// 亲属关系对话框。
//
// 添加父母、配偶、子女共用一套「选择已有成员 / 新建成员」交互：
//   - 已有成员：搜索 + 候选列表，展示姓名、性别、生卒年；
//   - 新建成员：姓名、性别、可选出生年，先建立关系，详细资料之后在详情页补。
//
// 所有输入都走 DOM 节点 + textContent，不拼 innerHTML（姓名、备注都是用户输入）。
// 保存失败时错误显示在对话框内（errorBar），成功后才关闭并交给 main.js 刷新。

import { h, field } from './dom.js';
import {
  store,
  personById,
  parentsOf,
  childrenOf,
  partnershipsOf,
  spouseIdOf,
  kindLabel,
  RELATION_KINDS,
  PARTNERSHIP_KINDS,
  partnershipKindLabel,
  roleFullLabel,
  sexLabel,
  lifeSpan,
} from './store.js';
import { api } from './api.js';
import { closeDialog, errorBar, openDialog, submitAction } from './dialog.js';
import { placePicker } from './place.js';
import { dateEditor } from './editor.js';

let sourceSeq = 0;

/** 地点选择器等复合控件不能套在 <label> 里；用带 aria-label 的 div.field。 */
function labeledField(labelText, control) {
  return h('div', { class: 'field' }, h('span', {}, labelText), control);
}

function selectInput(name, options, value) {
  const node = h(
    'select',
    { name },
    options.map(([optionValue, label]) => h('option', { value: optionValue }, label)),
  );
  node.value = value ?? '';
  return node;
}

const oppositeRole = (role) => (role === 'father' ? 'mother' : 'father');

/** 候选行上的摘要：性别 · 生卒年（传统字段打开时加世次）。 */
function personMeta(person) {
  return [
    store.showTraditional && person.generation ? `第${person.generation}世` : '',
    sexLabel(person.sex),
    lifeSpan(person),
  ]
    .filter(Boolean)
    .join(' · ');
}

function matchesKeyword(person, keyword) {
  if (!keyword) return true;
  const needle = keyword.toLowerCase();
  const fields = [person.name];
  if (store.showTraditional) fields.push(person.courtesy_name, person.art_name, person.generation_char);
  return fields.some((value) => typeof value === 'string' && value.toLowerCase().includes(needle));
}

/**
 * 成员选择器：搜索框 + 候选列表 + 已选状态。
 *
 * @param {{excludeIds?: number[], placeholder?: string, emptyText?: string, onChange?: (id: number|null) => void}} options
 */
export function personPicker({
  excludeIds = [],
  placeholder = '搜索姓名',
  emptyText = '还没有可选成员',
  onChange,
} = {}) {
  const excluded = new Set(excludeIds);
  let selectedId = null;
  let keyword = '';

  const searchInput = h('input', {
    type: 'search',
    class: 'picker-search',
    placeholder,
    'aria-label': placeholder,
    autocomplete: 'off',
  });
  const list = h('div', { class: 'picker-list' });
  const status = h('p', { class: 'picker-status', 'aria-live': 'polite' });

  const candidates = () => store.persons.filter((person) => !excluded.has(person.id));
  const visible = () => candidates().filter((person) => matchesKeyword(person, keyword));

  function updateStatus() {
    const picked = selectedId === null ? null : personById(selectedId);
    status.textContent = picked ? `已选择：${picked.name}` : '尚未选择成员';
    status.classList.toggle('picked', Boolean(picked));
  }

  function render() {
    const rows = visible();
    list.replaceChildren();
    if (rows.length === 0) {
      list.append(
        h(
          'p',
          { class: 'picker-empty' },
          keyword.trim() ? '没有匹配的成员；可切换到「新建成员」' : emptyText,
        ),
      );
    } else {
      for (const person of rows) {
        const selected = person.id === selectedId;
        list.append(
          h(
            'button',
            {
              type: 'button',
              class: 'picker-row',
              'aria-pressed': String(selected),
              onclick: () => select(person.id),
            },
            h(
              'span',
              { class: 'picker-main' },
              h('span', { class: 'p-name' }, person.name),
              h('span', { class: 'picker-meta' }, personMeta(person)),
            ),
            selected ? h('span', { class: 'picker-check', 'aria-hidden': 'true' }, '✓') : null,
          ),
        );
      }
    }
    updateStatus();
  }

  function select(id) {
    selectedId = id;
    render();
    onChange?.(id);
  }

  function clear() {
    selectedId = null;
    render();
    onChange?.(null);
  }

  searchInput.addEventListener('input', () => {
    keyword = searchInput.value;
    render();
  });
  searchInput.addEventListener('keydown', (event) => {
    if (event.key !== 'Enter') return;
    // 搜索框里按回车＝选第一位候选；不提交外层（对话框本身没有 form）。
    event.preventDefault();
    event.stopPropagation();
    const first = visible()[0];
    if (first) select(first.id);
  });

  render();

  return {
    node: h('div', { class: 'person-picker' }, searchInput, list, status),
    get selectedId() {
      return selectedId;
    },
    clear,
    focus() {
      searchInput.focus();
    },
  };
}

