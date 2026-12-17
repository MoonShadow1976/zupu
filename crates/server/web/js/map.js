// 故事地图 2.0（MapLibre GL JS 5）。
//
// 设计要点：
// - 数据契约：GET /api/genealogies/{id}/story.geojson?persons=… 返回 FeatureCollection；
//   features 已由服务端按 order 排序且只含已定位时刻。前端按数组顺序播放，**不**按日期重排。
// - 图层顺序固定：底图 → 县域（压暗 / 高亮）→ 路线（ghost / walked）→ 点 → 当前点。
//   切底图/语言时用 setStyle(styleFor(...), { diff: true }) 替换底图；diff 会清掉自定义 source/layer，
//   所以在 style.load 里按固定顺序把它们补回来（ensureLayers 是幂等的）。
// - 县域边界按需加载：只有当前故事含中国境内地点（或带 county_code）时才 fetch，
//   模块级缓存 promise；失败只影响县域层，不阻塞点与路线。
// - 所有 class 以 zmap- 开头；所有用户文本都走 textContent / DOM 节点，绝不拼 innerHTML。

import { h } from './dom.js';
import {
  store,
  personById,
  parentsOf,
  childrenOf,
  partnershipsOf,
  spouseIdOf,
  precisionLabel,
  eventKindLabel,
  lifeSpan,
} from './store.js';
import { api } from './api.js';
import {
  LANGUAGES,
  DEFAULT_LANGUAGE,
  basemapsFor,
  defaultBasemapFor,
  equivalentBasemap,
  getBasemap,
  styleFor,
} from './map-config.js';

// ── 常量 ─────────────────────────────────────────────────────

/** 人物固定色板（按 person_id 稳定取色，不随当前选择变化）。 */
const PALETTE = [
  '#2f8a72',
  '#cc5f45',
  '#3f78b5',
  '#b07a33',
  '#9260ad',
  '#c26189',
  '#6c9a45',
  '#2f97a8',
  '#b8673d',
  '#6672c7',
  '#c1982f',
  '#8d6a52',
];

const STYLE_STORAGE_KEY = 'zupu:map-style';
const BASEMAP_STORAGE_KEY = 'zupu:map-basemap';
const PROJECTION_STORAGE_KEY = 'zupu:map-projection';
const LANGUAGE_STORAGE_KEY = 'zupu:map-language';
const COUNTY_URL = '/static/data/china-counties.geojson';

const PLAY_INTERVAL = 1600;
const MAX_FIT_ZOOM = 11;
/** 跨 180° 经线的全局 fit：球体与平面两种投影的缩放换算不同，低一点才两边都装得下。 */
const MAX_GLOBAL_FIT_ZOOM = 1.8;
const NEAREST_COUNTY_KM = 80;
/** 涉及县高亮：低 zoom 时加粗 + 外发光，避免小县在 z≈5 只剩一个看不清的轮廓。 */
const HIGHLIGHT_LINE_WIDTH = ['interpolate', ['linear'], ['zoom'], 3, 3.2, 6, 2.6, 10, 2.2, 14, 2];
const HIGHLIGHT_GLOW_WIDTH = ['interpolate', ['linear'], ['zoom'], 3, 10, 6, 7.5, 10, 5, 14, 4];
const HIGHLIGHT_GLOW_OPACITY = 0.34;
/** 粗略的中国经纬度包围盒：只用来决定「要不要去拉县域边界」，最终以县域面为准。 */
const CHINA_ROUGH = { lngMin: 73, lngMax: 136, latMin: 3, latMax: 54.5 };

const LAYER = {
  countyDim: 'zmap-county-dim',
  countyEdges: 'zmap-county-edges',
  countyHiGlow: 'zmap-county-hi-glow',
  countyHiFill: 'zmap-county-hi-fill',
  countyHiLine: 'zmap-county-hi-line',
  routeGhost: 'zmap-route-ghost',
  routeWalked: 'zmap-route-walked',
  pointHit: 'zmap-point-hit',
  points: 'zmap-points',
  currentGlow: 'zmap-current-glow',
  current: 'zmap-current',
};

/** 从下到上的绘制顺序；ensureLayer 用它在「后补」图层时找 beforeId。 */
const LAYER_ORDER = [
  LAYER.countyDim,
  LAYER.countyEdges,
  LAYER.countyHiGlow,
  LAYER.countyHiFill,
  LAYER.countyHiLine,
  LAYER.routeGhost,
  LAYER.routeWalked,
  LAYER.pointHit,
  LAYER.points,
  LAYER.currentGlow,
  LAYER.current,
];

const SOURCE = {
  counties: 'zmap-src-counties',
  highlight: 'zmap-src-highlight',
  routes: 'zmap-src-routes',
  points: 'zmap-src-points',
  current: 'zmap-src-current',
};

const SCOPE_LABELS = { current: '当前人物', family: '家庭', custom: '自选', all: '全部' };

const PRECISION_ZOOM = { province: 6, prefecture: 8, county: 9.5, site: 13, unknown: 8 };

const STYLE_DEFAULTS = Object.freeze({
  personColors: true,
  pointColor: '#2f6b5b',
  pointRadius: 5.5,
  pointStroke: '#ffffff',
  pointStrokeWidth: 1.5,
  pointOpacity: 0.95,
  showRoute: true,
  lineColor: '#2f6b5b',
  lineWidth: 2.2,
  lineDash: 'solid',
  lineOpacity: 0.85,
  showCounties: true,
});

const STYLE_FIELDS = {
  personColors: {
    kind: 'checkbox',
    label: '按人物区分颜色（点 + 线）',
    hint: '关闭后，点与线改用下方统一颜色。',
  },
  pointColor: { kind: 'color', label: '点颜色（统一时）', disabledBy: 'personColors' },
  pointRadius: { kind: 'range', label: '点半径', min: 2, max: 14, step: 0.5, unit: ' px' },
  pointStroke: { kind: 'color', label: '描边颜色' },
  pointStrokeWidth: { kind: 'range', label: '描边宽度', min: 0, max: 5, step: 0.25, unit: ' px' },
  pointOpacity: { kind: 'range', label: '点透明度', min: 0.1, max: 1, step: 0.05 },
  showRoute: { kind: 'checkbox', label: '显示路线' },
  lineColor: { kind: 'color', label: '线颜色（统一时）', disabledBy: 'personColors' },
  lineWidth: { kind: 'range', label: '线宽', min: 0.5, max: 8, step: 0.25, unit: ' px' },
  lineDash: {
    kind: 'select',
    label: '线型',
    options: [
      ['solid', '实线'],
      ['dashed', '虚线'],
      ['dotted', '点线'],
    ],
  },
  lineOpacity: { kind: 'range', label: '线透明度', min: 0.1, max: 1, step: 0.05 },
  showCounties: { kind: 'checkbox', label: '显示县域（涉及县高亮 · 其余压暗）' },
};

const STYLE_GROUPS = [
  { fields: ['personColors'] },
  { title: '点', fields: ['pointColor', 'pointRadius', 'pointStroke', 'pointStrokeWidth', 'pointOpacity'] },
  { title: '路线', fields: ['showRoute', 'lineColor', 'lineWidth', 'lineDash', 'lineOpacity'] },
  { title: '县域', fields: ['showCounties'] },
];

const STYLE_COLOR_KEYS = ['pointColor', 'pointStroke', 'lineColor'];
const STYLE_BOOLEAN_KEYS = ['personColors', 'showRoute', 'showCounties'];
const STYLE_NUMBER_LIMITS = {
  pointRadius: [2, 14],
  pointStrokeWidth: [0, 5],
  pointOpacity: [0.1, 1],
  lineWidth: [0.5, 8],
  lineOpacity: [0.1, 1],
};
const LINE_DASH_VALUES = ['solid', 'dashed', 'dotted'];

/** 县域配色随底图微调：卫星影像上压暗更深、高亮更亮，街道 / 地形图上略收一点。 */
const COUNTY_PALETTES = {
  // OpenFreeMap 矢量底图（Liberty / Bright）：底色较浅、道路文字多，压暗略收、边线略亮。
  light: {
    dim: '#17231e', dimOpacity: 0.30, edge: '#ffffff', edgeOpacity: 0.42,
    hiFill: '#2f8f76', hiFillOpacity: 0.38, hiLine: '#0f8a6c', hiLineOpacity: 1,
  },
  street: {
    dim: '#17231e', dimOpacity: 0.36, edge: '#ffffff', edgeOpacity: 0.38,
    hiFill: '#2f8f76', hiFillOpacity: 0.36, hiLine: '#0f8a6c', hiLineOpacity: 1,
  },
  topo: {
    dim: '#1c2a24', dimOpacity: 0.33, edge: '#ffffff', edgeOpacity: 0.44,
    hiFill: '#2f8f76', hiFillOpacity: 0.36, hiLine: '#0f7d64', hiLineOpacity: 1,
  },
  satellite: {
    dim: '#0b1210', dimOpacity: 0.44, edge: '#f5f7f4', edgeOpacity: 0.24,
    hiFill: '#39c6a1', hiFillOpacity: 0.38, hiLine: '#93f6de', hiLineOpacity: 1,
  },
};

// ── 小工具 ───────────────────────────────────────────────────

/** 把 null / 空串 / 布尔 / NaN 都当成「没有数字」，避免 Number(null) === 0 混进来。 */
function toNumber(value) {
  if (value === null || value === undefined || value === '' || typeof value === 'boolean') return null;
  const number = Number(value);
  return Number.isFinite(number) ? number : null;
}

function toText(value) {
  if (value === null || value === undefined) return '';
  return typeof value === 'string' ? value : String(value);
}

function toCount(value, fallback) {
  const number = toNumber(value);
  return number === null ? fallback : Math.max(0, Math.trunc(number));
}

function clamp(value, min, max) {
  return Math.min(max, Math.max(min, value));
}

function emptyCollection() {
  return { type: 'FeatureCollection', features: [] };
}

function isHexColor(value) {
  return typeof value === 'string' && /^#[0-9a-f]{6}$/i.test(value);
}

function readStoredValue(key) {
  try {
    return window.localStorage.getItem(key);
  } catch {
    // localStorage 在隐私模式 / 被禁用时会抛错：读不到就当没有偏好。
    return null;
  }
}

function writeStoredValue(key, value) {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // 存不下就只在本次会话生效，不打断地图操作。
  }
}

function prefersReducedMotion() {
  try {
    return typeof window.matchMedia === 'function'
      && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  } catch {
    return false;
  }
}

function precisionText(precision) {
  if (!precision) return '精度未注';
  return precisionLabel(precision) || '精度未注';
}

// ── 纯函数：颜色 / 精度 / 范围 ────────────────────────────────

/** 按 person_id 稳定取色：同一人物在「当前 / 家庭 / 全部 / 自选」里颜色不变。 */
function colorForPerson(personId) {
  const id = toNumber(personId);
  const base = id === null ? 0 : Math.abs(Math.trunc(id));
  return PALETTE[base % PALETTE.length];
}

function precisionZoom(precision) {
  return PRECISION_ZOOM[precision] ?? PRECISION_ZOOM.unknown;
}

/** 家谱范围：selected + 父母 + 配偶 + 子女 + 兄弟姐妹（同父母的孩子），去重。 */
function familyIdsFor(personId) {
  if (personId === null || personId === undefined || !personById(personId)) return [];
  const ids = new Set([personId]);
  const add = (id) => {
    if (id !== null && id !== undefined && personById(id)) ids.add(id);
  };

  for (const link of parentsOf(personId)) {
    add(link.parent);
    // 兄弟姐妹 = 同父母的孩子；同父异母 / 同母异父也算（共享至少一位父母）。
    for (const sibling of childrenOf(link.parent)) add(sibling);
  }
  for (const partnership of partnershipsOf(personId)) {
    add(spouseIdOf(partnership, personId));
  }
  for (const child of childrenOf(personId)) add(child);

  return orderByPersons(ids);
}

/** 按 store.persons 的顺序排列 id，顺便滤掉已不存在的人。 */
function orderByPersons(ids) {
  const rank = new Map(store.persons.map((person, index) => [person.id, index]));
  const seen = new Set();
  const result = [];
  for (const id of ids) {
    if (seen.has(id) || !rank.has(id)) continue;
    seen.add(id);
    result.push(id);
  }
  result.sort((a, b) => rank.get(a) - rank.get(b));
  return result;
}

