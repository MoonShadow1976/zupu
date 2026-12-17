// 族人详情面板。
//
// 只读展示 + 动作入口：详情页直接完成"添加/更换父母、添加/编辑/解除配偶、
// 添加/解除子女、记一件事、核可、删人、建房/删房"，所有写操作都交给 editor / relations，
// 这样"看"和"改"的代码不会长在一起。
//
// 面板按现代卡片重排：头部（头像、摘要、操作）→ 家庭关系 → 生卒与地点 → 简介 →
// 事件 → 传统谱牒（仅顶栏「传统字段」打开时）。

import { h, clear } from './dom.js';
import {
  store,
  personById,
  parentsOf,
  childrenOf,
  partnershipsOf,
  spouseIdOf,
  placeTitle,
  displayDate,
  sexLabel,
  roleFullLabel,
  kindLabel,
  partnershipKindLabel,
  eventKindLabel,
  isPending,
  branchName,
  lifeSpan,
} from './store.js';
import { api } from './api.js';

/** 每次渲染递增；事件异步返回后若已换人/重绘，就不再往面板里塞旧数据。 */
let renderSeq = 0;

/**
 * 渲染详情。回调集合（均可选，缺省时对应按钮仍按 canEdit 显示但点击无副作用）：
 * onSelect, onEdit, onAddEvent, onEditEvent, onApprove, onDeletePerson, onDeleteEvent,
 * onUnlink, onEditPlace, onCreateBranch, onDeleteBranch,
 * onAddParent, onAddSpouse, onEditSpouse, onUnlinkSpouse, onAddChild
 */
export async function renderDetail(container, options = {}) {
  const seq = ++renderSeq;
  clear(container);

  const { personId, canEdit = false, isKeeper = false, ...callbacks } = options;
  if (!personId) {
    container.hidden = true;
    return;
  }
  const person = personById(personId);
  if (!person) {
    container.hidden = true;
    return;
  }
  container.hidden = false;

  const ctx = { person, personId, canEdit, isKeeper, ...callbacks };
  const eventsSection = buildEventsSection();

  const blocks = [
    buildHeader(ctx),
    buildPending(ctx),
    buildFamilySection(ctx),
    buildLifeSection(ctx),
    buildNoteSection(ctx),
    buildBranchSection(ctx),
    eventsSection.node,
    buildTraditionalSection(ctx),
  ].filter(Boolean);
  container.append(...blocks);

  // 事件按需加载：没看过的人不必拉一遍。缓存命中就同步画，不闪"加载中"。
  if (store.events.has(personId)) {
    paintEvents(eventsSection, store.events.get(personId), null, ctx);
    return;
  }
  eventsSection.body.replaceChildren(h('p', { class: 'empty-note' }, '加载事件…'));
  let events = [];
  let loadError = null;
  try {
    events = await api.events(personId);
    store.events.set(personId, events);
  } catch (error) {
    loadError = error.message;
  }
  if (seq !== renderSeq) return;
  paintEvents(eventsSection, events, loadError, ctx);
}

// ── 头部 ───────────────────────────────────────────────

function buildHeader(ctx) {
  const { person, canEdit, isKeeper } = ctx;
  const sex = person.sex === 'male' || person.sex === 'female' ? person.sex : 'unknown';
  const initial = [...String(person.name ?? '').trim()][0] ?? '？';

  const summary = [
    sex === 'unknown' ? '性别未记' : sexLabel(person.sex),
    lifeSpan(person),
    store.showTraditional && person.generation ? `第${person.generation}世` : '',
    branchName(person.branch),
  ].filter(Boolean);

  const actions = [];
  if (canEdit) {
    actions.push(
      h('button', { type: 'button', class: 'ghost', onclick: () => ctx.onEdit?.(person.id) }, '编辑'),
      h(
        'button',
        { type: 'button', class: 'ghost', onclick: () => ctx.onAddEvent?.(person.id) },
        '＋ 记一件事',
      ),
    );
  }
  // 删除是删了就回不来的：只给族长，且还会再确认一次。
  if (isKeeper) {
    actions.push(
      h(
        'button',
        {
          type: 'button',
          class: 'ghost danger',
          'aria-label': `删除${person.name}`,
          onclick: () => ctx.onDeletePerson?.(person.id),
        },
        '删除',
      ),
    );
  }

  return h(
    'header',
    { class: 'person-card' },
    h('span', { class: `person-avatar ${sex}`, 'aria-hidden': 'true' }, initial),
    h(
      'div',
      { class: 'person-headline' },
      h('h2', { class: 'person-name' }, person.name),
      summary.length > 0 ? h('p', { class: 'person-summary' }, summary.join(' · ')) : null,
    ),
    actions.length > 0 ? h('div', { class: 'person-actions' }, actions) : null,
  );
}