/**
 * 「已有成员 / 新建成员」来源选择器：两个 tab + 各自的表单。
 * read() 返回 `{existingId}` 或 `{newPerson}`；不完整时抛错，由对话框错误条展示。
 */
function createPersonSource({ excludeIds = [], newSex = 'unknown', onModeChange } = {}) {
  const seq = ++sourceSeq;
  const searchTabId = `source-tab-search-${seq}`;
  const newTabId = `source-tab-new-${seq}`;
  const searchPaneId = `source-pane-search-${seq}`;
  const newPaneId = `source-pane-new-${seq}`;

  const picker = personPicker({
    excludeIds,
    emptyText: '还没有可选成员；可切换到「新建成员」',
    onChange: () => {
      if (mode === 'search') onModeChange?.();
    },
  });

  const nameInput = h('input', {
    name: `new_name_${seq}`,
    type: 'text',
    required: true,
    maxlength: 64,
    placeholder: '姓名',
    autocomplete: 'off',
  });
  const sexInput = selectInput(
    `new_sex_${seq}`,
    [
      ['unknown', '未填'],
      ['male', '男'],
      ['female', '女'],
    ],
    newSex,
  );
  const birthYearInput = h('input', {
    name: `new_birth_year_${seq}`,
    type: 'number',
    inputmode: 'numeric',
    placeholder: '如 1925（可留空）',
  });

  let mode = 'search';

  const searchTab = h(
    'button',
    {
      type: 'button',
      class: 'picker-tab',
      role: 'tab',
      id: searchTabId,
      'aria-selected': 'true',
      'aria-controls': searchPaneId,
      onclick: () => setMode('search'),
    },
    '选择已有成员',
  );
  const newTab = h(
    'button',
    {
      type: 'button',
      class: 'picker-tab',
      role: 'tab',
      id: newTabId,
      'aria-selected': 'false',
      'aria-controls': newPaneId,
      onclick: () => setMode('new'),
    },
    '新建成员',
  );

  const searchPane = h(
    'div',
    {
      class: 'picker-pane',
      role: 'tabpanel',
      id: searchPaneId,
      'aria-labelledby': searchTabId,
    },
    picker.node,
  );
  const newPane = h(
    'div',
    {
      class: 'picker-pane',
      role: 'tabpanel',
      id: newPaneId,
      'aria-labelledby': newTabId,
      hidden: true,
    },
    h(
      'div',
      { class: 'form-grid cols-2' },
      field('姓名', nameInput),
      field('性别', sexInput),
    ),
    field('出生年（可选）', birthYearInput),
    h('p', { class: 'hint' }, '新建成员只需姓名与性别；详细资料之后可在其详情页补充。'),
  );

  function setMode(next) {
    mode = next;
    searchTab.setAttribute('aria-selected', String(mode === 'search'));
    newTab.setAttribute('aria-selected', String(mode === 'new'));
    searchPane.hidden = mode !== 'search';
    newPane.hidden = mode !== 'new';
    onModeChange?.(mode);
    (mode === 'new' ? nameInput : picker).focus?.();
  }

  function read() {
    if (mode === 'search') {
      const existingId = picker.selectedId;
      if (existingId === null) {
        throw new Error('请从已有成员中选一位，或切换到「新建成员」');
      }
      return { existingId };
    }

    const name = nameInput.value.trim();
    if (!name) {
      nameInput.focus();
      throw new Error('请填写新成员的姓名');
    }
    const profile = { name, sex: sexInput.value };
    const birthText = birthYearInput.value.trim();
    if (birthText) {
      const year = Number(birthText);
      if (!Number.isInteger(year) || year <= 0) {
        birthYearInput.focus();
        throw new Error('出生年应为整数年份，如 1925');
      }
      profile.birth = { year };
    }
    return { newPerson: profile };
  }

  return {
    node: h(
      'div',
      { class: 'person-source' },
      h('div', { class: 'picker-tabs', role: 'tablist', 'aria-label': '成员来源' }, searchTab, newTab),
      searchPane,
      newPane,
    ),
    get mode() {
      return mode;
    },
    read,
    setMode,
  };
}

