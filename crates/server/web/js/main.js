// 装配：把身份、数据、视图、编辑器接起来。
//
// 没有路由库也没有状态管理库：一个家族的规模用不上，而"什么变化触发什么重绘"
// 写成显式的几个函数，比让框架去猜依赖更容易维护。

import { h } from './dom.js';
import {
  store,
  rebuildIndex,
  isPending,
  eventKindLabel,
  personById,
  spouseIdOf,
  roleFullLabel,
  partnershipKindLabel,
  lifeSpan,
  setShowTraditional,
} from './store.js';
import { api } from './api.js';
import { renderTree } from './tree.js';
import { renderMap } from './map.js';
import { renderDetail } from './detail.js';
import { openPersonEditor, openEventEditor, openBranchDialog, openPlaceDialog } from './editor.js';
import { openParentDialog, openSpouseDialog, openChildDialog } from './relations.js';
import { probe, renderAuthScreen, session, logout, canEdit, isKeeper, roleLabel } from './auth.js';
import { renderGenealogyScreen } from './setup.js';
import { openUsersDialog, openPasswordDialog } from './users.js';
import { openFeedbackDialog } from './feedback.js';
import { openDataDialog } from './data.js';
import { closeDialog, confirmDialog, openDialog } from './dialog.js';

/** 地址栏参数。建谱之后会把 g 换成新谱的 id 而页面不重新加载，所以每次都现取。 */
const queryParams = () => new URLSearchParams(location.search);
const el = (id) => document.getElementById(id);

const nodes = {
  auth: el('auth'),
  title: el('genealogy-title'),
  tabs: el('tabs'),
  search: el('search'),
  list: el('person-list'),
  tree: el('tree-view'),
  map: el('map-view'),
  detail: el('detail'),
  add: el('add-person'),
  manage: el('manage-users'),
  data: el('data-button'),
  feedback: el('feedback-button'),
  pending: el('pending-badge'),
  branchFilter: el('branch-filter'),
  menu: el('menu-toggle'),
  user: el('current-user'),
  toast: el('toast'),
  // 由 lead 在 index.html 顶栏加入；缺失时下面的绑定全部带判空，不影响其余功能。
  traditional: el('toggle-traditional'),
};

let mapped = null;
let toastTimer = null;
let bound = false;
let onAuthScreen = false;

/** 页面阶段。挂到 body 上让无头浏览器和回归测试能看出卡在哪一步。 */
const mark = (value) => {
  document.body.dataset.state = value;
};

function toast(message) {
  nodes.toast.textContent = message;
  nodes.toast.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    nodes.toast.hidden = true;
  }, 3600);
}

async function load() {
  const [graph, places, branches] = await Promise.all([
    api.graph(store.genealogyId),
    api.places(store.genealogyId),
    api.branches(store.genealogyId),
  ]);
  store.genealogy = graph.genealogy;
  store.persons = graph.persons;
  store.links = graph.links;
  store.partnerships = graph.partnerships ?? [];
  store.places = new Map(places.map((place) => [place.id, place]));
  store.branches = branches;
  store.events.clear();
  rebuildIndex();
}

function syncUrl() {
  const query = new URLSearchParams();
  query.set('g', String(store.genealogyId));
  if (store.view !== 'tree') query.set('view', store.view);
  if (store.selectedId) query.set('p', String(store.selectedId));
  history.replaceState(null, '', `/?${query}`);
}

/** 传统字段开关的界面同步：aria-pressed 与搜索框 placeholder。 */
function syncTraditionalUi() {
  if (nodes.traditional) {
    nodes.traditional.setAttribute('aria-pressed', String(store.showTraditional));
  }
  if (nodes.search) {
    nodes.search.placeholder = store.showTraditional
      ? '搜索姓名、字、号、字辈…'
      : '搜索姓名';
  }
}

