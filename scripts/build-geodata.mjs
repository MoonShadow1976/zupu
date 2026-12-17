#!/usr/bin/env node
/**
 * zupu 地理数据构建脚本（Node 24，零第三方依赖）
 *
 * 数据源：DataV GeoAtlas areas_v3（GCJ-02）
 *   - 100000_full.json            省级要素（含 100000_JD 南海诸岛示意，非 6 位 adcode，忽略）
 *   - {adcode}_full.json          直接下级：省 → 市/直辖市辖区，市 → 区县
 *   - {adcode}.json               没有下级的节点（台湾、东莞、儋州、省直辖县级市等）用自身边界
 *   - 树结构完全由响应里的 adcode/name/center/centroid/childrenNum/level 推导，不写死行政区
 *
 * 输出（固定路径）：
 *   crates/server/web/data/china-admin.json        省 → 市 → 县 固定三级树（WGS84 中心点）
 *   crates/server/web/data/china-counties.geojson  县级边界（WGS84，Douglas–Peucker 简化，≤ 8 MB）
 *   crates/application/data/gazetteer.json         仅把 lat/lng 由 GCJ-02 转成 WGS84，其它字段原样保留
 *
 * 缓存（不提交）：
 *   os.tmpdir()/zupu-geodata-cache，可用环境变量 ZUPU_GEODATA_CACHE 覆盖。
 *   - 缓存 DataV 原始响应，重复运行不再打网络；--refresh 可强制重新下载。
 *   - 缓存 gazetteer 的 GCJ-02 原始副本：每次都从该副本重算，脚本可重复运行而不会二次偏移；
 *     若缓存被清空，脚本会用 DataV 地级中心点比对当前文件，识别出“已转成 WGS84”时跳过转换。
 *
 * 用法：node scripts/build-geodata.mjs [--refresh] [--skip-gazetteer] [--help]
 */
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const WEB_DATA_DIR = path.join(ROOT, 'crates/server/web/data');
const ADMIN_PATH = path.join(WEB_DATA_DIR, 'china-admin.json');
const COUNTIES_PATH = path.join(WEB_DATA_DIR, 'china-counties.geojson');
const GAZETTEER_PATH = path.join(ROOT, 'crates/application/data/gazetteer.json');
const CACHE_DIR = process.env.ZUPU_GEODATA_CACHE || path.join(os.tmpdir(), 'zupu-geodata-cache');
const GAZETTEER_CACHE_PATH = path.join(CACHE_DIR, 'gazetteer.gcj02.json');

const DATAV_BASE = 'https://geo.datav.aliyun.com/areas_v3/bound/';
const SOURCE_LABEL = 'DataV GeoAtlas, GCJ-02 converted to WGS84';

const ARGS = new Set(process.argv.slice(2));
const REFRESH = ARGS.has('--refresh');
const SKIP_GAZETTEER = ARGS.has('--skip-gazetteer');
const HELP = ARGS.has('--help') || ARGS.has('-h');

const CONCURRENCY = 8;
const REQUEST_TIMEOUT_MS = 20_000;
const MAX_ATTEMPTS = 3;

const CENTER_DECIMALS = 6; // 中心点 / gazetteer：约 0.1 m
const BOUNDARY_DECIMALS = 5; // 边界点：约 1 m，兼顾文件体积
// 极小碎岛阈值（度²）。0 表示不按面积丢弃；每个县始终保留面积最大的一块，避免整县消失。
// 当前数据在 0.004° 容差下即使全部保留也在体积预算内，所以先不丢岛；若源数据变大可调到 1e-5–2e-5。
const TINY_ISLAND_AREA_DEG2 = 0;
// 从细到粗尝试 Douglas–Peucker 容差，选第一个满足体积预算的。
const TOLERANCES = [0.004, 0.006, 0.008, 0.01, 0.012];
const SIZE_BUDGET_BYTES = 7.5 * 1024 * 1024; // 给 8 MB 上限留余量
const HARD_SIZE_LIMIT_BYTES = 8 * 1024 * 1024;

const USAGE = `用法: node scripts/build-geodata.mjs [--refresh] [--skip-gazetteer]

  --refresh          忽略临时目录里的 DataV 响应缓存，重新下载
  --skip-gazetteer   只重建行政区树与县边界，不改写 gazetteer.json
  --help             显示本说明
`;

// ---------------------------------------------------------------------------
// 小工具
// ---------------------------------------------------------------------------

const log = (...args) => console.log(...args);
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const round = (value, digits) => Math.round(value * 10 ** digits) / 10 ** digits;
const isSixDigit = (value) => /^\d{6}$/.test(String(value));
const fmtMiB = (bytes) => `${(bytes / 1024 / 1024).toFixed(2)} MiB`;
const rel = (file) => path.relative(ROOT, file).split(path.sep).join('/');

/** 有界并发、保持输入顺序的 map。 */
async function mapLimit(items, limit, fn) {
  const results = new Array(items.length);
  let next = 0;
  async function worker() {
    while (next < items.length) {
      const index = next;
      next += 1;
      results[index] = await fn(items[index], index);
    }
  }
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, () => worker()));
  return results;
}

// ---------------------------------------------------------------------------
// 坐标转换：标准 GCJ-02 → WGS84 近似反算（误差约 1–2 m），境外坐标原样返回
// ---------------------------------------------------------------------------

const GCJ_A = 6378245.0;
const GCJ_EE = 0.00669342162296594323;

function outOfChina(lng, lat) {
  return lng < 72.004 || lng > 137.8347 || lat < 0.8293 || lat > 55.8271;
}

