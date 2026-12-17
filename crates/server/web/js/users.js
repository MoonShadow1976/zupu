// 账号管理：注册审核、成员列表与改口令。
//
// 只有族长能进成员管理；这个判断和服务端是重复的，但重复是对的——
// 前端判权是为了体验（不给看不懂的按钮），服务端判权才是为了安全。
//
// 待审核申请与现有成员分两段：审核回答「谁能进来」，成员列表回答「现在谁能用」。
// 通过直接执行；拒绝多一步确认——拒绝会永久挡住这个用户名再次申请，值得多一次点击。

import { h, field } from './dom.js';
import { api } from './api.js';
import { closeDialog, errorBar, openDialog } from './dialog.js';
import { roleLabel } from './auth.js';
import { store } from './store.js';

const ROLE_OPTIONS = [
  ['editor', '编辑（能录能改）'],
  ['viewer', '只读'],
  ['keeper', '族长（可管账号）'],
];

/** created_at 是秒；转成本地时间字符串，异常值显示破折号而不是 Invalid Date。 */
function formatTime(seconds) {
  const date = new Date(Number(seconds) * 1000);
  return Number.isNaN(date.getTime()) ? '—' : date.toLocaleString('zh-CN', { hour12: false });
}

function branchLabelOf(branch) {
  if (branch === null || branch === undefined || branch === '') return '';
  const match = store.branches.find((each) => String(each.id) === String(branch));
  return match?.name ?? String(branch);
}

function noticeBar() {
  const node = h('p', { class: 'form-notice', role: 'status', hidden: true });
  return {
    node,
    show(text) {
      node.textContent = text;
      node.hidden = false;
      node.scrollIntoView?.({ block: 'nearest' });
    },
    hide() {
      node.hidden = true;
      node.textContent = '';
    },
  };
}

function memberRow(user) {
  const branch = branchLabelOf(user.branch);
  return h(
    'div',
    { class: 'user-row member-row' },
    h(
      'div',
      { class: 'member-main' },
      h('span', { class: 'user-name' }, user.display_name || user.username || '（未命名）'),
      h('span', { class: 'user-meta' }, `${user.username ?? ''} · ${roleLabel(user.role)}`),
    ),
    h(
      'div',
      { class: 'member-side' },
      branch ? h('span', { class: 'member-branch' }, `负责房：${branch}`) : null,
      h('span', { class: 'member-contact' }, `联系方式：${user.contact || '未留'}`),
    ),
  );
}

/**
 * 成员与注册审核。
 *
 * @param {{onChange?: (pendingCount: number) => void}} [options]
 *   onChange 在待审核数量变化后调用（初始加载、通过/拒绝成功），用来更新顶栏徽标。
 */
