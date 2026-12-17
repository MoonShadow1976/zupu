// 底图配置：语言 × 底图。
//
// 坐标统一 WGS84。地图标注分「中文 / English」两套：
// - 中文默认用 OpenFreeMap 矢量底图（Liberty / Bright），模板里重写了 text-field：
//   name:zh-Hans → name:zh → name:zh-Hant → name:en → name:latin → 本地名；
//   中国及全球主要地名的中文标注都来自 OSM 的 name:zh 标签，无需 Key。
// - English 用同一套矢量瓦片的英文标注，另保留原有 Esri 栅格底图（街道/地形/卫星）。
// - 中文模式的卫星影像是 Esri World Imagery，但不叠英文参考标注（无标注底图）；
//   English 模式才叠 Esri 的英文地名层。
//
// 为什么不直接用天地图：天地图要申请 Key、以中国为主，没有现成的 3D 球体与自定义样式；
// 而 OSM 矢量数据本身带中文名（name:zh），足以覆盖全球。需要天地图时可在这里追加条目。
//
// 样式模块 basemap-styles.js 由 scripts/build-basemap-styles.mjs 生成，随二进制内嵌；
// 瓦片、字体与雪碧图在运行时从 OpenFreeMap 在线加载（https://openfreemap.org）。

import { BASEMAP_STYLES } from './basemap-styles.js';

export const LANGUAGES = [
  { id: 'zh', label: '中文' },
  { id: 'en', label: 'English' },
];
export const DEFAULT_LANGUAGE = 'zh';

const ESRI_IMAGERY = 'https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}';
const ESRI_IMAGERY_LABELS = 'https://server.arcgisonline.com/ArcGIS/rest/services/Reference/World_Boundaries_and_Places/MapServer/tile/{z}/{y}/{x}';
const ESRI_STREET = 'https://server.arcgisonline.com/ArcGIS/rest/services/World_Street_Map/MapServer/tile/{z}/{y}/{x}';
const ESRI_TOPO = 'https://server.arcgisonline.com/ArcGIS/rest/services/World_Topo_Map/MapServer/tile/{z}/{y}/{x}';
const ESRI_IMAGERY_ATTRIBUTION = 'Imagery © Esri, Maxar, Earthstar Geographics';
const ESRI_BASE_ATTRIBUTION = 'Esri, HERE, Garmin, © OpenStreetMap contributors';

// 每个底图必须标注语言；选择底图时会按当前语言过滤。
// palette 只决定县域压暗/高亮配色（定义在 map.js 的 COUNTY_PALETTES）。
export const BASEMAPS = [
  {
    id: 'liberty-zh',
    lang: 'zh',
    label: '街道地图',
    kind: 'vector',
    palette: 'light',
  },
  {
    id: 'bright-zh',
    lang: 'zh',
    label: '明亮地图',
    kind: 'vector',
    palette: 'light',
  },
  {
    id: 'satellite-zh',
    lang: 'zh',
    label: '卫星影像',
    kind: 'raster',
    palette: 'satellite',
    tiles: [ESRI_IMAGERY],
    maxzoom: 19,
    attribution: ESRI_IMAGERY_ATTRIBUTION,
  },
  {
    id: 'liberty-en',
    lang: 'en',
    label: 'Street',
    kind: 'vector',
    palette: 'light',
  },
  {
    id: 'bright-en',
    lang: 'en',
    label: 'Bright',
    kind: 'vector',
    palette: 'light',
  },
  {
    id: 'street',
    lang: 'en',
    label: 'Esri Street',
    kind: 'raster',
    palette: 'street',
    tiles: [ESRI_STREET],
    maxzoom: 19,
    attribution: ESRI_BASE_ATTRIBUTION,
  },
  {
    id: 'topo',
    lang: 'en',
    label: 'Esri Topo',
    kind: 'raster',
    palette: 'topo',
    tiles: [ESRI_TOPO],
    maxzoom: 19,
    attribution: ESRI_BASE_ATTRIBUTION,
  },
  {
    id: 'satellite-en',
    lang: 'en',
    label: 'Satellite',
    kind: 'raster',
    palette: 'satellite',
    tiles: [ESRI_IMAGERY],
    labels: [ESRI_IMAGERY_LABELS],
    maxzoom: 19,
    attribution: ESRI_IMAGERY_ATTRIBUTION,
  },
];

export const DEFAULT_BASEMAP = 'liberty-zh';

export function basemapsFor(language = DEFAULT_LANGUAGE) {
  return BASEMAPS.filter((basemap) => basemap.lang === language);
}

export function defaultBasemapFor(language = DEFAULT_LANGUAGE) {
  return basemapsFor(language)[0] ?? BASEMAPS[0];
}

/** 按语言取底图；底图不属于该语言时回退回该语言的默认底图。 */
export function getBasemap(id, language = DEFAULT_LANGUAGE) {
  const matched = BASEMAPS.find((basemap) => basemap.id === id && basemap.lang === language);
  return matched ?? defaultBasemapFor(language);
}

/** 切换语言时保留底图“类型”：矢量街道↔矢量街道，卫星↔卫星，找不到就回默认。 */
export function equivalentBasemap(id, language = DEFAULT_LANGUAGE) {
  const current = BASEMAPS.find((basemap) => basemap.id === id);
  if (!current) return defaultBasemapFor(language);
  if (current.lang === language) return current;
  const family = id.replace(/-(zh|en)$/, '');
  const sameFamily = basemapsFor(language).find(
    (basemap) => basemap.id === `${family}-${language}`
      || (family === 'satellite' && basemap.palette === 'satellite'),
  );
  return sameFamily ?? defaultBasemapFor(language);
}

/**
 * 生成栅格底图 style。只用于 kind === 'raster' 的底图（卫星 / Esri）。
 * 矢量底图请用 styleFor()。
 */
export function rasterStyle(id, language = DEFAULT_LANGUAGE) {
  const basemap = getBasemap(id, language);
  const sources = {
    basemap: {
      type: 'raster',
      tiles: basemap.tiles,
      tileSize: 256,
      maxzoom: basemap.maxzoom ?? 19,
      attribution: basemap.attribution,
    },
  };
  const layers = [{ id: 'basemap', type: 'raster', source: 'basemap' }];
  if (basemap.labels) {
    sources.labels = {
      type: 'raster',
      tiles: basemap.labels,
      tileSize: 256,
      maxzoom: basemap.maxzoom ?? 19,
    };
    layers.push({ id: 'basemap-labels', type: 'raster', source: 'labels' });
  }
  return { version: 8, sources, layers };
}

/**
 * 取完整的 MapLibre style（同步）。矢量样式是预生成模块的深拷贝，
 * 避免地图实例或调用方改动共享对象；栅格样式按需生成。
 * 不包含 projection——由 map.js 在创建/切换时补上。
 */
export function styleFor(id, language = DEFAULT_LANGUAGE) {
  const basemap = getBasemap(id, language);
  if (basemap.kind === 'vector') {
    const source = BASEMAP_STYLES[basemap.id];
    if (source) {
      return typeof structuredClone === 'function' ? structuredClone(source) : JSON.parse(JSON.stringify(source));
    }
  }
  return rasterStyle(basemap.id, language);
}