/** GCJ-02 相对 WGS84 的偏移（度）。 */
function gcjDelta(lng, lat) {
  const x = lng - 105.0;
  const y = lat - 35.0;
  let dLat =
    -100.0 + 2.0 * x + 3.0 * y + 0.2 * y * y + 0.1 * x * y + 0.2 * Math.sqrt(Math.abs(x));
  dLat += ((20.0 * Math.sin(6.0 * x * Math.PI) + 20.0 * Math.sin(2.0 * x * Math.PI)) * 2.0) / 3.0;
  dLat += ((20.0 * Math.sin(y * Math.PI) + 40.0 * Math.sin((y / 3.0) * Math.PI)) * 2.0) / 3.0;
  dLat +=
    ((160.0 * Math.sin((y / 12.0) * Math.PI) + 320.0 * Math.sin((y * Math.PI) / 30.0)) * 2.0) / 3.0;

  let dLng = 300.0 + x + 2.0 * y + 0.1 * x * x + 0.1 * x * y + 0.1 * Math.sqrt(Math.abs(x));
  dLng += ((20.0 * Math.sin(6.0 * x * Math.PI) + 20.0 * Math.sin(2.0 * x * Math.PI)) * 2.0) / 3.0;
  dLng += ((20.0 * Math.sin(x * Math.PI) + 40.0 * Math.sin((x / 3.0) * Math.PI)) * 2.0) / 3.0;
  dLng +=
    ((150.0 * Math.sin((x / 12.0) * Math.PI) + 300.0 * Math.sin((x / 30.0) * Math.PI)) * 2.0) / 3.0;

  const radLat = (lat / 180.0) * Math.PI;
  let magic = Math.sin(radLat);
  magic = 1 - GCJ_EE * magic * magic;
  const sqrtMagic = Math.sqrt(magic);
  const dLatDeg = (dLat * 180.0) / (((GCJ_A * (1 - GCJ_EE)) / (magic * sqrtMagic)) * Math.PI);
  const dLngDeg = (dLng * 180.0) / ((GCJ_A / sqrtMagic) * Math.cos(radLat) * Math.PI);
  return [dLngDeg, dLatDeg];
}

/**
 * GCJ-02 → WGS84。采用通用近似反算（lng - Δlng, lat - Δlat）；
 * 境外坐标按约定不转换（交给底图的 WGS84 世界坐标）。
 */
function gcj02ToWgs84(lng, lat) {
  if (!Number.isFinite(lng) || !Number.isFinite(lat) || outOfChina(lng, lat)) return [lng, lat];
  const [dLng, dLat] = gcjDelta(lng, lat);
  return [lng - dLng, lat - dLat];
}

// ---------------------------------------------------------------------------
// DataV 请求：重试、超时、容错、原始响应缓存
// ---------------------------------------------------------------------------

async function fetchDataV(name) {
  const cachePath = path.join(CACHE_DIR, `${name}.json`);
  if (!REFRESH) {
    try {
      const cached = await fs.readFile(cachePath, 'utf8');
      const json = JSON.parse(cached);
      if (json?.type === 'FeatureCollection' && Array.isArray(json.features)) return json;
    } catch {
      // 没有缓存或缓存损坏 → 继续走网络
    }
  }

  let lastError = 'unknown';
  for (let attempt = 1; attempt <= MAX_ATTEMPTS; attempt += 1) {
    try {
      const res = await fetch(`${DATAV_BASE}${name}.json`, {
        headers: {
          'User-Agent': 'zupu-geodata-build/2.0 (DataV GeoAtlas to WGS84)',
          Accept: 'application/json',
        },
        signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
      });
      if (res.status === 404) {
        // 无下级节点本来就没有 _full：首次 404 稍等重试一次（防 CDN 抖动），之后按“不存在”处理
        if (attempt === 1) {
          await sleep(300);
          continue;
        }
        return null;
      }
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const text = await res.text();
      let json;
      try {
        json = JSON.parse(text);
      } catch {
        throw new Error('响应不是合法 JSON');
      }
      if (json?.type !== 'FeatureCollection' || !Array.isArray(json.features)) {
        throw new Error('响应不是 FeatureCollection');
      }
      await fs.writeFile(cachePath, text, 'utf8');
      return json;
    } catch (error) {
      lastError = error?.message ?? String(error);
      if (attempt < MAX_ATTEMPTS) await sleep(400 * attempt + Math.floor(Math.random() * 200));
    }
  }
  console.warn(`[warn] DataV 请求失败（${name}，已重试 ${MAX_ATTEMPTS} 次）: ${lastError}`);
  return null;
}

// ---------------------------------------------------------------------------
// 中心点：center 优先，缺失用 centroid；两者都缺时用几何 bbox 中心兜底
// ---------------------------------------------------------------------------

function geometryBBox(geometry) {
  if (!geometry) return null;
  const polygons =
    geometry.type === 'Polygon'
      ? [geometry.coordinates]
      : geometry.type === 'MultiPolygon'
        ? geometry.coordinates
        : null;
  if (!polygons) return null;
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const polygon of polygons) {
    if (!Array.isArray(polygon)) continue;
    for (const ring of polygon) {
      if (!Array.isArray(ring)) continue;
      for (const point of ring) {
        if (!Array.isArray(point)) continue;
        const lng = Number(point[0]);
        const lat = Number(point[1]);
        if (!Number.isFinite(lng) || !Number.isFinite(lat)) continue;
        if (lng < minX) minX = lng;
        if (lng > maxX) maxX = lng;
        if (lat < minY) minY = lat;
        if (lat > maxY) maxY = lat;
      }
    }
  }
  return minX <= maxX && minY <= maxY ? [minX, minY, maxX, maxY] : null;
}

function rawCenter(feature) {
  const props = feature?.properties ?? {};
  for (const key of ['center', 'centroid']) {
    const value = props[key];
    if (Array.isArray(value) && value.length >= 2 && Number.isFinite(value[0]) && Number.isFinite(value[1])) {
      return [value[0], value[1]];
    }
  }
  const bbox = geometryBBox(feature?.geometry);
  return bbox ? [(bbox[0] + bbox[2]) / 2, (bbox[1] + bbox[3]) / 2] : null;
}

/** 取要素的 DataV 中心（GCJ-02）→ WGS84 [lng, lat]，保留 6 位小数。 */
function featureCenterWgs(feature) {
  const raw = rawCenter(feature);
  if (!raw) throw new Error(`要素缺少 center/centroid 且无法从几何兜底: adcode=${feature?.properties?.adcode ?? '?'}`);
  const [lng, lat] = gcj02ToWgs84(raw[0], raw[1]);
  return [round(lng, CENTER_DECIMALS), round(lat, CENTER_DECIMALS)];
}

// ---------------------------------------------------------------------------
// 几何：GCJ-02 → WGS84 转换 + 清理；Douglas–Peucker 简化（保留外环与内环）
// ---------------------------------------------------------------------------

/** 转换一个环并去掉重复/非法坐标；自动闭合。无效环返回 null。 */
function convertRing(rawRing) {
  if (!Array.isArray(rawRing)) return null;
  const ring = [];
  for (const point of rawRing) {
    if (!Array.isArray(point) || point.length < 2) continue;
    const lng = Number(point[0]);
    const lat = Number(point[1]);
    if (!Number.isFinite(lng) || !Number.isFinite(lat)) continue;
    if (lng < -180 || lng > 180 || lat < -90 || lat > 90) continue; // 丢弃非法坐标
    const [wLng, wLat] = gcj02ToWgs84(lng, lat);
    const prev = ring[ring.length - 1];
    if (prev && prev[0] === wLng && prev[1] === wLat) continue;
    ring.push([wLng, wLat]);
  }
  if (ring.length < 3) return null;
  const first = ring[0];
  const last = ring[ring.length - 1];
  if (first[0] !== last[0] || first[1] !== last[1]) ring.push([first[0], first[1]]);
  return ring.length >= 4 ? ring : null;
}

