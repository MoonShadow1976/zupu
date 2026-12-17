// 现代家族树。
//
// 与旧世系图最大的不同：
// 1. 每个人（包括母亲与配偶）都是独立、完整的节点，不再出现「配 王氏」这种附庸文字；
// 2. 夫妻/伴侣是并排的两个节点，用一条横向伴侣线相连；子女从父母（或单亲）的中点连出；
// 3. 一个孩子同时挂在父亲与母亲之下（两条亲子边都参与布局），双系祖辈都会画出来；
// 4. 支持一位成员多段伴侣关系：通过伴侣关系连通的人合成一个「单元」，同代横排；
// 5. 按代际分层，同代按父母位置（重心）+ 出生年/id 排序，并做少量扫描减少连线交叉。
//
// 结构上刻意分成两层：
// - computeLayout()：纯函数，只接收数据、返回节点与连线几何，不读 DOM、不读 store，方便单测；
// - renderTree()：只负责把布局结果画成 SVG，并处理平移/缩放/选中/键盘操作。
//
// 数据来源（store.js 契约）：
//   store.persons / store.links / store.partnerships / store.branches /
//   store.branchFilter / store.showTraditional / store.selectedId
// 这里只 import store 本身，不依赖额外导出函数，避免和并行改造的 store 互相牵制。

import { h, svg, clear } from './dom.js';
import { store } from './store.js';

// ── 尺寸与缩放常量 ──────────────────────────────────────────────

const METRICS = Object.freeze({
  nodeW: 176,
  nodeH: 64,
  spouseGap: 46, // 夫妻两张卡片之间的间距（伴侣线的长度）
  unitGap: 56, // 同一代里两个单元之间的最小间距
  rowHeight: 168, // 行高：节点高 64 + 上下代之间的连线空间 104
  padX: 40,
  padY: 44,
  busOffset: 42, // 子女母线落在父母卡片底边下方多远
  partnerArc: 20, // 非相邻伴侣（多配偶）的基础弧线高度
  cornerRadius: 7, // 子女连线的圆角半径
  nodeRadius: 10,
  fitPadding: 24,
  fitMaxScale: 1.4,
  minScale: 0.08,
  maxScale: 2.4,
});

/** 导出给测试/其它模块引用（只读）。 */
export const TREE_METRICS = METRICS;

/** 房色。同一房在整张图里颜色一致；无房成员用浅灰条。 */
const BRANCH_COLORS = [
  '#3d6f9e',
  '#b26a1b',
  '#7a5ea8',
  '#3f7f8a',
  '#b35f78',
  '#5b7f3a',
  '#8a6d1a',
  '#6d5b8a',
];

const PARTNER_KIND_LABELS = {
  married: '婚姻',
  partnered: '伴侣',
  divorced: '离异',
  separated: '分居',
  unknown: '未记',
};

// ── 小工具（纯函数） ────────────────────────────────────────────

const compareIds = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

/** 数字 id 按数值比，其它按字符串兜底；用于排序父母集合、稳定输出。 */
const compareIdValues = (a, b) => {
  const na = Number(a);
  const nb = Number(b);
  if (Number.isFinite(na) && Number.isFinite(nb) && na !== nb) return na - nb;
  return compareIds(a, b);
};

const isPendingReview = (review) => review === 'pending';

/** 从 PartialDate 里取年份；兼容数字/字符串/对象，异常值返回 null。 */
function yearOf(date) {
  if (date === null || date === undefined) return null;
  if (typeof date === 'number') return Number.isFinite(date) && date > 0 ? Math.trunc(date) : null;
  if (typeof date === 'string') {
    const matched = date.match(/\d{4}/);
    return matched ? Number(matched[0]) : null;
  }
  if (typeof date === 'object') {
    const year = Number(date.year);
    return Number.isFinite(year) && year > 0 ? Math.trunc(year) : null;
  }
  return null;
}

function generationOf(person) {
  const generation = Number(person?.generation);
  return Number.isFinite(generation) && generation > 0 ? Math.trunc(generation) : null;
}

/**
 * 生卒年显示：1925–1998 / 1925– / –1998。
 * 只显示年份，不展示具体月日与原文——树节点是速览，详情里才看完整日期。
 */
export function lifeSpan(person) {
  const birth = yearOf(person?.birth);
  const death = yearOf(person?.death);
  if (birth !== null && death !== null) return `${birth}–${death}`;
  if (birth !== null) return `${birth}–`;
  if (death !== null) return `–${death}`;
  return '';
}

/**
 * 节点第二行文字：生卒年；只有打开「传统字段」时才加「第 X 世」。
 * 字号、字辈不进入树节点（见 docs/redesign.md）。
 */
export function nodeMeta(person, showTraditional = false) {
  const parts = [];
  const generation = generationOf(person);
  if (showTraditional && generation !== null) parts.push(`第${generation}世`);
  const years = lifeSpan(person);
  if (years) parts.push(years);
  return parts.join(' · ');
}

function normalizeSex(sex) {
  return sex === 'male' || sex === 'female' ? sex : 'unknown';
}

function firstCharOf(name) {
  const chars = Array.from(String(name ?? '').trim());
  return chars[0] ?? '未';
}

function branchOf(branch, branches) {
  if (branch === null || branch === undefined || branch === '') return null;
  const list = Array.isArray(branches) ? branches : [];
  return list.find((item) => item && String(item.id) === String(branch)) ?? null;
}

function branchColorOf(branch, branches) {
  if (branch === null || branch === undefined || branch === '') return null;
  const list = Array.isArray(branches) ? branches : [];
  const index = list.findIndex((item) => item && String(item.id) === String(branch));
  if (index >= 0) return BRANCH_COLORS[index % BRANCH_COLORS.length];
  // 数据里有房 id 但房列表没加载到：给个中性色，不丢房色信息。
  return '#9aa09b';
}

function branchNameOf(branch, branches) {
  return branchOf(branch, branches)?.name ?? '';
}

/** 并查集：用于把通过伴侣关系连通的人合并成单元。 */
class UnionFind {
  constructor(size) {
    this.parent = Array.from({ length: size }, (_, index) => index);
    this.rank = new Array(size).fill(0);
  }

  find(value) {
    let root = value;
    while (this.parent[root] !== root) root = this.parent[root];
    let current = value;
    while (this.parent[current] !== root) {
      const next = this.parent[current];
      this.parent[current] = root;
      current = next;
    }
    return root;
  }

  union(a, b) {
    const rootA = this.find(a);
    const rootB = this.find(b);
    if (rootA === rootB) return;
    if (this.rank[rootA] < this.rank[rootB]) {
      this.parent[rootA] = rootB;
    } else if (this.rank[rootA] > this.rank[rootB]) {
      this.parent[rootB] = rootA;
    } else {
      this.parent[rootB] = rootA;
      this.rank[rootA] += 1;
    }
  }
}

// ── 单元内成员排序 ──────────────────────────────────────────────