function buildPending(ctx) {
  if (!isPending(ctx.person.review)) return null;
  return h(
    'div',
    { class: 'review-banner', role: 'status' },
    h('span', {}, '未审核 · 待族长核可'),
    ctx.isKeeper
      ? h(
          'button',
          { type: 'button', class: 'primary btn-xs', onclick: () => ctx.onApprove?.(ctx.person.id) },
          '核可',
        )
      : null,
  );
}

// ── 家庭关系 ───────────────────────────────────────────

function buildFamilySection(ctx) {
  return h(
    'section',
    { class: 'detail-section family-section' },
    h('div', { class: 'section-head' }, h('h3', { class: 'section-title' }, '家庭关系')),
    buildParentsGroup(ctx),
    buildSpousesGroup(ctx),
    buildChildrenGroup(ctx),
  );
}

function buildParentsGroup(ctx) {
  const { person } = ctx;
  const rows = [
    ...parentRows(ctx, 'father'),
    ...parentRows(ctx, 'mother'),
  ];
  return h(
    'div',
    { class: 'family-group' },
    h(
      'div',
      { class: 'family-group-head' },
      h('span', { class: 'family-group-title' }, '父母'),
    ),
    h('div', { class: 'family-list' }, rows),
  );
}

function parentRows(ctx, role) {
  const { person, canEdit } = ctx;
  const roleName = roleFullLabel(role);
  const links = parentsOf(person.id).filter((link) => link.role === role);
  const rows = [];

  for (const link of links) {
    const parent = personById(link.parent);
    rows.push(
      h(
        'div',
        { class: 'family-row' },
        h('span', { class: 'family-role' }, roleName),
        h(
          'div',
          { class: 'family-main' },
          parent
            ? h(
                'button',
                {
                  type: 'button',
                  class: 'name-link',
                  onclick: () => ctx.onSelect?.(parent.id),
                },
                parent.name,
              )
            : h('span', { class: 'name-missing' }, '（成员已删除）'),
          h('span', { class: 'badge' }, kindLabel(link.kind)),
          store.showTraditional && parent?.generation
            ? h('span', { class: 'family-meta' }, `第${parent.generation}世`)
            : null,
        ),
        canEdit
          ? h(
              'div',
              { class: 'family-actions' },
              h(
                'button',
                {
                  type: 'button',
                  class: 'ghost btn-xs',
                  title: `更换${roleName}（会替换该角色下全部关系）`,
                  onclick: () =>
                    ctx.onAddParent?.({ childId: person.id, role, replace: true }),
                },
                '更换',
              ),
              h(
                'button',
                {
                  type: 'button',
                  class: 'ghost btn-xs danger',
                  'aria-label': `解除与${parent?.name ?? '该成员'}的${roleName}关系`,
                  onclick: () => ctx.onUnlink?.(link),
                },
                '解除',
              ),
            )
          : null,
      ),
    );
  }

  if (rows.length === 0) {
    rows.push(
      h(
        'div',
        { class: 'family-row empty-row' },
        h('span', { class: 'family-role' }, roleName),
        h('span', { class: 'family-empty' }, '未记'),
        canEdit
          ? h(
              'div',
              { class: 'family-actions' },
              h(
                'button',
                {
                  type: 'button',
                  class: 'ghost btn-xs',
                  onclick: () =>
                    ctx.onAddParent?.({ childId: person.id, role, replace: false }),
                },
                `＋ 添加${roleName}`,
              ),
            )
          : null,
      ),
    );
    return rows;
  }

  // 同一角色可以有多条边（生父 + 嗣父），也给一个继续添加的入口。
  if (canEdit) {
    rows.push(
      h(
        'div',
        { class: 'family-row add-row' },
        h('span', { class: 'family-role' }, ''),
        h(
          'div',
          { class: 'family-main' },
          h(
            'button',
            {
              type: 'button',
              class: 'ghost btn-xs',
              onclick: () => ctx.onAddParent?.({ childId: person.id, role, replace: false }),
            },
            `＋ 再添加一位${roleName}`,
          ),
        ),
      ),
    );
  }
  return rows;
}