/** 外环必须有效；无效内环直接丢弃，外环无效则该多边形整块剔除。 */
function convertPolygon(rawPolygon) {
  if (!Array.isArray(rawPolygon) || rawPolygon.length === 0) return null;
  const outer = convertRing(rawPolygon[0]);
  if (!outer) return null;
  const rings = [outer];
  for (let index = 1; index < rawPolygon.length; index += 1) {
    const hole = convertRing(rawPolygon[index]);
    if (hole) rings.push(hole);
  }
  return rings;
}

function convertGeometry(rawGeometry) {
  if (!rawGeometry || !Array.isArray(rawGeometry.coordinates)) return null;
  if (rawGeometry.type === 'Polygon') {
    const rings = convertPolygon(rawGeometry.coordinates);
    return rings ? { type: 'Polygon', coordinates: rings } : null;
  }
  if (rawGeometry.type === 'MultiPolygon') {
    const polygons = [];
    for (const rawPolygon of rawGeometry.coordinates) {
      const rings = convertPolygon(rawPolygon);
      if (rings) polygons.push(rings);
    }
    return polygons.length ? { type: 'MultiPolygon', coordinates: polygons } : null;
  }
  return null;
}

/** 有向面积（经纬度平面，度²）；仅用于比较大小与判定退化。 */
function polygonArea(ring) {
  let sum = 0;
  for (let i = 0, j = ring.length - 1; i < ring.length; j = i, i += 1) {
    sum += ring[j][0] * ring[i][1] - ring[i][0] * ring[j][1];
  }
  return sum / 2;
}

/** 一个县所有多边形（外环减内环）的平面面积（度²）；用于给极小县自适应收紧容差。 */
function geometryArea(geometry) {
  const polygons = geometry.type === 'Polygon' ? [geometry.coordinates] : geometry.coordinates;
  let total = 0;
  for (const polygon of polygons) {
    if (!Array.isArray(polygon) || polygon.length === 0) continue;
    let area = Math.abs(polygonArea(polygon[0]));
    for (let i = 1; i < polygon.length; i += 1) area -= Math.abs(polygonArea(polygon[i]));
    if (area > 0) total += area;
  }
  return total;
}

/**
 * 极小县/城区（如澳门各区只有几 km²）用全局 0.004° 容差会被压扁（约 400 m 误差）；
 * 按 sqrt(面积) 比例收紧这类要素的容差（下限 0.0008°），普通县仍用全局容差。
 * 只影响很小的要素，对总体积几乎无影响。
 */
function effectiveTolerance(geometry, tolerance) {
  const local = Math.sqrt(geometryArea(geometry)) * 0.1;
  return Math.min(tolerance, Math.max(0.0008, local));
}

function douglasPeucker(ring, tolerance) {
  const count = ring.length;
  const keep = new Uint8Array(count);
  keep[0] = 1;
  keep[count - 1] = 1;
  const toleranceSq = tolerance * tolerance;
  const stack = [[0, count - 1]];
  while (stack.length > 0) {
    const [start, end] = stack.pop();
    const ax = ring[start][0];
    const ay = ring[start][1];
    const bx = ring[end][0];
    const by = ring[end][1];
    const dx = bx - ax;
    const dy = by - ay;
    const lenSq = dx * dx + dy * dy;
    let maxDistSq = -1;
    let maxIndex = -1;
    for (let i = start + 1; i < end; i += 1) {
      const px = ring[i][0];
      const py = ring[i][1];
      let distSq;
      if (lenSq === 0) {
        // 闭合环的首尾同点：第一步退化为到起点的欧氏距离，自然找到离起点最远的顶点。
        distSq = (px - ax) * (px - ax) + (py - ay) * (py - ay);
      } else {
        const cross = dx * (py - ay) - dy * (px - ax);
        distSq = (cross * cross) / lenSq;
      }
      if (distSq > maxDistSq) {
        maxDistSq = distSq;
        maxIndex = i;
      }
    }
    if (maxIndex !== -1 && maxDistSq > toleranceSq) {
      keep[maxIndex] = 1;
      stack.push([start, maxIndex], [maxIndex, end]);
    }
  }
  const out = [];
  for (let i = 0; i < count; i += 1) if (keep[i]) out.push(ring[i]);
  return out;
}

/** 坐标保留 5 位小数；去掉取整后相邻重复点；退化（<4 点或面积为 0）返回 null。 */
function roundRing(ring) {
  const scale = 10 ** BOUNDARY_DECIMALS;
  const out = [];
  for (const [x, y] of ring) {
    const rx = Math.round(x * scale) / scale;
    const ry = Math.round(y * scale) / scale;
    const last = out[out.length - 1];
    if (!last || last[0] !== rx || last[1] !== ry) out.push([rx, ry]);
  }
  if (out.length < 3) return null;
  const first = out[0];
  const last = out[out.length - 1];
  if (first[0] !== last[0] || first[1] !== last[1]) {
    if (out.length + 1 < 4) return null;
    out.push([first[0], first[1]]);
  }
  if (out.length < 4) return null;
  if (Math.abs(polygonArea(out)) === 0) return null;
  return out;
}

function simplifyRing(ring, tolerance) {
  return roundRing(douglasPeucker(ring, tolerance));
}

/**
 * 简化一个县的几何：
 * - 外环、所有内环分别做 Douglas–Peucker（保留洞）；
 * - 简化后退化的环退回原始环（只取整），保证不会因为容差过大丢掉小县；
 * - 小于阈值的碎岛多边形丢弃，但面积最大的那块永远保留。
 */