/**
 * 单元内成员要横排在一起，并尽量让有伴侣关系的人相邻：
 * - 两人：按出生年、id；
 * - 链/环（最长链，每人至多两段伴侣关系）：沿伴侣关系走，所有伴侣都相邻；
 * - 多配偶（星形）：伴侣最多的人放中间，其余人按出生年交替分列两侧。
 */
function orderUnitMembers(members, adj, personMap) {
  const compare = (a, b) => {
    const yearA = yearOf(personMap.get(a)?.birth) ?? 9999;
    const yearB = yearOf(personMap.get(b)?.birth) ?? 9999;
    return yearA - yearB || compareIds(a, b);
  };
  const sorted = [...members].sort(compare);
  if (sorted.length <= 2) return sorted;

  const degree = (id) => adj.get(id)?.size ?? 0;
  const maxDegree = Math.max(...sorted.map(degree));

  if (maxDegree <= 2) {
    // 链或环：从端点（环则从出生最早的人）出发走一遍，保证每段伴侣都相邻。
    const endpoints = sorted.filter((id) => degree(id) <= 1);
    const start = endpoints[0] ?? sorted[0];
    const ordered = [];
    const visited = new Set();
    let current = start;
    while (current !== undefined && current !== null && !visited.has(current)) {
      visited.add(current);
      ordered.push(current);
      const next = [...(adj.get(current) ?? [])].filter((id) => !visited.has(id)).sort(compare);
      current = next[0] ?? null;
    }
    // 连通单元理论上会被一次走完；异常数据下补上漏掉的人，避免丢节点。
    for (const id of sorted) if (!visited.has(id)) ordered.push(id);
    return ordered;
  }

  // 多配偶：伴侣最多的人放中间，其余人按出生年交替分列两侧。
  const hub = [...sorted].sort((a, b) => degree(b) - degree(a) || compare(a, b))[0];
  const others = sorted.filter((id) => id !== hub);
  const left = [];
  const right = [];
  others.forEach((id, index) => (index % 2 === 0 ? left : right).push(id));
  left.reverse();
  return [...left, hub, ...right];
}

// ── 行内坐标：带约束的 1D 排布 ──────────────────────────────────

function medianOfSorted(values) {
  const length = values.length;
  if (length === 0) return 0;
  const middle = Math.floor(length / 2);
  return length % 2 === 1 ? values[middle] : (values[middle - 1] + values[middle]) / 2;
}

function mergeSorted(a, b) {
  const merged = new Array(a.length + b.length);
  let i = 0;
  let j = 0;
  let k = 0;
  while (i < a.length && j < b.length) {
    if (a[i] <= b[j]) merged[k++] = a[i++];
    else merged[k++] = b[j++];
  }
  while (i < a.length) merged[k++] = a[i++];
  while (j < b.length) merged[k++] = b[j++];
  return merged;
}

/**
 * 一行内的横向排布：给定从左到右的顺序与每个单元的理想中心，
 * 求「不重叠且总位移最小（L1）」的 x 坐标。
 *
 * 设 offset_i 为第 i 个单元之前所有单元宽度 + 间距之和，x_i = y_i + offset_i，
 * 不重叠约束就变成 y_0 <= y_1 <= ...；目标函数是 sum |y_i - target_i|。
 * 这是 L1 等距回归，用 PAVA（相邻违序块合并、块值取中位数）求解，
 * 结果既保持顺序、又让子女尽量落在父母正下方。
 */
function solveRow(unitsInOrder, desiredCenter, gap) {
  const count = unitsInOrder.length;
  const xByUnit = new Map();
  if (count === 0) return xByUnit;

  const offsets = new Array(count);
  const targets = new Array(count);
  let offset = 0;
  for (let index = 0; index < count; index++) {
    const unit = unitsInOrder[index];
    offsets[index] = offset;
    targets[index] = desiredCenter.get(unit.index) - offset - unit.width / 2;
    offset += unit.width + gap;
  }

  const blocks = [];
  for (let index = 0; index < count; index++) {
    blocks.push({ start: index, end: index, values: [targets[index]], median: targets[index] });
    while (blocks.length >= 2) {
      const last = blocks[blocks.length - 1];
      const previous = blocks[blocks.length - 2];
      if (previous.median <= last.median) break;
      previous.end = last.end;
      previous.values = mergeSorted(previous.values, last.values);
      previous.median = medianOfSorted(previous.values);
      blocks.pop();
    }
  }

  for (const block of blocks) {
    for (let index = block.start; index <= block.end; index++) {
      xByUnit.set(unitsInOrder[index].index, block.median + offsets[index]);
    }
  }
  return xByUnit;
}

// ── 纯布局函数 ──────────────────────────────────────────────────

/**
 * 计算家族树布局。
 *
 * @param {object} input
 * @param {Array} input.persons 人物数组
 * @param {Array} input.links ParentChild 边数组
 * @param {Array} input.partnerships Partnership 数组
 * @param {Array} [input.branches] 房列表（只用于房色/房名）
 * @param {*} [input.branchFilter] 房筛选；null/undefined 表示全谱
 * @param {boolean} [input.showTraditional] 是否在节点上显示世次
 * @param {*} [input.selectedId] 当前选中人物 id
 * @returns {object} { empty, nodes, units, partnerLinks, childLinks, width, height, ... }
 */