/** 添加上/更换父亲或母亲。replace=true 时原子替换该角色下的全部父母边。 */
export function openParentDialog({ childId, role, replace = false, onSaved, onError }) {
  const child = personById(childId);
  if (!child) {
    onError?.('找不到这位成员，可能已被删除');
    return;
  }
  const roleName = roleFullLabel(role);
  const error = errorBar();
  const allParents = parentsOf(childId);
  const existing = allParents.filter((link) => link.role === role);
  const oppositeParents = allParents
    .filter((link) => link.role !== role)
    .map((link) => link.parent);
  const existingNames = existing
    .map((link) => personById(link.parent)?.name)
    .filter(Boolean);

  // 添加时排除所有已有父母（同一条边会重复，另一角色会变成「既是父又是母」）；
  // 更换时保留当前同角色家长（允许只改关系性质），但排除另一角色家长。
  const excludeIds = replace
    ? [childId, ...oppositeParents]
    : [childId, ...allParents.map((link) => link.parent)];
  const source = createPersonSource({
    excludeIds,
    newSex: role === 'father' ? 'male' : 'female',
    onModeChange: () => error.hide(),
  });

  const kindInput = selectInput(
    'parent_kind',
    RELATION_KINDS.map((kind) => [kind, kindLabel(kind)]),
    'biological',
  );

  const hint =
    replace && existingNames.length > 0
      ? `将替换「${child.name}」现有的${roleName}：${existingNames.join('、')}。该角色下原有的父母关系会全部解除，再连到下面选择（或新建）的成员。`
      : `为「${child.name}」${replace ? '更换' : '添加'}${roleName}。可选已有成员，也可现场新建；新建只需姓名、性别与可选的出生年。`;

  const body = h(
    'div',
    { class: 'form-body relation-body' },
    h('p', { class: 'hint' }, hint),
    error.node,
    source.node,
    h('div', { class: 'form-grid cols-2' }, field('关系性质', kindInput)),
  );

  const save = async () => {
    const picked = await source.read();
    const payload = {
      kind: kindInput.value,
      ...(picked.existingId ? { parent_id: picked.existingId } : { new_parent: picked.newPerson }),
    };
    // PUT 的 role 在路径里；POST 才放在 body 里。
    return replace ? api.setParent(childId, role, payload) : api.addParent(childId, { role, ...payload });
  };

  openDialog({
    title: `${replace ? '更换' : '添加'}${roleName}`,
    body,
    actions: [
      { label: '取消', onClick: closeDialog },
      {
        label: replace ? '更换' : '添加',
        primary: true,
        onClick: submitAction({
          error,
          save,
          onSaved: (result) => onSaved?.(result, `${replace ? '已更换' : '已添加'}${roleName}`),
          onError,
        }),
      },
    ],
  });
}