function simplifyGeometry(geometry, tolerance) {
  const rawPolygons = geometry.type === 'Polygon' ? [geometry.coordinates] : geometry.coordinates;
  const parts = [];
  let fallbackRings = 0;

  for (const polygon of rawPolygons) {
    if (!Array.isArray(polygon) || polygon.length === 0) continue;
    const outerRaw = polygon[0];
    if (!Array.isArray(outerRaw) || outerRaw.length < 4) continue;
    const rawArea = Math.abs(polygonArea(outerRaw));
    if (!(rawArea > 0)) continue;

    let outer = simplifyRing(outerRaw, tolerance);
    if (!outer) {
      outer = roundRing(outerRaw);
      fallbackRings += 1;
    }
    if (!outer) continue;

    const holes = [];
    for (let i = 1; i < polygon.length; i += 1) {
      let hole = simplifyRing(polygon[i], tolerance);
      if (!hole) {
        hole = roundRing(polygon[i]);
        fallbackRings += 1;
      }
      if (hole) holes.push(hole);
    }
    parts.push({ outer, holes, rawArea });
  }

  if (parts.length === 0) return { geometry: null, droppedByArea: 0, fallbackRings };

  let largest = parts[0];
  for (const part of parts) if (part.rawArea > largest.rawArea) largest = part;

  const kept = [];
  let droppedByArea = 0;
  for (const part of parts) {
    if (part === largest || part.rawArea >= TINY_ISLAND_AREA_DEG2) kept.push(part);
    else droppedByArea += 1;
  }

  const coordinates = kept.map((part) => [part.outer, ...part.holes]);
  return {
    geometry:
      coordinates.length === 1
        ? { type: 'Polygon', coordinates: coordinates[0] }
        : { type: 'MultiPolygon', coordinates },
    droppedByArea,
    fallbackRings,
  };
}

function buildCountyLayer(records, tolerance) {
  const features = [];
  const stats = {
    points: 0,
    polygons: 0,
    holes: 0,
    droppedByArea: 0,
    fallbackRings: 0,
    droppedCounties: 0,
    tinyAdjusted: 0,
  };
  for (const record of records) {
    const countyTolerance = effectiveTolerance(record.geometry, tolerance);
    if (countyTolerance < tolerance - 1e-12) stats.tinyAdjusted += 1;
    const result = simplifyGeometry(record.geometry, countyTolerance);
    stats.droppedByArea += result.droppedByArea;
    stats.fallbackRings += result.fallbackRings;
    if (!result.geometry) {
      stats.droppedCounties += 1;
      continue;
    }
    const geometry = result.geometry;
    if (geometry.type === 'Polygon') {
      stats.polygons += 1;
      stats.holes += geometry.coordinates.length - 1;
      for (const ring of geometry.coordinates) stats.points += ring.length;
    } else {
      stats.polygons += geometry.coordinates.length;
      for (const polygon of geometry.coordinates) {
        stats.holes += polygon.length - 1;
        for (const ring of polygon) stats.points += ring.length;
      }
    }
    features.push({
      type: 'Feature',
      properties: {
        adcode: record.adcode,
        name: record.name,
        city_code: record.city_code,
        province_code: record.province_code,
      },
      geometry,
    });
  }
  return { geojson: { type: 'FeatureCollection', features }, stats };
}

// ---------------------------------------------------------------------------
// 抓取 + 组装三级树 + 收集县级边界
// ---------------------------------------------------------------------------

function pickOwnFeature(collection, code) {
  if (!collection || !Array.isArray(collection.features) || collection.features.length === 0) return null;
  return collection.features.find((feature) => String(feature?.properties?.adcode) === code) ?? collection.features[0];
}