function renderChrome() {
  nodes.title.textContent = store.genealogy?.title ?? '族谱';

  for (const tab of nodes.tabs.querySelectorAll('.tab')) {
    tab.setAttribute('aria-selected', String(tab.dataset.view === store.view));
  }

  syncTraditionalUi();

  // 游客也能看全谱：顶栏不显示账号，而是登录入口。
  nodes.user.hidden = false;
  nodes.user.textContent = session.user
    ? `${session.user.display_name} · ${roleLabel(session.user.role)}`
    : '登录 / 注册';
  nodes.user.classList.toggle('guest', !session.user);
  document.body.dataset.guest = session.user ? 'false' : 'true';
  // 按钮按角色显示：只读账号看不到"添加成员"，也就不会点进一个必然 403 的表单。
  nodes.add.hidden = !canEdit();
  nodes.manage.hidden = !isKeeper();
  const pendingRegistrations = session.pendingRegistrations ?? 0;
  nodes.manage.textContent = pendingRegistrations > 0
    ? `成员 · 待审 ${pendingRegistrations}`
    : '成员';
  nodes.manage.classList.toggle('has-pending', pendingRegistrations > 0);
  // 数据导出属于登录后的分享功能；游客只浏览，不暴露下载入口。
  if (nodes.data) nodes.data.hidden = !session.user;
  if (nodes.feedback) {
    nodes.feedback.hidden = false;
    nodes.feedback.textContent = isKeeper() ? '反馈箱' : '反馈';
  }

  // 待审数量只给族长看：族人看到一堆"待审"却核不了，只会困惑。
  const pending = store.persons.filter((person) => isPending(person.review));
  nodes.pending.hidden = !isKeeper() || pending.length === 0;
  nodes.pending.textContent = `待审 ${pending.length}`;
  nodes.pending.onclick = () => approveAll(pending.length);

  // 按房筛选：只有在真的分了房之后才有意义。
  nodes.branchFilter.hidden = store.branches.length === 0;
  if (!nodes.branchFilter.hidden) {
    const options = [
      h('option', { value: '' }, '全谱'),
      ...store.branches.map((branch) => h('option', { value: branch.id }, branch.name)),
    ];
    nodes.branchFilter.replaceChildren(...options);
    nodes.branchFilter.value = store.branchFilter ? String(store.branchFilter) : '';
  }
}

/** 一次核完全部待审。逐条之外的另一条路——几十条待审一条条点没人受得了。 */
function approveAll(count) {
  if (count === 0) return;
  confirmDialog({
    title: '批量核可',
    message: `这部谱里有 ${count} 条待审记录（含它们名下的事件），全部标为已核可？`,
    confirmLabel: '全部核可',
    onConfirm: async () => {
      const result = await api.approvePending(store.genealogyId);
      await refresh();
      toast(`已核可 ${result.approved} 条`);
    },
    onError: toast,
  });
}

/**
 * 搜索：传统字段关闭时只匹配姓名；打开后才匹配字、号、字辈。
 * 这样"传统字段"开关不只是显示开关，也决定搜索是否把字/号当检索词。
 */
function matchesKeyword(person, keyword) {
  if (!keyword) return true;
  const fields = [person.name];
  if (store.showTraditional) fields.push(person.courtesy_name, person.art_name, person.generation_char);
  return fields.filter(Boolean).some((value) => value.includes(keyword));
}

function renderList() {
  const keyword = store.filter.trim();
  const matched = store.persons.filter((person) => matchesKeyword(person, keyword));

  if (matched.length === 0) {
    nodes.list.replaceChildren(
      h(
        'li',
        { class: 'empty' },
        keyword ? '没有匹配的族人' : canEdit() ? '还没有族人，点右上角「添加成员」' : '还没有族人',
      ),
    );
    return;
  }

  nodes.list.replaceChildren(
    ...matched.map((person) => {
      const meta = [
        store.showTraditional && person.generation ? `第${person.generation}世` : '',
        lifeSpan(person),
      ]
        .filter(Boolean)
        .join(' · ');

      return h(
        'li',
        { 'aria-current': String(person.id === store.selectedId), onclick: () => select(person.id) },
        h('span', { class: 'name' }, person.name),
        h('span', { class: 'meta' }, meta),
      );
    }),
  );
}

function renderStage() {
  const isMap = store.view === 'map';
  nodes.tree.hidden = isMap;
  nodes.map.hidden = !isMap;

  if (mapped) {
    mapped.destroy();
    mapped = null;
  }

  if (isMap) {
    mapped = renderMap(nodes.map, { selectedId: store.selectedId, onSelect: focusPerson });
  } else {
    renderTree(nodes.tree, { onSelect: select, selectedId: store.selectedId });
  }
}