export function computeLayout({
  persons = [],
  links = [],
  partnerships = [],
  branches = [],
  branchFilter = null,
  showTraditional = false,
  selectedId = null,
} = {}) {
  const M = METRICS;

  // 1. 人物索引（按 id 去重，忽略脏数据）
  const personMap = new Map();
  for (const person of persons ?? []) {
    if (!person || person.id === null || person.id === undefined) continue;
    if (!personMap.has(person.id)) personMap.set(person.id, person);
  }
  const allIds = [...personMap.keys()];

  const filterActive = branchFilter !== null && branchFilter !== undefined && branchFilter !== '';
  const filterKey = filterActive ? String(branchFilter) : null;
  const selectedKey = selectedId === null || selectedId === undefined ? null : String(selectedId);

  // 2. 可见集合：全谱 = 全部；按房筛选 = 本房成员 ∪ 本房成员的配偶（只取直接配偶，
  //    不做传递闭包，否则一个配偶的其它配偶会把整张图都拉进来）。
  let branchName = '';
  const visible = new Set();
  if (!filterActive) {
    for (const id of allIds) visible.add(id);
  } else {
    branchName = branchOf(filterKey, branches)?.name ?? '';
    for (const person of personMap.values()) {
      if (person.branch !== null && person.branch !== undefined && String(person.branch) === filterKey) {
        visible.add(person.id);
      }
    }
    const spouseIds = new Set();
    for (const partnership of partnerships ?? []) {
      if (!partnership) continue;
      const a = partnership.person_a;
      const b = partnership.person_b;
      if (a === null || a === undefined || b === null || b === undefined || a === b) continue;
      if (visible.has(a) && personMap.has(b)) spouseIds.add(b);
      if (visible.has(b) && personMap.has(a)) spouseIds.add(a);
    }
    for (const id of spouseIds) visible.add(id);
  }

  const emptyResult = (extra = {}) => ({
    empty: true,
    emptyReason: extra.emptyReason ?? 'no-persons',
    branchName,
    nodes: [],
    units: [],
    partnerLinks: [],
    childLinks: [],
    rows: 0,
    width: 0,
    height: 0,
    rowUnitIds: [],
    crossings: 0,
    metrics: M,
  });

  if (visible.size === 0) {
    return emptyResult({ emptyReason: allIds.length === 0 ? 'no-persons' : 'filter-empty' });
  }

  const visiblePersons = allIds.filter((id) => visible.has(id)).map((id) => personMap.get(id));
  const visibleIndex = new Map(visiblePersons.map((person, index) => [person.id, index]));

  // 3. 过滤边：两端都可见才参与布局；同一对 parent→child 只保留一条。
  const visibleLinks = [];
  const seenLinks = new Set();
  for (const link of links ?? []) {
    if (!link) continue;
    const parent = link.parent;
    const child = link.child;
    if (parent === null || parent === undefined || child === null || child === undefined) continue;
    if (parent === child) continue; // 自环脏数据直接跳过
    if (!visible.has(parent) || !visible.has(child)) continue;
    const key = `${parent}>${child}`;
    if (seenLinks.has(key)) continue;
    seenLinks.add(key);
    visibleLinks.push({ parent, child, role: link.role ?? null, kind: link.kind ?? null });
  }

  const visiblePartnerships = [];
  const seenPairs = new Set();
  for (const partnership of partnerships ?? []) {
    if (!partnership) continue;
    let a = partnership.person_a;
    let b = partnership.person_b;
    if (a === null || a === undefined || b === null || b === undefined || a === b) continue;
    if (!visible.has(a) || !visible.has(b)) continue;
    if (compareIdValues(a, b) > 0) [a, b] = [b, a];
    const key = `${a}|${b}`;
    if (seenPairs.has(key)) continue;
    seenPairs.add(key);
    visiblePartnerships.push({ id: partnership.id ?? key, a, b, kind: partnership.kind ?? 'unknown' });
  }

  // 4. 单元：通过伴侣关系连通的人合并在一起；单元内成员同代、横排。
  const unitFind = new UnionFind(visiblePersons.length);
  for (const partnership of visiblePartnerships) {
    const indexA = visibleIndex.get(partnership.a);
    const indexB = visibleIndex.get(partnership.b);
    if (indexA === undefined || indexB === undefined) continue;
    unitFind.union(indexA, indexB);
  }

  const componentMembers = new Map();
  for (let index = 0; index < visiblePersons.length; index++) {
    const root = unitFind.find(index);
    if (!componentMembers.has(root)) componentMembers.set(root, []);
    componentMembers.get(root).push(visiblePersons[index].id);
  }

  const rawUnits = [];
  for (const members of componentMembers.values()) {
    const sorted = [...members].sort(compareIdValues);
    const anchorYear = Math.min(...sorted.map((id) => yearOf(personMap.get(id)?.birth) ?? 9999));
    rawUnits.push({ members: sorted, anchorYear, anchorId: sorted[0] });
  }
  rawUnits.sort((a, b) => a.anchorYear - b.anchorYear || compareIdValues(a.anchorId, b.anchorId));

  const units = rawUnits.map((raw, index) => {
    const unit = {
      index,
      id: raw.anchorId,
      anchorYear: raw.anchorYear,
      anchorId: raw.anchorId,
      members: raw.members,
      row: 0,
      x: 0,
      y: 0,
      width: 0,
      partners: [],
      slotOf: new Map(),
    };
    const memberSet = new Set(raw.members);
    const adj = new Map(raw.members.map((id) => [id, new Set()]));
    for (const partnership of visiblePartnerships) {
      if (!memberSet.has(partnership.a) || !memberSet.has(partnership.b)) continue;
      adj.get(partnership.a).add(partnership.b);
      adj.get(partnership.b).add(partnership.a);
      unit.partners.push(partnership);
    }
    unit.members = orderUnitMembers(raw.members, adj, personMap);
    unit.slotOf = new Map(unit.members.map((id, slot) => [id, slot]));
    unit.width = unit.members.length * M.nodeW + (unit.members.length - 1) * M.spouseGap;
    return unit;
  });

  const unitOf = new Map();
  for (const unit of units) for (const id of unit.members) unitOf.set(id, unit.index);

  // 5. 单元图：亲子关系变成单元之间的有向边（父代单元 → 子代单元）。
  const successors = units.map(() => new Set());
  const predecessors = units.map(() => new Set());
  for (const link of visibleLinks) {
    const parentUnit = unitOf.get(link.parent);
    const childUnit = unitOf.get(link.child);
    if (parentUnit === undefined || childUnit === undefined || parentUnit === childUnit) continue;
    // 同一单元内出现亲子关系（异常数据，例如伴侣同时也是父子）时无法上下分层，
    // 不参与行号推导，后面也不会为它画亲子线；伴侣关系仍按单元内处理。
    successors[parentUnit].add(childUnit);
    predecessors[childUnit].add(parentUnit);
  }
  const compareUnits = (a, b) =>
    units[a].anchorYear - units[b].anchorYear || compareIdValues(units[a].anchorId, units[b].anchorId);

  // 6. Kahn 拓扑排序；遇到环就按稳定顺序强行断开（忽略未处理节点指向它的边），
  //    保证任何异常数据都不会死循环，同时父代行号始终小于子代。
  const indegree = units.map((_, index) => predecessors[index].size);
  const remaining = new Set(units.map((_, index) => index));
  const ready = units.filter((unit) => indegree[unit.index] === 0).map((unit) => unit.index);
  ready.sort(compareUnits);
  const topoOrder = [];
  const keptSuccessors = units.map(() => []);
  const keptPredecessors = units.map(() => []);

  while (remaining.size > 0) {
    let current;
    if (ready.length > 0) {
      current = ready.shift();
    } else {
      // 环：挑一个剩余单元作为破环点；指向它的未处理边会在之后被丢弃。
      current = [...remaining].sort(compareUnits)[0];
    }
    if (!remaining.has(current)) continue;
    remaining.delete(current);
    topoOrder.push(current);
    for (const next of successors[current]) {
      if (!remaining.has(next)) continue;
      keptSuccessors[current].push(next);
      keptPredecessors[next].push(current);
      indegree[next] -= 1;
      if (indegree[next] === 0) ready.push(next);
    }
    ready.sort(compareUnits);
  }

  // 7. 行号：有亲子边的单元按「父代行 + 1」自顶向下推导（父 < 子始终成立）；
  //    没有上游的根单元（含独立人物）参考 generation 对齐代际——同一连通分量里
  //    没录世次的根，借用该分量其它根的最早世次，避免无谓的跨行连线。
  //    非根单元不采信 generation，否则世次录错时会把子女压到父母上面。
  const rowFind = new UnionFind(units.length);
  for (const unitIndex of topoOrder) {
    for (const next of keptSuccessors[unitIndex]) rowFind.union(unitIndex, next);
  }

  const unitGenerationRef = (unitIndex) => {
    const generations = units[unitIndex].members
      .map((id) => generationOf(personMap.get(id)))
      .filter((value) => value !== null);
    // 一个单元里取最大世次：传统谱里配偶的世次常常没录或录得偏低。
    return generations.length > 0 ? Math.max(...generations) - 1 : null;
  };

  const rootsByComponent = new Map();
  for (const unit of units) {
    if (keptPredecessors[unit.index].length > 0) continue;
    const root = rowFind.find(unit.index);
    if (!rootsByComponent.has(root)) rootsByComponent.set(root, []);
    rootsByComponent.get(root).push(unit.index);
  }

  const rootRow = new Map();
  for (const rootIndexes of rootsByComponent.values()) {
    const ownRows = new Map();
    for (const unitIndex of rootIndexes) {
      ownRows.set(unitIndex, unitGenerationRef(unitIndex));
    }
    const known = [...ownRows.values()].filter((value) => value !== null);
    const fallback = known.length > 0 ? Math.min(...known) : 0;
    for (const [unitIndex, ownRow] of ownRows) rootRow.set(unitIndex, ownRow ?? fallback);
  }

  const rawRows = new Array(units.length).fill(0);
  for (const unitIndex of topoOrder) {
    let row = rootRow.get(unitIndex) ?? 0;
    for (const previous of keptPredecessors[unitIndex]) {
      if (row < rawRows[previous] + 1) row = rawRows[previous] + 1;
    }
    rawRows[unitIndex] = row;
  }
  const minRow = Math.min(...rawRows);
  // 压掉完全没有节点的空行：世次录得离谱（例如根节点一个第 1 世、一个第 10 世）时
  // 不会拉出巨大的空白画布；有节点的行相对顺序保持不变。
  const usedRows = [...new Set(rawRows.map((row) => row - minRow))].sort((a, b) => a - b);
  const compactRow = new Map(usedRows.map((row, index) => [row, index]));
  for (const unit of units) unit.row = compactRow.get(rawRows[unit.index] - minRow);
  const rowCount = usedRows.length;

  // 8. 真正参与连线的亲子边：父代行号严格小于子代行号。
  //    环上被丢弃的反向边、同一单元内的异常亲子边都会在这里自然排除。
  const effectiveLinks = visibleLinks.filter((link) => {
    const parentUnit = unitOf.get(link.parent);
    const childUnit = unitOf.get(link.child);
    return (
      parentUnit !== undefined &&
      childUnit !== undefined &&
      units[parentUnit].row < units[childUnit].row
    );
  });

  // 每个单元有哪些「父母人物」/「子女人物」；用于按人物实际位置对齐，而不是按单元中心。
  // 这对多配偶很关键：同一位中心人物的两位配偶分列左右，各自子女要落在各自伴侣中点下方。
  const incomingByUnit = new Map();
  const outgoingByUnit = new Map();
  const parentsByChild = new Map();
  for (const link of effectiveLinks) {
    const parentUnit = unitOf.get(link.parent);
    const childUnit = unitOf.get(link.child);
    if (!incomingByUnit.has(childUnit)) incomingByUnit.set(childUnit, []);
    incomingByUnit.get(childUnit).push(link.parent);
    if (!outgoingByUnit.has(parentUnit)) outgoingByUnit.set(parentUnit, []);
    outgoingByUnit.get(parentUnit).push(link.child);
    if (!parentsByChild.has(link.child)) parentsByChild.set(link.child, new Set());
    parentsByChild.get(link.child).add(link.parent);
  }

  // 9. 初始顺序：同代按出生年、id 排。
  const rows = Array.from({ length: rowCount }, () => []);
  for (const unit of units) rows[unit.row].push(unit.index);
  for (const row of rows) row.sort(compareUnits);

  const personCenterX = (unitIndex, unitX, personId) => {
    const unit = units[unitIndex];
    return unitX + (unit.slotOf.get(personId) ?? 0) * (M.nodeW + M.spouseGap) + M.nodeW / 2;
  };

  /**
   * 给定每行的单元顺序，自上而下算出全部单元 x 与人物中心 x。
   * - 有父母的单元：理想中心 = 父母人物中心的平均值（多配偶 / 双系都按实际人物位置）；
   * - 无父母的根单元：按当前行顺序从左到右排布的自然位置；
   * - 行内用 solveRow() 解决重叠并尽量贴近理想位置。
   */
  const placeAll = (order) => {
    const xByUnit = new Map();
    const centers = new Map();
    const personX = new Map();
    for (let rowIndex = 0; rowIndex < order.length; rowIndex++) {
      const row = order[rowIndex];
      const packed = new Map();
      let cursor = 0;
      for (const unitIndex of row) {
        packed.set(unitIndex, cursor + units[unitIndex].width / 2);
        cursor += units[unitIndex].width + M.unitGap;
      }
      const desired = new Map();
      for (const unitIndex of row) {
        const anchors = incomingByUnit.get(unitIndex) ?? [];
        let sum = 0;
        let count = 0;
        for (const parentId of anchors) {
          const x = personX.get(parentId);
          if (x === undefined) continue;
          sum += x;
          count += 1;
        }
        desired.set(unitIndex, count > 0 ? sum / count : packed.get(unitIndex));
      }
      const rowX = solveRow(
        row.map((unitIndex) => units[unitIndex]),
        desired,
        M.unitGap,
      );
      for (const unitIndex of row) {
        const unit = units[unitIndex];
        const x = rowX.get(unitIndex);
        xByUnit.set(unitIndex, x);
        centers.set(unitIndex, x + unit.width / 2);
        for (const personId of unit.members) {
          personX.set(personId, personCenterX(unitIndex, x, personId));
        }
      }
    }
    return { xByUnit, centers, personX };
  };

  /**
   * 交叉数估计：用「每组子女的连线来源 x = 父母人物中心均值」与子女实际 x 比较。
   * 同一对父母的子女共享一条母线，来源相同，彼此不算交叉；这与实际绘制的连线一致。
   */
  const countCrossings = (placement) => {
    const entries = [];
    for (const [childId, parentSet] of parentsByChild) {
      let sum = 0;
      let count = 0;
      for (const parentId of parentSet) {
        const x = placement.personX.get(parentId);
        if (x === undefined) continue;
        sum += x;
        count += 1;
      }
      if (count === 0) continue;
      const childX = placement.personX.get(childId);
      if (childX === undefined) continue;
      const childUnit = unitOf.get(childId);
      if (childUnit === undefined) continue;
      entries.push({ row: units[childUnit].row, sourceX: sum / count, childX });
    }
    let crossings = 0;
    for (let i = 0; i < entries.length; i++) {
      const a = entries[i];
      for (let j = i + 1; j < entries.length; j++) {
        const b = entries[j];
        if (a.row !== b.row) continue;
        if ((a.sourceX - b.sourceX) * (a.childX - b.childX) < -1e-6) crossings += 1;
      }
    }
    return crossings;
  };

  /** 按父母（direction='parents'）或子女（direction='children'）的位置给一行重排。 */
  const sortRowByBarycenter = (row, direction, placement) => {
    const anchorsByUnit = direction === 'parents' ? incomingByUnit : outgoingByUnit;
    const scored = row.map((unitIndex, position) => {
      const anchors = anchorsByUnit.get(unitIndex) ?? [];
      let sum = 0;
      let count = 0;
      for (const personId of anchors) {
        const x = placement.personX.get(personId);
        if (x === undefined) continue;
        sum += x;
        count += 1;
      }
      // 没有对应锚点的单元保持当前相对位置，不参与“被拉来拉去”。
      const score = count > 0 ? sum / count : (placement.centers.get(unitIndex) ?? position);
      return { unitIndex, score };
    });
    scored.sort((a, b) => a.score - b.score || compareUnits(a.unitIndex, b.unitIndex));
    return scored.map((item) => item.unitIndex);
  };

  // 10. 排序优化：初始顺序 + 最多两轮「自上而下 / 自下而上」重心扫描，
  //     以交叉数与出生年/id 为稳定 tie-break，保留交叉最少的那一版顺序。
  let placement = placeAll(rows);
  let bestOrder = rows.map((row) => [...row]);
  let bestScore = countCrossings(placement);

  if (rowCount > 1) {
    for (let round = 0; round < 2; round++) {
      for (let rowIndex = 1; rowIndex < rowCount; rowIndex++) {
        rows[rowIndex] = sortRowByBarycenter(rows[rowIndex], 'parents', placement);
      }
      placement = placeAll(rows);
      let score = countCrossings(placement);
      if (score < bestScore) {
        bestScore = score;
        bestOrder = rows.map((row) => [...row]);
      }

      for (let rowIndex = rowCount - 2; rowIndex >= 0; rowIndex--) {
        rows[rowIndex] = sortRowByBarycenter(rows[rowIndex], 'children', placement);
      }
      placement = placeAll(rows);
      score = countCrossings(placement);
      if (score < bestScore) {
        bestScore = score;
        bestOrder = rows.map((row) => [...row]);
      }
    }
  }

  placement = placeAll(bestOrder);
  const finalCrossings = countCrossings(placement);

  // 11. 画布尺寸与全局平移：保证最左/最右都有 padX 留白。
  let minX = Infinity;
  let maxRight = -Infinity;
  for (const unit of units) {
    const x = placement.xByUnit.get(unit.index);
    if (!Number.isFinite(x)) continue;
    minX = Math.min(minX, x);
    maxRight = Math.max(maxRight, x + unit.width);
  }
  if (!Number.isFinite(minX)) {
    minX = 0;
    maxRight = 0;
  }
  const shiftX = M.padX - minX;
  // 用 ceil 而不是 round：坐标可能是小数，向上取整才能保证最右侧节点不越过 padX。
  const width = Math.max(1, Math.ceil(maxRight - minX + M.padX * 2));
  const height = Math.max(M.nodeH + M.padY * 2, Math.ceil(M.padY * 2 + (rowCount - 1) * M.rowHeight + M.nodeH));

  // 12. 节点几何 + 节点展示信息
  const nodes = [];
  const nodeMap = new Map();
  for (const unit of units) {
    const unitX = placement.xByUnit.get(unit.index) + shiftX;
    const unitY = M.padY + unit.row * M.rowHeight;
    unit.x = unitX;
    unit.y = unitY;
    unit.members.forEach((personId, slot) => {
      const person = personMap.get(personId);
      const pending = isPendingReview(person.review);
      const node = {
        id: personId,
        person,
        x: unitX + slot * (M.nodeW + M.spouseGap),
        y: unitY,
        w: M.nodeW,
        h: M.nodeH,
        row: unit.row,
        unitId: unit.id,
        slot,
        centerX: unitX + slot * (M.nodeW + M.spouseGap) + M.nodeW / 2,
        centerY: unitY + M.nodeH / 2,
        sex: normalizeSex(person.sex),
        firstChar: firstCharOf(person.name),
        branchColor: branchColorOf(person.branch, branches),
        branchName: branchNameOf(person.branch, branches),
        pending,
        selected: selectedKey !== null && String(personId) === selectedKey,
        years: lifeSpan(person),
        meta: nodeMeta(person, showTraditional),
      };
      nodes.push(node);
      nodeMap.set(personId, node);
    });
  }

  // 13. 伴侣连线：相邻则卡片中点高度画横线；多配偶导致不相邻时改为卡片上方的弧线。
  const partnerLinks = [];
  for (const unit of units) {
    for (const partnership of unit.partners) {
      const nodeA = nodeMap.get(partnership.a);
      const nodeB = nodeMap.get(partnership.b);
      if (!nodeA || !nodeB) continue;
      const [left, right] = nodeA.x <= nodeB.x ? [nodeA, nodeB] : [nodeB, nodeA];
      const kind = partnership.kind ?? 'unknown';
      const selected =
        selectedKey !== null &&
        (String(partnership.a) === selectedKey || String(partnership.b) === selectedKey);
      if (right.slot === left.slot + 1) {
        const y = left.y + M.nodeH / 2;
        const x1 = left.x + M.nodeW;
        const x2 = right.x;
        partnerLinks.push({
          id: partnership.id,
          a: partnership.a,
          b: partnership.b,
          kind,
          arc: false,
          arcDepth: 0,
          x1,
          y1: y,
          x2,
          y2: y,
          dotX: (x1 + x2) / 2,
          dotY: y,
          selected,
        });
      } else {
        // 多配偶时并非所有伴侣都能相邻（例如中心人物两侧各一位、第三位居边）。
        // 这时从两张卡片顶边（略微内收，避开顶边中心可能落下的亲子线）画一条上拱弧线，
        // 保证每条伴侣关系都有自己的连接。
        const inset = 12;
        const x1 = left.centerX + inset;
        const x2 = right.centerX - inset;
        const y = left.y;
        // 隔得越远拱得越高，多条弧线不会叠在同一高度；最高 40，仍在 padY 留白内。
        const arcDepth = Math.min(40, M.partnerArc + Math.max(0, right.slot - left.slot - 2) * 8);
        partnerLinks.push({
          id: partnership.id,
          a: partnership.a,
          b: partnership.b,
          kind,
          arc: true,
          arcDepth,
          x1,
          y1: y,
          x2,
          y2: y,
          dotX: (x1 + x2) / 2,
          dotY: y - arcDepth * 0.75,
          selected,
        });
      }
    }
  }

  // 14. 子女连线：按「父母集合」分组（同一对父母的子女共用一条来源竖线与横向母线）。
  //     来源 x = 父母卡片中心均值；单亲即该亲节点中心。来源 y 取父母卡片底边较低者。
  const groups = new Map();
  for (const [childId, parentSet] of parentsByChild) {
    const parentIds = [...parentSet].sort(compareIdValues);
    const key = parentIds.join('|');
    let group = groups.get(key);
    if (!group) {
      group = { key, parentIds, childIds: [] };
      groups.set(key, group);
    }
    group.childIds.push(childId);
  }

  const childLinks = [];
  for (const group of groups.values()) {
    const parentNodes = group.parentIds.map((id) => nodeMap.get(id)).filter(Boolean);
    const childNodes = group.childIds.map((id) => nodeMap.get(id)).filter(Boolean);
    if (parentNodes.length === 0 || childNodes.length === 0) continue;

    const sourceX = parentNodes.reduce((sum, node) => sum + node.centerX, 0) / parentNodes.length;
    const sourceY = Math.max(...parentNodes.map((node) => node.y + node.h));
    const childTop = Math.min(...childNodes.map((node) => node.y));
    const gap = childTop - sourceY;
    // 正常情况 gap = rowHeight - nodeH = 104；异常数据（同一行等）无法安全画线时跳过。
    if (gap <= 8) continue;
    const busY = sourceY + Math.min(M.busOffset, gap * 0.42);
    const parentSelected =
      selectedKey !== null && parentNodes.some((node) => String(node.id) === selectedKey);

    for (const child of childNodes) {
      childLinks.push({
        childId: child.id,
        parentIds: [...group.parentIds],
        sourceX,
        sourceY,
        busY,
        childX: child.centerX,
        childY: child.y,
        selected: parentSelected || (selectedKey !== null && String(child.id) === selectedKey),
      });
    }
  }
  childLinks.sort(
    (a, b) =>
      a.sourceY - b.sourceY ||
      a.sourceX - b.sourceX ||
      a.childX - b.childX ||
      compareIdValues(a.childId, b.childId),
  );

  return {
    empty: false,
    emptyReason: null,
    branchName,
    nodes,
    units: units.map((unit) => ({
      id: unit.id,
      row: unit.row,
      x: unit.x,
      y: unit.y,
      width: unit.width,
      height: M.nodeH,
      members: [...unit.members],
    })),
    partnerLinks,
    childLinks,
    rows: rowCount,
    width,
    height,
    rowUnitIds: bestOrder.map((row) => row.map((unitIndex) => units[unitIndex].id)),
    crossings: finalCrossings,
    metrics: M,
  };
}

