// 录谱表单。
//
// 三个表单（成员 / 事件 / 房）共用同一套模态外壳、日期编辑器与地点选择器。
// 表单是"整份提交"：PUT 会替换整条记录，所以字段清空就是真的清空——
// 这和接口语义一致，也避免"改了没生效"的错觉。
//
// 现代字段优先：姓名、性别、生卒、地点、简介是首屏；字、号、字辈、排行、世次
// 收进折叠的「传统谱牒字段（可选）」，但输入框始终在 DOM 里，保存时原样提交，
// 不会因为折叠而丢数据。

import { h, field } from './dom.js';
import {
  store,
  personById,
  EVENT_KINDS,
  eventKindLabel,
  kindLabel,
  RELATION_KINDS,
  branchName,
  sexLabel,
  lifeSpan,
} from './store.js';
import { api } from './api.js';
import { closeDialog, errorBar, openDialog, submitAction } from './dialog.js';
import {
  placePicker,
  loadAdmin,
  resolveAdminPath,
  nearestCountyInAdmin,
  adminChain,
  selectionCenter,
  createAdminCascade,
  createPlaceMiniMap,
  maplibreAvailable,
  zoomForPrecision,
} from './place.js';

/** 地点选择器不是原生 input，不能套在 <label> 里（点建议项会反复聚焦）；用带 aria-label 的 div.field。 */
function labeledField(labelText, control) {
  return h('div', { class: 'field' }, h('span', {}, labelText), control);
}

function formSection(title, ...children) {
  return h(
    'section',
    { class: 'form-section' },
    title ? h('h3', { class: 'form-section-title' }, title) : null,
    ...children,
  );
}

/** 生成带当前值的下拉框；用 .value 回填，选项顺序与值一一对应。 */
function selectInput(name, options, value) {
  const node = h(
    'select',
    { name },
    options.map(([optionValue, label]) => h('option', { value: optionValue }, label)),
  );
  node.value = value ?? '';
  return node;
}

const toInt = (value) => (value === '' || value === null || value === undefined ? null : Number(value));

/** 相对人的下拉标签：姓名（第 X 世 · 性别 · 生卒）。传统字段关闭时不显示世次。 */
function relativeOptionLabel(person) {
  const bits = [
    store.showTraditional && person.generation ? `第${person.generation}世` : '',
    person.sex === 'unknown' ? '' : sexLabel(person.sex),
    lifeSpan(person),
  ].filter(Boolean);
  return bits.length > 0 ? `${person.name}（${bits.join(' · ')}）` : person.name;
}

/** 下拉候选：按世次、出生年排，未知的放最后。 */
function sortedPersons() {
  return [...store.persons].sort(
    (a, b) =>
      (a.generation ?? 9999) - (b.generation ?? 9999) ||
      (a.birth?.year ?? 9999) - (b.birth?.year ?? 9999) ||
      a.id - b.id,
  );
}

function relativeSelect(name) {
  return h(
    'select',
    { name },
    h('option', { value: '' }, '（暂不指定）'),
    sortedPersons().map((person) => h('option', { value: person.id }, relativeOptionLabel(person))),
  );
}