// ── 纯函数：样式合并 / 校验 ───────────────────────────────────

function sanitizeStyleValue(key, value) {
  const fallback = STYLE_DEFAULTS[key];
  if (STYLE_BOOLEAN_KEYS.includes(key)) return typeof value === 'boolean' ? value : fallback;
  if (key === 'lineDash') return LINE_DASH_VALUES.includes(value) ? value : fallback;
  if (STYLE_COLOR_KEYS.includes(key)) return isHexColor(value) ? String(value).toLowerCase() : fallback;
  if (STYLE_NUMBER_LIMITS[key]) {
    const [min, max] = STYLE_NUMBER_LIMITS[key];
    const number = toNumber(value);
    if (number === null) return fallback;
    return Math.round(clamp(number, min, max) * 100) / 100;
  }
  return fallback;
}

/** 把 localStorage 里读到的任意对象合并到默认值上，坏字段逐项回退。 */
function mergeStyle(raw) {
  const next = { ...STYLE_DEFAULTS };
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return next;
  for (const key of Object.keys(STYLE_DEFAULTS)) {
    if (Object.prototype.hasOwnProperty.call(raw, key)) {
      next[key] = sanitizeStyleValue(key, raw[key]);
    }
  }
  return next;
}

function loadStyle() {
  try {
    const raw = JSON.parse(readStoredValue(STYLE_STORAGE_KEY) || 'null');
    return mergeStyle(raw);
  } catch {
    return mergeStyle(null);
  }
}

function saveStyle(style) {
  writeStoredValue(STYLE_STORAGE_KEY, JSON.stringify(style));
}

function lineDashFor(kind) {
  if (kind === 'dashed') return [2, 1.7];
  if (kind === 'dotted') return [0.25, 1.9];
  return null;
}

function formatStyleValue(key, value) {
  const spec = STYLE_FIELDS[key];
  if (!spec || spec.kind !== 'range') return String(value);
  const decimals = spec.step >= 1 ? 0 : spec.step >= 0.1 ? 1 : 2;
  const number = Number(value);
  const text = Number.isFinite(number) ? String(Number(number.toFixed(decimals))) : String(value);
  return `${text}${spec.unit ?? ''}`;
}

// ── 纯函数：故事数据 / 路线 ──────────────────────────────────

function normalizeStoryFeature(raw, index) {
  if (!raw || raw.type !== 'Feature' || !raw.geometry || raw.geometry.type !== 'Point') return null;
  const coordinates = raw.geometry.coordinates;
  if (!Array.isArray(coordinates) || coordinates.length < 2) return null;
  const lng = toNumber(coordinates[0]);
  const lat = toNumber(coordinates[1]);
  if (lng === null || lat === null || Math.abs(lng) > 180 || Math.abs(lat) > 90) return null;

  const source = raw.properties && typeof raw.properties === 'object' ? raw.properties : {};
  const parsedId = toNumber(source.person_id);
  // 缺 person_id 的脏数据退化成「每人一个负 id」，至少不会把不同人的点错误连线。
  const personId = parsedId === null ? -(index + 1) : Math.trunc(parsedId);
  const person = personById(personId);
  const kind = toText(source.kind);
  const label = toText(source.label) || eventKindLabel(kind) || '时刻';
  const fallbackName = personId < 0 ? '未知人物' : `成员 ${personId}`;

  return {
    type: 'Feature',
    geometry: { type: 'Point', coordinates: [lng, lat] },
    properties: {
      // 服务端已按 order 排好；这里用数组下标作为播放序号，缺失 / 重复 order 时也能正常播放。
      order: index,
      key: toText(source.key),
      person_id: personId,
      person_name: toText(source.person_name) || person?.name || fallbackName,
      color: colorForPerson(personId),
      source: toText(source.source),
      kind,
      label,
      date: toText(source.date),
      place: toText(source.place),
      modern_place: toText(source.modern_place),
      precision: toText(source.precision) || 'unknown',
      province_code: toText(source.province_code),
      city_code: toText(source.city_code),
      county_code: toText(source.county_code).trim(),
      title: toText(source.title),
      description: toText(source.description),
      event_id: source.event_id ?? null,
    },
  };
}

function normalizePersons(rawPersons, features) {
  const result = [];
  const seen = new Set();
  const add = (id, name) => {
    if (id === null || seen.has(id)) return;
    seen.add(id);
    result.push({ id, name: name || (id < 0 ? '未知人物' : `成员 ${id}`) });
  };

  if (Array.isArray(rawPersons)) {
    for (const entry of rawPersons) {
      if (!entry || typeof entry !== 'object') continue;
      const id = toNumber(entry.id);
      if (id === null) continue;
      add(Math.trunc(id), toText(entry.name) || personById(Math.trunc(id))?.name || '');
    }
  }
  // 顶层 persons 可能没列全：以 features 里的 person_id 兜底补上，图例才不会漏人。
  for (const feature of features) {
    const id = feature.properties.person_id;
    if (!seen.has(id)) add(id, feature.properties.person_name);
  }
  return result;
}

/** 每人按播放顺序把相邻点连成 LineString；不同人物之间绝不连接。 */
function buildRoutes(features) {
  const lastByPerson = new Map();
  const segments = [];
  for (const feature of features) {
    const props = feature.properties;
    const previous = lastByPerson.get(props.person_id);
    if (previous) {
      segments.push({
        type: 'Feature',
        geometry: {
          type: 'LineString',
          coordinates: [previous.geometry.coordinates, feature.geometry.coordinates],
        },
        properties: {
          person_id: props.person_id,
          color: props.color,
          // 走到这个目的地点时，这一段即算「已走过」。
          order: props.order,
          from_order: previous.properties.order,
        },
      });
    }
    lastByPerson.set(props.person_id, feature);
  }
  return { type: 'FeatureCollection', features: segments };
}

/**
 * 多点 fitBounds 用的经纬度范围。
 *
 * 关键点：MapLibre 的 LngLatBounds 按 min/max 经度算中心，若一批点跨了 180° 经线
 * （比如「全部」里既有江西又有美国旧金山），min/max 会得到 -122..121，球心被放到
 * 非洲，中国与旧金山都跑到球的两侧边缘。这里改为在 0..360 上找最大空隙，取覆盖
 * 所有点的最短弧：把 west 设为弧的起点、east 设为换算回 [-180,180] 的终点
 * （west > east 时 MapLibre 的 adjustAntiMeridian 会自动给 east 加 360）。
 * 弧长 ≥ 180° 时直接按全球范围 fit。
 */
function boundsForFeatures(features) {
  let minLat = Infinity;
  let maxLat = -Infinity;
  let minLng = Infinity;
  let maxLng = -Infinity;
  for (const feature of features) {
    const [lng, lat] = feature.geometry.coordinates;
    if (lng < minLng) minLng = lng;
    if (lng > maxLng) maxLng = lng;
    if (lat < minLat) minLat = lat;
    if (lat > maxLat) maxLat = lat;
  }
  if (maxLng - minLng <= 180) return { west: minLng, east: maxLng, south: minLat, north: maxLat };

  const lngs = [...new Set(features.map((feature) => (
    (((feature.geometry.coordinates[0] % 360) + 360) % 360)
  )))].sort((a, b) => a - b);
  let largestGap = -1;
  let gapAfter = lngs.length - 1;
  for (let i = 0; i < lngs.length; i += 1) {
    const next = i + 1 < lngs.length ? lngs[i + 1] : lngs[0] + 360;
    const gap = next - lngs[i];
    if (gap > largestGap) {
      largestGap = gap;
      gapAfter = i;
    }
  }
  const arcSpan = 360 - largestGap;
  if (arcSpan >= 180) return { west: -180, east: 180, south: minLat, north: maxLat };
  const arcStart = lngs[(gapAfter + 1) % lngs.length];
  // 去掉 0..360 归一化带来的浮点尾巴（106.27 → 106.26999999999998）。
  const wrapLng = (value) => Math.round((((((value + 180) % 360) + 360) % 360) - 180) * 1e6) / 1e6;
  return {
    west: wrapLng(arcStart),
    east: wrapLng(arcStart + arcSpan),
    south: minLat,
    north: maxLat,
  };
}

/** 把故事接口响应整理成地图内部结构；格式不对时抛错，由界面显示可重试错误。 */
function buildStoryData(body) {
  if (!body || !Array.isArray(body.features)) throw new Error('故事数据格式异常（缺少 features）');
  const props = body.properties && typeof body.properties === 'object' ? body.properties : {};

  const features = [];
  for (const raw of body.features) {
    const feature = normalizeStoryFeature(raw, features.length);
    if (feature) features.push(feature);
  }

  const located = toCount(props.moments_located, features.length);
  const total = toCount(props.moments_total, located);
  const wantsCounty = features.some((feature) => (
    Boolean(feature.properties.county_code) || inChinaRough(feature.geometry.coordinates)
  ));

  return {
    features,
    persons: normalizePersons(props.persons, features),
    routes: buildRoutes(features),
    total,
    located,
    wantsCounty,
  };
}

// ── 纯函数：县域匹配（点在多边形内 / 最近县中心） ─────────────

function polygonsOf(geometry) {
  if (!geometry || !Array.isArray(geometry.coordinates)) return [];
  if (geometry.type === 'Polygon') return [geometry.coordinates];
  if (geometry.type === 'MultiPolygon') return geometry.coordinates;
  return [];
}

function inChinaRough([lng, lat]) {
  return lng >= CHINA_ROUGH.lngMin && lng <= CHINA_ROUGH.lngMax
    && lat >= CHINA_ROUGH.latMin && lat <= CHINA_ROUGH.latMax;
}

function pointInRing(lng, lat, ring) {
  if (!Array.isArray(ring) || ring.length < 3) return false;
  let inside = false;
  let previous = ring[ring.length - 1];
  for (let i = 0; i < ring.length; i += 1) {
    const current = ring[i];
    const x0 = toNumber(previous?.[0]);
    const y0 = toNumber(previous?.[1]);
    const x1 = toNumber(current?.[0]);
    const y1 = toNumber(current?.[1]);
    previous = current;
    if (x0 === null || y0 === null || x1 === null || y1 === null) continue;
    // 标准射线法：一条水平向右的射线穿过边的次数为奇数则在环内。
    const straddles = (y1 > lat) !== (y0 > lat);
    if (straddles && lng < ((x0 - x1) * (lat - y1)) / (y0 - y1) + x1) inside = !inside;
  }
  return inside;
}

/** Polygon：rings[0] 是外环，其余是内环（洞）；洞里的点不算在县内。 */
function pointInPolygon(lng, lat, polygon) {
  if (!Array.isArray(polygon) || polygon.length === 0) return false;
  if (!pointInRing(lng, lat, polygon[0])) return false;
  for (let i = 1; i < polygon.length; i += 1) {
    if (pointInRing(lng, lat, polygon[i])) return false;
  }
  return true;
}

function pointInGeometry(lng, lat, geometry) {
  for (const polygon of polygonsOf(geometry)) {
    if (pointInPolygon(lng, lat, polygon)) return true;
  }
  return false;
}

function ringBBox(ring) {
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const point of ring) {
    const x = toNumber(point?.[0]);
    const y = toNumber(point?.[1]);
    if (x === null || y === null) continue;
    if (x < minX) minX = x;
    if (x > maxX) maxX = x;
    if (y < minY) minY = y;
    if (y > maxY) maxY = y;
  }
  return Number.isFinite(minX) ? [minX, minY, maxX, maxY] : null;
}

function geometryBBox(geometry) {
  let box = null;
  for (const polygon of polygonsOf(geometry)) {
    if (!Array.isArray(polygon)) continue;
    for (const ring of polygon) {
      if (!Array.isArray(ring)) continue;
      const each = ringBBox(ring);
      if (!each) continue;
      if (!box) box = [...each];
      else {
        box[0] = Math.min(box[0], each[0]);
        box[1] = Math.min(box[1], each[1]);
        box[2] = Math.max(box[2], each[2]);
        box[3] = Math.max(box[3], each[3]);
      }
    }
  }
  return box;
}