export async function openUsersDialog({ onChange } = {}) {
  const error = errorBar();
  const notice = noticeBar();

  let pending = [];
  const selected = new Set();
  let busy = false;

  // ── 注册申请区 ───────────────────────────────────────
  const pendingCount = h('span', { class: 'panel-count' }, '');
  const pendingList = h('div', { class: 'review-list' }, h('p', { class: 'empty small' }, '加载中…'));
  const selectAll = h('input', {
    type: 'checkbox',
    'aria-label': '全选待审核申请',
    onchange: onToggleAll,
  });
  const selectedCount = h('span', { class: 'selected-count' }, '已选 0 条');
  const approveButton = h(
    'button',
    { type: 'button', class: 'primary small', disabled: true, onclick: approveSelected },
    '批量通过',
  );
  const rejectButton = h(
    'button',
    { type: 'button', class: 'ghost small review-reject', disabled: true, onclick: askReject },
    '批量拒绝',
  );
  const reviewToolbar = h(
    'div',
    { class: 'review-toolbar', hidden: true },
    h('label', { class: 'check-all' }, selectAll, h('span', {}, '全选')),
    selectedCount,
    h('span', { class: 'toolbar-spacer' }),
    approveButton,
    rejectButton,
  );

  // 拒绝的确认放在对话框内部：confirmDialog 会替换掉整个对话框，审核后的列表和提示就看不到了。
  const confirmText = h('span', { class: 'review-confirm-text' });
  const confirmRejectButton = h(
    'button',
    { type: 'button', class: 'danger-button small', onclick: rejectSelected },
    '确认拒绝',
  );
  const cancelRejectButton = h(
    'button',
    { type: 'button', class: 'ghost small', onclick: cancelReject },
    '取消',
  );
  const confirmBar = h(
    'div',
    { class: 'review-confirm', role: 'group', 'aria-label': '确认拒绝申请', hidden: true },
    confirmText,
    confirmRejectButton,
    cancelRejectButton,
  );

  // ── 现有成员区 ───────────────────────────────────────
  const usersList = h(
    'div',
    { class: 'user-list member-list' },
    h('p', { class: 'empty small' }, '加载中…'),
  );

  const username = h('input', {
    name: 'new_username',
    type: 'text',
    autocomplete: 'off',
    autocapitalize: 'off',
    spellcheck: 'false',
    maxlength: 32,
    placeholder: '英文、数字或 _ - .',
  });
  const display = h('input', {
    name: 'new_display',
    type: 'text',
    autocomplete: 'off',
    maxlength: 32,
    placeholder: '如：刘德明',
  });
  const password = h('input', {
    name: 'new_password',
    type: 'password',
    autocomplete: 'new-password',
    maxlength: 128,
    placeholder: '至少 8 位',
  });
  const role = h(
    'select',
    { name: 'new_role' },
    ROLE_OPTIONS.map(([value, label]) => h('option', { value }, label)),
  );
  // 只负责一房的账号：选了房就只能改本房的人。空 = 全谱。
  const branch = h(
    'select',
    { name: 'new_branch' },
    h('option', { value: '' }, '全谱'),
    store.branches.map((each) => h('option', { value: each.id }, each.name)),
  );
  const contact = h('input', {
    name: 'new_contact',
    type: 'text',
    autocomplete: 'off',
    maxlength: 128,
    placeholder: '邮箱 / 微信 / 电话（可选）',
  });
  const addButton = h(
    'button',
    { type: 'button', class: 'primary', onclick: addMember },
    '添加',
  );

  // ── 行为 ─────────────────────────────────────────────

  function notifyChange() {
    try {
      onChange?.(pending.length);
    } catch (caught) {
      // 回调是调用者的代码；它出错不该把已经成功的审核变成失败提示。
      console.error(caught);
    }
  }

  function renderPending() {
    pendingCount.textContent = `待审核 ${pending.length} 条`;
    if (pending.length === 0) {
      pendingList.replaceChildren(h('p', { class: 'empty small' }, '暂无待审核申请'));
      return;
    }
    pendingList.replaceChildren(
      ...pending.map((user) => {
        const displayName = user.display_name || user.username || '（未命名）';
        return h(
          'label',
          { class: 'review-row' },
          h('input', {
            type: 'checkbox',
            'data-id': String(user.id),
            'aria-label': `选择 ${displayName}`,
          }),
          h(
            'span',
            { class: 'review-main' },
            h(
              'span',
              { class: 'review-title' },
              h('span', { class: 'user-name' }, displayName),
              h('span', { class: 'review-role' }, `申请身份：${roleLabel(user.role)}`),
            ),
            h('span', { class: 'review-meta' }, `用户名：${user.username ?? '—'}`),
            h('span', { class: 'review-meta' }, `联系方式：${user.contact || '未留'}`),
            h('span', { class: 'review-meta' }, `申请时间：${formatTime(user.created_at)}`),
          ),
        );
      }),
    );
  }

  function updateReviewControls() {
    const boxes = [...pendingList.querySelectorAll('input[type="checkbox"][data-id]')];
    let checked = 0;
    for (const box of boxes) {
      const id = Number(box.dataset.id);
      box.checked = selected.has(id);
      box.disabled = busy;
      if (box.checked) checked += 1;
    }
    selectAll.checked = boxes.length > 0 && checked === boxes.length;
    selectAll.indeterminate = checked > 0 && checked < boxes.length;
    selectAll.disabled = busy || boxes.length === 0;
    selectedCount.textContent = `已选 ${selected.size} 条`;
    approveButton.disabled = busy || selected.size === 0;
    rejectButton.disabled = busy || selected.size === 0;
    confirmRejectButton.disabled = busy;
    cancelRejectButton.disabled = busy;
    reviewToolbar.hidden = pending.length === 0;
    if (busy) confirmBar.hidden = true;
  }

  function onToggleAll() {
    if (busy) return;
    if (selectAll.checked) {
      for (const user of pending) selected.add(Number(user.id));
    } else {
      selected.clear();
    }
    confirmBar.hidden = true;
    updateReviewControls();
  }

  function askReject() {
    if (busy || selected.size === 0) return;
    error.hide();
    notice.hide();
    confirmText.textContent = `确定拒绝所选的 ${selected.size} 条申请？拒绝后这些账号无法登录，用户名也不能再次申请。`;
    confirmBar.hidden = false;
    confirmRejectButton.focus();
  }

  function cancelReject() {
    confirmBar.hidden = true;
    rejectButton.focus();
  }

  async function loadPending() {
    pendingList.replaceChildren(h('p', { class: 'empty small' }, '加载中…'));
    pendingCount.textContent = '';
    try {
      const rows = await api.registrations();
      pending = Array.isArray(rows) ? rows : [];
      selected.clear();
      renderPending();
      return true;
    } catch (caught) {
      // 拿不到最新列表时不能留着旧数据让人审核：清空并明确报错。
      pending = [];
      selected.clear();
      confirmBar.hidden = true;
      pendingList.replaceChildren(h('p', { class: 'empty small' }, '加载失败，请稍后重试'));
      error.show(caught?.message || '加载注册申请失败');
      return false;
    } finally {
      updateReviewControls();
    }
  }

  async function loadUsers() {
    usersList.replaceChildren(h('p', { class: 'empty small' }, '加载中…'));
    try {
      const rows = await api.users();
      const list = Array.isArray(rows) ? rows : [];
      usersList.replaceChildren(
        ...(list.length === 0
          ? [h('p', { class: 'empty small' }, '暂无成员')]
          : list.map((user) => memberRow(user))),
      );
      return true;
    } catch (caught) {
      usersList.replaceChildren(h('p', { class: 'empty small' }, '加载失败，请稍后重试'));
      error.show(caught?.message || '加载成员失败');
      return false;
    }
  }

  async function runReviewAction(action, ids) {
    error.hide();
    notice.hide();
    busy = true;
    confirmBar.hidden = true;
    updateReviewControls();
    try {
      const result =
        action === 'approve'
          ? await api.approveRegistrations(ids)
          : await api.rejectRegistrations(ids);
      selected.clear();
      const [pendingOk] = await Promise.all([loadPending(), loadUsers()]);
      if (pendingOk) {
        notifyChange();
        const handled = action === 'approve' ? result?.approved : result?.rejected;
        notice.show(`${action === 'approve' ? '已通过' : '已拒绝'} ${handled ?? ids.length} 条申请`);
      }
    } catch (caught) {
      error.show(caught?.message || '操作失败，请稍后再试');
    } finally {
      busy = false;
      updateReviewControls();
    }
  }

  function approveSelected() {
    if (busy || selected.size === 0) return undefined;
    return runReviewAction('approve', [...selected]);
  }

  function rejectSelected() {
    if (busy || selected.size === 0) return undefined;
    return runReviewAction('reject', [...selected]);
  }

  async function addMember() {
    error.hide();
    notice.hide();
    const displayName = display.value.trim();
    addButton.disabled = true;
    try {
      const created = await api.createUser({
        username: username.value.trim(),
        display_name: displayName,
        password: password.value,
        role: role.value,
        branch: branch.value ? Number(branch.value) : null,
        contact: contact.value.trim() || null,
      });
      username.value = '';
      display.value = '';
      password.value = '';
      contact.value = '';
      const loaded = await loadUsers();
      if (loaded) notice.show(`已添加成员「${created?.display_name || displayName}」`);
    } catch (caught) {
      error.show(caught?.message || '添加成员失败');
    } finally {
      addButton.disabled = false;
    }
  }

  // 列表行由 label 包住整行，点文字也能勾选；事件委托省掉每行一个监听器。
  pendingList.addEventListener('change', (event) => {
    const box = event.target?.closest?.('input[type="checkbox"][data-id]');
    if (!box) return;
    const id = Number(box.dataset.id);
    if (box.checked) selected.add(id);
    else selected.delete(id);
    confirmBar.hidden = true;
    updateReviewControls();
  });

  const body = h(
    'div',
    { class: 'form-body panel-body users-body' },
    h(
      'p',
      { class: 'hint' },
      '给族人开账号、审核注册申请。口令请当面告知——系统不显示、也找不回，忘了只能重设。',
    ),
    error.node,
    notice.node,
    h(
      'section',
      { class: 'panel-section review-section', 'aria-labelledby': 'review-section-title' },
      h(
        'div',
        { class: 'panel-head' },
        h('h3', { class: 'panel-title', id: 'review-section-title' }, '注册申请'),
        pendingCount,
      ),
      h(
        'p',
        { class: 'hint' },
        '通过后，申请人即可用注册时的用户名和口令登录。拒绝会保留记录，该用户名不能再次申请。',
      ),
      reviewToolbar,
      pendingList,
      confirmBar,
    ),
    h(
      'section',
      { class: 'panel-section members-section', 'aria-labelledby': 'members-section-title' },
      h(
        'div',
        { class: 'panel-head' },
        h('h3', { class: 'panel-title', id: 'members-section-title' }, '现有成员'),
      ),
      usersList,
    ),
    h(
      'fieldset',
      {},
      h('legend', {}, '添加成员'),
      h(
        'div',
        { class: 'form-grid' },
        field('用户名', username),
        field('显示名', display),
        field('初始口令', password),
        field('角色', role),
        field('负责房', branch),
        field('联系方式（可选）', contact),
      ),
      h('div', { class: 'form-actions' }, addButton),
    ),
  );

  openDialog({
    title: '成员与审核',
    body,
    actions: [{ label: '关闭', onClick: closeDialog }],
  });

  error.hide();
  const [pendingOk] = await Promise.all([loadPending(), loadUsers()]);
  if (pendingOk) notifyChange();
}

export function openPasswordDialog() {
  const current = h('input', {
    name: 'current_password',
    type: 'password',
    autocomplete: 'current-password',
  });
  const next = h('input', {
    name: 'new_password',
    type: 'password',
    autocomplete: 'new-password',
    placeholder: '至少 8 位',
  });
  const error = errorBar();

  const save = async () => {
    error.hide();
    try {
      await api.changePassword(current.value, next.value);
      closeDialog();
    } catch (caught) {
      error.show(caught.message);
    }
  };

  openDialog({
    title: '修改口令',
    body: h(
      'div',
      { class: 'form-body' },
      error.node,
      field('当前口令', current),
      field('新口令', next),
      h('p', { class: 'hint' }, '改完之后，其它设备上的登录会立刻失效，需要重新登录。'),
    ),
    actions: [
      { label: '取消', onClick: closeDialog },
      { label: '保存', primary: true, onClick: save },
    ],
  });
}