// ── SVG 渲染辅助 ────────────────────────────────────────────────

const fmt = (value) => {
  const rounded = Math.round(Number(value) * 100) / 100;
  return Number.isFinite(rounded) ? String(rounded) : '0';
};

const AVATAR_CX = 36;
const AVATAR_CY = 32;
const AVATAR_R = 15;
const NAME_X = 58;
const NAME_Y = 27;
const META_Y = 46;
const BADGE = { x: 134, y: 7, w: 34, h: 16, r: 8 };

function estimateTextWidth(text, fontSize) {
  let width = 0;
  for (const char of Array.from(String(text))) {
    const code = char.codePointAt(0) ?? 0;
    // CJK / 全角标点按一个汉字宽，数字、拉丁字母按 0.56 倍估算；只用于判断是否需要压缩。
    width += code >= 0x2e80 ? fontSize : fontSize * 0.56;
  }
  return width;
}

/** 名字/生卒年太长时不溢出卡片：超出就把文字按最大宽度轻微压扁。 */
function fitTextAttrs(text, fontSize, maxWidth) {
  if (estimateTextWidth(text, fontSize) <= maxWidth) return {};
  return { textLength: maxWidth, lengthAdjust: 'spacingAndGlyphs' };
}

function partnerPath(link) {
  if (!link.arc) return `M${fmt(link.x1)} ${fmt(link.y1)} H${fmt(link.x2)}`;
  const depth = link.arcDepth || METRICS.partnerArc;
  return [
    `M${fmt(link.x1)} ${fmt(link.y1)}`,
    `C${fmt(link.x1)} ${fmt(link.y1 - depth)} ${fmt(link.x2)} ${fmt(link.y2 - depth)} ${fmt(link.x2)} ${fmt(link.y2)}`,
  ].join(' ');
}