/** 面积加权质心（取最大外环）；算不出就退回包围盒中心。只用于「最近县中心」兜底。 */
function ringCentroid(ring) {
  if (!Array.isArray(ring) || ring.length < 3) return null;
  let twiceArea = 0;
  let cx = 0;
  let cy = 0;
  let previous = ring[ring.length - 1];
  for (const point of ring) {
    const x0 = toNumber(previous?.[0]);
    const y0 = toNumber(previous?.[1]);
    const x1 = toNumber(point?.[0]);
    const y1 = toNumber(point?.[1]);
    previous = point;
    if (x0 === null || y0 === null || x1 === null || y1 === null) continue;
    const cross = x0 * y1 - x1 * y0;
    twiceArea += cross;
    cx += (x0 + x1) * cross;
    cy += (y0 + y1) * cross;
  }
  if (Math.abs(twiceArea) < 1e-9) return null;
  return [cx / (3 * twiceArea), cy / (3 * twiceArea)];
}

function geometryCenter(geometry, bbox) {
  let bestRing = null;
  let bestArea = -1;
  for (const polygon of polygonsOf(geometry)) {
    const ring = polygon?.[0];
    if (!Array.isArray(ring)) continue;
    const box = ringBBox(ring);
    if (!box) continue;
    const area = (box[2] - box[0]) * (box[3] - box[1]);
    if (area > bestArea) {
      bestArea = area;
      bestRing = ring;
    }
  }
  const centroid = bestRing ? ringCentroid(bestRing) : null;
  if (centroid && Number.isFinite(centroid[0]) && Number.isFinite(centroid[1])) return centroid;
  return [(bbox[0] + bbox[2]) / 2, (bbox[1] + bbox[3]) / 2];
}

function haversineKm(aLng, aLat, bLng, bLat) {
  const toRad = Math.PI / 180;
  const dLat = (bLat - aLat) * toRad;
  const dLng = (bLng - aLng) * toRad;
  const h = Math.sin(dLat / 2) ** 2
    + Math.cos(aLat * toRad) * Math.cos(bLat * toRad) * Math.sin(dLng / 2) ** 2;
  return 6371.0088 * 2 * Math.asin(Math.min(1, Math.sqrt(h)));
}

/** 整理县域 GeoJSON：过滤坏数据、预计算包围盒与中心，并建 adcode 索引。 */
function prepareCounties(raw) {
  const source = raw && Array.isArray(raw.features) ? raw.features : [];
  const entries = [];
  const byCode = new Map();

  for (const feature of source) {
    if (!feature || feature.type !== 'Feature') continue;
    const props = feature.properties && typeof feature.properties === 'object' ? feature.properties : {};
    const code = toText(props.adcode).trim();
    if (!code || byCode.has(code)) continue;
    const geometry = feature.geometry;
    if (!geometry || (geometry.type !== 'Polygon' && geometry.type !== 'MultiPolygon')) continue;
    const bbox = geometryBBox(geometry);
    if (!bbox) continue;
    const center = geometryCenter(geometry, bbox);
    const entry = { code, feature, bbox, center };
    byCode.set(code, entry);
    entries.push(entry);
  }

  return {
    geojson: { type: 'FeatureCollection', features: entries.map((entry) => entry.feature) },
    entries,
    byCode,
  };
}

function pointInBBox(lng, lat, bbox) {
  return lng >= bbox[0] && lng <= bbox[2] && lat >= bbox[1] && lat <= bbox[3];
}

function nearestCountyCenter(lng, lat, entries, maxKm = NEAREST_COUNTY_KM) {
  let bestCode = null;
  let bestKm = Infinity;
  for (const entry of entries) {
    const km = haversineKm(lng, lat, entry.center[0], entry.center[1]);
    if (km < bestKm) {
      bestKm = km;
      bestCode = entry.code;
    }
  }
  return bestKm <= maxKm ? bestCode : null;
}

/**
 * 确定「涉及县」：
 * 1) county_code 直接在边界数据里找到 → 用 code；
 * 2) 否则点是否在县多边形内（含 MultiPolygon 与内环）；
 * 3) 还不行就取最近县中心，距离 ≤ 80km 才认。
 */
function matchCounties(features, counties) {
  const codes = new Set();
  if (!counties || !Array.isArray(counties.entries) || counties.entries.length === 0) return codes;

  for (const feature of features) {
    const props = feature.properties || {};
    const code = toText(props.county_code).trim();
    if (code && counties.byCode.has(code)) {
      codes.add(code);
      continue;
    }

    const coords = feature.geometry?.coordinates;
    const lng = toNumber(coords?.[0]);
    const lat = toNumber(coords?.[1]);
    if (lng === null || lat === null) continue;

    let hit = null;
    for (const entry of counties.entries) {
      if (!pointInBBox(lng, lat, entry.bbox)) continue;
      if (pointInGeometry(lng, lat, entry.feature.geometry)) {
        hit = entry.code;
        break;
      }
    }
    if (hit) {
      codes.add(hit);
      continue;
    }

    const nearest = nearestCountyCenter(lng, lat, counties.entries); // ≤ 80km 才有结果
    if (nearest) codes.add(nearest);
  }
  return codes;
}

function highlightCounties(counties, codes) {
  if (!counties) return emptyCollection();
  const features = [];
  for (const code of codes) {
    const entry = counties.byCode.get(code);
    if (entry) features.push(entry.feature);
  }
  return { type: 'FeatureCollection', features };
}

// ── 模块级缓存：县域边界只加载一次 ────────────────────────────

let countyCache = null;
let countyPromise = null;

function requestCountyData() {
  if (countyCache) return Promise.resolve(countyCache);
  if (!countyPromise) {
    countyPromise = fetch(COUNTY_URL, { credentials: 'same-origin' })
      .then((response) => {
        if (!response.ok) throw new Error(`县域边界数据请求失败（HTTP ${response.status}）`);
        return response.json();
      })
      .then((raw) => {
        const prepared = prepareCounties(raw);
        countyCache = prepared;
        return prepared;
      })
      .catch((error) => {
        // 失败后允许下一次故事加载再试；成功则永久缓存。
        countyPromise = null;
        throw error;
      });
  }
  return countyPromise;
}

// ── 样式面板构建（DOM） ──────────────────────────────────────

function buildStyleField({ key, idPrefix, style, onChange }) {
  const spec = STYLE_FIELDS[key];
  const inputId = `zmap-style-${idPrefix}-${key}`;

  if (spec.kind === 'checkbox') {
    const input = h('input', { type: 'checkbox', id: inputId });
    input.checked = Boolean(style[key]);
    input.addEventListener('change', () => onChange(key, input.checked));
    const label = h('label', { class: 'zmap-check', for: inputId }, input, h('span', {}, spec.label));
    if (!spec.hint) return { node: label, input };
    return {
      node: h('div', { class: 'zmap-check-block' }, label, h('p', { class: 'zmap-field-hint' }, spec.hint)),
      input,
    };
  }

  if (spec.kind === 'color') {
    const input = h('input', { type: 'color', class: 'zmap-color', id: inputId, value: style[key] });
    input.addEventListener('input', () => onChange(key, input.value));
    return {
      node: h(
        'label',
        { class: 'zmap-field zmap-field-inline', for: inputId },
        h('span', { class: 'zmap-field-name' }, spec.label),
        input,
      ),
      input,
    };
  }

  if (spec.kind === 'range') {
    const input = h('input', {
      type: 'range',
      class: 'zmap-range-input',
      id: inputId,
      min: String(spec.min),
      max: String(spec.max),
      step: String(spec.step),
      value: String(style[key]),
    });
    const output = h('output', { class: 'zmap-field-value', for: inputId }, formatStyleValue(key, style[key]));
    input.addEventListener('input', () => {
      output.textContent = formatStyleValue(key, Number(input.value));
      onChange(key, input.value);
    });
    return {
      node: h(
        'label',
        { class: 'zmap-field zmap-field-range', for: inputId },
        h(
          'span',
          { class: 'zmap-field-head' },
          h('span', { class: 'zmap-field-name' }, spec.label),
          output,
        ),
        input,
      ),
      input,
      output,
    };
  }

  const input = h(
    'select',
    { class: 'zmap-select zmap-select-small', id: inputId },
    ...spec.options.map(([value, label]) => h('option', { value }, label)),
  );
  input.value = style[key];
  input.addEventListener('change', () => onChange(key, input.value));
  return {
    node: h(
      'label',
      { class: 'zmap-field zmap-field-inline', for: inputId },
      h('span', { class: 'zmap-field-name' }, spec.label),
      input,
    ),
    input,
  };
}

function buildStylePanel({ idPrefix, style, onChange, onReset, onClose }) {
  const inputs = new Map();
  const outputs = new Map();
  const fields = new Map();
  const body = h('div', { class: 'zmap-style-body' });
  body.append(h('p', { class: 'zmap-style-lead' }, '改动立即生效，并记住在这台设备上。'));

  let countyStatus = null;
  for (const group of STYLE_GROUPS) {
    const section = h('section', { class: 'zmap-style-section' });
    if (group.title) section.append(h('h3', { class: 'zmap-style-section-title' }, group.title));
    for (const key of group.fields) {
      const item = buildStyleField({ key, idPrefix, style, onChange });
      inputs.set(key, item.input);
      if (item.output) outputs.set(key, item.output);
      fields.set(key, item.node);
      section.append(item.node);
      if (key === 'showCounties') {
        countyStatus = h('p', { class: 'zmap-field-hint zmap-county-status', hidden: true });
        section.append(countyStatus);
      }
    }
    body.append(section);
  }

  const resetButton = h('button', { type: 'button', class: 'zmap-textbtn' }, '恢复默认样式');
  resetButton.addEventListener('click', onReset);
  const closeButton = h('button', {
    type: 'button',
    class: 'zmap-iconbtn',
    'aria-label': '关闭样式设置',
    title: '关闭',
  }, '×');
  closeButton.addEventListener('click', onClose);

  const node = h(
    'aside',
    { class: 'zmap-stylepanel', id: `zmap-style-${idPrefix}`, 'aria-label': '地图样式设置', hidden: true },
    h('header', { class: 'zmap-style-head' }, h('h2', { class: 'zmap-style-title' }, '地图样式'), closeButton),
    body,
    h(
      'footer',
      { class: 'zmap-style-foot' },
      h('span', { class: 'zmap-style-foot-note' }, '样式只保存在本机'),
      resetButton,
    ),
  );

  return { node, inputs, outputs, fields, countyStatus };
}

/** 把当前 style 的数值 / 禁用状态同步回面板控件。 */
function syncStylePanel(panel, style) {
  for (const [key, input] of panel.inputs) {
    const spec = STYLE_FIELDS[key];
    if (spec.kind === 'checkbox') {
      input.checked = Boolean(style[key]);
    } else if (spec.kind === 'range') {
      const value = String(style[key]);
      if (input.value !== value) input.value = value;
      const output = panel.outputs.get(key);
      if (output) output.textContent = formatStyleValue(key, style[key]);
    } else if (spec.kind === 'color') {
      if (input.value.toLowerCase() !== String(style[key]).toLowerCase()) input.value = style[key];
    } else if (spec.kind === 'select' && input.value !== style[key]) {
      input.value = style[key];
    }

    const disabled = Boolean(spec.disabledBy && style[spec.disabledBy]);
    input.disabled = disabled;
    const field = panel.fields.get(key);
    if (field) field.classList.toggle('is-disabled', disabled);
  }
}

// ── 地图引擎不可用时的兜底 ────────────────────────────────────

function hasWebGL2() {
  try {
    const canvas = document.createElement('canvas');
    const gl = canvas.getContext('webgl2');
    if (!gl) return false;
    gl.getExtension('WEBGL_lose_context')?.loseContext();
    return true;
  } catch {
    return false;
  }
}

function renderFatal(container, title, body) {
  const node = h(
    'div',
    { class: 'zmap zmap-fatal', role: 'alert' },
    h(
      'div',
      { class: 'zmap-fatal-card' },
      h('span', { class: 'zmap-fatal-mark', 'aria-hidden': 'true' }, '!'),
      h('h2', { class: 'zmap-fatal-title' }, title),
      h('p', { class: 'zmap-fatal-body' }, body),
      h('p', { class: 'zmap-fatal-hint' }, '家族树、人物档案与其它功能不受影响。'),
    ),
  );
  container.replaceChildren(node);
  return {
    destroy() {
      container.replaceChildren();
    },
    reload() {},
  };
}