function buildSpousesGroup(ctx) {
  const { person, canEdit } = ctx;
  const partnerships = [...partnershipsOf(person.id)].sort(
    (a, b) => (a.start_date?.year ?? 9999) - (b.start_date?.year ?? 9999) || a.id - b.id,
  );

  const cards =
    partnerships.length > 0
      ? partnerships.map((partnership) => buildSpouseCard(ctx, partnership))
      : [
          h(
            'p',
            { class: 'empty-note' },
            canEdit ? '还没有记录配偶关系。点「＋ 添加配偶」选择或新建。' : '还没有记录配偶关系。',
          ),
        ];

  return h(
    'div',
    { class: 'family-group' },
    h(
      'div',
      { class: 'family-group-head' },
      h('span', { class: 'family-group-title' }, '配偶'),
      canEdit
        ? h(
            'div',
            { class: 'family-group-actions' },
            h(
              'button',
              {
                type: 'button',
                class: 'ghost btn-xs',
                onclick: () => ctx.onAddSpouse?.(person.id),
              },
              '＋ 添加配偶',
            ),
          )
        : null,
    ),
    h('div', { class: 'relation-list' }, cards),
  );
}

function buildSpouseCard(ctx, partnership) {
  const { person, canEdit } = ctx;
  const otherId = spouseIdOf(partnership, person.id);
  const other = otherId === null ? null : personById(otherId);
  const start = displayDate(partnership.start_date);
  const end = displayDate(partnership.end_date);
  const hasMeta = Boolean(start || end || partnership.place);

  return h(
    'div',
    { class: 'relation-card' },
    h(
      'div',
      { class: 'relation-head' },
      other
        ? h(
            'button',
            { type: 'button', class: 'name-link', onclick: () => ctx.onSelect?.(other.id) },
            other.name,
          )
        : h('span', { class: 'name-missing' }, '（成员已删除）'),
      h('span', { class: 'badge' }, partnershipKindLabel(partnership.kind)),
      canEdit
        ? h(
            'div',
            { class: 'family-actions' },
            h(
              'button',
              {
                type: 'button',
                class: 'ghost btn-xs',
                onclick: () => ctx.onEditSpouse?.(partnership),
              },
              '编辑',
            ),
            h(
              'button',
              {
                type: 'button',
                class: 'ghost btn-xs danger',
                onclick: () => ctx.onUnlinkSpouse?.(partnership),
              },
              '解除',
            ),
          )
        : null,
    ),
    hasMeta
      ? h(
          'div',
          { class: 'relation-meta' },
          start ? metaItem('开始', start) : null,
          end ? metaItem('结束', end) : null,
          partnership.place ? metaItem('地点', placeLink(partnership.place, ctx.onEditPlace)) : null,
        )
      : null,
    partnership.note ? h('p', { class: 'relation-note' }, partnership.note) : null,
  );
}

function metaItem(label, value) {
  return h(
    'span',
    { class: 'meta-item' },
    h('span', { class: 'meta-label' }, label),
    typeof value === 'string' ? h('span', { class: 'meta-value' }, value) : value,
  );
}