async function buildAdminAndBoundaries() {
  const top = await fetchDataV('100000_full');
  if (!top) throw new Error('无法获取全国省级数据 100000_full.json，终止构建');

  const provinceFeatures = top.features.filter((feature) => isSixDigit(feature?.properties?.adcode));
  if (provinceFeatures.length === 0) throw new Error('100000_full.json 中没有 6 位 adcode 的省级要素');
  if (provinceFeatures.length !== top.features.length) {
    log(`ℹ 忽略 ${top.features.length - provinceFeatures.length} 个非 6 位 adcode 的占位要素（DataV 的 100000_JD 南海诸岛示意）`);
  }

  // 1) 省级 _full：childrenNum=0 的省（台湾）没有 _full，直接作为省级叶子
  const provinceFull = await mapLimit(provinceFeatures, CONCURRENCY, (feature) => {
    const code = String(feature.properties.adcode);
    return Number(feature.properties.childrenNum) > 0 ? fetchDataV(`${code}_full`) : Promise.resolve(null);
  });

  const provincePlans = provinceFeatures.map((feature, index) => {
    const children = provinceFull[index]?.features ?? [];
    let mode = 'leaf';
    if (children.length > 0) {
      // 直辖市 / 香港 / 澳门：省直接下辖区县，合成一个与省同 code/name 的市
      mode = children.every((child) => child?.properties?.level === 'district') ? 'direct-districts' : 'cities';
    }
    return { pf: feature, children, mode };
  });

  // 2) 真实市级节点：childrenNum>0 拉 _full，否则拉自身边界（无下级的市 / 省直辖县级市）
  const cityTasks = [];
  for (const plan of provincePlans) {
    if (plan.mode === 'cities') for (const cf of plan.children) cityTasks.push(cf);
  }
  const cityResults = await mapLimit(cityTasks, CONCURRENCY, async (cf) => {
    const code = String(cf.properties.adcode);
    if (Number(cf.properties.childrenNum) > 0) {
      const full = await fetchDataV(`${code}_full`);
      if (full && full.features.length > 0) return { kind: 'full', full, degraded: false };
      // _full 404 / 失败：该市自身当作一个合成县，保留该市不丢
      return { kind: 'leaf', own: await fetchDataV(code), degraded: true };
    }
    return { kind: 'leaf', own: await fetchDataV(code), degraded: false };
  });
  const cityResultByCode = new Map(
    cityTasks.map((cf, index) => [String(cf.properties.adcode), cityResults[index]]),
  );

  // 3) 省级叶子（如台湾）：拉省自身边界，合成同 code/name 的市 + 县
  const leafProvincePlans = provincePlans.filter((plan) => plan.mode === 'leaf');
  const leafProvinceResults = await mapLimit(leafProvincePlans, CONCURRENCY, async (plan) => {
    const code = String(plan.pf.properties.adcode);
    return { code, own: await fetchDataV(code) };
  });
  const leafProvinceOwnByCode = new Map(leafProvinceResults.map((item) => [item.code, item.own]));

  // 4) 按 DataV 顺序组装固定三级树；records 与树中的县级节点一一对应
  const provinces = [];
  const records = [];
  const warnings = [];
  const georefs = []; // DataV 省直接下级（市 + 直辖市区 + 港澳区）的 GCJ/WGS 中心，用于 gazetteer 坐标系判定
  const usedCountyCodes = new Set();
  const usedCityCodes = new Set();
  const rawProvinceCenters = new Map();
  let syntheticCities = 0;
  let syntheticCounties = 0;

  function addCounty(city, provinceCode, spec) {
    const { code, name, center, feature, origin } = spec;
    if (usedCountyCodes.has(code)) {
      warnings.push(`重复县级 code=${code} ${name}：只保留首次出现的边界`);
      return;
    }
    const geometry = convertGeometry(feature?.geometry);
    if (!geometry) {
      warnings.push(`县级 ${code} ${name} 没有有效边界几何，未加入树与 GeoJSON`);
      return;
    }
    usedCountyCodes.add(code);
    city.counties.push({ code, name, center });
    records.push({
      adcode: code,
      name,
      city_code: city.code,
      province_code: provinceCode,
      geometry,
      origin,
    });
  }

  /** 记录 georef 并返回该要素的 WGS84 中心。 */
  function georef(feature, provinceName) {
    const raw = rawCenter(feature);
    const wgs = featureCenterWgs(feature);
    if (raw) georefs.push({ name: feature.properties.name, province: provinceName, raw, wgs });
    return wgs;
  }

  for (const plan of provincePlans) {
    const pf = plan.pf;
    const pp = pf.properties;
    const pcode = String(pp.adcode);
    const pname = pp.name;
    const pcenter = featureCenterWgs(pf);
    rawProvinceCenters.set(pcode, { raw: rawCenter(pf), wgs: pcenter });
    const province = { code: pcode, name: pname, center: pcenter, cities: [] };
    provinces.push(province);

    if (plan.mode === 'cities') {
      for (const cf of plan.children) {
        const cp = cf.properties;
        const ccode = String(cp.adcode);
        const cname = cp.name;
        if (usedCityCodes.has(ccode)) {
          warnings.push(`重复市级 code=${ccode} ${cname}：已忽略后者`);
          continue;
        }
        const ccenter = georef(cf, pname);
        const city = { code: ccode, name: cname, center: ccenter, counties: [] };
        const result = cityResultByCode.get(ccode);
        if (!result) {
          warnings.push(`市级 ${ccode} ${cname} 缺少抓取结果，已跳过`);
          continue;
        }

        if (result.kind === 'full') {
          for (const df of result.full.features) {
            const dp = df.properties;
            addCounty(city, pcode, {
              code: String(dp.adcode),
              name: dp.name,
              center: featureCenterWgs(df),
              feature: df,
              origin: 'district',
            });
          }
        } else {
          // 无下级数据的市 / 省直辖县级市：合成与市同 code/name 的县，用该市自身边界
          const own = pickOwnFeature(result.own, ccode);
          addCounty(city, pcode, {
            code: ccode,
            name: cname,
            center: ccenter,
            feature: own ?? cf,
            origin: own ? 'city-self' : 'parent-fallback',
          });
          syntheticCounties += 1;
          if (!own) warnings.push(`市级 ${ccode} ${cname} 没有自身边界，退回省级 _full 中的该市几何`);
          if (result.degraded) {
            warnings.push(`市级 _full 获取失败，已降级为与市同 code/name 的合成县：${ccode} ${cname}`);
          }
        }

        if (city.counties.length === 0) {
          warnings.push(`市级 ${ccode} ${cname} 下没有可用县级节点，已跳过`);
          continue;
        }
        usedCityCodes.add(ccode);
        province.cities.push(city);
      }
    } else if (plan.mode === 'direct-districts') {
      // 直辖市 / 特别行政区：没有地级市，合成与省同 code/name 的市
      const city = { code: pcode, name: pname, center: pcenter, counties: [] };
      for (const df of plan.children) {
        const dp = df.properties;
        const dc = georef(df, pname);
        addCounty(city, pcode, {
          code: String(dp.adcode),
          name: dp.name,
          center: dc,
          feature: df,
          origin: 'district',
        });
      }
      if (city.counties.length === 0) {
        warnings.push(`直辖市/特别行政区 ${pcode} ${pname} 下没有可用区县`);
      } else {
        usedCityCodes.add(pcode);
        province.cities.push(city);
        syntheticCities += 1;
      }
    } else {
      // 省级叶子（如台湾）：没有下级数据 → 合成同 code/name 的市与县，用省自身边界
      const own = pickOwnFeature(leafProvinceOwnByCode.get(pcode), pcode);
      const city = { code: pcode, name: pname, center: pcenter, counties: [] };
      addCounty(city, pcode, {
        code: pcode,
        name: pname,
        center: pcenter,
        feature: own ?? pf,
        origin: own ? 'province-self' : 'parent-fallback',
      });
      if (city.counties.length === 0) {
        warnings.push(`省级 ${pcode} ${pname} 没有可用边界`);
      } else {
        usedCityCodes.add(pcode);
        province.cities.push(city);
        syntheticCities += 1;
        syntheticCounties += 1;
      }
      if (!own) warnings.push(`省级 ${pcode} ${pname} 没有自身边界，退回全国 _full 中的该省几何`);
      if (Number(pp.childrenNum) > 0) {
        warnings.push(`省级 _full 获取失败，已降级为与省同 code/name 的合成市/县：${pcode} ${pname}`);
      }
    }
  }

  return {
    admin: { source: SOURCE_LABEL, provinces },
    records,
    georefs,
    rawProvinceCenters,
    warnings,
    syntheticCities,
    syntheticCounties,
  };
}

// ---------------------------------------------------------------------------
// 自检：结构、唯一性、非空、边界与树对齐、坐标范围、文件大小
// ---------------------------------------------------------------------------