export function openPersonEditor({ personId = null, onSaved, onError }) {
  const person = personId ? personById(personId) : null;
  if (personId && !person) {
    onError?.('找不到这位成员，可能已被删除');
    return;
  }
  const creating = !person;
  const error = errorBar();

  // ── 现代字段 ────────────────────────────────────────
  const nameInput = h('input', {
    name: 'name',
    type: 'text',
    value: person?.name ?? '',
    required: true,
    maxlength: 64,
    placeholder: '姓名',
    autocomplete: 'off',
  });
  const sexInput = selectInput(
    'sex',
    [
      ['unknown', '未填'],
      ['male', '男'],
      ['female', '女'],
    ],
    person?.sex ?? 'unknown',
  );
  const birth = dateEditor('出生', 'birth', person?.birth ?? null);
  const death = dateEditor('去世', 'death', person?.death ?? null);

  const birthPlace = placePicker({
    selectedId: person?.birth_place ?? null,
    ariaLabel: '出生地',
    placeholder: '选择出生地：省 / 市 / 区县，可补充详细地址',
  });
  const deathPlace = placePicker({
    selectedId: person?.death_place ?? null,
    ariaLabel: '去世地',
    placeholder: '选择去世地：省 / 市 / 区县，可补充详细地址',
  });
  const burialPlace = placePicker({
    selectedId: person?.burial_place ?? null,
    ariaLabel: '安葬地',
    placeholder: '选择安葬地：省 / 市 / 区县，可补充详细地址',
  });

  const noteInput = h(
    'textarea',
    {
      name: 'note',
      rows: 4,
      placeholder: '事略：谱书里附在此人名下的简介、生平事迹',
      'aria-label': '简介 / 事略',
    },
    person?.note ?? '',
  );

  // ── 传统字段：始终在 DOM 里，默认折叠 ────────────────
  const generationInput = h('input', {
    name: 'generation',
    type: 'number',
    min: 1,
    value: person?.generation ?? '',
    placeholder: '第几世',
  });
  const generationCharInput = h('input', {
    name: 'generation_char',
    type: 'text',
    maxlength: 4,
    value: person?.generation_char ?? '',
    placeholder: '如「德」',
  });
  const rankInput = h('input', {
    name: 'generation_rank',
    type: 'number',
    value: person?.generation_rank ?? '',
    placeholder: '排行',
  });
  const courtesyInput = h('input', {
    name: 'courtesy_name',
    type: 'text',
    maxlength: 64,
    value: person?.courtesy_name ?? '',
    placeholder: '字',
  });
  const artInput = h('input', {
    name: 'art_name',
    type: 'text',
    maxlength: 64,
    value: person?.art_name ?? '',
    placeholder: '号',
  });

  const traditional = h(
    'details',
    { class: 'traditional-fields', open: store.showTraditional ? true : null },
    h('summary', {}, '传统谱牒字段（可选）'),
    h('p', { class: 'hint' }, '世次、字辈、排行、字、号属于传统谱牒记法；默认收起，已有数据会原样保留。'),
    h(
      'div',
      { class: 'form-grid cols-3' },
      field('世次', generationInput),
      field('字辈', generationCharInput),
      field('排行', rankInput),
      field('字', courtesyInput),
      field('号', artInput),
    ),
  );

  // ── 新建时可顺带选家庭关系（已有成员） ──────────────
  let fatherSelect = null;
  let motherSelect = null;
  let spouseSelect = null;
  let relativesSection = null;
  if (creating) {
    const hasPeople = store.persons.length > 0;
    if (hasPeople) {
      fatherSelect = relativeSelect('father');
      motherSelect = relativeSelect('mother');
      spouseSelect = relativeSelect('spouse');
      relativesSection = formSection(
        '家庭关系（可选）',
        h(
          'div',
          { class: 'form-grid cols-3' },
          field('父亲', fatherSelect),
          field('母亲', motherSelect),
          field('配偶', spouseSelect),
        ),
        h(
          'p',
          { class: 'hint' },
          '这里只能选择已有成员；如需现场新建父母或配偶，保存后可在此人详情页添加。',
        ),
      );
    } else {
      relativesSection = formSection(
        '家庭关系（可选）',
        h('p', { class: 'hint' }, '谱里还没有其他成员；保存后可在详情页添加父母、配偶与子女。'),
      );
    }
  }

  const body = h(
    'div',
    { class: 'form-body editor-body' },
    error.node,
    formSection(
      '基本信息',
      h('div', { class: 'form-grid cols-2' }, field('姓名', nameInput), field('性别', sexInput)),
    ),
    formSection(
      '生卒',
      h('div', { class: 'date-stack' }, birth.node, death.node),
      h('p', { class: 'hint' }, '日期只填年份即可；月、日可留空，农历/年号原文可选填。'),
    ),
    formSection(
      '地点',
      h(
        'div',
        { class: 'form-stack' },
        labeledField('出生地', birthPlace.node),
        labeledField('去世地', deathPlace.node),
        labeledField('安葬地', burialPlace.node),
      ),
      h(
        'p',
        { class: 'hint' },
        '按「省 → 市 → 区县」选择，可补充详细地址或地图选点；古地名写进「历史地名 / 别称」，旧地点也可在「已有地点」中复用。',
      ),
    ),
    formSection('简介 / 事略', noteInput),
    relativesSection,
    traditional,
  );

  const readRelations = () => {
    if (!creating || !fatherSelect) return { fatherId: null, motherId: null, spouseId: null };
    const fatherId = fatherSelect.value ? Number(fatherSelect.value) : null;
    const motherId = motherSelect.value ? Number(motherSelect.value) : null;
    const spouseId = spouseSelect.value ? Number(spouseSelect.value) : null;
    if (fatherId && motherId && fatherId === motherId) {
      throw new Error('父亲与母亲不能是同一位成员');
    }
    if (spouseId && (spouseId === fatherId || spouseId === motherId)) {
      throw new Error('配偶不能同时是父母中的一位');
    }
    return { fatherId, motherId, spouseId };
  };

  const save = async () => {
    if (!nameInput.value.trim()) throw new Error('姓名不能为空');

    const birthDate = birth.read();
    const deathDate = death.read();
    if (birthDate && deathDate && deathDate.year < birthDate.year) {
      throw new Error('去世年份不能早于出生年份');
    }
    const relations = readRelations();

    // 地点最后解析：前面的校验失败时不要先在库里建出一串新地点。
    const birthPlaceId = await birthPlace.read();
    const deathPlaceId = await deathPlace.read();
    const burialPlaceId = await burialPlace.read();

    const profile = {
      name: nameInput.value.trim(),
      sex: sexInput.value,
      generation: toInt(generationInput.value),
      generation_char: generationCharInput.value.trim() || null,
      generation_rank: toInt(rankInput.value),
      courtesy_name: courtesyInput.value.trim() || null,
      art_name: artInput.value.trim() || null,
      birth: birthDate,
      death: deathDate,
      birth_place: birthPlaceId,
      death_place: deathPlaceId,
      burial_place: burialPlaceId,
      note: noteInput.value.trim() || null,
    };

    if (!creating) {
      const saved = await api.updatePerson(personId, profile);
      return { saved, warnings: [], creating: false };
    }

    const saved = await api.createPerson(store.genealogyId, profile);

    // 成员已经落库；家庭关系逐个连。某个关系失败不回滚人物（删除仅族长），
    // 而是把失败原因带回给调用方，让用户刷新后到详情页补。
    const warnings = [];
    if (relations.fatherId) {
      try {
        await api.addParent(saved.id, {
          parent_id: relations.fatherId,
          role: 'father',
          kind: 'biological',
        });
      } catch (caught) {
        warnings.push(`父亲未连上（${caught.message}）`);
      }
    }
    if (relations.motherId) {
      try {
        await api.addParent(saved.id, {
          parent_id: relations.motherId,
          role: 'mother',
          kind: 'biological',
        });
      } catch (caught) {
        warnings.push(`母亲未连上（${caught.message}）`);
      }
    }
    if (relations.spouseId) {
      try {
        await api.addSpouse(saved.id, { spouse_id: relations.spouseId, kind: 'married' });
      } catch (caught) {
        warnings.push(`配偶未连上（${caught.message}）`);
      }
    }
    return { saved, warnings, creating: true };
  };

  formDialog(
    creating ? '添加成员' : `编辑 · ${person.name}`,
    body,
    creating ? '添加' : '保存',
    submitAction({
      error,
      save,
      onSaved: (result) =>
        onSaved?.(result.saved, { warnings: result.warnings, creating: result.creating }),
      onError,
    }),
  );
}