async function renderDetailPanel() {
  await renderDetail(nodes.detail, {
    personId: store.selectedId,
    onSelect: select,
    canEdit: canEdit(),
    isKeeper: isKeeper(),
    onEdit: editPerson,
    onAddEvent: addEvent,
    onEditEvent: editEvent,
    onApprove: approve,
    onDeletePerson: deletePerson,
    onDeleteEvent: deleteEvent,
    onUnlink: unlink,
    // 地点坐标修正也是写操作：只读账号看到的是地名文本，不会点进一个必然 403 的对话框。
    onEditPlace: canEdit() ? editPlace : null,
    onCreateBranch: (founder) =>
      openBranchDialog({ founder, onSaved: branchSaved, onError: toast }),
    onDeleteBranch: deleteBranch,
    onAddParent: ({ childId, role, replace }) =>
      openParentDialog({ childId, role, replace, onSaved: afterRelation, onError: toast }),
    onAddSpouse: (personId) =>
      openSpouseDialog({ personId, onSaved: afterRelation, onError: toast }),
    onEditSpouse: (partnership) =>
      openSpouseDialog({
        personId: store.selectedId,
        partnership,
        onSaved: afterRelation,
        onError: toast,
      }),
    onUnlinkSpouse: unlinkSpouse,
    onAddChild: (parentId) =>
      openChildDialog({ parentId, onSaved: afterRelation, onError: toast }),
  });
  // 手机上的详情是覆盖在地图/树上的抽屉，给一个明确的收起入口。
  // 桌面布局里这条 mobile bar 被 CSS 隐藏，不占位置。
  if (store.selectedId && !nodes.detail.hidden) {
    nodes.detail.prepend(
      h(
        'div',
        { class: 'detail-mobile-bar' },
        h('button', { type: 'button', class: 'ghost small', onclick: closeDetail }, '收起详情'),
      ),
    );
  }
}

/**
 * 收起手机详情。地图模式下不重建地图：保留用户当前的范围与样式，
 * 只关掉覆盖层；树视图则重绘以去掉选中态。
 */
function closeDetail() {
  if (!store.selectedId) return;
  store.selectedId = null;
  syncUrl();
  renderList();
  if (store.view !== 'map') renderStage();
  renderDetailPanel();
}

// ── 成员 / 关系动作 ────────────────────────────────────

function addPerson() {
  openPersonEditor({
    onSaved: async (person, info = {}) => {
      store.selectedId = person.id;
      await refresh();
      if (info.warnings?.length) {
        toast(`「${person.name}」已保存，但${info.warnings.join('；')}。请到详情页补充关系。`);
      } else {
        toast('已添加成员');
      }
    },
    onError: toast,
  });
}

function editPerson(personId) {
  openPersonEditor({
    personId,
    onSaved: async () => {
      await refresh();
      toast('已保存');
    },
    onError: toast,
  });
}

async function afterRelation(_result, message) {
  await refresh();
  if (message) toast(message);
}

function addEvent(personId) {
  openEventEditor({
    personId,
    onSaved: async (_event, message) => {
      await refresh();
      toast(message || '已保存事件');
    },
    onError: toast,
  });
}

function editEvent(event) {
  openEventEditor({
    personId: event.person_id ?? store.selectedId,
    event,
    onSaved: async (_event, message) => {
      await refresh();
      toast(message || '已保存事件');
    },
    onError: toast,
  });
}

async function approve(personId) {
  try {
    await api.approvePerson(personId);
    await refresh();
    toast('已核可');
  } catch (error) {
    toast(error.message);
  }
}

function deletePerson(personId) {
  const person = personById(personId);
  confirmDialog({
    title: '删除成员',
    message: `确定删除「${person?.name ?? ''}」？此人的事件与所有亲缘关系会一并删除，无法恢复。`,
    onConfirm: async () => {
      await api.deletePerson(personId);
      if (store.selectedId === personId) store.selectedId = null;
      store.events.delete(personId);
      await refresh();
      toast('已删除成员');
    },
    onError: toast,
  });
}