/** 添加或编辑配偶关系。编辑时锁定配偶，只改关系资料（PUT 整条提交）。 */
export function openSpouseDialog({ personId, partnership = null, onSaved, onError }) {
  const person = personById(personId);
  if (!person) {
    onError?.('找不到这位成员，可能已被删除');
    return;
  }
  const editing = Boolean(partnership?.id);
  const otherId = editing ? spouseIdOf(partnership, personId) : null;
  const other = otherId === null ? null : personById(otherId);
  const error = errorBar();

  const kindInput = selectInput(
    'partnership_kind',
    PARTNERSHIP_KINDS.map((kind) => [kind, partnershipKindLabel(kind)]),
    partnership?.kind ?? 'married',
  );
  const start = dateEditor('开始', 'partner_start', partnership?.start_date ?? null);
  const end = dateEditor('结束', 'partner_end', partnership?.end_date ?? null);
  const place = placePicker({
    selectedId: partnership?.place ?? null,
    ariaLabel: '婚姻地点',
    placeholder: '选择婚姻地点：省 / 市 / 区县，可补充详细地址',
  });
  const noteInput = h(
    'textarea',
    {
      name: 'partnership_note',
      rows: 2,
      placeholder: '备注：如「民国三十七年离异」',
      'aria-label': '备注',
    },
    partnership?.note ?? '',
  );

  let source = null;
  if (!editing) {
    const existingSpouseIds = partnershipsOf(personId)
      .map((each) => spouseIdOf(each, personId))
      .filter((id) => id !== null);
    source = createPersonSource({
      excludeIds: [personId, ...existingSpouseIds],
      newSex: person.sex === 'male' ? 'female' : person.sex === 'female' ? 'male' : 'unknown',
      onModeChange: () => error.hide(),
    });
  }

  const hint = editing
    ? `编辑「${person.name}」与「${other?.name ?? '（成员已删除）'}」的配偶关系。编辑时不能更换配偶，只能修改关系资料。`
    : `为「${person.name}」添加配偶。可选已有成员，也可现场新建；新建只需姓名、性别与可选的出生年。`;

  const locked = editing
    ? h(
        'div',
        { class: 'relation-target' },
        h('span', { class: 'relation-target-label' }, '配偶'),
        h('strong', {}, other?.name ?? '（成员已删除）'),
        h('span', { class: 'muted' }, '编辑时锁定'),
      )
    : null;

  const body = h(
    'div',
    { class: 'form-body relation-body' },
    h('p', { class: 'hint' }, hint),
    error.node,
    locked,
    source?.node,
    h('div', { class: 'form-grid cols-2' }, field('关系类型', kindInput)),
    h('p', { class: 'hint' }, '日期只填年份即可；离异或分居时填结束日期，开始/结束可留空。'),
    h('div', { class: 'date-stack' }, start.node, end.node),
    labeledField('地点（可选）', place.node),
    field('备注', noteInput),
  );

  const save = async () => {
    const picked = editing ? null : await source.read();
    const startDate = start.read();
    const endDate = end.read();
    if (startDate && endDate && endDate.year < startDate.year) {
      throw new Error('结束年份不能早于开始年份');
    }
    const placeId = await place.read();
    const profile = {
      kind: kindInput.value,
      start_date: startDate,
      end_date: endDate,
      place: placeId,
      note: noteInput.value.trim() || null,
    };
    if (editing) return api.updatePartnership(partnership.id, profile);
    return api.addSpouse(personId, {
      ...(picked.existingId ? { spouse_id: picked.existingId } : { new_spouse: picked.newPerson }),
      ...profile,
    });
  };

  openDialog({
    title: editing ? '编辑配偶关系' : '添加配偶',
    body,
    actions: [
      { label: '取消', onClick: closeDialog },
      {
        label: editing ? '保存' : '添加',
        primary: true,
        onClick: submitAction({
          error,
          save,
          onSaved: (result) => onSaved?.(result, editing ? '已保存配偶关系' : '已添加配偶'),
          onError,
        }),
      },
    ],
  });
}