export function openEventEditor({ personId = null, event = null, onSaved, onError }) {
  const editing = Boolean(event?.id);
  const ownerId = personId ?? event?.person_id ?? null;
  const person = ownerId ? personById(ownerId) : null;
  const error = errorBar();

  const kindInput = selectInput(
    'kind',
    EVENT_KINDS.map((kind) => [kind, eventKindLabel(kind)]),
    event?.kind ?? 'migration',
  );
  const date = dateEditor('日期', 'event', event?.date ?? null);
  const place = placePicker({
    selectedId: event?.place ?? null,
    ariaLabel: '事件地点',
    placeholder: '选择事件地点：省 / 市 / 区县，可补充详细地址',
  });
  const titleInput = h('input', {
    name: 'title',
    type: 'text',
    maxlength: 128,
    value: event?.title ?? '',
    placeholder: '如「迁居吉安」',
    autocomplete: 'off',
  });
  const descriptionInput = h(
    'textarea',
    {
      name: 'description',
      rows: 3,
      placeholder: '细节：谁同行、为什么走、路上发生了什么',
      'aria-label': '描述',
    },
    event?.description ?? '',
  );
  // 同一天内多件事的叙事顺序；编辑时保留原值，不因为改标题而被清零。
  const storyOrder = event?.story_order ?? 0;

  const body = h(
    'div',
    { class: 'form-body editor-body' },
    h(
      'p',
      { class: 'hint' },
      editing
        ? `修改「${person?.name ?? ''}」的一条事件。`
        : `为「${person?.name ?? ''}」记一件事。有地点的事件才会出现在故事地图上。`,
    ),
    error.node,
    h(
      'div',
      { class: 'form-grid cols-2' },
      field('类型', kindInput),
      field('标题', titleInput),
    ),
    date.node,
    labeledField('地点', place.node),
    field('描述', descriptionInput),
  );

  const save = async () => {
    const profile = {
      kind: kindInput.value,
      date: date.read(),
      place: await place.read(),
      title: titleInput.value.trim() || null,
      description: descriptionInput.value.trim() || null,
      story_order: storyOrder,
    };
    return editing ? api.updateEvent(event.id, profile) : api.createEvent(ownerId, profile);
  };

  formDialog(
    editing ? '编辑事件' : '记一件事',
    body,
    editing ? '保存' : '记下',
    submitAction({
      error,
      save,
      onSaved: (saved) => onSaved?.(saved, editing ? '已保存事件' : '已记下这件事'),
      onError,
    }),
  );
}