function childLinkPath(link) {
  const { sourceX, sourceY, busY, childX, childY } = link;
  if (Math.abs(childX - sourceX) < 0.5) {
    return `M${fmt(sourceX)} ${fmt(sourceY)} V${fmt(childY)}`;
  }
  const direction = childX > sourceX ? 1 : -1;
  const radius = Math.max(
    1,
    Math.min(
      METRICS.cornerRadius,
      Math.abs(childX - sourceX) / 2,
      busY - sourceY - 1,
      childY - busY - 1,
    ),
  );
  return [
    `M${fmt(sourceX)} ${fmt(sourceY)}`,
    `V${fmt(busY - radius)}`,
    `Q${fmt(sourceX)} ${fmt(busY)} ${fmt(sourceX + direction * radius)} ${fmt(busY)}`,
    `H${fmt(childX - direction * radius)}`,
    `Q${fmt(childX)} ${fmt(busY)} ${fmt(childX)} ${fmt(busY + radius)}`,
    `V${fmt(childY)}`,
  ].join(' ');
}

function createNodeElement(node, { onSelect, isClickSuppressed }) {
  const pending = Boolean(node.pending);
  const name = String(node.person?.name ?? '').trim() || '未命名';
  // 角标在右上角时给名字让出位置，避免长姓名压到「待审」。
  const nameMaxWidth = pending ? BADGE.x - 4 - NAME_X : node.w - 12 - NAME_X;
  const metaMaxWidth = node.w - 12 - NAME_X;
  // 没有生卒年时没有第二行，把名字在卡片里垂直居中；有 meta 时两行整体居中。
  const nameY = node.meta ? NAME_Y : AVATAR_CY + 5.5;

  const classes = ['ft-node'];
  if (node.selected) classes.push('is-selected');
  if (pending) classes.push('is-pending');

  const ariaParts = [name];
  if (node.meta) ariaParts.push(node.meta);
  if (pending) ariaParts.push('待审');
  const titleParts = [name, node.meta, node.branchName, pending ? '待审' : ''].filter(Boolean);

  const element = svg(
    'g',
    {
      class: classes.join(' '),
      transform: `translate(${fmt(node.x)} ${fmt(node.y)})`,
      tabindex: 0,
      role: 'button',
      'aria-label': ariaParts.join('，'),
      'aria-pressed': node.selected ? 'true' : 'false',
      'data-person-id': node.id,
      'data-row': node.row,
      'data-unit': node.unitId,
      'data-sex': node.sex,
    },
    svg('title', {}, titleParts.join(' · ')),
    // 选中时卡片外圈多一层淡绿光环（CSS 控制显隐）。
    svg('rect', {
      class: 'ft-card-ring',
      x: -3,
      y: -3,
      width: node.w + 6,
      height: node.h + 6,
      rx: METRICS.nodeRadius + 3,
    }),
    svg('rect', { class: 'ft-card', width: node.w, height: node.h, rx: METRICS.nodeRadius }),
    // 左边细条 = 房色；无房成员留一条浅灰，保持卡片对齐。
    svg('rect', {
      class: 'ft-branch-strip',
      x: 9,
      y: 12,
      width: 4,
      height: node.h - 24,
      rx: 2,
      fill: node.branchColor ?? undefined,
    }),
    // 圆形头像 = 性别色 + 姓名首字。
    svg('circle', { class: 'ft-avatar', cx: AVATAR_CX, cy: AVATAR_CY, r: AVATAR_R }),
    svg(
      'text',
      {
        class: 'ft-avatar-text',
        x: AVATAR_CX,
        y: AVATAR_CY + 5.5,
        'text-anchor': 'middle',
      },
      node.firstChar,
    ),
    svg(
      'text',
      {
        class: 'ft-node-name',
        x: NAME_X,
        y: nameY,
        ...fitTextAttrs(name, 15, nameMaxWidth),
      },
      name,
    ),
    node.meta
      ? svg(
          'text',
          {
            class: 'ft-node-meta',
            x: NAME_X,
            y: META_Y,
            ...fitTextAttrs(node.meta, 11.5, metaMaxWidth),
          },
          node.meta,
        )
      : null,
    pending
      ? [
          svg('rect', {
            class: 'ft-pending-badge-bg',
            x: BADGE.x,
            y: BADGE.y,
            width: BADGE.w,
            height: BADGE.h,
            rx: BADGE.r,
          }),
          svg(
            'text',
            {
              class: 'ft-pending-badge-text',
              x: BADGE.x + BADGE.w / 2,
              y: BADGE.y + 11.3,
              'text-anchor': 'middle',
            },
            '待审',
          ),
        ]
      : null,
  );

  element.addEventListener('click', () => {
    if (isClickSuppressed()) return;
    if (typeof onSelect === 'function') onSelect(node.id);
  });
  element.addEventListener('keydown', (event) => {
    if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      if (typeof onSelect === 'function') onSelect(node.id);
    }
  });
  return element;
}