function deleteEvent(event) {
  confirmDialog({
    title: '删除事件',
    message: `确定删除这条「${eventKindLabel(event.kind)}」事件？`,
    onConfirm: async () => {
      await api.deleteEvent(event.id);
      store.events.clear();
      await refresh();
      toast('已删除事件');
    },
    onError: toast,
  });
}

/** 解除一条亲子边：详情里的"父母"与"子女"两处都用它，只删当前这一条边。 */
function unlink(link) {
  const child = personById(link.child);
  const parent = personById(link.parent);
  confirmDialog({
    title: '解除亲子关系',
    message: `解除「${parent?.name ?? ''}」作为「${child?.name ?? ''}」${roleFullLabel(link.role)}的关系？只解除这一条边，人物本身与其它关系不受影响。`,
    confirmLabel: '解除',
    onConfirm: async () => {
      await api.unlinkParent(link.child, link.parent, link.role);
      await refresh();
      toast('已解除亲子关系');
    },
    onError: toast,
  });
}

function unlinkSpouse(partnership, personId = store.selectedId) {
  const me = personById(personId);
  const otherId = spouseIdOf(partnership, personId);
  const other = otherId === null ? null : personById(otherId);
  confirmDialog({
    title: '解除配偶关系',
    message: `解除「${me?.name ?? ''}」与「${other?.name ?? ''}」的${partnershipKindLabel(partnership.kind)}关系？只删除这段伴侣关系，不删除人物与子女。`,
    confirmLabel: '解除',
    onConfirm: async () => {
      await api.deletePartnership(partnership.id);
      await refresh();
      toast('已解除配偶关系');
    },
    onError: toast,
  });
}

function editPlace(placeId) {
  const place = store.places.get(placeId);
  if (place) openPlaceDialog({ place, onSaved: placeSaved, onError: toast });
}

async function placeSaved() {
  await refresh();
  toast('地点已保存');
}

async function branchSaved() {
  await refresh();
  toast('已建一房');
}

function deleteBranch(branch) {
  confirmDialog({
    title: `删除「${branch.name}」房`,
    message: '房里的成员会退回「未归房」，下级房变成一级房；人和记录都不会被删。',
    onConfirm: async () => {
      await api.deleteBranch(branch.id);
      if (store.branchFilter === branch.id) store.branchFilter = null;
      await refresh();
      toast('已删除房');
    },
    onError: toast,
  });
}

function renderAll() {
  renderChrome();
  renderList();
  renderStage();
  renderDetailPanel();
}

function select(id) {
  // 再点一次同一个人＝收起详情。手机上没有别的地方可点，这样做最省事。
  store.selectedId = store.selectedId === id ? null : id;
  if (store.selectedId) document.body.classList.remove('sidebar-open');
  syncUrl();
  renderList();
  renderStage();
  renderDetailPanel();
}

/**
 * 地图 popup 的「查看此人」：只改选中与详情，不重启地图。
 * 走 select() 会重建地图，把用户刚选好的「家庭 / 全部」范围与自定义样式冲掉。
 */
function focusPerson(id) {
  if (!personById(id)) return;
  store.selectedId = id;
  syncUrl();
  renderList();
  renderDetailPanel();
}

async function refresh() {
  await load();
  // 新建/改动后搜索条件可能把目标藏起来，统一清掉搜索，保证保存完看得见。
  store.filter = '';
  nodes.search.value = '';
  // 选中的成员被删掉或不存在了就回退到第一位，避免详情面板停在一个空 id 上。
  if (!store.selectedId || !store.persons.some((person) => person.id === store.selectedId)) {
    store.selectedId = store.persons[0]?.id ?? null;
  }
  renderAll();
  syncUrl();
}

function openAccountMenu() {
  if (!session.user) return;
  openDialog({
    title: '账号',
    body: h(
      'div',
      { class: 'form-body' },
      h(
        'dl',
        { class: 'facts' },
        [h('dt', {}, '登录名'), h('dd', {}, session.user.username)],
        [h('dt', {}, '角色'), h('dd', {}, roleLabel(session.user.role))],
      ),
      h(
        'div',
        { class: 'form-actions' },
        h('button', { type: 'button', class: 'ghost', onclick: () => {
          closeDialog();
          openPasswordDialog();
        } }, '修改口令'),
        h('button', { type: 'button', class: 'ghost', onclick: signOut }, '退出登录'),
      ),
    ),
  });
}

