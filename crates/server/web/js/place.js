// 地点选择器（第二轮改版）。
//
// 交互分成三块：
//   1. 触发框：像输入框一样显示「省 / 市 / 区县」chips（每级可点重选），点开后在
//      body 上挂一个 fixed 定位的 popover——不会被 .dialog > .form-body 的滚动裁切。
//   2. popover 有三个 tab：标准地名（行政区级联 + 详细地址 + 别名）、已有地点
//      （复用 store.places）、其他地区（自由输入 / 海外）。
//   3. read() 只在用户真正改动后组装 PlaceProfile 调 api.resolvePlace；未改动直接
//      返回原 id（不发请求）。所有地名、别名都用 textContent，不拼 innerHTML。
//
// 行政区数据按需加载并共享缓存：加载失败保留错误与重试；「已有地点」「其他地区」
// 完全不依赖这份数据，所以 china-admin.json 挂了也不会把已有地名的选择堵死。
// map-config.js 的 styleFor 用于选点小地图（跟随主地图的中文/English 语言偏好）；
// MapLibre 来自 window.maplibregl（由 index.html 加载）。

import { h, clear } from './dom.js';
import { store } from './store.js';
import { api } from './api.js';
import { DEFAULT_LANGUAGE, LANGUAGES, defaultBasemapFor, styleFor } from './map-config.js';

/** 选点小地图与主地图共用语言偏好；未设置时默认中文标注。 */
function miniMapStyle() {
  let language = DEFAULT_LANGUAGE;
  try {
    const stored = window.localStorage.getItem('zupu:map-language');
    if (LANGUAGES.some((item) => item.id === stored)) language = stored;
  } catch {
    // localStorage 不可用时退回中文默认。
  }
  const basemap = defaultBasemapFor(language);
  return styleFor(basemap.id, language);
}

const ADMIN_URL = '/static/data/china-admin.json';
const CHINA_CENTER = { lat: 35.0, lng: 104.0 };
const MAX_INFER_KM = 80;

/** 坐标精度的人话标签（与 store.precisionLabel 保持一致；这里不引 store 的内部依赖）。 */
const PRECISION_LABEL = {
  unknown: '尚未定位',
  province: '省级质心',
  prefecture: '地级市',
  county: '县级',
  site: '具体地点',
};
const PRECISION_VALUES = ['unknown', 'province', 'prefecture', 'county', 'site'];

const LEVEL_CONFIG = {
  province: { title: '选择省份', search: '搜索省份', noun: '省份' },
  city: { title: '选择城市', search: '搜索城市', noun: '城市' },
  county: { title: '选择区县', search: '搜索区县', noun: '区县' },
};

// ── 小工具（纯函数，便于单测） ───────────────────────────

const normCode = (value) => (value === null || value === undefined ? '' : String(value).trim());
const text = (value) => (typeof value === 'string' ? value.trim() : value === null || value === undefined ? '' : String(value).trim());

function numericOrNull(value) {
  if (value === null || value === undefined || value === '') return null;
  const number = Number(value);
  return Number.isFinite(number) ? number : null;
}

function validLatLng(lat, lng) {
  const la = numericOrNull(lat);
  const ln = numericOrNull(lng);
  if (la === null || ln === null) return null;
  if (la < -90 || la > 90 || ln < -180 || ln > 180) return null;
  return { lat: la, lng: ln };
}

function coordsFromPlace(place) {
  const coords = validLatLng(place?.lat, place?.lng);
  if (!coords) return null;
  const precision = PRECISION_VALUES.includes(place?.precision) && place.precision !== 'unknown' ? place.precision : 'site';
  return { ...coords, precision, inherited: true };
}

const roundCoord = (value) => Math.round(Number(value) * 1e6) / 1e6;
const formatCoord = (value) => String(roundCoord(value));

function samePin(a, b) {
  if (!a && !b) return true;
  if (!a || !b) return false;
  return Math.abs(Number(a.lat) - Number(b.lat)) < 1e-6 && Math.abs(Number(a.lng) - Number(b.lng)) < 1e-6;
}

function sameCodes(a, b) {
  return (
    (a.province_code ?? null) === (b.province_code ?? null) &&
    (a.city_code ?? null) === (b.city_code ?? null) &&
    (a.county_code ?? null) === (b.county_code ?? null)
  );
}

function haversineKm(lat1, lng1, lat2, lng2) {
  const rad = Math.PI / 180;
  const dLat = (lat2 - lat1) * rad;
  const dLng = (lng2 - lng1) * rad;
  const a = Math.sin(dLat / 2) ** 2 + Math.cos(lat1 * rad) * Math.cos(lat2 * rad) * Math.sin(dLng / 2) ** 2;
  return 6371.0088 * 2 * Math.atan2(Math.sqrt(a), Math.sqrt(1 - a));
}

// ── 行政区数据：加载、缓存、索引 ─────────────────────────

const adminMeta = new WeakMap();
let adminPromise = null;
let adminCache = null;

function normCenter(center) {
  if (!Array.isArray(center) || center.length < 2) return null;
  const lng = Number(center[0]);
  const lat = Number(center[1]);
  if (!Number.isFinite(lat) || !Number.isFinite(lng)) return null;
  if (lat < -90 || lat > 90 || lng < -180 || lng > 180) return null;
  return { lat, lng };
}

/** 归一化三级树并建立 code 索引。直辖市/省直辖的合成市、合成县会与上级同 code/name。 */
function normalizeAdmin(raw) {
  const provinces = [];
  const provinceByCode = new Map();
  const cityByCode = new Map();
  const countyByCode = new Map();
  const counties = [];

  for (const rawProvince of raw?.provinces ?? []) {
    const province = {
      code: normCode(rawProvince?.code),
      name: text(rawProvince?.name),
      center: normCenter(rawProvince?.center),
      cities: [],
    };
    for (const rawCity of rawProvince?.cities ?? []) {
      const city = {
        code: normCode(rawCity?.code),
        name: text(rawCity?.name),
        center: normCenter(rawCity?.center),
        counties: [],
      };
      for (const rawCounty of rawCity?.counties ?? []) {
        const county = {
          code: normCode(rawCounty?.code),
          name: text(rawCounty?.name),
          center: normCenter(rawCounty?.center),
        };
        city.counties.push(county);
        const entry = { province, city, county };
        counties.push(entry);
        if (county.code) {
          if (!countyByCode.has(county.code)) countyByCode.set(county.code, []);
          countyByCode.get(county.code).push(entry);
        }
      }
      province.cities.push(city);
      if (city.code) {
        if (!cityByCode.has(city.code)) cityByCode.set(city.code, []);
        cityByCode.get(city.code).push({ province, city });
      }
    }
    provinces.push(province);
    if (province.code) provinceByCode.set(province.code, province);
  }

  const admin = { provinces };
  adminMeta.set(admin, { provinceByCode, cityByCode, countyByCode, counties });
  return admin;
}

/**
 * 首次需要时加载 /static/data/china-admin.json；多个 picker、弹窗共享同一个 Promise。
 * 失败时清掉 Promise 以便重试（调用方显示错误与重试按钮）。
 */
export function loadAdmin() {
  if (adminCache) return Promise.resolve(adminCache);
  if (!adminPromise) {
    adminPromise = (async () => {
      let response;
      try {
        response = await fetch(ADMIN_URL);
      } catch {
        throw new Error('行政区划数据加载失败：网络连接异常，请检查网络后重试');
      }
      if (!response.ok) throw new Error(`行政区划数据加载失败：HTTP ${response.status}`);
      let raw;
      try {
        raw = await response.json();
      } catch {
        throw new Error('行政区划数据加载失败：返回的不是合法 JSON');
      }
      if (!raw || !Array.isArray(raw.provinces) || raw.provinces.length === 0) {
        throw new Error('行政区划数据加载失败：数据为空');
      }
      adminCache = normalizeAdmin(raw);
      return adminCache;
    })().catch((error) => {
      adminPromise = null;
      throw error;
    });
  }
  return adminPromise;
}

/**
 * 用 code 回填行政区路径。容忍缺级 / 只有县级 code 的记录（按市、省的归属逐级找回）。
 * @returns {{province: object|null, city: object|null, county: object|null}}
 */
export function resolveAdminPath(admin, codes = {}) {
  const empty = { province: null, city: null, county: null };
  const meta = adminMeta.get(admin);
  if (!meta) return empty;
  const pc = normCode(codes.province_code);
  const cc = normCode(codes.city_code);
  const xc = normCode(codes.county_code);

  if (xc) {
    const entries = meta.countyByCode.get(xc) ?? [];
    const hit =
      entries.find((entry) => (!cc || entry.city.code === cc) && (!pc || entry.province.code === pc)) ?? entries[0];
    if (hit) return { province: hit.province, city: hit.city, county: hit.county };
  }
  if (cc) {
    const entries = meta.cityByCode.get(cc) ?? [];
    const hit = entries.find((entry) => !pc || entry.province.code === pc) ?? entries[0];
    if (hit) return { province: hit.province, city: hit.city, county: null };
  }
  if (pc) {
    const province = meta.provinceByCode.get(pc) ?? null;
    if (province) return { province, city: null, county: null };
  }
  return empty;
}

/** 展示名：合成市（与省同 code/name）显示「市辖区」，合成县同理，避免「北京市 > 北京市」。 */
export function adminDisplayName(level, node, parent = null) {
  if (!node) return '';
  if (level !== 'province' && parent && node.code === parent.code && node.name === parent.name) return '市辖区';
  return node.name || node.code || '';
}

/** 今地名用的行政区链：相邻同名只留一次；跳过「省直辖县级行政区划」这种非地名层级。 */
export function adminChain(province = null, city = null, county = null) {
  const names = [];
  for (const node of [province, city, county]) {
    const name = text(node?.name);
    if (!name) continue;
    if (/直辖县级行政区划$/.test(name)) continue;
    if (names.includes(name)) continue;
    names.push(name);
  }
  return names.join('');
}