/** 把某人定成房祖，建一房。 */
export function openBranchDialog({ founder, onSaved, onError }) {
  const person = personById(founder);
  const error = errorBar();

  const name = h('input', {
    name: 'branch_name',
    type: 'text',
    placeholder: '如「长房」「三房」「三公派下」',
    autocomplete: 'off',
  });
  name.value = person ? `${person.name}派下` : '';
  const parent = selectInput(
    'parent_branch',
    [['', '（一级房）'], ...store.branches.map((branch) => [String(branch.id), branchName(branch.id)])],
    '',
  );

  const save = async () => {
    if (!name.value.trim()) throw new Error('房名不能为空');
    return api.createBranch(store.genealogyId, {
      name: name.value.trim(),
      founder,
      parent: parent.value ? Number(parent.value) : null,
    });
  };

  openDialog({
    title: '设为房祖',
    body: h(
      'div',
      { class: 'form-body' },
      h(
        'p',
        { class: 'hint' },
        `以「${person?.name ?? ''}」为房祖建一房：他本人及其后代自动归入，之后建世系的孩子会跟随父亲。`,
      ),
      error.node,
      h('div', { class: 'form-grid cols-2' }, field('房名', name), field('上级房', parent)),
    ),
    actions: [
      { label: '取消', onClick: closeDialog },
      {
        label: '建这房',
        primary: true,
      onClick: submitAction({ error, save, onSaved: (saved) => onSaved?.(saved), onError }),
      },
    ],
  });
}

// ── 地点资料弹窗 ───────────────────────────────────────
//
// 旧版只改坐标与精度；现在整条地点资料都可以在这里修：
// 历史地名/别称、今地名、省市区级联、详细地址、经纬度 + inline 地图点选、精度、备注。
//
// 两个“按原样保留”的约定：
//   - 用户没动行政区（cascadeTouched=false）→ 保存时沿用原 place 的 codes/names；
//     无 codes 时按坐标推断出来的回填只是帮助填写，不点选就不会写回 codes。
//   - 只移动/手输坐标 → 其余字段原样提交（改动只落在 lat/lng/precision 上）。

const PLACE_PRECISION_OPTIONS = [
  ['unknown', '尚未定位'],
  ['province', '省级质心'],
  ['prefecture', '地级市'],
  ['county', '县级'],
  ['site', '具体地点（村/祠堂/坟山）'],
];
const PLACE_PRECISION_VALUES = PLACE_PRECISION_OPTIONS.map(([value]) => value);

const roundCoord6 = (value) => Math.round(Number(value) * 1e6) / 1e6;
const coordText = (value) => String(roundCoord6(value));
const placeText = (value) =>
  typeof value === 'string' ? value.trim() : value === null || value === undefined ? '' : String(value).trim();
const nameNode = (value) => {
  const name = placeText(value);
  return name ? { name } : null;
};

function placeCoordPair(lat, lng) {
  const la = lat === null || lat === undefined || lat === '' ? null : Number(lat);
  const ln = lng === null || lng === undefined || lng === '' ? null : Number(lng);
  if (la === null || ln === null || !Number.isFinite(la) || !Number.isFinite(ln)) return null;
  if (la < -90 || la > 90 || ln < -180 || ln > 180) return null;
  return { lat: la, lng: ln };
}