async function signOut() {
  closeDialog();
  try {
    await logout();
  } catch {
    // 退出失败也继续往下走：大不了服务端那张会话记录下次登录时自然过期。
  }
  // 直接刷新而不是手工拆界面：重新走一遍启动流程，比"回到某个中间态"可靠。
  location.reload();
}

function bindEvents() {
  if (bound) return;
  bound = true;

  nodes.tabs.addEventListener('click', (event) => {
    const tab = event.target.closest('.tab');
    if (!tab) return;
    store.view = tab.dataset.view;
    syncUrl();
    renderChrome();
    renderStage();
  });

  nodes.search.addEventListener('input', () => {
    store.filter = nodes.search.value;
    renderList();
  });

  // 传统字段总开关：显示偏好、搜索范围、列表/详情/树一起刷新。
  if (nodes.traditional) {
    nodes.traditional.addEventListener('click', () => {
      setShowTraditional(!store.showTraditional);
      renderAll();
    });
  }

  nodes.add.addEventListener('click', () => addPerson());

  nodes.manage.addEventListener('click', () => {
    openUsersDialog({
      onChange: (pendingCount) => {
        if (typeof pendingCount === 'number') session.pendingRegistrations = pendingCount;
        renderChrome();
      },
    }).catch((error) => toast(error.message));
  });

  nodes.user.addEventListener('click', () => {
    if (session.user) openAccountMenu();
    else showAuth('login');
  });

  if (nodes.feedback) {
    nodes.feedback.addEventListener('click', () => {
      openFeedbackDialog({ isKeeper: isKeeper() }).catch((error) => toast(error.message));
    });
  }

  if (nodes.data) {
    nodes.data.addEventListener('click', () => {
      openDataDialog({
        onDone: async () => {
          await refresh();
          toast('导入完成');
        },
        onError: toast,
      });
    });
  }

  // 手机上侧栏是抽屉，靠这个按钮开合。
  nodes.menu.addEventListener('click', () => {
    document.body.classList.toggle('sidebar-open');
  });

  nodes.branchFilter.addEventListener('change', () => {
    store.branchFilter = nodes.branchFilter.value ? Number(nodes.branchFilter.value) : null;
    renderStage();
  });

  // 任何一次请求撞上 401（会话过期、被改口令踢下线）都回到登录页。
  window.addEventListener('zupu:unauthorized', () => {
    if (onAuthScreen) return;
    // 游客没有会话可过期；仅当确实有登录用户时才弹登录。
    if (!session.user) return;
    onAuthScreen = true;
    session.user = null;
    showAuth('login');
  });
}

function showAuth(mode) {
  mark(`auth:${mode}`);
  onAuthScreen = true;
  document.getElementById('topbar').hidden = true;
  document.querySelector('main').hidden = true;
  renderAuthScreen(nodes.auth, {
    mode,
    onDone: async () => {
      onAuthScreen = false;
      nodes.auth.hidden = true;
      revealApp();
      // 登录响应不携带待审核数量：再问一次 /me，族长的「成员 · 待审 N」才是新的。
      try {
        await probe();
      } catch {
        // 已经登录成功；/me 失败不拦住进入主界面，下次操作会自然重试。
      }
      await startApp();
    },
    // 游客从顶栏或注册页点「先看看」时不登录，回到只读的应用。
    onCancel: () => {
      onAuthScreen = false;
      nodes.auth.hidden = true;
      revealApp();
      // 空库时没有谱：不能把游客丢回一个 genealogyId=null 的空壳主界面。
      if (!store.genealogyId) {
        showGenealogySetup();
        return;
      }
      renderAll();
      mark('ready');
    },
    onSwitchMode: (nextMode) => showAuth(nextMode === 'register' ? 'register' : 'login'),
  });
}

