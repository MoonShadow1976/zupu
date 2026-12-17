// 生成可切换中英文标注的矢量底图样式（OpenFreeMap / OpenMapTiles）。
//
// 为什么要有这个脚本：
// - Esri 栅格底图的地名只有英文（World Street Map），无法切换标注语言；
// - OpenFreeMap 的矢量瓦片已带 name:zh / name:zh-Hans / name:en 等字段，但官方样式默认
//   显示“地方名 + 拉丁转写”，也不提供语言开关；
// - 这里一次性抓取 Liberty / Bright 样式，把所有地名图层的 text-field 改成按语言取字段，
//   并把结果生成本地 JS 模块随二进制内嵌。运行时不依赖第三方样式服务器，只拉瓦片。
//
// 用法：node scripts/build-basemap-styles.mjs
// 数据与样式：OpenFreeMap（https://openfreemap.org）、OpenMapTiles、OpenStreetMap。
// 瓦片 URL 仍在运行时联网获取；样式里的 source URL 指向 OpenFreeMap 的 versioned tiles。

import fs from 'node:fs';

const STYLE_SOURCE = {
  liberty: 'https://tiles.openfreemap.org/styles/liberty',
  bright: 'https://tiles.openfreemap.org/styles/bright',
};
const OUTPUT = 'crates/server/web/js/basemap-styles.js';

const ATTRIBUTION = [
  '<a href="https://openfreemap.org" target="_blank" rel="noopener">OpenFreeMap</a>',
  '<a href="https://www.openmaptiles.org/" target="_blank" rel="noopener">© OpenMapTiles</a>',
  '<a href="https://www.openstreetmap.org/copyright" target="_blank" rel="noopener">© OpenStreetMap contributors</a>',
].join(' · ');

/** 中文：简体优先，其次通用中文/繁体；缺中文时退到英文、拉丁转写、本地名。 */
const ZH_NAME = [
  'coalesce',
  ['get', 'name:zh-Hans'],
  ['get', 'name:zh'],
  ['get', 'name:zh-Hant'],
  ['get', 'name:en'],
  ['get', 'name:latin'],
  ['get', 'name:nonlatin'],
  ['get', 'name'],
];

/** 英文：英文名优先，再拉丁转写、非拉丁本地名。 */
const EN_NAME = [
  'coalesce',
  ['get', 'name:en'],
  ['get', 'name:latin'],
  ['get', 'name:nonlatin'],
  ['get', 'name'],
];

async function fetchJson(url) {
  const response = await fetch(url, {
    headers: {
      'User-Agent': 'zupu-build-basemap-styles/1.0 (+https://github.com/MoonShadow1976/zupu)',
      Accept: 'application/json',
      Referer: 'https://openfreemap.org/',
    },
  });
  if (!response.ok) throw new Error(`GET ${url} -> HTTP ${response.status}`);
  return response.json();
}

function usesPlaceName(textField) {
  if (!textField) return false;
  const serialized = JSON.stringify(textField);
  // 道路编号盾牌只取 ref，不改；其它含 name 的图层（城市/国家/道路/水系/POI）全部替换。
  return serialized.includes('name');
}

function localizeStyle(style, language) {
  const next = structuredClone(style);
  const expression = language === 'zh' ? ZH_NAME : EN_NAME;
  let replaced = 0;
  const skipped = [];
  for (const layer of next.layers ?? []) {
    if (layer.type !== 'symbol' || !layer.layout) continue;
    const field = layer.layout['text-field'];
    if (!field) continue;
    if (!usesPlaceName(field)) {
      if (layer.layout['text-field']) skipped.push(layer.id);
      continue;
    }
    layer.layout['text-field'] = expression;
    replaced += 1;
  }
  // 官方样式没有把 attribution 放进 source，这里补上；否则地图上看不到数据来源，也不符合 OSM 署名要求。
  for (const [id, source] of Object.entries(next.sources ?? {})) {
    if (id === 'ne2_shaded') {
      source.attribution = 'Natural Earth';
    } else {
      source.attribution = ATTRIBUTION;
    }
  }
  next.metadata = {
    ...(next.metadata ?? {}),
    'zupu:language': language,
    'zupu:source': 'OpenFreeMap / OpenMapTiles / OpenStreetMap',
  };
  return { style: next, replaced, skipped };
}

const styles = {};
let report = [];
for (const [styleName, url] of Object.entries(STYLE_SOURCE)) {
  const original = await fetchJson(url);
  if (original.version !== 8 || !Array.isArray(original.layers)) {
    throw new Error(`${styleName} 样式格式意外：version=${original.version}`);
  }
  for (const language of ['zh', 'en']) {
    const id = `${styleName}-${language}`;
    const { style, replaced, skipped } = localizeStyle(original, language);
    styles[id] = style;
    report.push({ id, layers: style.layers.length, replaced, skipped });
  }
}

const header = [
  '// 自动生成，请勿手改！重新生成：node scripts/build-basemap-styles.mjs',
  '// 样式来源：OpenFreeMap（Liberty / Bright）· OpenMapTiles · OpenStreetMap。',
  '// 与官方样式的差异：所有含 name 的 symbol 图层按语言重写 text-field；补全 source attribution。',
  '// 瓦片（矢量 PBF、字体、雪碧图、Natural Earth 底色）在运行时从 OpenFreeMap 在线获取。',
  '// 修改语言回退顺序请改 scripts/build-basemap-styles.mjs，并重新生成本文件。',
  '',
].join('\n');
const body = `export const BASEMAP_STYLES = Object.freeze(${JSON.stringify(styles)});\n`;
fs.writeFileSync(OUTPUT, `${header}${body}`, 'utf8');
console.log(JSON.stringify({ output: OUTPUT, bytes: Buffer.byteLength(header + body), report }, null, 2));