export function openPlaceDialog({ place, onSaved, onError }) {
  if (!place) {
    onError?.('找不到地点资料，可能已被删除');
    return;
  }
  const original = place;
  const originalCodes = {
    province_code: original.province_code ?? null,
    city_code: original.city_code ?? null,
    county_code: original.county_code ?? null,
  };
  const hadCodes = Boolean(originalCodes.province_code || originalCodes.city_code || originalCodes.county_code);
  const initialLatLng = placeCoordPair(original.lat, original.lng);
  const initialPrecision = PLACE_PRECISION_VALUES.includes(original.precision) ? original.precision : 'unknown';
  const error = errorBar();

  let cascadeTouched = false;
  let modernTouched = false;
  let cascade = null;
  let miniMap = null;
  let dialog = null;
  let observer = null;
  let disposed = false;

  // 行政区加载前的回退选择（用于「今地名」自动生成）；加载成功后换成真正的节点。
  let fallbackSelection = {
    province: originalCodes.province_code
      ? { code: originalCodes.province_code, name: original.province_name ?? '', center: null }
      : null,
    city: originalCodes.city_code ? { code: originalCodes.city_code, name: original.city_name ?? '', center: null } : null,
    county: originalCodes.county_code
      ? { code: originalCodes.county_code, name: original.county_name ?? '', center: null }
      : null,
  };

  const initialDetail = typeof original.detail === 'string' ? original.detail : '';
  const initialChain = adminChain(
    nameNode(original.province_name),
    nameNode(original.city_name),
    nameNode(original.county_name),
  );
  const initialModern =
    (typeof original.modern_name === 'string' && original.modern_name.trim()) || initialChain + initialDetail;

  // ── 名称 / 地址 ──────────────────────────────────────
  const historicalInput = h('input', {
    name: 'place_historical',
    type: 'text',
    maxlength: 128,
    value: original.historical_name ?? '',
    placeholder: '如：江西吉安府庐陵县（留空则自动用今地名）',
    autocomplete: 'off',
    'aria-label': '历史地名 / 别称',
  });
  const modernInput = h('input', {
    name: 'place_modern',
    type: 'text',
    maxlength: 128,
    value: initialModern,
    placeholder: '如：江西省吉安市吉安县敦厚镇某村',
    autocomplete: 'off',
    'aria-label': '今地名',
  });
  modernInput.addEventListener('input', () => {
    modernTouched = true;
  });
  const detailInput = h('input', {
    name: 'place_detail',
    type: 'text',
    maxlength: 256,
    value: initialDetail,
    placeholder: '村 / 街道 / 门牌 / 自然村（可选）',
    autocomplete: 'off',
    'aria-label': '详细地址',
  });
  const noteInput = h(
    'textarea',
    {
      name: 'place_note',
      rows: 3,
      maxlength: 1000,
      placeholder: '备注：如「祖屋已拆」「坐标由后人回忆」（可选）',
      'aria-label': '备注',
    },
    original.note ?? '',
  );

  // ── 坐标 / 精度 ──────────────────────────────────────
  const latInput = h('input', {
    name: 'place_lat',
    type: 'number',
    step: '0.000001',
    min: '-90',
    max: '90',
    inputmode: 'decimal',
    value: initialLatLng ? String(initialLatLng.lat) : '',
    placeholder: '如 27.1130',
    'aria-label': '纬度',
  });
  const lngInput = h('input', {
    name: 'place_lng',
    type: 'number',
    step: '0.000001',
    min: '-180',
    max: '180',
    inputmode: 'decimal',
    value: initialLatLng ? String(initialLatLng.lng) : '',
    placeholder: '如 114.9860',
    'aria-label': '经度',
  });
  const precisionInput = selectInput('place_precision', PLACE_PRECISION_OPTIONS, initialPrecision);
  const clearCoordsButton = h('button', { type: 'button', class: 'ghost small plc-coord-clear' }, '清除坐标');
  const coordsHint = h(
    'span',
    { class: 'plc-coord-hint' },
    '点击地图会放置定位点并把精度设为「具体地点」；也可以直接输入经纬度，再选择精度。',
  );

  // ── 行政区级联 / 地图 ────────────────────────────────
  const cascadeHost = h('div', { class: 'plc-dialog-cascade' }, h('p', { class: 'plc-admin-loading' }, '正在加载行政区划数据…'));
  const inferHint = h('p', { class: 'plc-infer-hint', hidden: true });
  const mapCanvas = h('div', { class: 'plc-dialog-map', role: 'application', 'aria-label': '地点地图：点击放置定位点' });
  const mapFallback = h(
    'p',
    { class: 'plc-map-fallback', hidden: true },
    '地图组件未加载（maplibre），暂时不能在地图上点选；仍可在下方手动填写经纬度与精度。',
  );

  /** 今地名自动生成：动过行政区（或原地点本来就有行政区）时才用行政区链，避免把推断结果当作既定事实。 */
  function autoModern(selection = null) {
    if (modernTouched) return;
    const current = selection ?? (cascade ? cascade.getSelection() : fallbackSelection);
    const chain =
      cascadeTouched || hadCodes
        ? adminChain(current?.province ?? null, current?.city ?? null, current?.county ?? null)
        : '';
    const detailText = detailInput.value.trim();
    if (chain || !modernInput.value.trim()) modernInput.value = chain + detailText;
  }

  /** 级联改动：自动更新今地名、坐标与地图；清空级联时按“只清行政区、保留坐标”处理。 */
  function handleCascadeChange(selection, meta) {
    const reason = meta?.reason ?? 'select';
    // 只点了某级 chip 打开重选列表、还没真正选择：不记作修改；若不选就保存，沿用原行政区字段。
    if (reason === 'open-level') return;
    cascadeTouched = true;
    inferHint.hidden = true;
    autoModern(selection);
    const center = selectionCenter(selection.province, selection.city, selection.county);
    if (center) {
      latInput.value = coordText(center.lat);
      lngInput.value = coordText(center.lng);
      precisionInput.value = center.precision;
      if (miniMap) miniMap.setPoint(center.lat, center.lng, { fly: true });
    }
    if (reason === 'select' && meta?.level === 'county') {
      try {
        detailInput.focus({ preventScroll: false });
      } catch {
        // 焦点不是关键路径。
      }
    }
  }

  detailInput.addEventListener('input', () => {
    autoModern(cascade ? cascade.getSelection() : fallbackSelection);
  });

  function syncMapFromInputs(fly) {
    const point = placeCoordPair(latInput.value, lngInput.value);
    if (point && miniMap) miniMap.setPoint(point.lat, point.lng, { fly });
  }
  latInput.addEventListener('input', () => syncMapFromInputs(false));
  lngInput.addEventListener('input', () => syncMapFromInputs(false));
  latInput.addEventListener('change', () => syncMapFromInputs(true));
  lngInput.addEventListener('change', () => syncMapFromInputs(true));
  clearCoordsButton.addEventListener('click', () => {
    latInput.value = '';
    lngInput.value = '';
    precisionInput.value = 'unknown';
    if (miniMap) miniMap.clearPoint();
    error.hide();
  });

  // ── 保存 ────────────────────────────────────────────
  const save = async () => {
    if (cascade) cascade.commitPending();

    const latText = latInput.value.trim();
    const lngText = lngInput.value.trim();
    if ((latText === '') !== (lngText === '')) throw new Error('纬度和经度要么都填，要么都不填');
    let latValue = null;
    let lngValue = null;
    if (latText !== '') {
      latValue = Number(latText);
      lngValue = Number(lngText);
      if (!Number.isFinite(latValue) || !Number.isFinite(lngValue)) throw new Error('经纬度应为数字');
      if (latValue < -90 || latValue > 90) throw new Error('纬度应在 -90 到 90 之间');
      if (lngValue < -180 || lngValue > 180) throw new Error('经度应在 -180 到 180 之间');
      if (precisionInput.value === 'unknown') {
        throw new Error('填了坐标就要选择精度，或点「清除坐标」');
      }
    }

    const detailText = detailInput.value.trim();
    const currentSelection = cascade ? cascade.getSelection() : { province: null, city: null, county: null };
    let codes;
    let names;
    if (cascadeTouched) {
      codes = {
        province_code: currentSelection.province?.code ?? null,
        city_code: currentSelection.city?.code ?? null,
        county_code: currentSelection.county?.code ?? null,
      };
      names = {
        province_name: currentSelection.province?.name ?? null,
        city_name: currentSelection.city?.name ?? null,
        county_name: currentSelection.county?.name ?? null,
      };
    } else {
      // 没动行政区：原 place 有 codes 就原样保留；没有（含推断回填）则保持为空。
      codes = { ...originalCodes };
      names = {
        province_name: original.province_name ?? null,
        city_name: original.city_name ?? null,
        county_name: original.county_name ?? null,
      };
    }

    const chain = adminChain(nameNode(names.province_name), nameNode(names.city_name), nameNode(names.county_name));
    let modern = modernInput.value.trim();
    if (!modern) modern = chain + detailText;
    let historical = historicalInput.value.trim();
    if (!historical) historical = modern;
    if (!historical) {
      throw new Error('历史地名不能为空：请填写历史地名 / 别称，或选择省市区 / 填写今地名');
    }

    const profile = {
      historical_name: historical,
      modern_name: modern || null,
      province_code: codes.province_code,
      province_name: names.province_name,
      city_code: codes.city_code,
      city_name: names.city_name,
      county_code: codes.county_code,
      county_name: names.county_name,
      detail: detailText || null,
      lat: latValue,
      lng: lngValue,
      precision: latValue === null ? 'unknown' : precisionInput.value,
      note: noteInput.value.trim() || null,
    };

    if (!api || typeof api.updatePlace !== 'function') {
      throw new Error('当前无法保存地点：地点更新接口不可用，请刷新页面后重试');
    }
    let saved;
    try {
      saved = await api.updatePlace(original.id, profile);
    } catch (caught) {
      const message = String(caught?.message ?? '');
      if (!message || /failed to fetch|networkerror|load failed|network request failed|fetch/i.test(message)) {
        throw new Error('地点保存失败：网络连接异常，请检查网络后重试');
      }
      throw new Error(/^地点/.test(message) ? message : `地点保存失败：${message}`);
    }
    if (!saved || saved.id === null || saved.id === undefined) {
      throw new Error('地点保存失败：服务端返回的数据不完整');
    }
    store.places.set(saved.id, saved);
    return saved;
  };

  const body = h(
    'div',
    { class: 'form-body place-dialog-body' },
    h(
      'p',
      { class: 'hint' },
      '这里可以整条修正地点资料：旧地名、今地名、行政区、详细地址、坐标与精度。只改某一项时，其余字段会原样保留。',
    ),
    error.node,
    formSection(
      '名称',
      h(
        'div',
        { class: 'form-grid cols-2' },
        field('历史地名 / 别称', historicalInput),
        field('今地名', modernInput),
      ),
      h('p', { class: 'hint' }, '「历史地名 / 别称」留空时会自动用今地名补齐；今地名留空时会用「行政区链 + 详细地址」补齐。'),
    ),
    formSection(
      '标准行政区划',
      cascadeHost,
      inferHint,
      field('详细地址（村 / 街道 / 门牌 / 自然村）', detailInput),
      h(
        'p',
        { class: 'hint' },
        '没有行政区的旧地点会按坐标就近推断回填（仅作参考）；不改动行政区时保存不会写入这些 codes。',
      ),
    ),
    formSection(
      '坐标与地图',
      h('div', { class: 'plc-dialog-mapwrap' }, mapCanvas, mapFallback),
      h(
        'div',
        { class: 'form-grid cols-3 plc-coord-grid' },
        field('纬度', latInput),
        field('经度', lngInput),
        field('精度', precisionInput),
      ),
      h('div', { class: 'plc-coord-actions' }, clearCoordsButton, coordsHint),
    ),
    formSection('备注', noteInput),
  );

  dialog = openDialog({
    title: `地点 · ${original.historical_name}`,
    body,
    actions: [
      { label: '取消', onClick: closeDialog },
      {
        label: '保存',
        primary: true,
        onClick: submitAction({ error, save, onSaved: (saved) => onSaved?.(saved), onError }),
      },
    ],
  });
  if (!dialog) return;

  function disposeResources() {
    if (disposed) return;
    disposed = true;
    if (miniMap) {
      try {
        miniMap.destroy();
      } catch {
        // ignore
      }
    }
    miniMap = null;
    if (observer) {
      observer.disconnect();
      observer = null;
    }
  }

  // dialog.js 关闭时清空 #modal；用 MutationObserver 兜底销毁地图（关闭按钮 / 遮罩 / Esc / 保存都走这条路）。
  const modal = document.getElementById('modal');
  if (modal) {
    observer = new MutationObserver(() => {
      if (!dialog.isConnected || modal.hidden) disposeResources();
    });
    observer.observe(modal, { childList: true, attributes: true, attributeFilter: ['hidden'] });
  }

  // ── inline 小地图 ────────────────────────────────────
  if (maplibreAvailable()) {
    miniMap = createPlaceMiniMap(mapCanvas, {
      lat: initialLatLng?.lat ?? null,
      lng: initialLatLng?.lng ?? null,
      zoom: initialLatLng ? zoomForPrecision(initialPrecision) : 4.2,
      onPick: (pickLat, pickLng) => {
        latInput.value = coordText(pickLat);
        lngInput.value = coordText(pickLng);
        precisionInput.value = 'site';
      },
    });
  }
  if (!miniMap) {
    mapCanvas.hidden = true;
    mapFallback.hidden = false;
    coordsHint.textContent = '地图不可用：可直接输入经纬度并选择精度。';
  }

  // ── 行政区级联（异步加载；失败可重试，不影响其余字段） ──
  async function setupCascade() {
    cascadeHost.replaceChildren(h('p', { class: 'plc-admin-loading' }, '正在加载行政区划数据…'));
    let admin;
    try {
      admin = await loadAdmin();
    } catch (caught) {
      if (disposed || !dialog?.isConnected) return;
      cascadeHost.replaceChildren(
        h(
          'div',
          { class: 'plc-admin-error', role: 'alert' },
          h('p', {}, caught?.message || '行政区划数据加载失败'),
          h('p', { class: 'plc-admin-hint' }, '仍可修改历史地名、今地名、详细地址、坐标与备注；行政区与坐标推断暂不可用。'),
          h('button', { type: 'button', class: 'ghost plc-admin-retry', onclick: () => setupCascade() }, '重试'),
        ),
      );
      return;
    }
    if (disposed || !dialog?.isConnected || cascade) return;

    let selection = { province: null, city: null, county: null };
    let inferred = false;
    let distanceKm = 0;
    if (hadCodes) {
      selection = resolveAdminPath(admin, originalCodes);
      if (!selection.province && !selection.city && !selection.county && initialLatLng) {
        const hit = nearestCountyInAdmin(admin, initialLatLng.lat, initialLatLng.lng);
        if (hit) {
          selection = { province: hit.province, city: hit.city, county: hit.county };
          inferred = true;
          distanceKm = hit.distanceKm;
        }
      }
    } else if (initialLatLng) {
      const hit = nearestCountyInAdmin(admin, initialLatLng.lat, initialLatLng.lng);
      if (hit) {
        selection = { province: hit.province, city: hit.city, county: hit.county };
        inferred = true;
        distanceKm = hit.distanceKm;
      }
    }
    fallbackSelection = selection;
    if (inferred) {
      inferHint.textContent = `已按现有坐标就近推断行政区：${adminChain(selection.province, selection.city, selection.county)}（约 ${Math.max(1, Math.round(distanceKm))} km）。仅作参考，不改动行政区时保存不会写入这些 codes。`;
      inferHint.hidden = false;
    }

    cascade = createAdminCascade({
      admin,
      rollbackOnCancel: false,
      ariaLabel: '地点省市区',
      onChange: handleCascadeChange,
    });
    cascade.setSelectionByCodes(
      {
        province_code: selection.province?.code ?? null,
        city_code: selection.city?.code ?? null,
        county_code: selection.county?.code ?? null,
      },
      { silent: true },
    );
    cascadeHost.replaceChildren(cascade.node);

    // 没有坐标点时，让地图先看向行政区中心（只是视角，不会写 pin）。
    if (!initialLatLng && miniMap) {
      const center = selectionCenter(selection.province, selection.city, selection.county);
      if (center) miniMap.jumpTo(center.lat, center.lng, zoomForPrecision(center.precision));
    }
  }

  setupCascade();
}