function validateResult(built, chosen) {
  const { admin, records, georefs } = built;
  const geo = chosen.geojson;
  const warnings = [...built.warnings];
  const errors = [];

  const provinceCodes = new Set();
  const cityCodes = new Set();
  const countyByCode = new Map();

  const checkCenter = (center, label) => {
    if (!Array.isArray(center) || center.length !== 2 || !center.every(Number.isFinite)) {
      errors.push(`中心点无效: ${label} ${JSON.stringify(center)}`);
      return;
    }
    const [lng, lat] = center;
    if (lng < -180 || lng > 180 || lat < -90 || lat > 90) errors.push(`中心点超出经纬度范围: ${label}`);
  };

  if (admin.source !== SOURCE_LABEL) errors.push('admin.source 文案不符合约定');
  if (!Array.isArray(admin.provinces) || admin.provinces.length === 0) errors.push('省级列表为空');

  for (const province of admin.provinces) {
    if (!isSixDigit(province.code)) errors.push(`省级 code 非 6 位字符串: ${JSON.stringify(province.code)}`);
    if (typeof province.name !== 'string' || province.name.length === 0) errors.push(`省级名称为空: ${province.code}`);
    if (provinceCodes.has(province.code)) errors.push(`省级 code 重复: ${province.code}`);
    provinceCodes.add(province.code);
    checkCenter(province.center, `省 ${province.code}`);
    if (!Array.isArray(province.cities) || province.cities.length === 0) {
      errors.push(`省没有市级节点: ${province.code} ${province.name}`);
      continue;
    }
    for (const city of province.cities) {
      if (!isSixDigit(city.code)) errors.push(`市级 code 非 6 位字符串: ${JSON.stringify(city.code)}`);
      if (typeof city.name !== 'string' || city.name.length === 0) errors.push(`市级名称为空: ${city.code}`);
      if (cityCodes.has(city.code)) errors.push(`市级 code 重复: ${city.code}`);
      cityCodes.add(city.code);
      checkCenter(city.center, `市 ${city.code}`);
      if (!Array.isArray(city.counties) || city.counties.length === 0) {
        errors.push(`市没有县级节点: ${city.code} ${city.name}`);
        continue;
      }
      for (const county of city.counties) {
        if (!isSixDigit(county.code)) errors.push(`县级 code 非 6 位字符串: ${JSON.stringify(county.code)}`);
        if (typeof county.name !== 'string' || county.name.length === 0) errors.push(`县级名称为空: ${county.code}`);
        if (countyByCode.has(county.code)) errors.push(`县级 code 重复: ${county.code}`);
        countyByCode.set(county.code, { county, city, province });
        checkCenter(county.center, `县 ${county.code}`);
      }
    }
  }

  if (records.length !== countyByCode.size) {
    errors.push(`records (${records.length}) 与树中县级数 (${countyByCode.size}) 不一致`);
  }

  const expectedKeyNames = ['adcode', 'city_code', 'name', 'province_code'].join(',');
  const featureCodes = new Set();
  let pointCount = 0;
  let polygonCount = 0;
  let holeCount = 0;
  let minLng = Infinity;
  let minLat = Infinity;
  let maxLng = -Infinity;
  let maxLat = -Infinity;

  if (geo?.type !== 'FeatureCollection' || !Array.isArray(geo.features)) {
    errors.push('GeoJSON 不是 FeatureCollection');
  } else {
    for (const feature of geo.features) {
      const props = feature?.properties ?? {};
      if (Object.keys(props).sort().join(',') !== expectedKeyNames) {
        errors.push(`feature properties 字段不符约定: ${JSON.stringify(props)}`);
        continue;
      }
      const code = props.adcode;
      if (featureCodes.has(code)) errors.push(`feature adcode 重复: ${code}`);
      featureCodes.add(code);
      const tree = countyByCode.get(code);
      if (!tree) {
        errors.push(`feature adcode 不在树中: ${code}`);
        continue;
      }
      if (props.name !== tree.county.name) errors.push(`feature 名称与树不一致: ${code}`);
      if (props.city_code !== tree.city.code) errors.push(`feature city_code 与树不一致: ${code}`);
      if (props.province_code !== tree.province.code) errors.push(`feature province_code 与树不一致: ${code}`);

      const geometry = feature.geometry;
      if (!geometry || !['Polygon', 'MultiPolygon'].includes(geometry.type)) {
        errors.push(`feature geometry 类型无效: ${code}`);
        continue;
      }
      const polygons = geometry.type === 'Polygon' ? [geometry.coordinates] : geometry.coordinates;
      if (!Array.isArray(polygons) || polygons.length === 0) {
        errors.push(`feature geometry 为空: ${code}`);
        continue;
      }
      for (const polygon of polygons) {
        if (!Array.isArray(polygon) || polygon.length === 0) {
          errors.push(`feature polygon 为空: ${code}`);
          continue;
        }
        polygonCount += 1;
        for (let ringIndex = 0; ringIndex < polygon.length; ringIndex += 1) {
          const ring = polygon[ringIndex];
          if (ringIndex > 0) holeCount += 1;
          if (!Array.isArray(ring) || ring.length < 4) {
            errors.push(`feature ring 点数不足: ${code}`);
            continue;
          }
          const first = ring[0];
          const last = ring[ring.length - 1];
          if (!first || !last || first[0] !== last[0] || first[1] !== last[1]) {
            errors.push(`feature ring 未闭合: ${code}`);
          }
          for (const point of ring) {
            if (
              !Array.isArray(point) ||
              point.length !== 2 ||
              !Number.isFinite(point[0]) ||
              !Number.isFinite(point[1])
            ) {
              errors.push(`feature 坐标非法: ${code}`);
              continue;
            }
            const [lng, lat] = point;
            if (lng < -180 || lng > 180 || lat < -90 || lat > 90) {
              errors.push(`feature 坐标超出经纬度范围: ${code} ${JSON.stringify(point)}`);
            }
            if (lng < minLng) minLng = lng;
            if (lng > maxLng) maxLng = lng;
            if (lat < minLat) minLat = lat;
            if (lat > maxLat) maxLat = lat;
            pointCount += 1;
          }
          if (Math.abs(polygonArea(ring)) === 0) errors.push(`feature ring 面积为 0: ${code}`);
        }
        if (Math.abs(polygonArea(polygon[0])) === 0) errors.push(`feature 外环面积为 0: ${code}`);
      }
    }
  }

  const missing = [...countyByCode.keys()].filter((code) => !featureCodes.has(code));
  const extra = [...featureCodes].filter((code) => !countyByCode.has(code));
  const matchRate = countyByCode.size === 0 ? 0 : (countyByCode.size - missing.length) / countyByCode.size;
  if (extra.length > 0) errors.push(`存在树外 feature ${extra.length} 个`);
  if (matchRate < 0.95) errors.push(`县 feature 匹配率 ${(matchRate * 100).toFixed(2)}% 低于 95%`);
  if (chosen.bytes > HARD_SIZE_LIMIT_BYTES) errors.push(`china-counties.geojson 超过 8 MB: ${fmtMiB(chosen.bytes)}`);
  if (chosen.stats.droppedCounties > 0) errors.push(`简化后有 ${chosen.stats.droppedCounties} 个县丢失几何`);

  if (minLng < 70 || maxLng > 140 || minLat < 0 || maxLat > 56) {
    warnings.push(`县边界 bbox 超出中国范围: [${minLng}, ${minLat}, ${maxLng}, ${maxLat}]`);
  }

  const provinceCount = admin.provinces.length;
  const cityCount = cityCodes.size;
  const countyCount = countyByCode.size;

  return {
    errors,
    warnings,
    stats: {
      provinceCount,
      cityCount,
      countyCount,
      featureCount: geo?.features?.length ?? 0,
      matchRate,
      missing,
      extra,
      pointCount,
      polygonCount,
      holeCount,
      bbox: [minLng, minLat, maxLng, maxLat],
      bytes: chosen.bytes,
      tolerance: chosen.tolerance,
      droppedByArea: chosen.stats.droppedByArea,
      fallbackRings: chosen.stats.fallbackRings,
      tinyAdjusted: chosen.stats.tinyAdjusted,
      syntheticCities: built.syntheticCities,
      syntheticCounties: built.syntheticCounties,
      georefCount: georefs.length,
    },
  };
}