/** 添加子女：可选已有/新建，可同时连上另一位家长（来自当前人物的配偶）。 */
export function openChildDialog({ parentId, onSaved, onError }) {
  const parent = personById(parentId);
  if (!parent) {
    onError?.('找不到这位成员，可能已被删除');
    return;
  }
  const error = errorBar();

  // 已经和当前人物有亲子关系的孩子不再出现在候选里，避免重复连边报错。
  const source = createPersonSource({
    excludeIds: [parentId, ...childrenOf(parentId)],
    newSex: 'unknown',
    onModeChange: () => error.hide(),
  });

  // 与后端推断保持一致：本身性别已知就按性别；未记时看另一位家长——
  // 对方是男，当前默认记母亲；对方是女或未知，当前默认记父亲。
  const defaultRole = (coParentId) => {
    if (parent.sex === 'male') return 'father';
    if (parent.sex === 'female') return 'mother';
    // <select> 的 value 是字符串，personById 的索引键是数字 id。
    const selected = coParentId ? personById(Number(coParentId)) : null;
    return selected?.sex === 'male' ? 'mother' : 'father';
  };

  const roleInput = selectInput(
    'parent_role',
    [
      ['father', '父亲'],
      ['mother', '母亲'],
    ],
    defaultRole(null),
  );
  const kindInput = selectInput(
    'child_kind',
    RELATION_KINDS.map((kind) => [kind, kindLabel(kind)]),
    'biological',
  );

  // 「另一位家长」直接来自当前人物的配偶；同一个人只列一次。
  const partners = [];
  const seen = new Set();
  for (const partnership of partnershipsOf(parentId)) {
    const spouseId = spouseIdOf(partnership, parentId);
    if (spouseId === null || seen.has(spouseId)) continue;
    const spouse = personById(spouseId);
    if (!spouse) continue;
    seen.add(spouseId);
    partners.push({ person: spouse, kind: partnership.kind });
  }

  let coParentSelect = null;
  let roleTouched = false;
  const coParentHint = h('p', { class: 'hint co-parent-hint', hidden: true });
  function updateCoParentHint() {
    if (!coParentSelect) return;
    if (!coParentSelect.value) {
      coParentHint.hidden = true;
      coParentHint.textContent = '';
      return;
    }
    coParentHint.hidden = false;
    coParentHint.textContent = `另一位家长将记为孩子的${roleFullLabel(oppositeRole(roleInput.value))}（与「我的身份」相反）。`;
  }

  let identityFields;
  if (partners.length > 0) {
    coParentSelect = h(
      'select',
      { name: 'co_parent' },
      h('option', { value: '' }, '暂不指定'),
      partners.map(({ person, kind }) =>
        h('option', { value: person.id }, `${person.name}（${partnershipKindLabel(kind)}）`),
      ),
    );
    coParentSelect.addEventListener('change', () => {
      // 只有本身性别未记时才自动跟随另一位家长；已明确性别或用户手动改过身份时不覆盖。
      if (parent.sex === 'unknown' && !roleTouched) {
        roleInput.value = defaultRole(coParentSelect.value || null);
      }
      updateCoParentHint();
    });
    roleInput.addEventListener('change', () => {
      roleTouched = true;
      updateCoParentHint();
    });
    identityFields = h(
      'div',
      { class: 'co-parent-field' },
      h(
        'div',
        { class: 'form-grid cols-2' },
        field('另一位家长', coParentSelect),
        field('我的身份', roleInput),
      ),
      coParentHint,
    );
  } else {
    identityFields = h(
      'div',
      { class: 'form-stack' },
      h('div', { class: 'form-grid cols-2' }, field('我的身份', roleInput)),
      h(
        'p',
        { class: 'hint' },
        '当前人物还没有记录配偶，因此只先连上你这一条亲子关系；之后可在详情页添加配偶。',
      ),
    );
  }

  const hint = `为「${parent.name}」添加子女。可选已有成员，也可现场新建；新建只需姓名、性别与可选的出生年。`;

  const body = h(
    'div',
    { class: 'form-body relation-body' },
    h('p', { class: 'hint' }, hint),
    error.node,
    source.node,
    identityFields,
    h('div', { class: 'form-grid cols-2' }, field('关系性质', kindInput)),
  );

  const save = async () => {
    const picked = await source.read();
    const coParentId = coParentSelect && coParentSelect.value ? Number(coParentSelect.value) : null;
    if (coParentId !== null && picked.existingId === coParentId) {
      throw new Error('孩子与另一位家长不能是同一人');
    }
    const payload = {
      role: roleInput.value,
      kind: kindInput.value,
      ...(picked.existingId ? { child_id: picked.existingId } : { new_child: picked.newPerson }),
    };
    if (coParentId !== null) payload.co_parent_id = coParentId;
    return api.addChild(parentId, payload);
  };

  openDialog({
    title: '添加子女',
    body,
    actions: [
      { label: '取消', onClick: closeDialog },
      {
        label: '添加',
        primary: true,
        onClick: submitAction({
          error,
          save,
          onSaved: (result) => onSaved?.(result, '已添加子女'),
          onError,
        }),
      },
    ],
  });
}