function buildChildrenGroup(ctx) {
  const { person, canEdit } = ctx;
  // 与家族树保持一致的排法：先按出生年，再按排行，最后按 id 兜底。
  const childIds = [...childrenOf(person.id)].sort((a, b) => {
    const pa = personById(a);
    const pb = personById(b);
    return (
      (pa?.birth?.year ?? 9999) - (pb?.birth?.year ?? 9999) ||
      (pa?.generation_rank ?? 9999) - (pb?.generation_rank ?? 9999) ||
      a - b
    );
  });
  const rows = [];

  for (const childId of childIds) {
    const child = personById(childId);
    if (!child) continue;

    // 一个孩子可能有父边和母边；这里只处理"当前人物"这一条边。
    const links = parentsOf(childId).filter((link) => link.parent === person.id);
    // 当前人物性别未知时直接沿用边上的 role；性别已知时优先取与性别相符的那条。
    const preferredRole = person.sex === 'male' ? 'father' : person.sex === 'female' ? 'mother' : null;
    const link = links.find((each) => each.role === preferredRole) ?? links[0] ?? null;
    const kinds = [...new Set(links.map((each) => each.kind))];
    const meta = [
      lifeSpan(child),
      store.showTraditional && child.generation ? `第${child.generation}世` : '',
    ]
      .filter(Boolean)
      .join(' · ');

    rows.push(
      h(
        'div',
        { class: 'family-row child-row' },
        h(
          'div',
          { class: 'family-main' },
          h(
            'button',
            { type: 'button', class: 'name-link', onclick: () => ctx.onSelect?.(child.id) },
            child.name,
          ),
          meta ? h('span', { class: 'family-meta' }, meta) : null,
          ...kinds.map((kind) => h('span', { class: 'badge' }, kindLabel(kind))),
        ),
        canEdit && link
          ? h(
              'div',
              { class: 'family-actions' },
              h(
                'button',
                {
                  type: 'button',
                  class: 'ghost btn-xs danger',
                  'aria-label': `解除与${child.name}的亲子关系`,
                  onclick: () => ctx.onUnlink?.(link),
                },
                '解除',
              ),
            )
          : null,
      ),
    );
  }

  return h(
    'div',
    { class: 'family-group' },
    h(
      'div',
      { class: 'family-group-head' },
      h('span', { class: 'family-group-title' }, '子女'),
      canEdit
        ? h(
            'div',
            { class: 'family-group-actions' },
            h(
              'button',
              {
                type: 'button',
                class: 'ghost btn-xs',
                onclick: () => ctx.onAddChild?.(person.id),
              },
              '＋ 添加子女',
            ),
          )
        : null,
    ),
    h(
      'div',
      { class: 'family-list' },
      rows.length > 0
        ? rows
        : [h('p', { class: 'empty-note' }, canEdit ? '还没有记录子女。点「＋ 添加子女」添加。' : '还没有记录子女。')],
    ),
  );
}

// ── 生卒与地点 / 简介 / 房 ─────────────────────────────

function buildLifeSection(ctx) {
  const { person } = ctx;
  const rows = [];
  const add = (label, date, placeId) => {
    const when = displayDate(date);
    if (!when && !placeId) return;
    rows.push(
      h(
        'div',
        { class: 'life-row' },
        h('span', { class: 'life-label' }, label),
        h(
          'div',
          { class: 'life-value' },
          when ? h('span', { class: 'life-date' }, when) : null,
          placeId ? placeLink(placeId, ctx.onEditPlace) : null,
        ),
      ),
    );
  };
  add('出生', person.birth, person.birth_place);
  add('去世', person.death, person.death_place);
  add('安葬', null, person.burial_place);

  // 什么都没记就不堆空行；编辑入口在头部。
  if (rows.length === 0) return null;
  return h(
    'section',
    { class: 'detail-section' },
    h('div', { class: 'section-head' }, h('h3', { class: 'section-title' }, '生卒与地点')),
    h('div', { class: 'life-list' }, rows),
  );
}

function buildNoteSection(ctx) {
  if (!ctx.person.note) return null;
  return h(
    'section',
    { class: 'detail-section' },
    h('div', { class: 'section-head' }, h('h3', { class: 'section-title' }, '简介 / 事略')),
    h('p', { class: 'detail-prose' }, ctx.person.note),
  );
}

function buildBranchSection(ctx) {
  if (!ctx.isKeeper) return null;
  const { person } = ctx;
  const founded = store.branches.find((branch) => branch.founder === person.id) ?? null;

  if (founded) {
    return h(
      'section',
      { class: 'detail-section' },
      h('div', { class: 'section-head' }, h('h3', { class: 'section-title' }, '房')),
      h(
        'div',
        { class: 'branch-row' },
        h('span', { class: 'branch-text' }, `「${founded.name}」房房祖`),
        h(
          'button',
          {
            type: 'button',
            class: 'ghost btn-xs danger',
            onclick: () => ctx.onDeleteBranch?.(founded),
          },
          `删除「${founded.name}」房`,
        ),
      ),
    );
  }

  // 还没归房的人可以由族长立成房祖——这是"分房"唯一需要人工介入的一步。
  if (!person.branch) {
    return h(
      'section',
      { class: 'detail-section' },
      h('div', { class: 'section-head' }, h('h3', { class: 'section-title' }, '房')),
      h(
        'div',
        { class: 'branch-row' },
        h('span', { class: 'branch-text muted' }, '尚未归房'),
        h(
          'button',
          {
            type: 'button',
            class: 'ghost btn-xs',
            onclick: () => ctx.onCreateBranch?.(person.id),
          },
          '以此为房祖建一房',
        ),
      ),
    );
  }

  return null;
}

// ── 事件 ───────────────────────────────────────────────

function buildEventsSection() {
  const heading = h('h3', { class: 'section-title' }, '事件');
  const body = h('div', { class: 'events-body' });
  const node = h(
    'section',
    { class: 'detail-section events-section' },
    h('div', { class: 'section-head' }, heading),
    body,
  );
  return { node, heading, body };
}