function createPartnerElement(link) {
  const classes = ['ft-partner'];
  if (link.arc) classes.push('is-arc');
  if (link.selected) classes.push('is-active');
  return svg(
    'g',
    {
      class: classes.join(' '),
      'data-kind': link.kind,
      'data-person-a': link.a,
      'data-person-b': link.b,
    },
    svg('title', {}, PARTNER_KIND_LABELS[link.kind] ?? '伴侣'),
    svg('path', { class: 'ft-partner-line', d: partnerPath(link) }),
    svg('circle', {
      class: 'ft-partner-dot',
      cx: fmt(link.dotX),
      cy: fmt(link.dotY),
      r: link.arc ? 4.5 : 4,
    }),
  );
}

function createChildLinkElement(link) {
  return svg('path', {
    class: `ft-child-link${link.selected ? ' is-active' : ''}`,
    d: childLinkPath(link),
    'data-child': link.childId,
    'data-parents': link.parentIds.join(' '),
  });
}

function createEmptyState(layout) {
  const isFiltered = layout.emptyReason === 'filter-empty';
  const branchLabel = layout.branchName ? `「${layout.branchName}」` : '这一房';
  const title = isFiltered ? `${branchLabel}还没有成员` : '还没有成员';
  const hint = isFiltered
    ? '当前按房筛选，没有显示任何成员。可以在顶栏切回「全谱」查看。'
    : '点右上角「添加成员」开始记录这部族谱。';

  const art = svg(
    'svg',
    { class: 'ft-empty-art', viewBox: '0 0 120 72', 'aria-hidden': 'true' },
    svg('path', { class: 'ft-empty-line', d: 'M52 20 H68' }),
    svg('path', { class: 'ft-empty-line', d: 'M60 20 V36 M60 36 H30 V48 M60 36 H90 V48' }),
    svg('rect', { class: 'ft-empty-card', x: 12, y: 10, width: 40, height: 20, rx: 6 }),
    svg('rect', { class: 'ft-empty-card', x: 68, y: 10, width: 40, height: 20, rx: 6 }),
    svg('rect', { class: 'ft-empty-card', x: 10, y: 48, width: 40, height: 20, rx: 6 }),
    svg('rect', { class: 'ft-empty-card', x: 70, y: 48, width: 40, height: 20, rx: 6 }),
  );

  return h(
    'div',
    { class: 'ft ft-empty', role: 'status' },
    art,
    h('p', { class: 'ft-empty-title' }, title),
    h('p', { class: 'ft-empty-hint' }, hint),
  );
}

