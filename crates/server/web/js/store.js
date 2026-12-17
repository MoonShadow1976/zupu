// 前端唯一的共享状态。
//
// 刻意不引响应式框架：这个应用的数据量是"一个家族"，所有渲染都是毫秒级，
// 手工调用 render 比让框架去猜依赖更可控，也省掉一整套构建链。

/** 传统谱牒字段（世次、字辈、排行、字、号）的显示偏好。 */
const TRADITIONAL_KEY = 'zupu:show-traditional';

/** 读偏好。localStorage 在隐私模式/被禁用时会抛错，读不到就按默认关闭处理。 */
function readShowTraditional() {
  try {
    const raw = localStorage.getItem(TRADITIONAL_KEY);
    return raw === '1' || raw === 'true';
  } catch {
    return false;
  }
}

export const store = {
  /** 当前打开的谱。开页面时由 main.js 问服务端决定，不再假定 id=1。 */
  genealogyId: null,
  genealogy: null,
  persons: [],
  links: [],
  /** 配偶 / 伴侣关系。与 parent_child 平级，不再挂在某个人名下。 */
  partnerships: [],
  places: new Map(),
  /** 房 / 支派。空的谱没有房，所有人 branch 为 null。 */
  branches: [],
  /** personId -> 事件数组。按需加载，没看过的人不占内存。 */
  events: new Map(),
  selectedId: null,
  editing: null,
  view: 'tree',
  filter: '',
  /** 世系图只看某一房；null = 全谱。 */
  branchFilter: null,
  /** 传统字段是否显示：默认关闭，偏好保存在 localStorage。 */
  showTraditional: readShowTraditional(),
  ready: false,
};

let personIndex = new Map();
let childIndex = new Map();
let parentIndex = new Map();
let partnershipIndex = new Map();

/** 索引只在数据变化时重建一次，渲染路径上不再做线性查找。 */
export function rebuildIndex() {
  personIndex = new Map(store.persons.map((person) => [person.id, person]));
  childIndex = new Map();
  parentIndex = new Map();
  partnershipIndex = new Map();

  for (const link of store.links) {
    if (!childIndex.has(link.parent)) childIndex.set(link.parent, []);
    childIndex.get(link.parent).push(link.child);

    if (!parentIndex.has(link.child)) parentIndex.set(link.child, []);
    parentIndex.get(link.child).push(link);
  }

  for (const partnership of store.partnerships ?? []) {
    for (const personId of [partnership.person_a, partnership.person_b]) {
      if (!partnershipIndex.has(personId)) partnershipIndex.set(personId, []);
      partnershipIndex.get(personId).push(partnership);
    }
  }
}

/** 切换传统字段显示，并持久化偏好。读写失败不影响本次会话内的显示。 */
export function setShowTraditional(value) {
  store.showTraditional = Boolean(value);
  try {
    localStorage.setItem(TRADITIONAL_KEY, store.showTraditional ? '1' : '0');
  } catch {
    // 存不下就只在本次会话生效；显示偏好不值得打断用户。
  }
  return store.showTraditional;
}

export const personById = (id) => personIndex.get(id) ?? null;

/** 某人的子女（去重：父母两条边都指向同一个孩子时只算一次）。 */
export const childrenOf = (id) => [...new Set(childIndex.get(id) ?? [])];

/** 某人的子女边（带 role / kind，解除子女关系时要用到）。 */
export const childLinksOf = (id) => store.links.filter((link) => link.parent === id);

/** 某人的父母边（可能同时有生父和嗣父）。 */
export const parentsOf = (id) => parentIndex.get(id) ?? [];

/** 某人参与的伴侣关系（可能有多段）。 */
export const partnershipsOf = (id) => partnershipIndex.get(id) ?? [];

/** 一段伴侣关系里，给定其中一人，返回另一人的 id。 */
export function spouseIdOf(partnership, personId) {
  if (!partnership) return null;
  if (partnership.person_a === personId) return partnership.person_b;
  if (partnership.person_b === personId) return partnership.person_a;
  return null;
}