function paintEvents(section, events, loadError, ctx) {
  section.heading.textContent = events.length > 0 ? `事件（${events.length}）` : '事件';

  if (loadError) {
    section.body.replaceChildren(
      h('p', { class: 'empty-note error-note' }, `事件加载失败：${loadError}`),
    );
    return;
  }

  if (events.length === 0) {
    section.body.replaceChildren(
      h(
        'div',
        { class: 'events-empty' },
        h(
          'p',
          { class: 'empty-note' },
          '还没有事件。迁徙、婚嫁、任职这些记下来，故事地图才有内容。',
        ),
        ctx.canEdit
          ? h(
              'button',
              {
                type: 'button',
                class: 'ghost btn-xs',
                onclick: () => ctx.onAddEvent?.(ctx.person.id),
              },
              '＋ 记第一件事',
            )
          : null,
      ),
    );
    return;
  }

  section.body.replaceChildren(
    h(
      'ul',
      { class: 'event-list' },
      events.map((event) => buildEventItem(event, ctx)),
    ),
  );
}

function buildEventItem(event, ctx) {
  const pending = isPending(event.review);
  const when = displayDate(event.date) || '年份不详';
  const kindText = eventKindLabel(event.kind);
  const hasSub = Boolean(event.place || event.description);

  return h(
    'li',
    { class: `event-item${pending ? ' pending' : ''}` },
    h('span', { class: 'event-when' }, when),
    h(
      'div',
      { class: 'event-main' },
      h(
        'div',
        { class: 'event-head' },
        h('span', { class: 'event-kind' }, kindText),
        event.title ? h('span', { class: 'event-title' }, event.title) : null,
        pending ? h('span', { class: 'badge warn' }, '待审') : null,
      ),
      hasSub
        ? h(
            'div',
            { class: 'event-sub' },
            event.place ? placeLink(event.place, ctx.onEditPlace) : null,
            event.description ? h('span', { class: 'event-desc' }, event.description) : null,
          )
        : null,
    ),
    ctx.canEdit
      ? h(
          'div',
          { class: 'event-actions' },
          h(
            'button',
            {
              type: 'button',
              class: 'ghost btn-xs',
              'aria-label': `编辑${kindText}事件`,
              onclick: () => ctx.onEditEvent?.(event),
            },
            '编辑',
          ),
          h(
            'button',
            {
              type: 'button',
              class: 'ghost btn-xs danger',
              'aria-label': `删除${kindText}事件`,
              onclick: () => ctx.onDeleteEvent?.(event),
            },
            '删除',
          ),
        )
      : null,
  );
}

// ── 传统谱牒（仅开关打开时） ────────────────────────────

function buildTraditionalSection(ctx) {
  if (!store.showTraditional) return null;
  const { person } = ctx;
  const rows = [];
  if (person.generation) rows.push(['世次', `第${person.generation}世`]);
  if (person.generation_char) rows.push(['字辈', person.generation_char]);
  if (person.generation_rank) rows.push(['排行', `第${person.generation_rank}`]);
  if (person.courtesy_name) rows.push(['字', person.courtesy_name]);
  if (person.art_name) rows.push(['号', person.art_name]);

  return h(
    'section',
    { class: 'detail-section traditional-section' },
    h('div', { class: 'section-head' }, h('h3', { class: 'section-title' }, '传统谱牒')),
    rows.length > 0
      ? h(
          'dl',
          { class: 'fact-list' },
          rows.map(([label, value]) => [h('dt', {}, label), h('dd', {}, value)]),
        )
      : h('p', { class: 'empty-note' }, '未记传统字段。'),
  );
}

// ── 小工具 ─────────────────────────────────────────────

/** 地名链接：点击打开坐标修正对话框。地点资料缺失时退化成纯文本。 */
function placeLink(placeId, onEditPlace) {
  const place = store.places.get(placeId);
  if (!place) return h('span', { class: 'place-missing' }, '地点资料缺失');
  const title = placeTitle(placeId);
  if (!onEditPlace) {
    return h('span', { class: 'place-name', title }, place.historical_name);
  }
  return h(
    'button',
    {
      type: 'button',
      class: 'place-link',
      title: title ? `${title}（点击修正坐标）` : '改这个地点的坐标',
      onclick: () => onEditPlace?.(placeId),
    },
    place.historical_name,
  );
}