/** 已选行政区的中心：county → city → province；precision 表示这个中心点来自哪一级。 */
export function selectionCenter(province = null, city = null, county = null) {
  if (county?.center) return { lat: county.center.lat, lng: county.center.lng, precision: 'county' };
  if (city?.center) return { lat: city.center.lat, lng: city.center.lng, precision: 'prefecture' };
  if (province?.center) return { lat: province.center.lat, lng: province.center.lng, precision: 'province' };
  return null;
}

/** 最深已选层级对应的精度（picker 未选点时的 precision 依据）。 */
export function deepestPrecision(province = null, city = null, county = null) {
  if (county) return 'county';
  if (city) return 'prefecture';
  if (province) return 'province';
  return 'unknown';
}

/** 最近的县级中心（≤ maxKm）。用于旧地点无 codes 时按坐标推断回填（仅帮助用户）。 */
export function nearestCountyInAdmin(admin, lat, lng, maxKm = MAX_INFER_KM) {
  const meta = adminMeta.get(admin);
  const point = validLatLng(lat, lng);
  if (!meta || !point) return null;
  let best = null;
  for (const entry of meta.counties) {
    if (!entry.county.center) continue;
    const distanceKm = haversineKm(point.lat, point.lng, entry.county.center.lat, entry.county.center.lng);
    if (!best || distanceKm < best.distanceKm) best = { ...entry, distanceKm };
  }
  if (!best || best.distanceKm > maxKm) return null;
  return best;
}

/** loadAdmin + nearestCountyInAdmin 的便捷封装。 */
export async function inferAdminByCoords(lat, lng, maxKm = MAX_INFER_KM) {
  const admin = await loadAdmin();
  return nearestCountyInAdmin(admin, lat, lng, maxKm);
}

// ── MapLibre 相关的小工具 ───────────────────────────────

export function maplibreAvailable() {
  return typeof window !== 'undefined' && Boolean(window.maplibregl && typeof window.maplibregl.Map === 'function');
}

export function zoomForPrecision(precision) {
  return (
    { site: 12, county: 9.5, prefecture: 7.5, province: 5.5, unknown: 9 }[precision] ?? 8
  );
}

let closeActiveMapDialog = null;

/**
 * 地点 picker 的「地图选点」小弹窗。
 *
 * 返回 Promise：{lat, lng}（确认）/ 'clear'（清除选点）/ null（取消、Esc、关闭）。
 * 用 MapLibre + 当前语言默认矢量底图；支持滚轮缩放、点击放点、拖动标记微调。
 */
export function openMapPointDialog({ lat = null, lng = null, center = null, title = '地图选点' } = {}) {
  if (!maplibreAvailable()) {
    return Promise.reject(new Error('地图组件未加载，暂时无法在地图上选点'));
  }
  if (closeActiveMapDialog) closeActiveMapDialog(null);

  return new Promise((resolve) => {
    const lib = window.maplibregl;
    let settled = false;
    let destroyed = false;
    let map = null;
    let marker = null;
    let draft = validLatLng(lat, lng);
    const previousFocus = document.activeElement;

    const canvas = h('div', { class: 'plc-map-canvas', role: 'application', 'aria-label': '地图：点击放置定位点' });
    const readout = h('p', { class: 'plc-map-readout', 'aria-live': 'polite' });
    const okButton = h('button', { type: 'button', class: 'primary plc-map-ok' }, '使用此位置');
    const clearButton = h('button', { type: 'button', class: 'ghost plc-map-clear' }, '清除选点');
    const cancelButton = h('button', { type: 'button', class: 'ghost plc-map-cancel' }, '取消');
    const closeButton = h(
      'button',
      { type: 'button', class: 'icon plc-map-close', 'aria-label': '关闭地图选点' },
      '✕',
    );

    const overlay = h(
      'div',
      { class: 'plc-map-overlay' },
      h('div', { class: 'plc-map-backdrop', onclick: () => finish(null) }),
      h(
        'div',
        { class: 'plc-map-modal', role: 'dialog', 'aria-modal': 'true', 'aria-label': title },
        h('header', { class: 'plc-map-head' }, h('h3', {}, title), closeButton),
        canvas,
        h(
          'div',
          { class: 'plc-map-foot' },
          h(
            'div',
            { class: 'plc-map-info' },
            readout,
            h('p', { class: 'plc-map-tip' }, '滚轮缩放、拖动平移；点击地图放置定位点，也可以拖动标记微调。'),
          ),
          h('div', { class: 'plc-map-actions' }, clearButton, cancelButton, okButton),
        ),
      ),
    );

    function updateReadout() {
      if (draft) {
        readout.textContent = `纬度 ${draft.lat.toFixed(6)} · 经度 ${draft.lng.toFixed(6)}`;
        okButton.disabled = false;
        clearButton.disabled = false;
      } else {
        readout.textContent = '尚未选点 · 点击地图选择位置';
        okButton.disabled = true;
        clearButton.disabled = true;
      }
    }

    function ensureMarker() {
      if (destroyed || !map || !draft) return;
      try {
        if (!marker) {
          marker = new lib.Marker({ color: '#2f6b5b', draggable: true });
          marker.on('dragend', () => {
            if (destroyed || !marker) return;
            const position = marker.getLngLat();
            draft = { lat: position.lat, lng: position.lng };
            updateReadout();
          });
          marker.setLngLat([draft.lng, draft.lat]).addTo(map);
        } else {
          marker.setLngLat([draft.lng, draft.lat]);
        }
      } catch {
        // 标记画不出来时仍允许用点击得到的经纬度。
      }
    }

    function setDraft(point) {
      if (!point) return;
      draft = { lat: point.lat, lng: point.lng };
      ensureMarker();
      updateReadout();
    }

    let closeActive = null;
    function cleanup() {
      destroyed = true;
      if (closeActiveMapDialog === closeActive) closeActiveMapDialog = null;
      document.removeEventListener('keydown', onKeyDown, true);
      try {
        marker?.remove();
      } catch {
        // 地图可能已经销毁。
      }
      marker = null;
      try {
        map?.remove();
      } catch {
        // 地图实例可能尚未初始化完成。
      }
      map = null;
      overlay.remove();
      if (previousFocus && previousFocus.isConnected && typeof previousFocus.focus === 'function') {
        try {
          previousFocus.focus({ preventScroll: true });
        } catch {
          // 焦点恢复失败无所谓。
        }
      }
    }

    function finish(value) {
      if (settled) return;
      settled = true;
      cleanup();
      resolve(value);
    }
    closeActive = () => finish(null);
    closeActiveMapDialog = closeActive;

    function onKeyDown(event) {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      event.stopPropagation();
      event.stopImmediatePropagation();
      finish(null);
    }

    closeButton.addEventListener('click', () => finish(null));
    cancelButton.addEventListener('click', () => finish(null));
    okButton.addEventListener('click', () => {
      if (draft) finish({ lat: draft.lat, lng: draft.lng });
    });
    clearButton.addEventListener('click', () => finish('clear'));

    document.body.append(overlay);
    document.addEventListener('keydown', onKeyDown, true);

    const fallbackCenter = center ? validLatLng(center.lat, center.lng) : null;
    const start = draft ?? fallbackCenter ?? CHINA_CENTER;
    const startZoom = draft ? 11 : center ? zoomForPrecision(center.precision ?? 'prefecture') : 3.8;

    try {
      map = new lib.Map({
        container: canvas,
    style: miniMapStyle(),
        center: [start.lng, start.lat],
        zoom: startZoom,
        dragRotate: false,
        pitchWithRotate: false,
      });
      try {
        map.addControl(new lib.NavigationControl({ showCompass: false }), 'top-right');
      } catch {
        // 缩放按钮不是必须的，滚轮与触控仍然可用。
      }
      map.on('click', (event) => {
        if (!destroyed) setDraft({ lat: event.lngLat.lat, lng: event.lngLat.lng });
      });
      map.on('load', () => {
        if (!destroyed) ensureMarker();
      });
      map.on('error', () => {
        // 底图瓦片加载失败不打断选点：经纬度仍来自点击位置。
      });
    } catch {
      map = null;
      readout.textContent = '地图初始化失败，请关闭后重试，或直接手动填写经纬度。';
    }

    ensureMarker();
    updateReadout();
    try {
      cancelButton.focus({ preventScroll: true });
    } catch {
      // ignore
    }
  });
}

/**
 * 地点弹窗内的 inline 小地图（宽占满弹窗，点击/拖动更新坐标）。
 * 返回 null 表示 MapLibre 没加载或初始化失败——调用方据此显示降级提示。
 */