/**
 * 进入主界面：显式把壳层亮出来。
 *
 * index.html 里 #topbar 与 <main> 默认带 hidden；只有经过登录/建谱流程
 * （showAuth / showGenealogySetup 的 onDone）才会被摘掉。已有有效会话时
 * boot() 直接走 startApp()，不经过 onDone——不在这里显式显示，刷新页面就只剩背景。
 */
function revealApp() {
  const topbar = document.getElementById('topbar');
  if (topbar) topbar.hidden = false;
  const main = document.querySelector('main');
  if (main) main.hidden = false;
  if (nodes.auth) nodes.auth.hidden = true;
}

/**
 * 库里还没有谱：先把谱建出来，再进主界面。
 *
 * 谱是数据的容器，没有它录人无处可挂；而建谱要填谱名、堂号这类只有族长知道的信息，
 * 所以不替用户造一部名叫“我的族谱”的空壳——那会变成一条谁也改不掉的错数据。
 */
function showGenealogySetup() {
  mark('setup:genealogy');
  onAuthScreen = true;
  document.getElementById('topbar').hidden = true;
  document.querySelector('main').hidden = true;

  renderGenealogyScreen(nodes.auth, {
    canCreate: canEdit(),
    guest: !session.user,
    onCreated: async (genealogy) => {
      onAuthScreen = false;
      nodes.auth.hidden = true;
      revealApp();
      store.genealogyId = genealogy.id;
      history.replaceState(null, '', `/?g=${genealogy.id}`);
      await startApp();
    },
    onSignOut: session.user ? signOut : () => showAuth('login'),
  });
}

/**
 * 打开页面时先决定看哪一部谱。
 *
 * 以前这里写死 id=1：刚建完族长账号、库里还没有谱，首屏就直接撞
 * 「genealogy 不存在（id=1）」。现在先问服务端有哪些谱：地址栏的 g 有效就用它，
 * 否则用第一部；一部都没有则返回 null，交给建谱界面。
 */
async function resolveGenealogyId() {
  const list = await api.genealogies();
  const requested = Number(queryParams().get('g'));
  if (requested && list.some((genealogy) => genealogy.id === requested)) return requested;
  return list[0]?.id ?? null;
}

async function startApp() {
  mark('loading');
  revealApp();

  // 深链接参数必须在 syncUrl() 重写地址栏之前取出来，否则 ?edit=… 会被抹掉。
  const editParam = queryParams().get('edit');
  store.view = queryParams().get('view') === 'map' ? 'map' : 'tree';

  let genealogyId;
  try {
    genealogyId = await resolveGenealogyId();
  } catch (error) {
    mark(`error: ${error.message}`);
    toast(error.message);
    return;
  }

  if (!genealogyId) {
    showGenealogySetup();
    return;
  }

  store.genealogyId = genealogyId;

  try {
    await load();
  } catch (error) {
    mark(`error: ${error.message}`);
    toast(error.message);
    return;
  }

  // 选人优先级：?p= 指定的成员 → ?edit=ID 要编辑的成员 → 第一位。
  const requestedId = Number(queryParams().get('p'));
  let selected =
    requestedId && store.persons.some((person) => person.id === requestedId) ? requestedId : null;
  const editId = editParam && editParam !== 'new' ? Number(editParam) : null;
  if (!selected && editId && store.persons.some((person) => person.id === editId)) {
    selected = editId;
  }
  store.selectedId = selected ?? store.persons[0]?.id ?? null;

  // 地址栏里的 g 跟真正打开的谱对齐（可能是兜底选中的那一部，也可能刚建好）。
  syncUrl();

  bindEvents();
  renderAll();
  mark('ready');

  // 深链接：?edit=new 或 ?edit=3 直接打开表单（也方便截图回归）。
  if (editParam === 'new') {
    addPerson();
  } else if (editParam) {
    if (editId && personById(editId)) {
      editPerson(editId);
    } else {
      toast('找不到要编辑的成员，可能已被删除');
    }
  }
}

async function boot() {
  mark('booting');
  try {
    const state = await probe();
    if (state.setup_required) {
      showAuth('setup');
      return;
    }
  } catch (error) {
    mark(`error: ${error.message}`);
    toast(error.message);
    return;
  }

  // 没登录也能看：登录只影响写操作与个人按钮，游客直接进入只读界面。
  await startApp();
}

boot();