// ── 视图状态（选中重绘时保留用户的平移/缩放） ─────────────────────

const viewStates = new WeakMap();

function layoutSignature(layout, branchFilter) {
  const nodes = layout.nodes.map((node) => `${node.id}@${fmt(node.x)},${fmt(node.y)}`).join(';');
  const filter = branchFilter === null || branchFilter === undefined ? '' : String(branchFilter);
  return `${layout.width}x${layout.height}#${filter}#${nodes}`;
}

/**
 * 渲染家族树。
 *
 * 保持旧签名：renderTree(container, { onSelect, selectedId })。
 * 返回 { fit, layout }；main.js 目前不消费返回值，但保留 fit 便于外部调用。
 */
export function renderTree(container, { onSelect, selectedId } = {}) {
  clear(container);

  const activeSelectedId = selectedId !== undefined ? selectedId : (store?.selectedId ?? null);

  const layout = computeLayout({
    persons: store?.persons ?? [],
    links: store?.links ?? [],
    partnerships: store?.partnerships ?? [],
    branches: store?.branches ?? [],
    branchFilter: store?.branchFilter ?? null,
    showTraditional: Boolean(store?.showTraditional),
    selectedId: activeSelectedId,
  });

  if (layout.empty) {
    viewStates.delete(container);
    container.append(createEmptyState(layout));
    return { fit: () => false, layout };
  }

  const M = METRICS;
  const signature = layoutSignature(layout, store?.branchFilter ?? null);
  const prior = viewStates.get(container);
  const restored = Boolean(
    prior &&
      prior.signature === signature &&
      Number.isFinite(prior.scale) &&
      Number.isFinite(prior.tx) &&
      Number.isFinite(prior.ty),
  );
  const selectionChanged =
    !restored || String(prior?.selectedId ?? '') !== String(activeSelectedId ?? '');

  let scale = restored ? prior.scale : 1;
  let tx = restored ? prior.tx : 0;
  let ty = restored ? prior.ty : 0;
  let drag = null;
  let suppressClick = false;

  const root = h('div', { class: 'ft' });
  const stage = h('div', { class: 'ft-stage' });
  const canvas = svg('svg', {
    class: 'ft-canvas',
    role: 'group',
    'aria-label': '家族树，可拖拽平移、滚轮缩放',
  });
  const viewport = svg('g', { class: 'ft-viewport' });
  const edgesLayer = svg('g', { class: 'ft-edges' });
  const childLayer = svg('g', { class: 'ft-child-links' });
  const partnerLayer = svg('g', { class: 'ft-partner-links' });
  const nodesLayer = svg('g', { class: 'ft-nodes' });

  for (const link of layout.childLinks) childLayer.append(createChildLinkElement(link));
  for (const link of layout.partnerLinks) partnerLayer.append(createPartnerElement(link));
  for (const node of layout.nodes) {
    nodesLayer.append(
      createNodeElement(node, {
        onSelect,
        isClickSuppressed: () => suppressClick,
      }),
    );
  }

  // 先画边、后画节点：所有连线都在卡片下方，不会压住文字。
  edgesLayer.append(childLayer, partnerLayer);
  viewport.append(edgesLayer, nodesLayer);
  canvas.append(viewport);
  stage.append(canvas);

  const state = { signature, scale, tx, ty, selectedId: activeSelectedId };
  viewStates.set(container, state);

  const apply = () => {
    state.scale = scale;
    state.tx = tx;
    state.ty = ty;
    viewport.setAttribute('transform', `translate(${fmt(tx)} ${fmt(ty)}) scale(${fmt(scale)})`);
  };

  const stageBox = () => {
    const box = stage.getBoundingClientRect();
    return box.width > 0 && box.height > 0 ? box : null;
  };

  const fit = () => {
    const box = stageBox();
    if (!box) return false;
    // 留一点边距，避免最外层卡片贴着视口边缘。
    const availableWidth = Math.max(1, box.width - M.fitPadding * 2);
    const availableHeight = Math.max(1, box.height - M.fitPadding * 2);
    const raw = Math.min(
      availableWidth / Math.max(1, layout.width),
      availableHeight / Math.max(1, layout.height),
      M.fitMaxScale,
    );
    scale = Math.min(M.fitMaxScale, Math.max(M.minScale, raw));
    tx = (box.width - layout.width * scale) / 2;
    ty = (box.height - layout.height * scale) / 2;
    apply();
    return true;
  };

  const zoomBy = (factor) => {
    const box = stageBox();
    if (!box) return;
    const centerX = box.width / 2;
    const centerY = box.height / 2;
    const next = Math.min(M.maxScale, Math.max(M.minScale, scale * factor));
    const ratio = next / scale;
    tx = centerX - (centerX - tx) * ratio;
    ty = centerY - (centerY - ty) * ratio;
    scale = next;
    apply();
  };

  const isNodeVisible = (node, box) => {
    const margin = 12;
    const left = node.x * scale + tx;
    const top = node.y * scale + ty;
    const right = left + node.w * scale;
    const bottom = top + node.h * scale;
    return left >= margin && top >= margin && right <= box.width - margin && bottom <= box.height - margin;
  };

  const centerOn = (node, box = stageBox()) => {
    if (!box) return;
    tx = box.width / 2 - (node.x + node.w / 2) * scale;
    ty = box.height / 2 - (node.y + node.h / 2) * scale;
    apply();
  };

  const zoomControls = h(
    'div',
    { class: 'ft-zoom', role: 'group', 'aria-label': '缩放与复位' },
    h(
      'button',
      { type: 'button', class: 'ft-zoom-btn', title: '放大', 'aria-label': '放大', onclick: () => zoomBy(1.25) },
      '＋',
    ),
    h(
      'button',
      { type: 'button', class: 'ft-zoom-btn', title: '缩小', 'aria-label': '缩小', onclick: () => zoomBy(0.8) },
      '－',
    ),
    h(
      'button',
      {
        type: 'button',
        class: 'ft-zoom-btn ft-zoom-fit',
        title: '复位视图',
        'aria-label': '复位视图',
        onclick: () => fit(),
      },
      '⤢',
    ),
  );
  const hint = h('div', { class: 'ft-hint', 'aria-hidden': 'true' }, '拖拽平移 · 滚轮缩放');

  root.append(stage, zoomControls, hint);
  container.append(root);

  // 滚轮缩放：以鼠标位置为锚点，缩放时指针下的内容保持不动。
  canvas.addEventListener(
    'wheel',
    (event) => {
      event.preventDefault();
      const box = stageBox();
      if (!box) return;
      const mouseX = event.clientX - box.left;
      const mouseY = event.clientY - box.top;
      const next = Math.min(
        M.maxScale,
        Math.max(M.minScale, scale * Math.exp(-event.deltaY * 0.0015)),
      );
      const ratio = next / scale;
      tx = mouseX - (mouseX - tx) * ratio;
      ty = mouseY - (mouseY - ty) * ratio;
      scale = next;
      apply();
    },
    { passive: false },
  );

  // 拖拽平移：从节点上拖也会冒泡到 canvas；用「移动过就吞掉本次 click」区分点击与拖拽。
  canvas.addEventListener('pointerdown', (event) => {
    if (event.button !== 0) return;
    drag = { x: event.clientX, y: event.clientY, tx, ty, moved: false };
    root.classList.add('is-dragging');
    try {
      canvas.setPointerCapture(event.pointerId);
    } catch {
      // 少数环境不支持指针捕获；此时拖动仍可用，只是移出画布会中断。
    }
  });

  canvas.addEventListener('pointermove', (event) => {
    if (!drag) return;
    const dx = event.clientX - drag.x;
    const dy = event.clientY - drag.y;
    if (Math.abs(dx) + Math.abs(dy) > 3) drag.moved = true;
    tx = drag.tx + dx;
    ty = drag.ty + dy;
    apply();
  });

  const endDrag = () => {
    if (drag?.moved) {
      suppressClick = true;
      setTimeout(() => {
        suppressClick = false;
      }, 0);
    }
    drag = null;
    root.classList.remove('is-dragging');
  };
  canvas.addEventListener('pointerup', endDrag);
  canvas.addEventListener('pointercancel', endDrag);
  canvas.addEventListener('lostpointercapture', () => {
    if (drag) endDrag();
  });

  // 先把当前视图写进 transform：恢复时立即还原，首次渲染则为默认视口，
  // 等 rAF 里拿到容器尺寸后再 fit（避免首帧出现无 transform 的闪烁）。
  apply();

  const settle = () => {
    const box = stageBox();
    if (!box) return false;
    if (!restored) {
      fit();
      return true;
    }
    // 从侧栏/搜索结果选中时，如果选中节点不在视口内，把它平移到视口中心；
    // 直接点击节点时它本来就在视口里，所以不会打断用户的平移/缩放。
    if (selectionChanged && activeSelectedId !== null && activeSelectedId !== undefined) {
      const node = layout.nodes.find((item) => String(item.id) === String(activeSelectedId));
      if (node && !isNodeVisible(node, box)) centerOn(node, box);
    }
    return true;
  };

  // 首帧容器可能还没有尺寸（刚插入、或从地图视图切回）；用 rAF 适配，必要时等一次尺寸变化。
  requestAnimationFrame(() => {
    if (settle()) return;
    if (restored) return;
    if (typeof ResizeObserver !== 'function') {
      setTimeout(() => {
        settle();
      }, 60);
      return;
    }
    const observer = new ResizeObserver(() => {
      if (settle()) observer.disconnect();
    });
    observer.observe(stage);
  });

  return { fit, layout };
}