// ── 对外入口 ─────────────────────────────────────────────────

let instanceSeq = 0;

/**
 * 渲染故事地图。返回 { destroy, reload }：
 * - destroy(): 停定时器、移除 map、断开 ResizeObserver、移除全局监听，并清空容器。
 * - reload(): 按当前范围重新拉取故事数据（不重建地图、不重置样式/底图/投影）。
 */
export function renderMap(container, { selectedId = null, onSelect = null } = {}) {
  if (!container || typeof container.replaceChildren !== 'function') {
    return { destroy() {}, reload() {} };
  }

  const maplibregl = window.maplibregl;
  if (!maplibregl || typeof maplibregl.Map !== 'function') {
    return renderFatal(
      container,
      '地图引擎尚未加载',
      '页面的地图引擎（MapLibre GL JS）没有就绪。请确认已加载 /static/vendor/maplibre-gl.js，并重启服务后刷新重试。',
    );
  }
  if (!hasWebGL2()) {
    return renderFatal(
      container,
      '当前环境无法显示交互地图',
      '浏览器没有可用的 WebGL 2。请在浏览器设置里开启硬件加速，或换用较新的 Chrome / Edge / Firefox / Safari 后重试。',
    );
  }

  const instanceId = ++instanceSeq;
  let destroyed = false;
  let map = null;
  let requestSeq = 0;
  let viewState = 'idle'; // idle | loading | ready | empty | error | hint
  let popup = null;
  let playTimer = null;
  let styleOpen = false;
  let pickerOpen = false;
  let styleReady = false;
  let pendingFit = false;
  let resizeFrame = 0;
  let resizeObserver = null;

  const liveSelectedId = () => {
    const id = toNumber(store.selectedId);
    return id !== null && personById(id) ? id : null;
  };
  const initial = toNumber(selectedId);
  let activeSelectedId = initial !== null && personById(initial) ? initial : null;
  let scope = activeSelectedId !== null ? 'current' : 'all';
  let customIds = [];
  let language = pickLanguagePreference();
  let basemapId = pickBasemapPreference(language);
  let projectionMode = pickProjectionPreference();
  let style = loadStyle();

  const state = {
    features: [],
    persons: [],
    routes: emptyCollection(),
    highlight: emptyCollection(),
    total: 0,
    located: 0,
    cursor: -1,
    wantsCounty: false,
    involved: new Set(),
    hasChina: false,
    countyData: countyCache,
    countyState: countyCache ? 'ready' : 'idle',
    countyFetching: false,
  };

  let pickerSelection = new Set();
  let pickerRows = [];

  // ── DOM：外壳 ─────────────────────────────────────────────

  const root = h('div', {
    class: 'zmap',
    role: 'region',
    'aria-label': '故事地图',
    dataset: { basemap: basemapId, projection: projectionMode, language },
  });

  const scopeNote = h('span', { class: 'zmap-scope-note', 'aria-live': 'polite' });
  const scopeButtons = [];
  const scopeSeg = h('div', { class: 'zmap-seg', role: 'group', 'aria-label': '人物范围' });
  for (const key of ['current', 'family', 'custom', 'all']) {
    const button = h('button', {
      type: 'button',
      class: 'zmap-seg-btn',
      'data-scope': key,
      'aria-pressed': 'false',
    }, SCOPE_LABELS[key]);
    button.addEventListener('click', () => onScopeClick(key));
    scopeButtons.push(button);
    scopeSeg.append(button);
  }

  const languageSelect = h(
    'select',
    { class: 'zmap-select zmap-lang-select', 'aria-label': '地图标注语言' },
    ...LANGUAGES.map((item) => h('option', { value: item.id }, item.label)),
  );
  languageSelect.value = language;
  languageSelect.addEventListener('change', () => setLanguage(languageSelect.value));

  const basemapSelect = h('select', { class: 'zmap-select', 'aria-label': '底图' });
  function fillBasemapOptions() {
    basemapSelect.replaceChildren(
      ...basemapsFor(language).map((basemap) => h('option', { value: basemap.id }, basemap.label)),
    );
    basemapSelect.value = basemapId;
  }
  fillBasemapOptions();
  basemapSelect.addEventListener('change', () => setBasemap(basemapSelect.value));

  const projectionButtons = [];
  const projectionSeg = h('div', { class: 'zmap-seg', role: 'group', 'aria-label': '地图投影' });
  for (const [mode, label] of [['globe', '3D 地球'], ['mercator', '2D 平面']]) {
    const button = h('button', {
      type: 'button',
      class: 'zmap-seg-btn',
      'data-projection': mode,
      'aria-pressed': 'false',
    }, label);
    button.addEventListener('click', () => setProjection(mode));
    projectionButtons.push(button);
    projectionSeg.append(button);
  }

  const fitButton = h('button', {
    type: 'button',
    class: 'zmap-tool-btn',
    title: '把当前范围的全部时刻缩放到视野内',
  }, '适应全部');
  fitButton.addEventListener('click', () => fitToFeatures({ animate: true }));

  const styleToggle = h('button', {
    type: 'button',
    class: 'zmap-tool-btn',
    'aria-expanded': 'false',
    'aria-controls': `zmap-style-${instanceId}`,
  }, '样式');
  styleToggle.addEventListener('click', () => setStylePanel(!styleOpen));

  const toolbar = h(
    'div',
    { class: 'zmap-toolbar', role: 'group', 'aria-label': '地图工具栏' },
    h(
      'div',
      { class: 'zmap-toolbar-group zmap-scope-group' },
      h('span', { class: 'zmap-toolbar-label' }, '范围'),
      scopeSeg,
      scopeNote,
    ),
    h('span', { class: 'zmap-toolbar-spacer', 'aria-hidden': 'true' }),
    h(
      'div',
      { class: 'zmap-toolbar-group' },
      h('span', { class: 'zmap-toolbar-label' }, '语言'),
      languageSelect,
      h('span', { class: 'zmap-toolbar-label' }, '底图'),
      basemapSelect,
      projectionSeg,
      fitButton,
      styleToggle,
    ),
  );

  // ── DOM：地图舞台 ─────────────────────────────────────────

  const canvasNode = h('div', { class: 'zmap-canvas' });

  const legendTitle = h('span', { class: 'zmap-legend-title' }, '人物');
  const legendItems = h('div', { class: 'zmap-legend-items' });
  const legendNode = h(
    'div',
    { class: 'zmap-legend', role: 'group', 'aria-label': '人物颜色图例', hidden: true },
    legendTitle,
    legendItems,
  );

  const stateIcon = h('span', { class: 'zmap-state-icon', 'aria-hidden': 'true' });
  const stateTitle = h('p', { class: 'zmap-state-title' });
  const stateBody = h('p', { class: 'zmap-state-body' });
  const stateActions = h('div', { class: 'zmap-state-actions' });
  const stateNode = h(
    'div',
    { class: 'zmap-state', hidden: true },
    stateIcon,
    stateTitle,
    stateBody,
    stateActions,
  );

  const stylePanel = buildStylePanel({
    idPrefix: String(instanceId),
    style,
    onChange: handleStyleChange,
    onReset: resetStyle,
    onClose: () => setStylePanel(false),
  });
  syncStylePanel(stylePanel, style);

  const stageNode = h(
    'div',
    { class: 'zmap-stage' },
    canvasNode,
    legendNode,
    stateNode,
    stylePanel.node,
  );

  // ── DOM：时间轴 ───────────────────────────────────────────

  const captionNode = h('div', { class: 'zmap-caption' });
  const timelineMeta = h('span', { class: 'zmap-timeline-meta' });

  const playButton = h('button', {
    type: 'button',
    class: 'zmap-play',
    'aria-label': '播放时间轴',
    'aria-pressed': 'false',
  }, '▶ 播放');
  playButton.addEventListener('click', togglePlay);

  const scrubber = h('input', {
    type: 'range',
    class: 'zmap-range',
    min: '0',
    max: '0',
    step: '1',
    value: '0',
    'aria-label': '时间轴：拖动查看不同时刻',
  });
  scrubber.disabled = true;
  scrubber.addEventListener('input', () => {
    pause();
    setCursor(Number(scrubber.value), { follow: true });
  });

  const progress = h('span', { class: 'zmap-progress' }, '0 / 0');

  // 涉及县数量在样式抽屉之外也露出一个可见 chip（点击打开样式面板，可关/开县域层）。
  const countyChip = h('button', {
    type: 'button',
    class: 'zmap-county-chip',
    hidden: true,
    title: '涉及县已在地图上高亮；点击打开地图样式',
  });
  countyChip.addEventListener('click', () => setStylePanel(true));

  const timeline = h(
    'footer',
    { class: 'zmap-timeline', 'aria-label': '故事时间轴' },
    h('div', { class: 'zmap-caption-row' }, captionNode, countyChip, timelineMeta),
    h('div', { class: 'zmap-transport' }, playButton, scrubber, progress),
  );

  // ── DOM：自选人物弹层 ─────────────────────────────────────

  const pickerTitleId = `zmap-picker-title-${instanceId}`;
  const pickerSearch = h('input', {
    type: 'search',
    class: 'zmap-picker-search',
    placeholder: '搜索姓名',
    'aria-label': '搜索成员',
  });
  const pickerAll = h('input', { type: 'checkbox' });
  const pickerCount = h('span', { class: 'zmap-picker-count', 'aria-live': 'polite' }, '已选 0 人');
  const pickerList = h('div', { class: 'zmap-picker-list', role: 'group', 'aria-label': '成员列表' });
  const pickerEmpty = h('p', { class: 'zmap-picker-empty', hidden: true }, '没有匹配的成员');
  const pickerApply = h('button', { type: 'button', class: 'zmap-btn zmap-btn-primary' }, '应用');
  pickerApply.disabled = true;
  const pickerClose = h('button', {
    type: 'button',
    class: 'zmap-iconbtn',
    'aria-label': '关闭自选人物',
    title: '关闭',
  }, '×');
  const pickerCancel = h('button', { type: 'button', class: 'zmap-btn' }, '取消');
  const pickerBackdrop = h('div', { class: 'zmap-picker-backdrop' });

  const pickerNode = h(
    'div',
    { class: 'zmap-picker', hidden: true },
    pickerBackdrop,
    h(
      'div',
      { class: 'zmap-picker-card', role: 'dialog', 'aria-modal': 'true', 'aria-labelledby': pickerTitleId },
      h(
        'header',
        { class: 'zmap-picker-head' },
        h(
          'div',
          { class: 'zmap-picker-heading' },
          h('h2', { class: 'zmap-picker-title', id: pickerTitleId }, '自选人物'),
          h('p', { class: 'zmap-picker-sub' }, '勾选要放在同一张地图上的成员'),
        ),
        pickerClose,
      ),
      h(
        'div',
        { class: 'zmap-picker-tools' },
        pickerSearch,
        h('label', { class: 'zmap-check zmap-picker-all' }, pickerAll, h('span', {}, '全选')),
      ),
      h('div', { class: 'zmap-picker-meta' }, pickerCount),
      pickerList,
      h('footer', { class: 'zmap-picker-foot' }, pickerCancel, pickerApply),
    ),
  );

  pickerSearch.addEventListener('input', syncPickerUi);
  pickerAll.addEventListener('change', () => {
    for (const item of pickerRows) {
      if (item.row.hidden) continue;
      if (pickerAll.checked) pickerSelection.add(item.person.id);
      else pickerSelection.delete(item.person.id);
    }
    syncPickerUi();
  });
  pickerApply.addEventListener('click', applyPicker);
  pickerClose.addEventListener('click', () => closePicker());
  pickerCancel.addEventListener('click', () => closePicker());
  pickerBackdrop.addEventListener('click', () => closePicker());

  root.append(toolbar, stageNode, timeline, pickerNode);
  container.replaceChildren(root);

  // ── MapLibre 初始化 ───────────────────────────────────────

  try {
    map = new maplibregl.Map({
      container: canvasNode,
      // v5 的球体投影是 style 的一部分：初始 style 就带上，避免先闪一下平面再变地球。
      style: { ...styleFor(basemapId, language), projection: { type: projectionMode } },
      center: [104.5, 34.5],
      zoom: 2.6,
      minZoom: 0,
      maxZoom: 20,
      attributionControl: false,
      dragRotate: true,
      pitchWithRotate: true,
      renderWorldCopies: true,
    });
  } catch (error) {
    return renderFatal(
      container,
      '地图初始化失败',
      `交互地图无法启动：${error && error.message ? error.message : '未知错误'}。请刷新页面重试，或换用支持 WebGL 2 的浏览器。`,
    );
  }

  try {
    map.addControl(new maplibregl.NavigationControl({ visualizePitch: true }), 'top-right');
    map.addControl(new maplibregl.AttributionControl({ compact: true }), 'bottom-right');
  } catch {
    // 控件只是辅助功能，加不上不影响地图本身。
  }

  map.on('load', handleMapLoad);
  map.on('style.load', handleStyleLoad);
  map.on('click', onMapClick);
  map.on('mouseenter', LAYER.pointHit, onPointEnter);
  map.on('mouseleave', LAYER.pointHit, onPointLeave);

  // ── 生命周期 / 全局监听 ────────────────────────────────────

  function scheduleResize() {
    if (destroyed || resizeFrame) return;
    resizeFrame = requestAnimationFrame(() => {
      resizeFrame = 0;
      if (destroyed || !map) return;
      try {
        map.resize();
      } catch {
        // 地图正在销毁或样式切换时 resize 可能失败，忽略即可。
      }
    });
  }

  if (typeof ResizeObserver === 'function') {
    resizeObserver = new ResizeObserver(scheduleResize);
    resizeObserver.observe(stageNode);
  }
  window.addEventListener('resize', scheduleResize);

  function onDocumentKeydown(event) {
    if (event.key !== 'Escape') return;
    if (pickerOpen) {
      event.preventDefault();
      closePicker();
      return;
    }
    if (popup) {
      closePopup();
      return;
    }
    if (styleOpen) {
      setStylePanel(false);
      styleToggle.focus();
    }
  }
  document.addEventListener('keydown', onDocumentKeydown);

  function destroy() {
    if (destroyed) return;
    destroyed = true;
    requestSeq += 1;
    pendingFit = false;
    pause();
    if (resizeFrame) {
      cancelAnimationFrame(resizeFrame);
      resizeFrame = 0;
    }
    if (resizeObserver) {
      resizeObserver.disconnect();
      resizeObserver = null;
    }
    window.removeEventListener('resize', scheduleResize);
    document.removeEventListener('keydown', onDocumentKeydown);
    closePopup();
    closePicker({ restoreFocus: false });
    if (map) {
      const current = map;
      map = null;
      try {
        current.remove();
      } catch {
        // map.remove() 失败时也不应阻止后续重绘；容器会被清空，旧实例由 GC 回收。
      }
    }
    if (container.contains(root)) container.replaceChildren();
  }

  function reload() {
    if (!destroyed) loadStory();
  }

  // ── 初始化界面状态 ────────────────────────────────────────

  syncProjectionButtons();
  syncStyleUi();
  updateScopeUi();
  syncPlayButton();
  updateTimeline();
  renderLegend();
  updateCountyStatus();

  loadStory();

  return { destroy, reload };

  // ═══════════════════════════════════════════════════════════
  //  底图 / 投影
  // ═══════════════════════════════════════════════════════════

  function pickLanguagePreference() {
    const stored = readStoredValue(LANGUAGE_STORAGE_KEY);
    return LANGUAGES.some((item) => item.id === stored) ? stored : DEFAULT_LANGUAGE;
  }

  function pickBasemapPreference(preferredLanguage) {
    const stored = readStoredValue(BASEMAP_STORAGE_KEY);
    const matched = basemapsFor(preferredLanguage).find((basemap) => basemap.id === stored);
    return matched ? matched.id : defaultBasemapFor(preferredLanguage).id;
  }

  function pickProjectionPreference() {
    const stored = readStoredValue(PROJECTION_STORAGE_KEY);
    return stored === 'mercator' ? 'mercator' : 'globe';
  }

  function syncProjectionButtons() {
    for (const button of projectionButtons) {
      button.setAttribute('aria-pressed', String(button.dataset.projection === projectionMode));
    }
    root.dataset.projection = projectionMode;
  }

  function applyBasemapStyle() {
    if (!map || destroyed) return;
    styleReady = false;
    try {
      // diff 会移除不在新 style 里的自定义图层；style.load 里的 ensureLayers 负责补回。
      map.setStyle({ ...styleFor(basemapId, language), projection: { type: projectionMode } }, { diff: true });
    } catch (error) {
      styleReady = true;
      console.warn('切换底图失败：', error);
      ensureLayers();
    }
  }

  function setBasemap(id) {
    const next = getBasemap(id, language);
    if (next.id === basemapId) {
      basemapSelect.value = basemapId;
      return;
    }
    basemapId = next.id;
    writeStoredValue(BASEMAP_STORAGE_KEY, basemapId);
    basemapSelect.value = basemapId;
    root.dataset.basemap = basemapId;
    closePopup();
    applyBasemapStyle();
  }

  function setLanguage(nextId) {
    if (!LANGUAGES.some((item) => item.id === nextId) || nextId === language) {
      languageSelect.value = language;
      return;
    }
    language = nextId;
    writeStoredValue(LANGUAGE_STORAGE_KEY, language);
    languageSelect.value = language;
    root.dataset.language = language;
    // 保留底图类型：矢量街道 ↔ 矢量街道、卫星 ↔ 卫星；Esri 街道/地形没有中文版，回中文默认。
    const target = equivalentBasemap(basemapId, language);
    basemapId = target.id;
    writeStoredValue(BASEMAP_STORAGE_KEY, basemapId);
    fillBasemapOptions();
    root.dataset.basemap = basemapId;
    closePopup();
    applyBasemapStyle();
  }

  function setProjection(mode) {
    if (mode !== 'globe' && mode !== 'mercator') return;
    if (projectionMode === mode) return;
    projectionMode = mode;
    writeStoredValue(PROJECTION_STORAGE_KEY, mode);
    syncProjectionButtons();
    applyProjection();
  }

  function applyProjection() {
    if (!map || destroyed || !styleReady) return;
    try {
      const current = typeof map.getProjection === 'function' ? map.getProjection()?.type : null;
      if (current !== projectionMode) map.setProjection({ type: projectionMode });
    } catch {
      // 样式还没就绪：style.load 的回调里会再应用一次。
    }
  }

  // ═══════════════════════════════════════════════════════════
  //  样式面板
  // ═══════════════════════════════════════════════════════════

  function syncStyleUi() {
    syncStylePanel(stylePanel, style);
  }

  function setStylePanel(open) {
    styleOpen = Boolean(open);
    stylePanel.node.hidden = !styleOpen;
    styleToggle.setAttribute('aria-expanded', String(styleOpen));
    styleToggle.classList.toggle('is-active', styleOpen);
    if (styleOpen) syncStyleUi();
  }

  function handleStyleChange(key, raw) {
    const next = sanitizeStyleValue(key, raw);
    if (style[key] === next) {
      syncStyleUi();
      return;
    }
    style[key] = next;
    saveStyle(style);
    syncStyleUi();
    applyStyle();
    renderLegend();
    updateCountyStatus();
    // 弹窗里的色点会过期；与颜色有关的改动直接把它关掉。
    if (popup && (key === 'personColors' || key === 'pointColor')) closePopup();
  }

  function resetStyle() {
    style = { ...STYLE_DEFAULTS };
    saveStyle(style);
    syncStyleUi();
    applyStyle();
    renderLegend();
    updateCountyStatus();
    closePopup();
  }

  // ═══════════════════════════════════════════════════════════
  //  范围切换 / 自选人物
  // ═══════════════════════════════════════════════════════════

  function updateScopeUi() {
    const live = liveSelectedId();
    const active = personById(activeSelectedId);

    for (const button of scopeButtons) {
      const key = button.dataset.scope;
      button.setAttribute('aria-pressed', String(key === scope));
      // 没选中人物时「当前人物 / 家庭」无从谈起：禁用，并靠下方 note 与空态提示。
      button.disabled = (key === 'current' || key === 'family') && live === null && active === null;
      button.textContent = key === 'custom' && customIds.length > 0
        ? `${SCOPE_LABELS.custom} ${customIds.length}`
        : SCOPE_LABELS[key];
    }

    let note = '';
    let warning = false;
    if (scope === 'current') {
      note = active ? `当前人物 · ${active.name}` : '当前人物 · 尚未选中人物';
      warning = !active;
    } else if (scope === 'family') {
      note = active ? `家庭 · ${familyIdsFor(active.id).length} 人` : '家庭 · 尚未选中人物';
      warning = !active;
    } else if (scope === 'custom') {
      note = customIds.length > 0 ? `自选 · ${customIds.length} 人` : '自选 · 尚未选择成员';
      warning = customIds.length === 0;
    } else if (live === null && active === null) {
      note = '未选中人物 · 已显示全部成员';
      warning = true;
    } else {
      note = `全部成员 · ${store.persons.length} 人`;
    }
    scopeNote.textContent = note;
    scopeNote.title = note;
    scopeNote.classList.toggle('is-warning', warning);
  }

  function onScopeClick(next) {
    if (next === 'custom') {
      openPicker();
      return;
    }
    if (next === 'current' || next === 'family') {
      // focusPerson 只改 store.selectedId、不重建地图；所以「当前人物」要点的时候现取最新选中。
      const live = liveSelectedId();
      if (live !== null) activeSelectedId = live;
      if (activeSelectedId === null) return;
    }
    scope = next;
    closePopup();
    updateScopeUi();
    loadStory();
  }

  function resolveScopeTarget() {
    if (scope === 'all') return { param: 'all', kind: 'all' };

    if (scope === 'custom') {
      const ids = orderByPersons(customIds);
      if (ids.length === 0) return { param: null, kind: 'custom-empty' };
      return { param: ids.join(','), kind: 'custom', ids };
    }

    let person = personById(activeSelectedId);
    if (!person) {
      const live = liveSelectedId();
      if (live !== null) {
        activeSelectedId = live;
        person = personById(live);
      }
    }
    if (!person) {
      // 明确回退到「全部」，同时 updateScopeUi 会给出「未选中人物」的提示。
      scope = 'all';
      return { param: 'all', kind: 'all' };
    }
    if (scope === 'current') return { param: String(person.id), kind: 'current', ids: [person.id] };

    const ids = familyIdsFor(person.id);
    if (ids.length === 0) {
      scope = 'all';
      return { param: 'all', kind: 'all' };
    }
    return { param: ids.join(','), kind: 'family', ids };
  }

  // ── 自选弹层 ──────────────────────────────────────────────

  function buildPickerRows() {
    pickerRows = store.persons.map((person) => {
      const checkbox = h('input', { type: 'checkbox', value: String(person.id) });
      checkbox.addEventListener('change', () => {
        if (checkbox.checked) pickerSelection.add(person.id);
        else pickerSelection.delete(person.id);
        syncPickerUi();
      });
      const row = h(
        'label',
        { class: 'zmap-pick-row' },
        checkbox,
        h('span', { class: 'zmap-pick-name' }, person.name || `成员 ${person.id}`),
        h('span', { class: 'zmap-pick-meta' }, lifeSpan(person) || ''),
      );
      return { row, checkbox, person, name: person.name || '' };
    });
    pickerList.replaceChildren(...pickerRows.map((item) => item.row), pickerEmpty);
  }

  function syncPickerUi() {
    const keyword = pickerSearch.value.trim().toLowerCase();
    let visibleCount = 0;
    let visibleChecked = 0;
    for (const item of pickerRows) {
      const matches = !keyword || item.name.toLowerCase().includes(keyword);
      item.row.hidden = !matches;
      item.checkbox.checked = pickerSelection.has(item.person.id);
      if (matches) {
        visibleCount += 1;
        if (item.checkbox.checked) visibleChecked += 1;
      }
    }
    const empty = pickerRows.length === 0 || visibleCount === 0;
    pickerEmpty.hidden = !empty;
    pickerEmpty.textContent = pickerRows.length === 0 ? '这部谱还没有成员。' : '没有匹配的成员。';
    pickerAll.disabled = visibleCount === 0;
    pickerAll.checked = visibleCount > 0 && visibleChecked === visibleCount;
    pickerAll.indeterminate = visibleChecked > 0 && visibleChecked < visibleCount;
    const total = [...pickerSelection].filter((id) => personById(id)).length;
    pickerCount.textContent = `已选 ${total} 人`;
    pickerApply.disabled = total === 0;
  }

  function openPicker() {
    if (destroyed) return;
    pause();
    closePopup();
    const seed = [];
    if (customIds.length > 0) {
      seed.push(...customIds);
    } else {
      const live = liveSelectedId();
      if (live !== null) seed.push(live);
      else if (activeSelectedId !== null) seed.push(activeSelectedId);
    }
    pickerSelection = new Set(orderByPersons(seed));
    buildPickerRows();
    pickerSearch.value = '';
    pickerNode.hidden = false;
    pickerOpen = true;
    root.classList.add('is-picker-open');
    syncPickerUi();
    try {
      pickerSearch.focus({ preventScroll: true });
    } catch {
      pickerSearch.focus();
    }
  }

  function closePicker({ restoreFocus = true } = {}) {
    if (!pickerOpen) return;
    pickerOpen = false;
    pickerNode.hidden = true;
    root.classList.remove('is-picker-open');
    if (restoreFocus) {
      const button = scopeButtons.find((each) => each.dataset.scope === 'custom');
      try {
        button?.focus({ preventScroll: true });
      } catch {
        button?.focus();
      }
    }
  }

  function applyPicker() {
    const ids = orderByPersons([...pickerSelection]);
    if (ids.length === 0) return;
    closePicker({ restoreFocus: false });
    customIds = ids;
    scope = 'custom';
    updateScopeUi();
    loadStory();
    const button = scopeButtons.find((each) => each.dataset.scope === 'custom');
    try {
      button?.focus({ preventScroll: true });
    } catch {
      button?.focus();
    }
  }

  // ═══════════════════════════════════════════════════════════
  //  故事数据加载
  // ═══════════════════════════════════════════════════════════

  async function loadStory() {
    if (destroyed) return;
    const seq = (requestSeq += 1);
    pause();
    closePopup();
    if (pickerOpen) closePicker({ restoreFocus: false });
    const target = resolveScopeTarget();
    updateScopeUi();
    beginLoadingView();

    if (target.kind === 'custom-empty') {
      showHintState();
      return;
    }

    try {
      const body = await api.storyGeoJson(store.genealogyId, target.param);
      if (destroyed || seq !== requestSeq) return; // 旧请求不能覆盖新范围
      applyStory(body);
    } catch (error) {
      if (destroyed || seq !== requestSeq) return;
      clearStorySnapshot();
      showErrorState(error);
    }
  }

  function clearStorySnapshot() {
    state.features = [];
    state.persons = [];
    state.routes = emptyCollection();
    state.highlight = emptyCollection();
    state.total = 0;
    state.located = 0;
    state.cursor = -1;
    state.wantsCounty = false;
    state.involved = new Set();
    state.hasChina = false;
    pendingFit = false;
    pause();
    closePopup();
    updateStorySources();
    applyCursor();
    applyStyle();
    renderLegend();
  }

  function beginLoadingView() {
    viewState = 'loading';
    clearStorySnapshot();
    updateTimeline();
    updateCountyStatus();
    showState({ kind: 'loading', title: '正在加载故事数据…' });
    root.setAttribute('aria-busy', 'true');
  }

  function applyStory(body) {
    const data = buildStoryData(body);
    state.features = data.features;
    state.persons = data.persons;
    state.routes = data.routes;
    state.total = data.total;
    state.located = data.located;
    state.wantsCounty = data.wantsCounty;
    state.cursor = data.features.length > 0 ? 0 : -1;
    recomputeCountyInvolvement();

    viewState = data.features.length > 0 ? 'ready' : 'empty';
    ensureLayers();
    updateStorySources();
    applyCursor();
    applyStyle();
    renderLegend();
    updateTimeline();
    updateCountyStatus();
    root.setAttribute('aria-busy', 'false');

    if (viewState === 'ready') {
      hideState();
      fitToFeatures({ animate: false });
    } else {
      showEmptyState();
    }

    if (state.wantsCounty) ensureCountyData();
  }

  function recomputeCountyInvolvement() {
    const usable = state.countyData && state.wantsCounty && state.features.length > 0;
    state.involved = usable ? matchCounties(state.features, state.countyData) : new Set();
    state.hasChina = state.involved.size > 0;
    state.highlight = state.hasChina
      ? highlightCounties(state.countyData, state.involved)
      : emptyCollection();
  }

  function ensureCountyData() {
    if (destroyed || state.countyData || state.countyFetching) return;
    state.countyFetching = true;
    state.countyState = 'loading';
    updateCountyStatus();

    requestCountyData()
      .then((data) => {
        state.countyFetching = false;
        if (destroyed) return;
        state.countyData = data;
        state.countyState = 'ready';
        recomputeCountyInvolvement();
        ensureLayers();
        updateStorySources();
        applyStyle();
        updateCountyStatus();
      })
      .catch(() => {
        state.countyFetching = false;
        if (destroyed) return;
        // 县域数据失败只影响县域层：点、路线、时间轴照常工作。
        state.countyState = 'error';
        updateCountyStatus();
      });
  }

  function showEmptyState() {
    viewState = 'empty';
    root.setAttribute('aria-busy', 'false');
    let body;
    if (store.persons.length === 0) {
      body = '这部谱还没有成员。添加成员并补上地点后，故事地图会自动出现。';
    } else if (state.located > 0) {
      body = `有 ${state.located} 个已定位的时刻，但坐标无效，无法显示在地图上。请到人物档案中修正地点坐标。`;
    } else if (state.total > 0) {
      body = `所选范围共有 ${state.total} 个时刻，但都还没有地点坐标。到人物档案或事件里补上出生、去世、安葬等地点，再回来看看。`;
    } else {
      body = '所选范围还没有记录出生、去世、安葬或其它事件。';
    }
    showState({ kind: 'empty', title: '还没有可定位的时刻', body });
    renderLegend();
    updateTimeline();
    updateCountyStatus();
  }

  function showHintState() {
    viewState = 'hint';
    root.setAttribute('aria-busy', 'false');
    showState({
      kind: 'hint',
      title: '还没有选择人物',
      body: '在「自选」里勾选至少一位成员后，就能把他们的故事放到同一张地图上。',
      actions: [
        { label: '选择成员', primary: true, onClick: openPicker },
        {
          label: '查看全部',
          onClick: () => {
            scope = 'all';
            updateScopeUi();
            loadStory();
          },
        },
      ],
    });
    renderLegend();
    updateTimeline();
    updateCountyStatus();
  }

  function showErrorState(error) {
    viewState = 'error';
    root.setAttribute('aria-busy', 'false');
    const message = error && error.message ? error.message : '网络或服务异常，请稍后重试。';
    showState({
      kind: 'error',
      title: '故事数据加载失败',
      body: message,
      actions: [{ label: '重试', primary: true, onClick: () => loadStory() }],
    });
    renderLegend();
    updateTimeline();
    updateCountyStatus();
  }

  // ═══════════════════════════════════════════════════════════
  //  状态提示层
  // ═══════════════════════════════════════════════════════════

  function showState({ kind = 'info', title = '', body = '', actions = [] }) {
    stateNode.hidden = false;
    stateNode.dataset.kind = kind;
    stateNode.setAttribute('role', kind === 'error' ? 'alert' : 'status');
    stateNode.setAttribute('aria-live', kind === 'error' ? 'assertive' : 'polite');
    stateIcon.textContent = kind === 'error' ? '!' : kind === 'hint' ? '?' : kind === 'empty' ? '⌖' : '';
    stateTitle.textContent = title;
    stateTitle.hidden = !title;
    stateBody.textContent = body;
    stateBody.hidden = !body;
    stateActions.replaceChildren(...actions.map((action) => {
      const button = h(
        'button',
        { type: 'button', class: action.primary ? 'zmap-btn zmap-btn-primary' : 'zmap-btn' },
        action.label,
      );
      button.addEventListener('click', action.onClick);
      return button;
    }));
    stateActions.hidden = actions.length === 0;
  }

  function hideState() {
    stateNode.hidden = true;
  }

  // ═══════════════════════════════════════════════════════════
  //  图层管理
  // ═══════════════════════════════════════════════════════════

  function hasLayer(layerId) {
    try {
      return Boolean(map && map.getLayer(layerId));
    } catch {
      return false;
    }
  }

  function ensureGeoSource(sourceId, data) {
    try {
      if (!map.getSource(sourceId)) map.addSource(sourceId, { type: 'geojson', data });
    } catch {
      // 样式加载中的竞态：下一次 style.load / ensureLayers 再补。
    }
  }

  function ensureLayer(spec) {
    if (hasLayer(spec.id)) return;
    // 矢量底图自带地名 symbol 图层：县域层插在第一个 symbol 之前，
    // 否则压暗（哪怕 0.3 透明）会把中文地名压得几乎看不见。点/线仍在最上层。
    const countyLayerIds = [
      LAYER.countyDim,
      LAYER.countyEdges,
      LAYER.countyHiGlow,
      LAYER.countyHiFill,
      LAYER.countyHiLine,
    ];
    const index = LAYER_ORDER.indexOf(spec.id);
    let beforeId;
    if (countyLayerIds.includes(spec.id)) {
      try {
        const layers = map.getStyle()?.layers ?? [];
        beforeId = layers.find(
          (layer) => layer.type === 'symbol' && !String(layer.id).startsWith('zmap-'),
        )?.id;
      } catch {
        // 取不到 style 时退回按 LAYER_ORDER 找 beforeId。
      }
    }
    if (!beforeId) {
      for (let i = index + 1; i < LAYER_ORDER.length; i += 1) {
        if (hasLayer(LAYER_ORDER[i])) {
          beforeId = LAYER_ORDER[i];
          break;
        }
      }
    }
    try {
      if (beforeId) map.addLayer(spec, beforeId);
      else map.addLayer(spec);
    } catch {
      // 同上：样式切换期间失败时等下一次事件。
    }
  }

  function setSourceData(sourceId, data) {
    try {
      const source = map?.getSource(sourceId);
      if (source && typeof source.setData === 'function') source.setData(data);
    } catch {
      // 源不存在或样式加载中：等 ensureLayers 重建时用 state 里的最新数据。
    }
  }

  function setPaint(layerId, name, value) {
    if (!hasLayer(layerId)) return;
    try {
      map.setPaintProperty(layerId, name, value);
    } catch {
      // 忽略样式切换瞬间的失败。
    }
  }

  function setLayout(layerId, name, value) {
    if (!hasLayer(layerId)) return;
    try {
      map.setLayoutProperty(layerId, name, value);
    } catch {
      // 同上。
    }
  }

  function setFilter(layerId, filter) {
    if (!hasLayer(layerId)) return;
    try {
      map.setFilter(layerId, filter);
    } catch {
      // 同上。
    }
  }

  function countyPalette() {
    return COUNTY_PALETTES[getBasemap(basemapId, language).palette] || COUNTY_PALETTES.light;
  }

  function pointColorExpression() {
    return style.personColors ? ['get', 'color'] : style.pointColor;
  }

  function lineColorExpression() {
    return style.personColors ? ['get', 'color'] : style.lineColor;
  }

  function currentCollection() {
    return {
      type: 'FeatureCollection',
      features: state.cursor >= 0 && state.features[state.cursor] ? [state.features[state.cursor]] : [],
    };
  }

  function updateStorySources() {
    setSourceData(SOURCE.points, { type: 'FeatureCollection', features: state.features });
    setSourceData(SOURCE.routes, state.routes);
    setSourceData(SOURCE.highlight, state.highlight);
    updateCurrentSource();
  }

  function updateCurrentSource() {
    setSourceData(SOURCE.current, currentCollection());
  }

  /** 幂等：样式加载 / 切底图 / 县域数据到达时都调用它，缺什么补什么，顺序始终固定。 */
  function ensureLayers() {
    if (!map || destroyed || !styleReady) return;
    try {
      const palette = countyPalette();
      const pointColor = pointColorExpression();
      const lineColor = lineColorExpression();
      const dash = lineDashFor(style.lineDash);
      const ghostOpacity = Math.max(0.08, style.lineOpacity * 0.3);

      // 县域层只在「有涉及县」时出现；全球其余地区绝不压暗。
      if (state.hasChina && state.countyData) {
        ensureGeoSource(SOURCE.counties, state.countyData.geojson);
        ensureLayer({
          id: LAYER.countyDim,
          type: 'fill',
          source: SOURCE.counties,
          paint: { 'fill-color': palette.dim, 'fill-opacity': palette.dimOpacity },
        });
        ensureLayer({
          id: LAYER.countyEdges,
          type: 'line',
          source: SOURCE.counties,
          paint: {
            'line-color': palette.edge,
            'line-opacity': palette.edgeOpacity,
            'line-width': 0.6,
          },
        });
        ensureGeoSource(SOURCE.highlight, state.highlight);
        // 外发光：同一高亮源上先铺一条宽而淡的绿线；再叠填充和 2–3px 描边，低 zoom 也醒目。
        ensureLayer({
          id: LAYER.countyHiGlow,
          type: 'line',
          source: SOURCE.highlight,
          layout: { 'line-join': 'round', 'line-cap': 'round' },
          paint: {
            'line-color': palette.hiLine,
            'line-opacity': HIGHLIGHT_GLOW_OPACITY,
            'line-width': HIGHLIGHT_GLOW_WIDTH,
            'line-blur': 2,
          },
        });
        ensureLayer({
          id: LAYER.countyHiFill,
          type: 'fill',
          source: SOURCE.highlight,
          paint: { 'fill-color': palette.hiFill, 'fill-opacity': palette.hiFillOpacity },
        });
        ensureLayer({
          id: LAYER.countyHiLine,
          type: 'line',
          source: SOURCE.highlight,
          layout: { 'line-join': 'round' },
          paint: {
            'line-color': palette.hiLine,
            'line-opacity': palette.hiLineOpacity,
            'line-width': HIGHLIGHT_LINE_WIDTH,
          },
        });
      }

      ensureGeoSource(SOURCE.routes, state.routes);
      ensureLayer({
        id: LAYER.routeGhost,
        type: 'line',
        source: SOURCE.routes,
        layout: {
          'line-cap': 'round',
          'line-join': 'round',
          visibility: style.showRoute ? 'visible' : 'none',
        },
        paint: {
          'line-color': lineColor,
          'line-width': style.lineWidth,
          'line-opacity': ghostOpacity,
          ...(dash ? { 'line-dasharray': dash } : {}),
        },
      });
      ensureLayer({
        id: LAYER.routeWalked,
        type: 'line',
        source: SOURCE.routes,
        filter: ['<=', ['get', 'order'], state.cursor],
        layout: {
          'line-cap': 'round',
          'line-join': 'round',
          visibility: style.showRoute ? 'visible' : 'none',
        },
        paint: {
          'line-color': lineColor,
          'line-width': style.lineWidth,
          'line-opacity': style.lineOpacity,
          ...(dash ? { 'line-dasharray': dash } : {}),
        },
      });

      ensureGeoSource(SOURCE.points, { type: 'FeatureCollection', features: state.features });
      ensureLayer({
        id: LAYER.pointHit,
        type: 'circle',
        source: SOURCE.points,
        paint: {
          // 比点略大一圈的透明命中区：手机上点小圆点也能点中。opacity 0.01 而不是 0，
          // 确保 MapLibre 仍把它当作已渲染要素，queryRenderedFeatures 能查到。
          'circle-color': '#000000',
          'circle-radius': style.pointRadius + 10,
          'circle-opacity': 0.01,
          'circle-stroke-width': 0,
        },
      });
      ensureLayer({
        id: LAYER.points,
        type: 'circle',
        source: SOURCE.points,
        paint: {
          'circle-color': pointColor,
          'circle-radius': style.pointRadius,
          'circle-stroke-color': style.pointStroke,
          'circle-stroke-width': style.pointStrokeWidth,
          'circle-opacity': style.pointOpacity,
          'circle-stroke-opacity': style.pointOpacity,
        },
      });
      ensureGeoSource(SOURCE.current, currentCollection());
      ensureLayer({
        id: LAYER.currentGlow,
        type: 'circle',
        source: SOURCE.current,
        paint: {
          'circle-color': pointColor,
          'circle-radius': style.pointRadius + 11,
          'circle-opacity': 0.22,
          'circle-blur': 0.7,
          'circle-stroke-width': 0,
        },
      });
      ensureLayer({
        id: LAYER.current,
        type: 'circle',
        source: SOURCE.current,
        paint: {
          'circle-color': pointColor,
          'circle-radius': style.pointRadius + 3.5,
          'circle-stroke-color': '#ffffff',
          'circle-stroke-width': Math.max(2, style.pointStrokeWidth + 0.75),
          'circle-opacity': 1,
          'circle-stroke-opacity': 1,
        },
      });

      updateStorySources();
      applyStyle();
      applyCursor();
    } catch {
      // 样式还在加载：style.load 回调会再来一次，不会丢图层。
    }
  }

  function applyStyle() {
    if (!map || destroyed || !styleReady) return;
    const pointColor = pointColorExpression();
    const lineColor = lineColorExpression();
    const dash = lineDashFor(style.lineDash);
    const ghostOpacity = Math.max(0.08, style.lineOpacity * 0.3);

    // 点
    setPaint(LAYER.pointHit, 'circle-radius', style.pointRadius + 10);
    setPaint(LAYER.points, 'circle-color', pointColor);
    setPaint(LAYER.points, 'circle-radius', style.pointRadius);
    setPaint(LAYER.points, 'circle-stroke-color', style.pointStroke);
    setPaint(LAYER.points, 'circle-stroke-width', style.pointStrokeWidth);
    setPaint(LAYER.points, 'circle-opacity', style.pointOpacity);
    setPaint(LAYER.points, 'circle-stroke-opacity', style.pointOpacity);

    // 当前点（单独一圈光环 + 白边大圆点，播放/拖动时始终看得出在哪）
    setPaint(LAYER.currentGlow, 'circle-color', pointColor);
    setPaint(LAYER.currentGlow, 'circle-radius', style.pointRadius + 11);
    setPaint(LAYER.current, 'circle-color', pointColor);
    setPaint(LAYER.current, 'circle-radius', style.pointRadius + 3.5);
    setPaint(LAYER.current, 'circle-stroke-width', Math.max(2, style.pointStrokeWidth + 0.75));

    // 路线：ghost = 全程低透明度，walked = 走到 cursor 为止的高亮段
    for (const layerId of [LAYER.routeGhost, LAYER.routeWalked]) {
      setPaint(layerId, 'line-color', lineColor);
      setPaint(layerId, 'line-width', style.lineWidth);
      setPaint(layerId, 'line-opacity', layerId === LAYER.routeGhost ? ghostOpacity : style.lineOpacity);
      setPaint(layerId, 'line-dasharray', dash);
      setLayout(layerId, 'visibility', style.showRoute ? 'visible' : 'none');
    }

    // 县域：其余压暗 + 涉及县高亮
    const palette = countyPalette();
    setPaint(LAYER.countyDim, 'fill-color', palette.dim);
    setPaint(LAYER.countyDim, 'fill-opacity', palette.dimOpacity);
    setPaint(LAYER.countyEdges, 'line-color', palette.edge);
    setPaint(LAYER.countyEdges, 'line-opacity', palette.edgeOpacity);
    setPaint(LAYER.countyEdges, 'line-width', 0.6);
    setPaint(LAYER.countyHiGlow, 'line-color', palette.hiLine);
    setPaint(LAYER.countyHiGlow, 'line-opacity', HIGHLIGHT_GLOW_OPACITY);
    setPaint(LAYER.countyHiGlow, 'line-width', HIGHLIGHT_GLOW_WIDTH);
    setPaint(LAYER.countyHiGlow, 'line-blur', 2);
    setPaint(LAYER.countyHiFill, 'fill-color', palette.hiFill);
    setPaint(LAYER.countyHiFill, 'fill-opacity', palette.hiFillOpacity);
    setPaint(LAYER.countyHiLine, 'line-color', palette.hiLine);
    setPaint(LAYER.countyHiLine, 'line-opacity', palette.hiLineOpacity);
    setPaint(LAYER.countyHiLine, 'line-width', HIGHLIGHT_LINE_WIDTH);

    const countyVisible = Boolean(style.showCounties && state.hasChina);
    for (const layerId of [
      LAYER.countyDim,
      LAYER.countyEdges,
      LAYER.countyHiGlow,
      LAYER.countyHiFill,
      LAYER.countyHiLine,
    ]) {
      setLayout(layerId, 'visibility', countyVisible ? 'visible' : 'none');
    }
  }

  function applyCursor() {
    if (!map || destroyed) return;
    // ghost 是全程；walked 只画「目的地 order ≤ 当前 order」的线段。
    setFilter(LAYER.routeWalked, ['<=', ['get', 'order'], state.cursor]);
  }

  // ═══════════════════════════════════════════════════════════
  //  地图事件（样式加载 / 点击 / 交互）
  // ═══════════════════════════════════════════════════════════

  function handleStyleLoad() {
    styleReady = true;
    ensureLayers();
    applyProjection();
    if (pendingFit) fitToFeatures({ animate: false });
  }

  function handleMapLoad() {
    styleReady = true;
    ensureLayers();
    applyProjection();
    if (pendingFit) fitToFeatures({ animate: false });
  }

  function featureAtPoint(point) {
    if (!map || destroyed || !hasLayer(LAYER.pointHit)) return null;
    try {
      const features = map.queryRenderedFeatures(point, { layers: [LAYER.pointHit] });
      return features && features.length > 0 ? features[0] : null;
    } catch {
      return null;
    }
  }

  function onMapClick(event) {
    if (!map || destroyed) return;
    const hit = featureAtPoint(event.point);
    if (!hit) {
      closePopup();
      return;
    }
    pause(); // 点开某人的时刻时先停下时间轴，方便读
    openPopup(hit);
  }

  function onPointEnter() {
    if (!map || destroyed || pickerOpen) return;
    try {
      map.getCanvas().style.cursor = 'pointer';
    } catch {
      // 画布还没就绪，忽略。
    }
  }

  function onPointLeave() {
    if (!map) return;
    try {
      map.getCanvas().style.cursor = '';
    } catch {
      // 忽略。
    }
  }

  // ── 弹出卡片 ──────────────────────────────────────────────

  function popupDotColor(props) {
    return style.personColors ? props.color : style.pointColor;
  }

  function placeLine(props) {
    const parts = [props.place];
    if (props.modern_place && props.modern_place !== props.place) parts.push(props.modern_place);
    const text = parts.filter(Boolean).join(' · ');
    return text || '地点未详';
  }

  function buildPopupContent(feature) {
    const props = feature.properties;
    const dot = h('span', { class: 'zmap-pop-dot', 'aria-hidden': 'true' });
    dot.style.backgroundColor = popupDotColor(props);

    const node = h(
      'div',
      { class: 'zmap-pop' },
      h(
        'div',
        { class: 'zmap-pop-head' },
        dot,
        h('strong', { class: 'zmap-pop-name' }, props.person_name),
        h('span', { class: 'zmap-pop-kind' }, props.label || '时刻'),
      ),
      h(
        'dl',
        { class: 'zmap-pop-facts' },
        h('dt', {}, '日期'), h('dd', {}, props.date || '年份不详'),
        h('dt', {}, '类型'), h('dd', {}, props.label || '时刻'),
        h('dt', {}, '地点'), h('dd', {}, placeLine(props)),
        h('dt', {}, '精度'), h('dd', {}, precisionText(props.precision)),
      ),
    );

    if (props.title) node.append(h('p', { class: 'zmap-pop-title' }, props.title));
    if (props.description) node.append(h('p', { class: 'zmap-pop-desc' }, props.description));

    if (typeof onSelect === 'function' && personById(props.person_id)) {
      const button = h('button', { type: 'button', class: 'zmap-pop-btn' }, '查看此人');
      button.addEventListener('click', () => {
        closePopup();
        try {
          onSelect(props.person_id);
        } catch (error) {
          console.error('查看此人失败：', error);
        }
        // focusPerson 只改 store.selectedId、不重建地图：把「当前人物 / 家庭」按钮的可用状态刷新一下。
        updateScopeUi();
      });
      node.append(button);
    }
    return node;
  }

  function openPopup(hitFeature) {
    if (!map || destroyed) return;
    const order = Number(hitFeature?.properties?.order);
    const feature = Number.isInteger(order) && state.features[order]
      ? state.features[order]
      : hitFeature;
    if (!feature || !feature.geometry || !Array.isArray(feature.geometry.coordinates)) return;

    closePopup();
    const instance = new maplibregl.Popup({
      offset: 14,
      closeButton: true,
      closeOnClick: false, // 点击由地图统一处理：点空白关、点另一个点换
      closeOnMove: false,
      focusAfterOpen: false,
      maxWidth: '320px',
      className: 'zmap-popup',
    });
    instance.on('close', () => {
      if (popup === instance) popup = null;
    });
    popup = instance
      .setLngLat(feature.geometry.coordinates)
      .setDOMContent(buildPopupContent(feature))
      .addTo(map);
  }

  function closePopup() {
    if (!popup) return;
    const current = popup;
    popup = null;
    try {
      current.remove();
    } catch {
      // 地图已销毁时 popup 可能已被移除，忽略。
    }
  }

  // ═══════════════════════════════════════════════════════════
  //  时间轴 / 自动视图
  // ═══════════════════════════════════════════════════════════

  function currentFeature() {
    return state.cursor >= 0 ? state.features[state.cursor] : null;
  }

  function syncPlayButton() {
    const playing = playTimer !== null;
    playButton.textContent = playing ? '❚❚ 暂停' : '▶ 播放';
    playButton.setAttribute('aria-label', playing ? '暂停时间轴播放' : '播放时间轴');
    playButton.setAttribute('aria-pressed', String(playing));
    playButton.classList.toggle('is-playing', playing);
  }

  function pause() {
    if (playTimer !== null) {
      clearInterval(playTimer);
      playTimer = null;
    }
    syncPlayButton();
  }

  function advancePlayback() {
    if (destroyed || viewState !== 'ready' || state.features.length === 0) {
      pause();
      return;
    }
    if (state.cursor >= state.features.length - 1) {
      pause();
      return;
    }
    setCursor(state.cursor + 1, { follow: true });
    if (state.cursor >= state.features.length - 1) pause();
  }

  function togglePlay() {
    if (playTimer !== null) {
      pause();
      return;
    }
    if (viewState !== 'ready' || state.features.length === 0) return;
    if (state.cursor >= state.features.length - 1) setCursor(0, { follow: true });
    playTimer = setInterval(advancePlayback, PLAY_INTERVAL);
    syncPlayButton();
  }

  function setCursor(next, { follow = false } = {}) {
    const total = state.features.length;
    if (total === 0) return;
    const numeric = Number(next);
    const index = Number.isFinite(numeric) ? Math.trunc(numeric) : 0;
    state.cursor = clamp(index, 0, total - 1);
    updateCurrentSource();
    applyCursor();
    updateTimeline();
    if (follow) followCurrent();
  }

  function updateTimeline() {
    const total = state.features.length;
    const ready = viewState === 'ready';

    scrubber.max = String(Math.max(0, total - 1));
    scrubber.value = String(ready && state.cursor >= 0 ? state.cursor : 0);
    scrubber.disabled = !ready || total === 0;
    playButton.disabled = !ready || total === 0;
    progress.textContent = ready && total > 0 ? `${state.cursor + 1} / ${total}` : `0 / ${total}`;

    const overall = Math.max(state.total, total);
    if (ready && total > 0) {
      timelineMeta.textContent = overall > total ? `已定位 ${total} / 共 ${overall} 个时刻` : `共 ${total} 个时刻`;
    } else if (viewState === 'empty' && overall > 0) {
      timelineMeta.textContent = `已定位 ${state.located} / 共 ${overall} 个时刻`;
    } else {
      timelineMeta.textContent = '';
    }

    syncPlayButton();

    if (ready && total > 0 && currentFeature()) renderCaption();
    else renderCaptionMessage();
  }

  function renderCaptionMessage() {
    let text = '';
    if (viewState === 'loading') text = '正在加载所选范围的故事…';
    else if (viewState === 'error') text = '故事数据加载失败，请重试';
    else if (viewState === 'hint') text = '还没有选择人物';
    else if (viewState === 'empty') text = state.total > 0 ? '所选范围没有可定位的时刻' : '所选范围还没有时刻';
    captionNode.replaceChildren(
      h('span', { class: 'zmap-caption-empty' }, text || '—'),
    );
  }

  function renderCaption() {
    const feature = currentFeature();
    if (!feature) return;
    const props = feature.properties;
    const dot = h('span', { class: 'zmap-legend-dot zmap-cap-dot', 'aria-hidden': 'true' });
    dot.style.backgroundColor = style.personColors ? props.color : style.pointColor;

    const parts = [
      h('span', { class: 'zmap-cap-index' }, `${state.cursor + 1} / ${state.features.length}`),
      h('span', { class: 'zmap-cap-person' }, dot, props.person_name),
      h('span', { class: 'zmap-cap-date' }, props.date || '年份不详'),
      h('span', { class: 'zmap-cap-kind' }, props.label || '时刻'),
      h('span', { class: 'zmap-cap-place', title: placeLine(props) }, props.place || props.modern_place || '地点未详'),
      h('span', { class: 'zmap-cap-precision' }, precisionText(props.precision)),
    ];
    const nodes = [];
    parts.forEach((part, index) => {
      if (index > 0) nodes.push(h('span', { class: 'zmap-cap-sep', 'aria-hidden': 'true' }, '·'));
      nodes.push(part);
    });
    captionNode.replaceChildren(...nodes);
  }

  function fitPadding() {
    const width = stageNode.clientWidth || 800;
    const height = stageNode.clientHeight || 520;
    const side = width < 600 ? 26 : 48;
    const bottom = width < 600 ? 68 : 86;
    return { top: side, right: side, bottom, left: side };
  }

  /** 当前视图适配：单点按精度给缩放；多点 fitBounds（maxZoom 11，避免两村相邻时怼太近）。 */
  function fitToFeatures({ animate = true } = {}) {
    pendingFit = false;
    if (!map || destroyed) return;
    if (!styleReady) {
      pendingFit = true;
      return;
    }
    const features = state.features;
    if (features.length === 0) return;
    const duration = animate && !prefersReducedMotion() ? 650 : 0;
    try {
      if (features.length === 1) {
        const feature = features[0];
        const view = {
          center: feature.geometry.coordinates,
          zoom: precisionZoom(feature.properties.precision),
        };
        if (duration > 0) map.easeTo({ ...view, duration });
        else map.jumpTo(view);
        return;
      }
      // 跨 180° 经线的多点（如中国 + 旧金山）用最短弧：否则球心会被放到非洲。
      const box = boundsForFeatures(features);
      const bounds = new maplibregl.LngLatBounds([box.west, box.south], [box.east, box.north]);
      // 球体在低 zoom 会把边缘压扁，fit 算出的 zoom 偏大；平面投影沿用同一个 zoom 就会裁掉
      // 另一侧的点。跨 180° / 全球范围时把 maxZoom 收到 2，切到 2D 也能同时看到中国与旧金山。
      const wide = box.east < box.west || (box.east - box.west) >= 180;
      map.fitBounds(bounds, {
        padding: fitPadding(),
        maxZoom: wide ? MAX_GLOBAL_FIT_ZOOM : MAX_FIT_ZOOM,
        duration,
      });
    } catch {
      // 极端情况下（样式重建中）地图还接不了相机操作：等 style.load 后再 fit。
      if (!styleReady) pendingFit = true;
    }
  }

  /** 播放 / 拖动时把当前点带入视野：不把用户已放大的视角拉远（zoom 取 Math.max）。 */
  function followCurrent() {
    const feature = currentFeature();
    if (!feature || !map || destroyed || !styleReady) return;
    const zoom = Math.max(map.getZoom(), precisionZoom(feature.properties.precision));
    const duration = prefersReducedMotion() ? 0 : (playTimer !== null ? 700 : 450);
    try {
      if (duration > 0) map.easeTo({ center: feature.geometry.coordinates, zoom, duration });
      else map.jumpTo({ center: feature.geometry.coordinates, zoom });
    } catch {
      // 相机操作失败不影响时间轴状态。
    }
  }

  // ═══════════════════════════════════════════════════════════
  //  图例 / 县域状态
  // ═══════════════════════════════════════════════════════════

  function renderLegend() {
    if (viewState !== 'ready' || state.persons.length === 0) {
      legendNode.hidden = true;
      legendItems.replaceChildren();
      return;
    }
    legendNode.hidden = false;
    legendTitle.textContent = style.personColors
      ? (state.persons.length > 1 ? '人物颜色' : '人物')
      : '统一颜色';
    const located = new Set(state.features.map((feature) => feature.properties.person_id));
    legendItems.replaceChildren(...state.persons.map((person) => {
      const dot = h('span', { class: 'zmap-legend-dot', 'aria-hidden': 'true' });
      dot.style.backgroundColor = style.personColors ? colorForPerson(person.id) : style.pointColor;
      const hasMoments = located.has(person.id);
      const item = h(
        'span',
        {
          class: 'zmap-legend-item',
          title: hasMoments ? person.name : `${person.name}（无可定位时刻）`,
        },
        dot,
        h('span', { class: 'zmap-legend-name' }, person.name),
      );
      if (!hasMoments) item.classList.add('is-muted');
      return item;
    }));
  }

  function updateCountyStatus() {
    const node = stylePanel.countyStatus;
    if (!node) return;
    const chipCount = state.involved.size;
    const showChip = viewState === 'ready' && chipCount > 0;
    countyChip.hidden = !showChip;
    if (showChip) {
      countyChip.textContent = `涉及 ${chipCount} 个县`;
      countyChip.classList.toggle('is-off', !style.showCounties);
      countyChip.title = style.showCounties
        ? '涉及县已在地图上高亮；点击打开地图样式'
        : '涉及县当前未显示（县域层已关闭）；点击打开地图样式';
    }
    let text = '';
    if (viewState === 'ready') {
      if (!state.wantsCounty) {
        text = '当前范围没有中国境内地点，县域层已隐藏。';
      } else if (state.countyState === 'loading') {
        text = '正在加载县域边界…';
      } else if (state.countyState === 'error') {
        text = '县域边界数据加载失败；点与路线不受影响，下次加载故事时会重试。';
      } else if (state.countyData) {
        const count = state.involved.size;
        if (count > 0) {
          text = style.showCounties
            ? `涉及 ${count} 个县。`
            : `涉及 ${count} 个县；县域层当前已关闭显示。`;
        } else {
          text = '未能匹配到涉及县，县域层已隐藏。';
        }
      }
    } else if (viewState === 'empty' && state.wantsCounty && state.countyState === 'loading') {
      text = '正在加载县域边界…';
    }
    node.textContent = text;
    node.hidden = !text;
  }
}

// ── 离屏自测用的纯函数出口（不参与界面，也不依赖 DOM） ────────
// 说明：产品代码只用 renderMap；这里导出少量无 DOM 依赖的函数，方便用 Node 临时脚本
// 验证家谱范围、县域匹配、路线分组、样式合并等逻辑，无需浏览器或留测试文件。

export const __mapInternals = Object.freeze({
  PALETTE,
  STYLE_DEFAULTS,
  STYLE_FIELDS,
  colorForPerson,
  precisionZoom,
  familyIdsFor,
  orderByPersons,
  sanitizeStyleValue,
  mergeStyle,
  loadStyle,
  lineDashFor,
  formatStyleValue,
  pointInRing,
  pointInPolygon,
  pointInGeometry,
  haversineKm,
  prepareCounties,
  matchCounties,
  highlightCounties,
  buildRoutes,
  boundsForFeatures,
  buildStoryData,
});