export function createPlaceMiniMap(container, { lat = null, lng = null, zoom = null, onPick = null } = {}) {
  const lib = typeof window !== 'undefined' ? window.maplibregl : null;
  if (!container || !lib || typeof lib.Map !== 'function') return null;

  const start = validLatLng(lat, lng);
  let map;
  try {
    map = new lib.Map({
      container,
    style: miniMapStyle(),
      center: start ? [start.lng, start.lat] : [CHINA_CENTER.lng, CHINA_CENTER.lat],
      zoom: zoom ?? (start ? 9 : 3.8),
      dragRotate: false,
      pitchWithRotate: false,
    });
  } catch {
    return null;
  }

  let destroyed = false;
  let loaded = false;
  let marker = null;
  let point = start;
  let pendingView = null;

  try {
    map.addControl(new lib.NavigationControl({ showCompass: false }), 'top-right');
  } catch {
    // ignore
  }

  function ensureMarker() {
    if (destroyed || !map || !point) return;
    try {
      if (!marker) {
        marker = new lib.Marker({ color: '#2f6b5b', draggable: true });
        marker.on('dragend', () => {
          if (destroyed || !marker) return;
          const position = marker.getLngLat();
          point = { lat: position.lat, lng: position.lng };
          onPick?.(point.lat, point.lng, 'drag');
        });
        marker.setLngLat([point.lng, point.lat]).addTo(map);
      } else {
        marker.setLngLat([point.lng, point.lat]);
      }
    } catch {
      // 标记失败不阻断经纬度输入。
    }
  }

  map.on('click', (event) => {
    if (destroyed) return;
    point = { lat: event.lngLat.lat, lng: event.lngLat.lng };
    ensureMarker();
    onPick?.(point.lat, point.lng, 'map');
  });

  map.on('load', () => {
    loaded = true;
    if (destroyed) return;
    if (pendingView) {
      try {
        map.jumpTo(pendingView);
      } catch {
        // ignore
      }
      pendingView = null;
    }
    ensureMarker();
  });

  map.on('error', () => {
    // 底图瓦片失败不影响点击选点。
  });

  ensureMarker();

  return {
    setPoint(latValue, lngValue, { fly = false } = {}) {
      if (destroyed) return;
      const next = validLatLng(latValue, lngValue);
      if (!next) return;
      point = next;
      ensureMarker();
      if (fly && loaded) {
        try {
          const currentZoom = typeof map.getZoom === 'function' ? map.getZoom() : 9;
          map.flyTo({ center: [next.lng, next.lat], zoom: Math.max(currentZoom, 9), speed: 1.4, essential: true });
        } catch {
          // ignore
        }
      }
    },
    clearPoint() {
      point = null;
      try {
        marker?.remove();
      } catch {
        // ignore
      }
      marker = null;
    },
    jumpTo(latValue, lngValue, zoomValue) {
      if (destroyed) return;
      const next = validLatLng(latValue, lngValue);
      if (!next) return;
      const view = { center: [next.lng, next.lat], ...(Number.isFinite(zoomValue) ? { zoom: zoomValue } : {}) };
      if (!loaded) {
        pendingView = view;
        return;
      }
      try {
        map.jumpTo(view);
      } catch {
        pendingView = view;
      }
    },
    isReady: () => !destroyed && Boolean(map),
    destroy() {
      if (destroyed) return;
      destroyed = true;
      try {
        marker?.remove();
      } catch {
        // ignore
      }
      marker = null;
      try {
        map?.remove();
      } catch {
        // ignore
      }
      map = null;
    },
  };
}

// ── 共享的「省 → 市 → 区县」级联组件 ────────────────────

function wireRovingList(list, itemSelector, searchInput) {
  list.addEventListener('focusin', (event) => {
    const item = event.target instanceof Element ? event.target.closest(itemSelector) : null;
    if (!item || !list.contains(item)) return;
    for (const other of list.querySelectorAll(itemSelector)) other.tabIndex = other === item ? 0 : -1;
  });
  list.addEventListener('keydown', (event) => {
    const items = [...list.querySelectorAll(itemSelector)];
    if (items.length === 0) return;
    const current = items.indexOf(document.activeElement);
    let next = -1;
    if (event.key === 'ArrowDown') next = current < 0 ? 0 : Math.min(items.length - 1, current + 1);
    else if (event.key === 'ArrowUp') {
      if (current <= 0) {
        event.preventDefault();
        searchInput?.focus();
        return;
      }
      next = current - 1;
    } else if (event.key === 'Home') next = 0;
    else if (event.key === 'End') next = items.length - 1;
    else return;
    event.preventDefault();
    items[next]?.focus();
  });
  if (searchInput) {
    searchInput.addEventListener('keydown', (event) => {
      if (event.key === 'ArrowDown') {
        event.preventDefault();
        list.querySelector(itemSelector)?.focus();
      } else if (event.key === 'Enter') {
        const first = list.querySelector(itemSelector);
        if (first) {
          event.preventDefault();
          event.stopPropagation();
          first.click();
        }
      }
    });
  }
}

function revealInList(list, item) {
  if (!list || !item || list.clientHeight <= 0) return;
  const top = item.offsetTop;
  const bottom = top + item.offsetHeight;
  if (top < list.scrollTop) list.scrollTop = top;
  else if (bottom > list.scrollTop + list.clientHeight) list.scrollTop = bottom - list.clientHeight;
}

/**
 * 省 → 市 → 区县 级联组件（picker 的 popover 与地点弹窗共用）。
 *
 * - chips 每级一个按钮：点已选层级会清空该级及下级并显示该级列表；
 *   未选层级也可点，会自动落到最早缺的那一级（再次点未完成的下级 / 继续选择）。
 * - 选省 → 自动列市；选市 → 自动列区县；选区县 → 完成（保持列表，等待下一步）。
 * - 搜索只过滤当前级；列表项是原生 button，支持方向键 / Enter。
 * - rollbackOnCancel=true 时，点 chip 清空后的状态在取消（Esc / 点外）时回滚，
 *   避免“只是想看看/重选”却把已选层级清掉；picker 会这样用。
 *
 * @returns {{node: HTMLElement, getSelection: Function, setSelectionByCodes: Function,
 *   selectLevel: Function, reset: Function, focusSearch: Function,
 *   commitPending: Function, cancelPending: Function, getLevel: Function, destroy: Function}}
 */
export function createAdminCascade({
  admin,
  onChange = null,
  rollbackOnCancel = false,
  ariaLabel = '省市区选择',
} = {}) {
  const meta = adminMeta.get(admin);
  if (!meta) throw new Error('行政区划数据不可用');

  const state = { province: null, city: null, county: null, level: 'province', query: '' };
  let pending = null;
  let visible = [];
  let destroyed = false;

  const chips = h('div', { class: 'plc-chips', role: 'group', 'aria-label': '已选行政区' });
  const levelTitle = h('span', { class: 'plc-level-title' });
  const levelCount = h('span', { class: 'plc-level-count' });
  const search = h('input', {
    type: 'search',
    class: 'plc-search',
    autocomplete: 'off',
    spellcheck: 'false',
    placeholder: '搜索省份',
    'aria-label': '搜索行政区',
  });
  const list = h('div', { class: 'plc-list', role: 'listbox', 'aria-label': '行政区列表' });
  const emptyNote = h('p', { class: 'plc-list-empty', hidden: true });
  const node = h(
    'div',
    { class: 'plc-cascade', role: 'group', 'aria-label': ariaLabel },
    chips,
    h('div', { class: 'plc-level-head' }, levelTitle, levelCount),
    h('div', { class: 'plc-search-wrap' }, search),
    list,
    emptyNote,
  );

  function getSelection() {
    return { province: state.province, city: state.city, county: state.county };
  }

  function snapshot() {
    return { province: state.province, city: state.city, county: state.county, level: state.level };
  }

  function emit(reason, level) {
    onChange?.(getSelection(), { reason, level, complete: Boolean(state.county) });
  }

  function parentOf(level) {
    if (level === 'city') return state.province;
    if (level === 'county') return state.city;
    return null;
  }

  function itemsFor(level) {
    if (level === 'province') return admin.provinces;
    if (level === 'city') return state.province?.cities ?? [];
    return state.city?.counties ?? [];
  }

  function nextLevel() {
    if (!state.province) return 'province';
    if (!state.city) return 'city';
    return 'county';
  }

  function isChosen(item, level) {
    const current = level === 'province' ? state.province : level === 'city' ? state.city : state.county;
    return Boolean(current && current.code === item.code);
  }

  function renderChips() {
    clear(chips);
    const definitions = [
      ['province', '省', state.province, '选择省份'],
      ['city', '市', state.city, '选择城市'],
      ['county', '区县', state.county, '选择区县'],
    ];
    definitions.forEach(([level, tag, value, emptyText], index) => {
      if (index > 0) chips.append(h('span', { class: 'plc-chip-sep', 'aria-hidden': 'true' }, '›'));
      const display = value ? adminDisplayName(level, value, parentOf(level)) : emptyText;
      const canonical = value?.name ?? '';
      chips.append(
        h(
          'button',
          {
            type: 'button',
            class: `plc-chip${value ? ' is-set' : ' is-empty'}`,
            dataset: { level },
            title: value ? `点击重新选择${tag}（${canonical}）` : emptyText,
            'aria-label': `${tag}：${value ? canonical : emptyText}，点击重新选择`,
            onclick: () => selectLevel(level),
          },
          h('span', { class: 'plc-chip-tag' }, tag),
          h('span', { class: 'plc-chip-text' }, display),
        ),
      );
    });
    chips.append(
      h(
        'button',
        {
          type: 'button',
          class: 'plc-chip-reset',
          title: '清空行政区，重新选择',
          onclick: () => reset(),
        },
        '清空重选',
      ),
    );
  }

  function renderList() {
    const level = state.level;
    const config = LEVEL_CONFIG[level];
    const source = itemsFor(level);
    const keyword = state.query.trim().toLowerCase();
    visible = source.filter((item) => {
      if (!keyword) return true;
      const display = adminDisplayName(level, item, parentOf(level));
      return display.toLowerCase().includes(keyword) || String(item.name ?? '').toLowerCase().includes(keyword);
    });

    let chosenIndex = -1;
    const fragment = document.createDocumentFragment();
    visible.forEach((item, index) => {
      const chosen = isChosen(item, level);
      if (chosen && !keyword) chosenIndex = index;
      const display = adminDisplayName(level, item, parentOf(level));
      const synthetic = display !== item.name;
      fragment.append(
        h(
          'button',
          {
            type: 'button',
            class: `plc-item${chosen ? ' is-selected' : ''}`,
            role: 'option',
            'aria-selected': String(chosen),
            tabindex: '-1',
            title: synthetic ? `${display}（${item.name}）` : item.name,
            dataset: { index: String(index) },
            onclick: () => choose(item),
          },
          h('span', { class: 'plc-item-name' }, display),
          chosen ? h('span', { class: 'plc-item-check', 'aria-hidden': 'true' }, '✓ 当前') : null,
        ),
      );
    });
    list.replaceChildren(fragment);

    const buttons = [...list.children];
    const focusIndex = keyword ? 0 : chosenIndex >= 0 ? chosenIndex : 0;
    buttons.forEach((button, index) => {
      button.tabIndex = index === focusIndex ? 0 : -1;
    });

    emptyNote.hidden = visible.length > 0;
    if (visible.length === 0) {
      emptyNote.textContent = keyword ? `没有匹配「${state.query.trim()}」的${config.noun}` : `暂无可选的${config.noun}`;
    }
    levelCount.textContent = keyword ? `${visible.length} / ${source.length} 个` : `共 ${source.length} 个`;

    if (chosenIndex >= 0) revealInList(list, buttons[chosenIndex]);
  }

  function render() {
    renderChips();
    const level = state.level;
    const config = LEVEL_CONFIG[level];
    const parent = parentOf(level);
    const parentName = parent ? adminDisplayName(level === 'county' ? 'county' : 'city', parent, level === 'county' ? state.province : null) : '';
    levelTitle.textContent = parentName ? `${config.title} · ${parentName}` : config.title;
    search.placeholder = config.search;
    search.setAttribute('aria-label', config.search);
    search.value = state.query;
    renderList();
  }

  function choose(item) {
    if (destroyed) return;
    pending = null;
    const level = state.level;
    if (level === 'province') {
      state.province = item;
      state.city = null;
      state.county = null;
      state.level = 'city';
    } else if (level === 'city') {
      state.city = item;
      state.county = null;
      state.level = 'county';
    } else {
      state.county = item;
    }
    state.query = '';
    render();
    emit('select', level);
    if (level !== 'county') focusSearch();
  }

  function selectLevel(level) {
    if (destroyed) return;
    let target = level;
    if (target === 'city' && !state.province) target = 'province';
    else if (target === 'county' && !state.province) target = 'province';
    else if (target === 'county' && !state.city) target = 'city';

    const before = snapshot();
    if (rollbackOnCancel) pending = before;
    else pending = null;

    if (target === 'province') {
      state.province = null;
      state.city = null;
      state.county = null;
    } else if (target === 'city') {
      state.city = null;
      state.county = null;
    } else {
      state.county = null;
    }
    state.level = target;
    state.query = '';
    render();
    emit('open-level', target);
    focusSearch();
  }

  function reset() {
    if (destroyed) return;
    pending = null;
    state.province = null;
    state.city = null;
    state.county = null;
    state.level = 'province';
    state.query = '';
    render();
    emit('reset', 'province');
    focusSearch();
  }

  function setSelectionByCodes(codes = {}, { silent = true } = {}) {
    if (destroyed) return;
    pending = null;
    const resolved = resolveAdminPath(admin, codes);
    state.province = resolved.province;
    state.city = resolved.city;
    state.county = resolved.county;
    state.level = nextLevel();
    state.query = '';
    render();
    if (!silent) emit('select', state.level);
  }

  function focusSearch() {
    try {
      search.focus({ preventScroll: true });
    } catch {
      // ignore
    }
  }

  function commitPending() {
    if (!pending) return false;
    pending = null;
    return true;
  }

  function cancelPending() {
    if (!pending) return false;
    const before = pending;
    pending = null;
    state.province = before.province;
    state.city = before.city;
    state.county = before.county;
    state.level = before.level;
    state.query = '';
    render();
    emit('restore', before.level);
    return true;
  }

  search.addEventListener('input', () => {
    state.query = search.value;
    renderList();
  });

  wireRovingList(list, '.plc-item', search);
  render();

  return {
    node,
    getSelection,
    setSelectionByCodes,
    selectLevel,
    reset,
    focusSearch,
    commitPending,
    cancelPending,
    getLevel: () => state.level,
    destroy() {
      destroyed = true;
      pending = null;
      clear(node);
      clear(list);
    },
  };
}