/**
 * 画树时用的"主父"：优先父系亲生，其次父系其它，最后才是母系。
 *
 * 现代家族树不再依赖它（双亲都会画出来）；保留只是为了兼容旧调用方。
 */
export function primaryParentOf(id) {
  const links = parentsOf(id);
  const rank = (link) =>
    (link.role === 'father' ? 0 : 2) + (link.kind === 'biological' ? 0 : 1);
  return [...links].sort((a, b) => rank(a) - rank(b))[0]?.parent ?? null;
}

export function branchName(branchId) {
  if (!branchId) return '';
  return store.branches.find((branch) => branch.id === branchId)?.name ?? '';
}

export function placeLabel(placeId) {
  const place = store.places.get(placeId);
  return place?.historical_name || place?.modern_name || '';
}

export function placeTitle(placeId) {
  const place = store.places.get(placeId);
  if (!place) return '';
  const parts = [place.historical_name];
  if (place.modern_name && place.modern_name !== place.historical_name) {
    parts.push(`今 ${place.modern_name}`);
  }
  if (place.lat !== undefined && place.lng !== undefined) {
    parts.push(`${Number(place.lat).toFixed(4)}, ${Number(place.lng).toFixed(4)}`);
  }
  return parts.join(' · ');
}

const MONTHS = ['一', '二', '三', '四', '五', '六', '七', '八', '九', '十', '十一', '十二'];

/** 日期的人话表示：原文优先，其次按已知精度拼公历。 */
export function displayDate(date) {
  if (!date) return '';
  if (date.original) return date.original;
  const prefix = date.approximate ? '约' : '';
  const month = date.month ? `${MONTHS[date.month - 1]}月` : '';
  const day = date.day ? `${date.day}日` : '';
  return `${prefix}${date.year}年${month}${day}`;
}

export const sexLabel = (sex) => ({ male: '男', female: '女' })[sex] ?? '未记';

/** 生卒年摘要：`1901–1980`、`1901–`、`–1980`，两者皆无时为空串。 */
export function lifeSpan(person) {
  const birth = person?.birth?.year;
  const death = person?.death?.year;
  if (birth && death) return `${birth}–${death}`;
  if (birth) return `${birth}–`;
  if (death) return `–${death}`;
  return '';
}

/** 审核状态。未审核的记录**可见**，只是标出来——藏起来会让人以为没存上。 */
export const isPending = (review) => review === 'pending';

/** 坐标精度的人话。地图上看到的点到底有多准，得说清楚。 */
export const precisionLabel = (precision) =>
  ({ province: '省级质心', prefecture: '地级市', county: '县级', site: '具体地点' })[precision] ?? '';

export const reviewLabel = (review) => (review === 'pending' ? '未审核' : '已核可');

export const roleLabel = (role) => (role === 'father' ? '父' : '母');

/** 完整角色名，用在详情与对话框里（"父亲 / 母亲"）。 */
export const roleFullLabel = (role) => (role === 'father' ? '父亲' : '母亲');

export const kindLabel = (kind) =>
  ({ biological: '亲生', adopted: '过继', step: '继', foster: '抚养' })[kind] ?? kind;

export const RELATION_KINDS = ['biological', 'adopted', 'step', 'foster'];

export const partnershipKindLabel = (kind) =>
  ({ married: '婚姻', partnered: '伴侣', divorced: '离异', separated: '分居', unknown: '未记' })[kind] ??
  kind ??
  '';

export const PARTNERSHIP_KINDS = ['married', 'partnered', 'divorced', 'separated', 'unknown'];

export const eventKindLabel = (kind) =>
  ({
    birth: '出生',
    death: '去世',
    marriage: '婚嫁',
    migration: '迁徙',
    appointment: '任职',
    honor: '功名',
    burial: '葬',
    other: '其他',
  })[kind] ?? kind;

export const EVENT_KINDS = [
  'birth',
  'death',
  'marriage',
  'migration',
  'appointment',
  'honor',
  'burial',
  'other',
];