// ---------------------------------------------------------------------------
// gazetteer：只把 lat/lng 转成 WGS84，结构与其它字段原样保留
// ---------------------------------------------------------------------------

/** 用 DataV 省直接下级中心比对 gazetteer.prefectures，判断当前文件是 GCJ-02 还是已转 WGS84。 */
function detectGazetteerState(gazetteer, georefs) {
  if (!Array.isArray(gazetteer?.prefectures)) return 'unknown';
  const index = new Map(georefs.map((item) => [`${item.province}\u0000${item.name}`, item]));
  let matched = 0;
  let rawHits = 0;
  let wgsHits = 0;
  for (const entry of gazetteer.prefectures) {
    if (!Number.isFinite(entry.lng) || !Number.isFinite(entry.lat)) continue;
    const ref = index.get(`${entry.province}\u0000${entry.name}`);
    if (!ref) continue;
    matched += 1;
    if (Math.hypot(entry.lng - ref.raw[0], entry.lat - ref.raw[1]) < 0.003) rawHits += 1;
    else if (Math.hypot(entry.lng - ref.wgs[0], entry.lat - ref.wgs[1]) < 0.003) wgsHits += 1;
  }
  log(`[gazetteer] 坐标系判定：${matched} 个地级中心可对比，GCJ-02 命中 ${rawHits}，WGS84 命中 ${wgsHits}`);
  if (matched < 50) return 'unknown';
  return wgsHits > rawHits ? 'wgs84' : 'gcj';
}

async function convertGazetteer(georefs) {
  let originalText = null;
  let origin = '';
  try {
    originalText = await fs.readFile(GAZETTEER_CACHE_PATH, 'utf8');
    origin = '临时缓存里的 GCJ-02 原始副本';
  } catch {
    const currentText = await fs.readFile(GAZETTEER_PATH, 'utf8');
    const current = JSON.parse(currentText);
    const state = detectGazetteerState(current, georefs);
    if (state === 'wgs84') {
      log('[gazetteer] 临时缓存缺失，但当前 lat/lng 与 WGS84 中心吻合 → 视为已经转换，跳过');
      return { skipped: true, state };
    }
    originalText = currentText;
    await fs.writeFile(GAZETTEER_CACHE_PATH, originalText, 'utf8');
    origin =
      state === 'gcj'
        ? '当前 GCJ-02 文件（已把原始副本写入临时缓存）'
        : '当前文件（状态未知，按文档约定当作 GCJ-02，已写入临时缓存）';
    if (state === 'unknown') log('[gazetteer] 无法用 DataV 中心判定坐标系，按约定视为 GCJ-02');
  }

  const original = JSON.parse(originalText);
  if (!Array.isArray(original.prefectures) || !Array.isArray(original.counties)) {
    throw new Error('gazetteer.json 缺少 prefectures / counties 数组');
  }
  const converted = JSON.parse(originalText);

  let total = 0;
  let unchanged = 0;
  let outside = 0;
  let minShift = Infinity;
  let maxShift = 0;
  let shiftSum = 0;
  const examples = [];

  for (const group of ['prefectures', 'counties']) {
    for (const entry of converted[group]) {
      if (!Number.isFinite(entry.lng) || !Number.isFinite(entry.lat)) continue;
      const beforeLng = entry.lng;
      const beforeLat = entry.lat;
      if (outOfChina(beforeLng, beforeLat)) outside += 1;
      const [lng, lat] = gcj02ToWgs84(beforeLng, beforeLat);
      const shift = Math.hypot(lng - beforeLng, lat - beforeLat);
      if (lng === beforeLng && lat === beforeLat) unchanged += 1;
      if (shift < minShift) minShift = shift;
      if (shift > maxShift) maxShift = shift;
      shiftSum += shift;
      if (group === 'prefectures' && (entry.name === '银川市' || entry.name === '吉安市')) {
        examples.push({ name: entry.name, from: [beforeLng, beforeLat], to: [lng, lat] });
      }
      entry.lng = round(lng, CENTER_DECIMALS);
      entry.lat = round(lat, CENTER_DECIMALS);
      total += 1;
    }
  }

  // 只允许 lng/lat 改变：结构、字段顺序、其它字段都要原样
  for (const group of ['prefectures', 'counties']) {
    if (original[group].length !== converted[group].length) {
      throw new Error(`gazetteer.${group} 长度发生变化`);
    }
    for (let i = 0; i < original[group].length; i += 1) {
      const before = original[group][i];
      const after = converted[group][i];
      if (Object.keys(before).join(',') !== Object.keys(after).join(',')) {
        throw new Error(`gazetteer.${group}[${i}] 字段发生变化`);
      }
      for (const key of Object.keys(before)) {
        if (key !== 'lng' && key !== 'lat' && before[key] !== after[key]) {
          throw new Error(`gazetteer.${group}[${i}].${key} 被意外改动`);
        }
      }
    }
  }

  await fs.writeFile(GAZETTEER_PATH, JSON.stringify(converted), 'utf8');
  return {
    skipped: false,
    origin,
    total,
    unchanged,
    outside,
    minShift,
    maxShift,
    avgShift: total === 0 ? 0 : shiftSum / total,
    examples,
    prefectures: converted.prefectures.length,
    counties: converted.counties.length,
  };
}

// ---------------------------------------------------------------------------
// main
// ---------------------------------------------------------------------------