/** 模态外壳：交给 dialog.js，成员 / 事件表单共用同一套取消/保存按钮。 */
function formDialog(title, body, primaryLabel, onSave) {
  openDialog({
    title,
    body,
    actions: [
      { label: '取消', onClick: closeDialog },
      { label: primaryLabel, primary: true, onClick: onSave },
    ],
  });
}

/**
 * 日期编辑器：年 + 月 + 日 + 约 + 可选纪年原文。
 *
 * `year` 是必须的，因为领域模型里 `PartialDate` 必须有公历年；
 * 只填年号原文（或只填月/日）时宁可拒绝，也不要替用户编一个年份。
 * 只填年份是最常见的形态，因此月、日、原文都可留空。
 *
 * 供 editor 与 relations 共用；返回 { node, read }，read 抛出带字段名的错误。
 */
export function dateEditor(label, prefix, initial = null) {
  const year = h('input', {
    name: `${prefix}_year`,
    type: 'number',
    inputmode: 'numeric',
    placeholder: '年',
    class: 'date-year',
    value: initial?.year ?? '',
    'aria-label': `${label}年份`,
  });
  const month = h('input', {
    name: `${prefix}_month`,
    type: 'number',
    min: 1,
    max: 12,
    placeholder: '月',
    class: 'date-month',
    value: initial?.month ?? '',
    'aria-label': `${label}月份`,
  });
  const day = h('input', {
    name: `${prefix}_day`,
    type: 'number',
    min: 1,
    max: 31,
    placeholder: '日',
    class: 'date-day',
    value: initial?.day ?? '',
    'aria-label': `${label}日期`,
  });
  const approximate = h('input', {
    name: `${prefix}_approximate`,
    type: 'checkbox',
    checked: initial?.approximate === true,
  });
  const original = h('input', {
    name: `${prefix}_original`,
    type: 'text',
    class: 'date-original',
    placeholder: '农历/年号原文，如「清宣统三年」（可选）',
    value: initial?.original ?? '',
    autocomplete: 'off',
    'aria-label': `${label}纪年原文`,
  });

  const node = h(
    'div',
    { class: 'date-editor' },
    h('span', { class: 'date-editor-label' }, label),
    h(
      'div',
      { class: 'date-editor-body' },
      h(
        'div',
        { class: 'date-parts' },
        year,
        month,
        day,
        h('label', { class: 'date-approx', title: '年份为估算值时勾选' }, approximate, h('span', {}, '约')),
      ),
      original,
    ),
  );

  return {
    node,
    read() {
      const yearText = year.value.trim();
      const monthText = month.value.trim();
      const dayText = day.value.trim();
      const originalText = original.value.trim();
      const hasAny = Boolean(yearText || monthText || dayText || originalText);
      if (!hasAny) return null;
      if (!yearText) {
        throw new Error(`${label}：填了月、日或纪年原文时，必须填换算后的公历年`);
      }
      const yearNumber = Number(yearText);
      if (!Number.isInteger(yearNumber)) {
        throw new Error(`${label}：年份应为整数`);
      }
      if (dayText && !monthText) {
        throw new Error(`${label}：填了日就必须填月`);
      }
      const monthNumber = monthText ? Number(monthText) : null;
      if (monthNumber !== null && (!Number.isInteger(monthNumber) || monthNumber < 1 || monthNumber > 12)) {
        throw new Error(`${label}：月份应在 1–12 之间`);
      }
      const dayNumber = dayText ? Number(dayText) : null;
      if (dayNumber !== null && (!Number.isInteger(dayNumber) || dayNumber < 1 || dayNumber > 31)) {
        throw new Error(`${label}：日期应在 1–31 之间`);
      }

      const value = { year: yearNumber, approximate: approximate.checked };
      if (monthNumber !== null) value.month = monthNumber;
      if (dayNumber !== null) value.day = dayNumber;
      if (originalText) value.original = originalText;
      return value;
    },
  };
}