// ── 地点 picker ─────────────────────────────────────────

let activePopover = null;

/**
 * @param {object} options
 * @param {number|null} [options.selectedId] 已选地点 id（编辑已有记录时预填）
 * @param {string} [options.name] 没有 selectedId 时的初始文本（兼容旧签名，按自由输入解析）
 * @param {string} [options.placeholder]
 * @param {boolean} [options.allowCreate]
 * @param {string} [options.ariaLabel]
 * @returns {{node: HTMLElement, read: () => Promise<number|null>, focus: () => void}}
 */
export function placePicker({
  selectedId = null,
  name = '',
  placeholder = '选择省 / 市 / 区县，可补充详细地址',
  allowCreate = true,
  ariaLabel = '地点',
} = {}) {
  const initialSelectedId = selectedId === null || selectedId === undefined ? null : selectedId;
  const initialPlace = initialSelectedId !== null ? store.places.get(initialSelectedId) ?? null : null;
  const initialName = initialSelectedId === null ? text(name) : '';

  const emptyStandard = () => ({ p: null, c: null, co: null, detail: '', alias: '', pin: null });
  const emptyOther = () => ({ name: '', detail: '', alias: '', pin: null });
  const nodeFromFields = (code, nodeName) => {
    const c = normCode(code);
    if (!c) return null;
    const n = text(nodeName);
    return { code: c, name: n || c, center: null };
  };
  function prefillStandard(place) {
    if (!place) return emptyStandard();
    return {
      p: nodeFromFields(place.province_code, place.province_name),
      c: nodeFromFields(place.city_code, place.city_name),
      co: nodeFromFields(place.county_code, place.county_name),
      detail: typeof place.detail === 'string' ? place.detail : '',
      // 回填历史名：否则只改详细地址时 historical_name 会被替换成新地名，
      // 服务端按同名复用找不到旧地点，会静默新建一条并把旧别名丢失。
      alias: typeof place.historical_name === 'string' ? place.historical_name : '',
      pin: coordsFromPlace(place),
    };
  }

  const state = {
    mode: 'standard',
    existingId: initialSelectedId,
    standard: prefillStandard(initialPlace),
    other: emptyOther(),
  };
  if (initialName) state.other.name = initialName;

  let sourceId = initialSelectedId;
  const hasStructuredCodes = () => Boolean(state.standard.p || state.standard.c || state.standard.co);

  function snapshotStandard() {
    return {
      province_code: state.standard.p?.code ?? null,
      city_code: state.standard.c?.code ?? null,
      county_code: state.standard.co?.code ?? null,
      detail: state.standard.detail.trim(),
      alias: state.standard.alias.trim(),
      pin: state.standard.pin ? { lat: Number(state.standard.pin.lat), lng: Number(state.standard.pin.lng) } : null,
    };
  }
  function snapshotOther() {
    return {
      name: state.other.name.trim(),
      detail: state.other.detail.trim(),
      alias: state.other.alias.trim(),
      pin: state.other.pin ? { lat: Number(state.other.pin.lat), lng: Number(state.other.pin.lng) } : null,
    };
  }

  let baselineStandard = snapshotStandard();
  // name 作为初始文本时应该被视为“待创建”：基线留空，read() 才会去 resolve。
  let baselineOther = initialName ? { name: '', detail: '', alias: '', pin: null } : snapshotOther();

  if (initialSelectedId === null) {
    state.mode = initialName ? 'other' : allowCreate ? 'standard' : 'existing';
  } else {
    state.mode = allowCreate && hasStructuredCodes() ? 'standard' : 'existing';
  }

  // ── 触发框 ──────────────────────────────────────────
  const triggerBody = h('div', { class: 'plc-trigger-body' });
  const openBtn = h(
    'button',
    { type: 'button', class: 'plc-open', 'aria-haspopup': 'dialog', 'aria-expanded': 'false', 'aria-label': `打开${ariaLabel}选择`, title: '打开地点选择' },
    '▾',
  );
  const trigger = h(
    'div',
    { class: 'plc-trigger', role: 'group', 'aria-label': ariaLabel, title: placeholder || ariaLabel },
    triggerBody,
    openBtn,
  );
  const clearBtn = h(
    'button',
    { type: 'button', class: 'plc-clear', title: '清空地点', 'aria-label': `清空${ariaLabel}`, hidden: true },
    '×',
  );
  const sub = h('p', { class: 'plc-sub', hidden: true });
  const field = h('div', { class: 'plc-field' }, h('div', { class: 'plc-control' }, trigger, clearBtn), sub);

  // ── popover 里的输入项 ──────────────────────────────
  const detailInput = h('input', {
    type: 'text',
    class: 'plc-detail-input',
    maxlength: 256,
    autocomplete: 'off',
    value: state.standard.detail,
    placeholder: '村 / 街道 / 门牌 / 自然村（可选）',
  });
  const aliasInput = h('input', {
    type: 'text',
    class: 'plc-alias-input',
    maxlength: 128,
    autocomplete: 'off',
    value: state.standard.alias,
    placeholder: '如旧地名「江西吉安府庐陵县」；留空自动用今地名',
  });
  const otherNameInput = h('input', {
    type: 'text',
    class: 'plc-other-name',
    maxlength: 128,
    autocomplete: 'off',
    value: state.other.name,
    placeholder: '地名，如：海外新加坡 / 台湾 / 某古村',
  });
  const otherDetailInput = h('input', {
    type: 'text',
    class: 'plc-other-detail',
    maxlength: 256,
    autocomplete: 'off',
    value: state.other.detail,
    placeholder: '详细地址（可选）',
  });
  const otherAliasInput = h('input', {
    type: 'text',
    class: 'plc-other-alias',
    maxlength: 128,
    autocomplete: 'off',
    value: state.other.alias,
    placeholder: '历史地名 / 别称（可选，留空自动）',
  });

  // ── 地图坐标行（标准 / 其他地区各一份，共用同一份状态） ──
  const pinRows = {};
  function buildPinRow(mode) {
    const status = h('span', { class: 'plc-pin-status' });
    const mapButton = h('button', { type: 'button', class: 'ghost plc-map-btn' }, '地图选点');
    const clearPinButton = h('button', { type: 'button', class: 'ghost plc-pin-clear' }, '清除选点');
    const note = h('p', { class: 'plc-map-note', hidden: true }, '地图组件未加载（maplibre），暂时不能在地图上选点；稍后重试，或到详情页手动填写经纬度。');
    const row = h(
      'div',
      { class: 'plc-pin' },
      h('div', { class: 'plc-pin-main' }, h('span', { class: 'plc-pin-label' }, '地图坐标'), status),
      h('div', { class: 'plc-pin-actions' }, mapButton, clearPinButton),
      note,
    );
    mapButton.addEventListener('click', () => {
      if (mapButton.disabled) return;
      openMapForMode(mode);
    });
    clearPinButton.addEventListener('click', () => {
      if (!state[mode].pin) return;
      state[mode].pin = null;
      renderPinRows();
      syncUi();
    });
    pinRows[mode] = { status, mapButton, clearPinButton, note };
    return row;
  }

  function currentStandardCenter() {
    const st = state.standard;
    const codes = { province_code: st.p?.code ?? null, city_code: st.c?.code ?? null, county_code: st.co?.code ?? null };
    const resolved = adminCache ? resolveAdminPath(adminCache, codes) : { province: st.p, city: st.c, county: st.co };
    return selectionCenter(resolved.province, resolved.city, resolved.county);
  }

  function pinStatusFor(mode) {
    const bucket = state[mode];
    if (bucket.pin) {
      const precision = bucket.pin.precision ?? 'site';
      return `已选坐标：纬度 ${Number(bucket.pin.lat).toFixed(6)}，经度 ${Number(bucket.pin.lng).toFixed(6)}（精度：${PRECISION_LABEL[precision] ?? precision}）`;
    }
    if (mode === 'standard') {
      if (!state.standard.p) return '未选点；选择行政区后会自动使用行政区中心。';
      const center = currentStandardCenter();
      const precision = deepestPrecision(state.standard.p, state.standard.c, state.standard.co);
      const label = PRECISION_LABEL[precision] ?? precision;
      if (center) {
        return `未选点；保存时使用行政区中心（约 ${center.lat.toFixed(3)}, ${center.lng.toFixed(3)}，精度：${label}）。`;
      }
      return `未选点；保存时使用行政区中心（精度：${label}）。`;
    }
    return '未选点；自由输入的地点将不带坐标（精度：未知）。';
  }

  function renderPinRows() {
    const available = maplibreAvailable();
    for (const mode of Object.keys(pinRows)) {
      const row = pinRows[mode];
      row.status.textContent = pinStatusFor(mode);
      row.clearPinButton.hidden = !state[mode].pin;
      row.mapButton.disabled = !available;
      row.mapButton.title = available ? '在地图上点选位置（精度记为具体地点）' : '地图组件尚未加载';
      row.note.hidden = available;
    }
  }

  // ── 已有地点 tab ────────────────────────────────────
  const existingSearch = h('input', {
    type: 'search',
    class: 'plc-existing-search',
    autocomplete: 'off',
    spellcheck: 'false',
    placeholder: '搜索已有地点：历史地名 / 今地名 / 行政区',
    'aria-label': '搜索已有地点',
  });
  const existingList = h('div', { class: 'plc-existing-list', role: 'listbox', 'aria-label': '已有地点列表' });
  const existingEmpty = h('p', { class: 'plc-empty', hidden: true });
  const existingHint = h(
    'p',
    { class: 'plc-tab-hint' },
    '选择已有地点会直接把这条记录关联到它；要改行政区或详细地址，请用「标准地名」新建，或到详情页点地名编辑。',
  );

  // ── popover ─────────────────────────────────────────
  const tabs = [
    ['standard', '标准地名'],
    ['existing', '已有地点'],
    ['other', '其他地区'],
  ].map(([mode, label]) =>
    h(
      'button',
      {
        type: 'button',
        role: 'tab',
        class: 'plc-tab',
        dataset: { mode },
        'aria-selected': 'false',
        tabindex: '-1',
        onclick: () => setMode(mode),
      },
      label,
    ),
  );
  const tablist = h('div', { class: 'plc-tabs', role: 'tablist', 'aria-label': '地点输入方式' }, tabs);

  const adminHost = h('div', { class: 'plc-admin-host' });
  const standardAllowNote = h(
    'p',
    { class: 'plc-allow-note', hidden: allowCreate },
    '当前表单只能复用已有地点，或保留原地点；用「标准地名 / 其他地区」新建时保存会提示失败。',
  );
  const otherAllowNote = h(
    'p',
    { class: 'plc-allow-note', hidden: allowCreate },
    '当前表单只能复用已有地点，或保留原地点；自由输入新建时保存会提示失败。',
  );
  const standardPanel = h(
    'div',
    { class: 'plc-panel', role: 'tabpanel', 'aria-label': '标准地名', dataset: { panel: 'standard' } },
    adminHost,
    h('div', { class: 'plc-fields' },
      h('label', { class: 'plc-input-field' }, h('span', {}, '详细地址'), detailInput),
      h('label', { class: 'plc-input-field' }, h('span', {}, '历史地名 / 别称（可选，留空自动用今地名）'), aliasInput),
      buildPinRow('standard'),
    ),
    standardAllowNote,
    h(
      'div',
      { class: 'plc-pop-foot' },
      h('span', { class: 'plc-foot-hint' }, '选择省 → 市 → 区县后可继续填详细地址；旧地名请写进「历史地名 / 别称」。'),
      h('button', { type: 'button', class: 'primary plc-done', onclick: () => closePopover({ restorePending: false, refocus: true }) }, '完成'),
    ),
  );

  const existingPanel = h(
    'div',
    { class: 'plc-panel', role: 'tabpanel', 'aria-label': '已有地点', dataset: { panel: 'existing' } },
    existingSearch,
    existingList,
    existingEmpty,
    existingHint,
    h(
      'div',
      { class: 'plc-pop-foot' },
      h('span', { class: 'plc-foot-hint' }, '列表来自本谱已登记的地点。'),
      h('button', { type: 'button', class: 'primary plc-done', onclick: () => closePopover({ restorePending: false, refocus: true }) }, '完成'),
    ),
  );

  const otherPanel = h(
    'div',
    { class: 'plc-panel', role: 'tabpanel', 'aria-label': '其他地区', dataset: { panel: 'other' } },
    h('div', { class: 'plc-fields' },
      h('label', { class: 'plc-input-field' }, h('span', {}, '地名'), otherNameInput),
      h('label', { class: 'plc-input-field' }, h('span', {}, '详细地址（可选）'), otherDetailInput),
      h('label', { class: 'plc-input-field' }, h('span', {}, '历史地名 / 别称（可选，留空自动用今地名）'), otherAliasInput),
      buildPinRow('other'),
    ),
    otherAllowNote,
    h(
      'div',
      { class: 'plc-pop-foot' },
      h('span', { class: 'plc-foot-hint' }, '没有标准行政区或位于海外时使用；今地名 = 地名 + 详细地址。'),
      h('button', { type: 'button', class: 'primary plc-done', onclick: () => closePopover({ restorePending: false, refocus: true }) }, '完成'),
    ),
  );

  const panels = { standard: standardPanel, existing: existingPanel, other: otherPanel };
  const popover = h(
    'div',
    { class: 'plc-popover', role: 'dialog', 'aria-label': `${ariaLabel}选择`, 'aria-modal': 'false' },
    tablist,
    standardPanel,
    existingPanel,
    otherPanel,
  );
  // 初始 tabindex / hidden 状态（真正的显隐由 showPanel 每次同步）。
  for (const [mode, tab] of tabs.entries()) tab.tabIndex = mode === 0 ? 0 : -1;

  // ── 事件：输入同步 ──────────────────────────────────
  detailInput.addEventListener('input', () => {
    state.standard.detail = detailInput.value;
    syncUi();
  });
  aliasInput.addEventListener('input', () => {
    state.standard.alias = aliasInput.value;
    syncUi();
  });
  otherNameInput.addEventListener('input', () => {
    state.other.name = otherNameInput.value;
    syncUi();
  });
  otherDetailInput.addEventListener('input', () => {
    state.other.detail = otherDetailInput.value;
    syncUi();
  });
  otherAliasInput.addEventListener('input', () => {
    state.other.alias = otherAliasInput.value;
    syncUi();
  });
  existingSearch.addEventListener('input', () => renderExistingList());

  clearBtn.addEventListener('click', (event) => {
    event.stopPropagation();
    clearAll();
  });

  trigger.addEventListener('click', (event) => {
    if (event.target instanceof Element && event.target.closest('button')) return;
    if (isOpen) return;
    openPanelAtLevel(null);
  });
  openBtn.addEventListener('click', (event) => {
    event.stopPropagation();
    if (isOpen) closePopover({ restorePending: true, refocus: true });
    else openPanelAtLevel(null);
  });

  tablist.addEventListener('keydown', (event) => {
    if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
    const index = tabs.indexOf(document.activeElement);
    if (index < 0) return;
    event.preventDefault();
    const next = tabs[(index + (event.key === 'ArrowRight' ? 1 : tabs.length - 1)) % tabs.length];
    next.focus();
    setMode(next.dataset.mode);
  });
  tablist.addEventListener('click', (event) => {
    const tab = event.target instanceof Element ? event.target.closest('.plc-tab') : null;
    if (tab && tab.dataset.mode !== state.mode) setMode(tab.dataset.mode);
  });
  // tab 上的 onclick 与 tablist 的 click 会重复触发；setMode 对同值直接 return，所以安全。

  wireRovingList(existingList, '.plc-existing-item', existingSearch);

  // ── 级联加载 ────────────────────────────────────────
  let cascade = null;
  let cascadePromise = null;
  let adminErrorShown = false;

  function upgradeStandardNodes() {
    if (!adminCache) return;
    const current = {
      province_code: state.standard.p?.code ?? null,
      city_code: state.standard.c?.code ?? null,
      county_code: state.standard.co?.code ?? null,
    };
    if (!sameCodes(current, baselineStandard)) return;
    const resolved = resolveAdminPath(adminCache, current);
    if (!resolved.province && !resolved.city && !resolved.county) return;
    state.standard.p = resolved.province;
    state.standard.c = resolved.city;
    state.standard.co = resolved.county;
    baselineStandard.province_code = resolved.province?.code ?? null;
    baselineStandard.city_code = resolved.city?.code ?? null;
    baselineStandard.county_code = resolved.county?.code ?? null;
    syncUi();
  }

  function showAdminError(error) {
    adminErrorShown = true;
    const message = error?.message || '行政区划数据加载失败';
    const retry = h(
      'button',
      {
        type: 'button',
        class: 'ghost plc-admin-retry',
        onclick: () => {
          cascadePromise = null;
          prepareCascade()
            .then(() => {
              if (!isOpen || state.mode !== 'standard' || !cascade) return;
              syncCascadeFromState();
              cascade.focusSearch();
            })
            .catch(() => {});
        },
      },
      '重试',
    );
    adminHost.replaceChildren(
      h(
        'div',
        { class: 'plc-admin-error', role: 'alert' },
        h('p', { class: 'plc-admin-error-text' }, message),
        h('p', { class: 'plc-admin-hint' }, '已有地点与「其他地区」仍可使用；也可以稍后重试。'),
        retry,
      ),
    );
  }

  function prepareCascade() {
    if (cascade) return Promise.resolve(cascade);
    if (cascadePromise) return cascadePromise;
    adminErrorShown = false;
    adminHost.replaceChildren(h('p', { class: 'plc-admin-loading' }, '正在加载行政区划数据…'));
    cascadePromise = loadAdmin()
      .then((admin) => {
        adminCache = admin;
        upgradeStandardNodes();
        cascade = createAdminCascade({
          admin,
          rollbackOnCancel: true,
          ariaLabel: '省 → 市 → 区县',
          onChange: handleCascadeChange,
        });
        cascade.setSelectionByCodes(codesOfStandard(), { silent: true });
        adminHost.replaceChildren(cascade.node);
        return cascade;
      })
      .catch((error) => {
        showAdminError(error);
        throw error;
      })
      .finally(() => {
        cascadePromise = null;
      });
    return cascadePromise;
  }

  function codesOfStandard() {
    return {
      province_code: state.standard.p?.code ?? null,
      city_code: state.standard.c?.code ?? null,
      county_code: state.standard.co?.code ?? null,
    };
  }

  function syncCascadeFromState() {
    if (!cascade) return;
    cascade.setSelectionByCodes(codesOfStandard(), { silent: true });
  }

  function handleCascadeChange(selection, meta) {
    state.standard.p = selection.province;
    state.standard.c = selection.city;
    state.standard.co = selection.county;
    const reason = meta?.reason;
    if (reason === 'select' || reason === 'reset') state.standard.pin = null;
    syncUi();
    renderPinRows();
    if (reason === 'select' && meta?.level === 'county') {
      try {
        detailInput.focus({ preventScroll: false });
      } catch {
        // ignore
      }
    }
  }

  // ── 已有地点列表 ────────────────────────────────────
  function existingMeta(place) {
    const bits = [];
    if (place.province_name || place.city_name || place.county_name) {
      bits.push([place.province_name, place.city_name, place.county_name].filter(Boolean).join(' / '));
    }
    if (place.detail) bits.push(place.detail);
    if (validLatLng(place.lat, place.lng)) {
      const label = PRECISION_LABEL[place.precision];
      bits.push(label ? `已定位（${label}）` : '已定位');
    } else {
      bits.push('尚未定位');
    }
    return bits.join(' · ');
  }

  function renderExistingList() {
    const rawQuery = existingSearch.value.trim();
    const query = rawQuery.toLowerCase();
    const all = [...store.places.values()];
    const matches = all.filter((place) => {
      if (!query) return true;
      const haystack = [
        place.historical_name,
        place.modern_name,
        place.province_name,
        place.city_name,
        place.county_name,
        place.detail,
      ]
        .filter((value) => typeof value === 'string')
        .join(' ')
        .toLowerCase();
      return haystack.includes(query);
    });
    matches.sort((a, b) => String(a.historical_name ?? '').localeCompare(String(b.historical_name ?? ''), 'zh-CN'));

    let focusIndex = 0;
    if (!query) {
      const selectedIndex = matches.findIndex((place) => state.existingId !== null && place.id === state.existingId);
      if (selectedIndex >= 0) focusIndex = selectedIndex;
    }
    const fragment = document.createDocumentFragment();
    matches.forEach((place) => {
      const selected = state.existingId !== null && place.id === state.existingId;
      const modern = typeof place.modern_name === 'string' ? place.modern_name.trim() : '';
      const displayName = typeof place.historical_name === 'string' && place.historical_name.trim() ? place.historical_name : `地点 #${place.id}`;
      fragment.append(
        h(
          'button',
          {
            type: 'button',
            class: `plc-existing-item${selected ? ' is-selected' : ''}`,
            role: 'option',
            'aria-selected': String(selected),
            tabindex: '-1',
            onclick: () => chooseExisting(place.id),
          },
          h(
            'span',
            { class: 'plc-existing-main' },
            h('span', { class: 'plc-existing-name' }, displayName, selected ? h('span', { class: 'plc-existing-badge' }, '当前') : null),
            modern && modern !== displayName ? h('span', { class: 'plc-existing-modern' }, `今：${modern}`) : null,
            h('span', { class: 'plc-existing-meta' }, existingMeta(place)),
          ),
        ),
      );
    });
    existingList.replaceChildren(fragment);
    const buttons = [...existingList.children];
    buttons.forEach((button, index) => {
      button.tabIndex = index === focusIndex ? 0 : -1;
    });
    existingEmpty.hidden = matches.length > 0;
    if (matches.length === 0) {
      existingEmpty.textContent =
        all.length === 0
          ? '还没有已有地点；可以切到「标准地名」新建一个。'
          : `没有匹配「${rawQuery}」的已有地点；可换个关键词，或切到「标准地名」新建。`;
    }
    if (focusIndex >= 0 && buttons[focusIndex]) revealInList(existingList, buttons[focusIndex]);
  }

  // ── 状态切换 ────────────────────────────────────────
  function applySource(placeId) {
    const place = store.places.get(placeId) ?? null;
    sourceId = placeId;
    state.existingId = placeId;
    state.standard = prefillStandard(place);
    state.other = emptyOther();
    baselineStandard = snapshotStandard();
    baselineOther = snapshotOther();
    upgradeStandardNodes();
    syncInputsFromState();
    syncUi();
  }

  function chooseExisting(placeId) {
    applySource(placeId);
    state.mode = 'existing';
    if (cascade) cascade.setSelectionByCodes(codesOfStandard(), { silent: true });
    syncUi();
    closePopover({ restorePending: false });
    if (openBtn.isConnected) openBtn.focus({ preventScroll: true });
  }

  function clearAll() {
    closePopover({ restorePending: false });
    sourceId = null;
    state.existingId = null;
    state.standard = emptyStandard();
    state.other = emptyOther();
    baselineStandard = snapshotStandard();
    baselineOther = snapshotOther();
    state.mode = allowCreate ? 'standard' : 'existing';
    if (cascade) cascade.setSelectionByCodes({ province_code: null, city_code: null, county_code: null }, { silent: true });
    syncInputsFromState();
    renderExistingList();
    syncUi();
    openPanelAtLevel(null);
  }

  function syncInputsFromState() {
    detailInput.value = state.standard.detail;
    aliasInput.value = state.standard.alias;
    otherNameInput.value = state.other.name;
    otherDetailInput.value = state.other.detail;
    otherAliasInput.value = state.other.alias;
    existingSearch.value = '';
    renderPinRows();
  }

  // ── popover 开关 / 定位 / 事件 ──────────────────────
  let isOpen = false;
  let modalObserver = null;

  function positionPopover() {
    if (!isOpen) return;
    const rect = trigger.getBoundingClientRect();
    if (rect.bottom < 0 || rect.top > window.innerHeight || rect.width === 0) {
      closePopover({ restorePending: true });
      return;
    }
    const margin = 8;
    const gap = 6;
    const width = Math.min(470, Math.max(220, window.innerWidth - margin * 2));
    const left = Math.max(margin, Math.min(rect.left, window.innerWidth - width - margin));
    popover.style.width = `${width}px`;
    popover.style.left = `${left}px`;
    const spaceBelow = window.innerHeight - rect.bottom - gap - margin;
    const spaceAbove = rect.top - gap - margin;
    popover.style.top = '';
    popover.style.bottom = '';
    if (spaceBelow >= 280 || spaceBelow >= spaceAbove) {
      popover.style.top = `${Math.max(margin, rect.bottom + gap)}px`;
      popover.style.maxHeight = `${Math.max(180, Math.min(620, spaceBelow))}px`;
    } else {
      popover.style.bottom = `${Math.max(margin, window.innerHeight - rect.top + gap)}px`;
      popover.style.maxHeight = `${Math.max(180, Math.min(620, spaceAbove))}px`;
    }
  }

  function onViewportChange(event) {
    if (!isOpen) return;
    if (event?.type === 'scroll' && popover.contains(event.target)) return;
    if (!trigger.isConnected) {
      closePopover({ restorePending: true });
      return;
    }
    positionPopover();
  }

  function onDocPointerDown(event) {
    if (!isOpen) return;
    const target = event.target;
    if (!(target instanceof Node)) return;
    if (popover.contains(target) || trigger.contains(target) || clearBtn.contains(target)) return;
    closePopover({ restorePending: true });
  }

  function onDocKeyDown(event) {
    if (!isOpen || event.key !== 'Escape') return;
    // 只收 popover，不让外层 dialog 的 Esc 监听顺手关掉整个对话框。
    event.preventDefault();
    event.stopPropagation();
    event.stopImmediatePropagation();
    closePopover({ restorePending: true, refocus: true });
  }

  function onModalMutation() {
    const modal = document.getElementById('modal');
    if (!isOpen) return;
    if (!trigger.isConnected || !modal || modal.hidden) closePopover({ restorePending: false });
  }

  const controller = { close: () => closePopover({ restorePending: true }) };

  function openPopoverDom() {
    if (isOpen) return;
    if (activePopover && activePopover !== controller) activePopover.close();
    document.body.append(popover);
    isOpen = true;
    activePopover = controller;
    field.classList.add('is-open');
    trigger.classList.add('is-open');
    openBtn.setAttribute('aria-expanded', 'true');
    positionPopover();
    document.addEventListener('pointerdown', onDocPointerDown, true);
    document.addEventListener('keydown', onDocKeyDown, true);
    window.addEventListener('resize', onViewportChange);
    window.addEventListener('scroll', onViewportChange, true);
    const modal = document.getElementById('modal');
    if (modal && trigger.closest('#modal')) {
      modalObserver = new MutationObserver(onModalMutation);
      modalObserver.observe(modal, { childList: true, attributes: true, attributeFilter: ['hidden'] });
    }
    renderTabsAndPanels();
    renderPinRows();
    renderExistingList();
  }

  function closePopover({ restorePending = true, refocus = false } = {}) {
    if (!isOpen) return;
    isOpen = false;
    if (cascade) {
      if (restorePending) {
        cascade.cancelPending();
      } else if (cascade.commitPending()) {
        // 点 chip 清空后没再选、但明确点了“完成”或点了地图：按清空后的状态继续。
        state.standard.pin = null;
      }
    }
    document.removeEventListener('pointerdown', onDocPointerDown, true);
    document.removeEventListener('keydown', onDocKeyDown, true);
    window.removeEventListener('resize', onViewportChange);
    window.removeEventListener('scroll', onViewportChange, true);
    if (modalObserver) {
      modalObserver.disconnect();
      modalObserver = null;
    }
    popover.remove();
    field.classList.remove('is-open');
    trigger.classList.remove('is-open');
    openBtn.setAttribute('aria-expanded', 'false');
    if (activePopover === controller) activePopover = null;
    renderPinRows();
    syncUi();
    if (refocus && openBtn.isConnected) openBtn.focus({ preventScroll: true });
  }

  function renderTabsAndPanels() {
    for (const tab of tabs) {
      const active = tab.dataset.mode === state.mode;
      tab.classList.toggle('is-active', active);
      tab.setAttribute('aria-selected', String(active));
      tab.tabIndex = active ? 0 : -1;
    }
    for (const [mode, panel] of Object.entries(panels)) panel.hidden = mode !== state.mode;
  }

  function focusPanelDefault() {
    if (state.mode === 'existing') {
      renderExistingList();
      try {
        existingSearch.focus({ preventScroll: true });
      } catch {
        // ignore
      }
    } else if (state.mode === 'other') {
      try {
        otherNameInput.focus({ preventScroll: true });
      } catch {
        // ignore
      }
    }
  }

  function openPanelAtLevel(level = null, { focus = 'auto' } = {}) {
    if (level) state.mode = 'standard';
    renderTabsAndPanels();
    if (!isOpen) openPopoverDom();
    else {
      renderTabsAndPanels();
      renderPinRows();
      if (state.mode === 'existing') renderExistingList();
    }

    if (state.mode === 'standard') {
      if (isOpen && cascade && level) cascade.cancelPending();
      prepareCascade()
        .then(() => {
          if (!isOpen || state.mode !== 'standard' || !cascade) return;
          syncCascadeFromState();
          if (level) cascade.selectLevel(level);
          if (focus === 'detail') {
            try {
              detailInput.focus({ preventScroll: false });
            } catch {
              // ignore
            }
          } else {
            cascade.focusSearch();
          }
        })
        .catch(() => {});
    } else {
      focusPanelDefault();
    }
  }

  function setMode(mode) {
    if (mode === state.mode) return;
    if (cascade) cascade.cancelPending();
    state.mode = mode;
    renderTabsAndPanels();
    if (!isOpen) return;
    if (mode === 'standard') {
      prepareCascade()
        .then(() => {
          if (!isOpen || state.mode !== 'standard' || !cascade) return;
          syncCascadeFromState();
          cascade.focusSearch();
        })
        .catch(() => {});
    } else {
      focusPanelDefault();
      renderPinRows();
    }
  }

  // ── 地图选点（从 popover 里打开） ────────────────────
  async function openMapForMode(mode) {
    if (!maplibreAvailable()) {
      renderPinRows();
      return;
    }
    closePopover({ restorePending: false });
    try {
      await loadAdmin();
    } catch {
      // 行政区加载失败时仍可基于已有 pin 或中国全境选点。
    }
    let center = null;
    if (mode === 'standard' && state.standard.p) {
      const st = state.standard;
      const resolved = adminCache
        ? resolveAdminPath(adminCache, codesOfStandard())
        : { province: st.p, city: st.c, county: st.co };
      center = selectionCenter(resolved.province, resolved.city, resolved.county);
    }
    let result = null;
    try {
      result = await openMapPointDialog({
        lat: state[mode].pin?.lat ?? null,
        lng: state[mode].pin?.lng ?? null,
        center,
        title: `地图选点 · ${ariaLabel}`,
      });
    } catch {
      result = null;
    }
    if (!field.isConnected) return;
    if (result === 'clear') {
      state[mode].pin = null;
    } else if (result && Number.isFinite(result.lat) && Number.isFinite(result.lng)) {
      state[mode].pin = { lat: Number(result.lat), lng: Number(result.lng), precision: 'site', inherited: false };
    }
    syncUi();
    renderPinRows();
    if (state.mode !== mode) state.mode = mode;
    renderTabsAndPanels();
    openPanelAtLevel(null, { focus: mode === 'standard' ? 'detail' : 'auto' });
  }

  // ── 触发框 / 提示渲染 ────────────────────────────────
  function renderTrigger() {
    clear(triggerBody);
    if (state.mode === 'standard') {
      const st = state.standard;
      if (!st.p) {
        triggerBody.append(h('span', { class: 'plc-trigger-placeholder' }, placeholder || '选择省 / 市 / 区县，可补充详细地址'));
        return;
      }
      const definitions = [
        ['province', '省', st.p, '选择省份'],
        ['city', '市', st.c, '选择城市'],
        ['county', '区县', st.co, '选择区县'],
      ];
      definitions.forEach(([level, tag, value, emptyText], index) => {
        if (index > 0) triggerBody.append(h('span', { class: 'plc-sep', 'aria-hidden': 'true' }, '›'));
        const parent = level === 'city' ? st.p : level === 'county' ? st.c : null;
        const display = value ? adminDisplayName(level, value, parent) : emptyText;
        triggerBody.append(
          h(
            'button',
            {
              type: 'button',
              class: `plc-tchip${value ? ' is-set' : ' is-empty'}`,
              dataset: { level },
              title: value ? `点击重新选择${tag}` : emptyText,
              'aria-label': `${tag}：${value ? value.name || display : emptyText}，点击重新选择`,
              onclick: (event) => {
                event.stopPropagation();
                openPanelAtLevel(level);
              },
            },
            h('span', { class: 'plc-tchip-tag' }, tag),
            h('span', { class: 'plc-tchip-text' }, display),
          ),
        );
      });
      const detail = st.detail.trim();
      if (detail) triggerBody.append(h('span', { class: 'plc-trigger-detail' }, ` · ${detail}`));
    } else if (state.mode === 'existing') {
      const place = state.existingId !== null ? store.places.get(state.existingId) ?? null : null;
      if (place) {
        triggerBody.append(h('span', { class: 'plc-trigger-text' }, place.historical_name || `地点 #${place.id}`));
      } else {
        triggerBody.append(h('span', { class: 'plc-trigger-placeholder' }, '从已有地点中选择'));
      }
    } else {
      const o = state.other;
      const otherNameText = o.name.trim();
      const otherDetailText = o.detail.trim();
      if (otherNameText) {
        triggerBody.append(h('span', { class: 'plc-trigger-text' }, otherNameText + (otherDetailText ? ` · ${otherDetailText}` : '')));
      } else {
        triggerBody.append(h('span', { class: 'plc-trigger-placeholder' }, placeholder || '填写地名（自由输入 / 其他地区）'));
      }
    }
  }

  function hasAnyContent() {
    const s = state.standard;
    const o = state.other;
    return Boolean(
      sourceId !== null ||
        state.existingId !== null ||
        s.p ||
        s.detail.trim() ||
        s.alias.trim() ||
        s.pin ||
        o.name.trim() ||
        o.detail.trim() ||
        o.alias.trim() ||
        o.pin,
    );
  }

  function renderSub() {
    const parts = [];
    if (state.mode === 'existing') {
      const place = state.existingId !== null ? store.places.get(state.existingId) ?? null : null;
      if (place) {
        const modern = typeof place.modern_name === 'string' ? place.modern_name.trim() : '';
        if (modern && modern !== place.historical_name) parts.push(`今：${modern}`);
        if (validLatLng(place.lat, place.lng)) {
          const label = PRECISION_LABEL[place.precision];
          parts.push(label ? `已定位（${label}）` : '已定位');
        } else {
          parts.push('尚未定位 · 可在详情页点地名补坐标');
        }
      }
    } else {
      const bucket = state.mode === 'standard' ? state.standard : state.other;
      // 预填的已有地点在未改动时，把历史名也露出来（chips 显示的是标准行政区链）。
      if (state.mode === 'standard' && sourceId !== null && sourceId !== undefined && !standardDirty()) {
        const sourcePlace = store.places.get(sourceId);
        if (sourcePlace?.historical_name) parts.push(`当前地点：${sourcePlace.historical_name}`);
      }
      const alias = bucket.alias.trim();
      if (alias) parts.push(`历史地名 / 别称：${alias}`);
      if (bucket.pin) {
        const label = PRECISION_LABEL[bucket.pin.precision ?? 'site'] ?? '具体地点';
        parts.push(`已选坐标：${Number(bucket.pin.lat).toFixed(4)}, ${Number(bucket.pin.lng).toFixed(4)}（${label}）`);
      }
    }
    sub.hidden = parts.length === 0;
    sub.textContent = parts.join(' · ');
  }

  function syncUi() {
    renderTrigger();
    clearBtn.hidden = !hasAnyContent();
    renderSub();
    if (isOpen) {
      renderTabsAndPanels();
      renderPinRows();
      if (state.mode === 'existing') renderExistingList();
    }
  }

  // ── 读取 / 解析 ─────────────────────────────────────
  function sourceNote() {
    if (sourceId === null || sourceId === undefined) return null;
    return store.places.get(sourceId)?.note ?? null;
  }

  function findExistingByName(historical, modern) {
    const places = [...store.places.values()];
    const byHistorical = places.find((place) => place.historical_name === historical);
    if (byHistorical) return byHistorical;
    if (modern) {
      const byModern = places.find((place) => place.modern_name === modern);
      if (byModern) return byModern;
    }
    return null;
  }

  function commitResolved(saved) {
    sourceId = saved.id;
    state.existingId = saved.id;
    baselineStandard = snapshotStandard();
    baselineOther = snapshotOther();
    syncUi();
  }

  async function finishProfile(profile) {
    if (!allowCreate) {
      const match = findExistingByName(profile.historical_name, profile.modern_name);
      if (match) return match.id;
      throw new Error(`当前不能新建地点：没有找到「${profile.historical_name}」，请从「已有地点」中选择`);
    }
    if (!api || typeof api.resolvePlace !== 'function') {
      throw new Error('当前无法保存地点：地点解析接口不可用，请刷新页面后重试');
    }
    if (store.genealogyId === null || store.genealogyId === undefined) {
      throw new Error('当前没有打开的族谱，无法保存地点');
    }
    let saved;
    try {
      saved = await api.resolvePlace(store.genealogyId, profile);
    } catch (error) {
      const message = String(error?.message ?? '');
      if (!message || /failed to fetch|networkerror|load failed|network request failed|fetch/i.test(message)) {
        throw new Error('地点保存失败：网络连接异常，请检查网络后重试');
      }
      throw new Error(/^地点/.test(message) ? message : `地点保存失败：${message}`);
    }
    if (!saved || saved.id === null || saved.id === undefined) {
      throw new Error('地点保存失败：服务端返回的数据不完整');
    }
    store.places.set(saved.id, saved);
    commitResolved(saved);
    return saved.id;
  }

  /**
   * 编辑已选地点本身（行政区未变，只改详细地址/别名/坐标时走这里）。
   *
   * 这类修改语义上是「修同一条地点记录」，不是换一个地点；
   * 若仍走 resolve，同名会直接返回旧记录而忽略新 detail，或换名后另建一条造成重复/丢别名。
   */
  async function finishUpdate(profile, id) {
    if (!api || typeof api.updatePlace !== 'function') {
      throw new Error('当前无法保存地点：地点更新接口不可用，请刷新页面后重试');
    }
    let saved;
    try {
      saved = await api.updatePlace(id, profile);
    } catch (error) {
      const message = String(error?.message ?? '');
      if (!message || /failed to fetch|networkerror|load failed|network request failed|fetch/i.test(message)) {
        throw new Error('地点保存失败：网络连接异常，请检查网络后重试');
      }
      throw new Error(/^地点/.test(message) ? message : `地点保存失败：${message}`);
    }
    if (!saved || saved.id === null || saved.id === undefined) {
      throw new Error('地点保存失败：服务端返回的数据不完整');
    }
    store.places.set(saved.id, saved);
    commitResolved(saved);
    return saved.id;
  }

  async function resolveStandardProfile() {
    const st = state.standard;
    const detailText = st.detail.trim();
    const aliasText = st.alias.trim();
    if (!st.p) {
      if (detailText || aliasText || st.pin) {
        throw new Error('请先选择省份（省 / 市 / 区县），或切换到「其他地区」直接填写地名');
      }
      return null;
    }
    // 读坐标需要行政区中心；如果数据还没加载，先等它（失败则按无坐标处理，由服务端按名称定位）。
    if (!adminCache) {
      try {
        await loadAdmin();
      } catch {
        // ignore
      }
    }
    // 刚加载完数据时把旧地点只有县级 code 这类情况补全为完整路径（未改动时）
    upgradeStandardNodes();
    const codes = {
      province_code: st.p?.code ?? null,
      city_code: st.c?.code ?? null,
      county_code: st.co?.code ?? null,
    };
    const resolved = adminCache ? resolveAdminPath(adminCache, codes) : { province: null, city: null, county: null };
    const nodeP = resolved.province ?? st.p;
    const nodeC = resolved.city ?? st.c;
    const nodeCo = resolved.county ?? st.co;
    const chain = adminChain(nodeP, nodeC, nodeCo);
    const modern = chain + detailText;
    if (!modern) throw new Error('无法生成今地名：请选择省 / 市 / 区县，或填写详细地址');
    const source = sourceId !== null && sourceId !== undefined ? store.places.get(sourceId) ?? null : null;
    const sameAdmin = Boolean(
      source
      && (source.province_code ?? null) === codes.province_code
      && (source.city_code ?? null) === codes.city_code
      && (source.county_code ?? null) === codes.county_code,
    );
    // 选了新行政区但没改别名时不要沿用旧别名：否则 resolve 会按旧名把原地点又找回来。
    const aliasForNewPlace = aliasText && (!source || sameAdmin || aliasText !== (source.historical_name ?? '').trim());
    const historical = aliasForNewPlace ? aliasText : modern;

    const profile = {
      historical_name: historical,
      modern_name: modern,
      province_code: codes.province_code,
      province_name: nodeP?.name || null,
      city_code: codes.city_code,
      city_name: nodeC?.name || null,
      county_code: codes.county_code,
      county_name: nodeCo?.name || null,
      detail: detailText || null,
      note: sourceNote(),
    };
    if (st.pin) {
      profile.lat = Number(st.pin.lat);
      profile.lng = Number(st.pin.lng);
      profile.precision = st.pin.precision && PRECISION_VALUES.includes(st.pin.precision) ? st.pin.precision : 'site';
    } else {
      const center = selectionCenter(nodeP, nodeC, nodeCo);
      if (center) {
        profile.lat = center.lat;
        profile.lng = center.lng;
      }
      profile.precision = deepestPrecision(st.p, st.c, st.co);
    }
    // 行政区未变：这是在修订当前地点（如补/改详细地址、改别名），走 PUT 而不是 resolve。
    if (sameAdmin && source) return finishUpdate(profile, source.id);
    return finishProfile(profile);
  }

  async function resolveOtherProfile() {
    const o = state.other;
    const otherNameText = o.name.trim();
    const otherDetailText = o.detail.trim();
    const aliasText = o.alias.trim();
    if (!otherNameText) {
      if (otherDetailText || aliasText || o.pin) throw new Error('请填写地名（其他地区）');
      return null;
    }
    const modern = otherNameText + otherDetailText;
    const historical = aliasText || modern;
    const profile = {
      historical_name: historical,
      modern_name: modern,
      province_code: null,
      province_name: null,
      city_code: null,
      city_name: null,
      county_code: null,
      county_name: null,
      detail: otherDetailText || null,
      precision: o.pin ? 'site' : 'unknown',
      note: sourceNote(),
    };
    if (o.pin) {
      profile.lat = Number(o.pin.lat);
      profile.lng = Number(o.pin.lng);
    }
    return finishProfile(profile);
  }

  function standardDirty() {
    const snap = snapshotStandard();
    const base = baselineStandard;
    return (
      snap.province_code !== base.province_code ||
      snap.city_code !== base.city_code ||
      snap.county_code !== base.county_code ||
      snap.detail !== base.detail ||
      snap.alias !== base.alias ||
      !samePin(snap.pin, base.pin)
    );
  }

  function otherDirty() {
    const snap = snapshotOther();
    const base = baselineOther;
    return (
      snap.name !== base.name ||
      snap.detail !== base.detail ||
      snap.alias !== base.alias ||
      !samePin(snap.pin, base.pin)
    );
  }

  // ── 初始化 ──────────────────────────────────────────
  syncInputsFromState();
  renderExistingList();
  syncUi();

  loadAdmin()
    .then((admin) => {
      adminCache = admin;
      upgradeStandardNodes();
    })
    .catch(() => {
      // 不在这里弹错：真正需要行政区数据（打开标准地名）时才显示错误与重试。
    });

  return {
    node: field,
    get selectedId() {
      return sourceId;
    },
    focus() {
      if (openBtn.isConnected) openBtn.focus({ preventScroll: true });
      else trigger.focus?.();
    },
    /**
     * 解析成地点 id：
     * - 未改动 → 直接返回原 selectedId（不发请求）；
     * - 已有地点 → 返回其 id；
     * - 标准地名 / 其他地区 → 组装 PlaceProfile → api.resolvePlace → 写入 store.places。
     * - 空输入 → null。
     */
    async read() {
      // 以 DOM 输入框为准（避免脚本直接改 input.value 而没触发 input 事件的差异）。
      state.standard.detail = detailInput.value;
      state.standard.alias = aliasInput.value;
      state.other.name = otherNameInput.value;
      state.other.detail = otherDetailInput.value;
      state.other.alias = otherAliasInput.value;

      if (cascade) {
        const hadPending = cascade.commitPending();
        if (hadPending) state.standard.pin = null;
      }

      if (state.mode === 'existing') {
        return state.existingId ?? null;
      }
      if (state.mode === 'standard') {
        if (!standardDirty()) return sourceId ?? null;
        return resolveStandardProfile();
      }
      if (!otherDirty()) return sourceId ?? null;
      return resolveOtherProfile();
    },
  };
}