async function main() {
  if (HELP) {
    console.log(USAGE);
    return;
  }
  await fs.mkdir(CACHE_DIR, { recursive: true });
  await fs.mkdir(WEB_DATA_DIR, { recursive: true });
  const startedAt = Date.now();
  log('[build-geodata] 开始构建：DataV GeoAtlas（GCJ-02）→ WGS84');
  log(`  缓存目录: ${CACHE_DIR}`);

  const built = await buildAdminAndBoundaries();

  // 容差自动选择：从细到粗，直到文件进入体积预算。
  let chosen = null;
  for (const tolerance of TOLERANCES) {
    const layer = buildCountyLayer(built.records, tolerance);
    const text = `${JSON.stringify(layer.geojson)}\n`;
    const bytes = Buffer.byteLength(text, 'utf8');
    chosen = { tolerance, geojson: layer.geojson, stats: layer.stats, text, bytes };
    log(
      `  容差 ${tolerance}° → ${fmtMiB(bytes)}，${layer.stats.points} 点，${layer.stats.polygons} 多边形，丢弃碎岛 ${layer.stats.droppedByArea} 块`,
    );
    if (bytes <= SIZE_BUDGET_BYTES) break;
  }
  if (!chosen || chosen.bytes > HARD_SIZE_LIMIT_BYTES) {
    throw new Error(`县边界简化后为 ${fmtMiB(chosen?.bytes ?? 0)}，超过 8 MB 上限；请调大 TOLERANCES 或 TINY_ISLAND_AREA_DEG2`);
  }
  if (chosen.bytes > SIZE_BUDGET_BYTES) {
    log(`⚠ 已超过内部预算 ${fmtMiB(SIZE_BUDGET_BYTES)}，但仍小于 8 MB`);
  }

  const validation = validateResult(built, chosen);
  const stats = validation.stats;

  if (validation.errors.length > 0) {
    console.error('\n自检失败:');
    for (const error of validation.errors) console.error(`  - ${error}`);
    throw new Error(`地理数据自检失败（${validation.errors.length} 项）`);
  }

  // 写盘（先写临时目录同级的正常文件；直接覆盖，数据可由本脚本完整重建）
  await fs.writeFile(ADMIN_PATH, `${JSON.stringify(built.admin, null, 2)}\n`, 'utf8');
  await fs.writeFile(COUNTIES_PATH, chosen.text, 'utf8');

  // 回读校验落盘结果，确认不是“内存里对、盘上坏”
  const adminOnDisk = JSON.parse(await fs.readFile(ADMIN_PATH, 'utf8'));
  const countiesOnDisk = JSON.parse(await fs.readFile(COUNTIES_PATH, 'utf8'));
  if (adminOnDisk.provinces.length !== stats.provinceCount) throw new Error('china-admin.json 回读校验失败');
  if (countiesOnDisk.features.length !== stats.featureCount) throw new Error('china-counties.geojson 回读校验失败');

  const adminBytes = (await fs.stat(ADMIN_PATH)).size;
  const countiesBytes = (await fs.stat(COUNTIES_PATH)).size;

  log('');
  log('================ 地理数据构建结果 ================');
  log(`省 / 市 / 县: ${stats.provinceCount} / ${stats.cityCount} / ${stats.countyCount}`);
  log(`县 feature: ${stats.featureCount}；与树中县级 code 匹配率 ${(stats.matchRate * 100).toFixed(2)}%（missing ${stats.missing.length}，extra ${stats.extra.length}）`);
  log(`合成市: ${stats.syntheticCities}；合成县: ${stats.syntheticCounties}（与市/省同 code/name，使用自身边界）`);
  log(`县边界简化容差: ${chosen.tolerance}°；点数 ${stats.pointCount}；多边形 ${stats.polygonCount}（洞 ${stats.holeCount}）；丢弃碎岛 ${stats.droppedByArea} 块；回落原始环 ${stats.fallbackRings} 个；小县自适应收紧 ${stats.tinyAdjusted} 个`);
  log(`县边界 bbox: [${stats.bbox.map((v) => v.toFixed(3)).join(', ')}]`);
  log(`文件: ${rel(ADMIN_PATH)} ${(adminBytes / 1024).toFixed(1)} KiB；${rel(COUNTIES_PATH)} ${fmtMiB(countiesBytes)} (${countiesBytes} bytes)`);
  log(`DataV 中心参考点: ${stats.georefCount} 个`);

  // 抽样坐标（WGS84），并打印与 DataV 原值（GCJ-02）的差值
  const findCity = (code) => {
    for (const province of built.admin.provinces) {
      for (const city of province.cities) if (city.code === code) return city;
    }
    return null;
  };
  const samples = [
    { label: '北京市(省)', center: built.admin.provinces.find((p) => p.code === '110000')?.center, raw: built.rawProvinceCenters.get('110000')?.raw },
    { label: '银川市(市)', center: findCity('640100')?.center, raw: built.georefs.find((r) => r.name === '银川市')?.raw },
    { label: '吉安市(市)', center: findCity('360800')?.center, raw: built.georefs.find((r) => r.name === '吉安市')?.raw },
  ];
  log('');
  log('抽样中心点（DataV GCJ-02 → WGS84）:');
  for (const sample of samples) {
    if (!sample.center || !sample.raw) {
      log(`  ${sample.label}: 未找到`);
      continue;
    }
    const dLng = sample.center[0] - sample.raw[0];
    const dLat = sample.center[1] - sample.raw[1];
    log(
      `  ${sample.label}: [${sample.raw[0]}, ${sample.raw[1]}] → [${sample.center[0]}, ${sample.center[1]}]  Δ=(${dLng.toFixed(4)}, ${dLat.toFixed(4)})`,
    );
  }

  log('');
  if (!SKIP_GAZETTEER) {
    const gaz = await convertGazetteer(built.georefs);
    if (gaz.skipped) {
      log('gazetteer: 已跳过（当前已是 WGS84）');
    } else {
      log('gazetteer: 已转换 lat/lng → WGS84（其它字段与结构保持不变）');
      log(`  来源: ${gaz.origin}`);
      log(`  prefectures ${gaz.prefectures} + counties ${gaz.counties} = ${gaz.total} 个坐标；境外未转 ${gaz.outside} 个；位移为 0 的 ${gaz.unchanged} 个`);
      log(`  位移 min/avg/max: ${gaz.minShift.toFixed(4)} / ${gaz.avgShift.toFixed(4)} / ${gaz.maxShift.toFixed(4)}°`);
      for (const example of gaz.examples) {
        log(`  示例 ${example.name}: [${example.from[0]}, ${example.from[1]}] → [${round(example.to[0], 6)}, ${round(example.to[1], 6)}]`);
      }
    }
  } else {
    log('gazetteer: 已按 --skip-gazetteer 跳过');
  }

  if (validation.warnings.length > 0) {
    log('');
    log(`⚠ 警告 ${validation.warnings.length} 条:`);
    for (const warning of validation.warnings) log(`  - ${warning}`);
  }

  log('');
  log(`✅ 完成，用时 ${((Date.now() - startedAt) / 1000).toFixed(1)} s`);
}

main().catch((error) => {
  console.error('\n[build-geodata] 构建失败:', error?.stack ?? error);
  process.exitCode = 1;
});
