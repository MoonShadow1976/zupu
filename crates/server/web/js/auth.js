// 会话与登录界面。
//
// 前端不"相信"自己的角色：真正的裁决在服务端守卫里，这里只决定显示什么。
// 即使有人改了 JS 把按钮点出来，写请求也会被 403 挡回去。
//
// 游客是正常状态：登录只影响写操作。所以登录页既能「先看看」回到应用，
// 也能让没有账号的人提交注册申请——申请要等族长审核通过后才能登录。

import { h, field, clear } from './dom.js';
import { api } from './api.js';

export const session = {
  user: null,
  /** 待审核的注册申请数。只有族长能看到真实数量，其他人恒为 0。 */
  pendingRegistrations: 0,
  /** 库里还没有任何账号：首次启动时显示「创建族长账号」。 */
  setupRequired: false,
};

export const canEdit = () => session.user?.role === 'keeper' || session.user?.role === 'editor';
export const isKeeper = () => session.user?.role === 'keeper';

export const roleLabel = (role) =>
  ({ keeper: '族长', editor: '编辑', viewer: '只读' })[role] ?? role ?? '';

export async function probe() {
  const state = await api.me();
  session.user = state.user ?? null;
  session.pendingRegistrations = state.pending_registrations ?? 0;
  session.setupRequired = state.setup_required ?? false;
  return state;
}

export async function login(username, password) {
  const result = await api.login(username, password);
  session.user = result.user;
  return result.user;
}

export async function setupAccount(username, displayName, password) {
  const result = await api.setup({
    username,
    display_name: displayName,
    password,
  });
  session.user = result.user;
  session.setupRequired = false;
  return result.user;
}

export async function logout() {
  await api.logout();
  session.user = null;
  // 待审核数属于刚退出会话的族长；留在内存里会让下一位游客看到不该看的数字。
  session.pendingRegistrations = 0;
}

const authError = () => h('p', { class: 'auth-error', role: 'alert', hidden: true });

/** 品牌行：和 app.css 的 .brand-mark 共用视觉。 */
function brand(title = '族谱') {
  return h(
    'div',
    { class: 'auth-brand' },
    h('span', { class: 'brand-mark', 'aria-hidden': 'true' }, '谱'),
    h('h1', {}, title),
  );
}

/** 带说明的字段。说明放在 label 外面，避免被读屏当作字段名的一部分。 */
function hintedField(labelText, input, hint) {
  return h('div', { class: 'field-group' }, field(labelText, input), h('p', { class: 'field-hint' }, hint));
}

function showFailure(node, error) {
  node.textContent = error?.message || '操作失败，请稍后再试';
  node.hidden = false;
}

function renderSetup(container, { onDone }) {
  const username = h('input', {
    name: 'username',
    type: 'text',
    autocomplete: 'username',
    autocapitalize: 'off',
    spellcheck: 'false',
    required: true,
    placeholder: '英文、数字或 _ - .',
  });
  const display = h('input', {
    name: 'display_name',
    type: 'text',
    autocomplete: 'name',
    required: true,
    placeholder: '如：刘德明',
  });
  const password = h('input', {
    name: 'password',
    type: 'password',
    autocomplete: 'new-password',
    required: true,
    placeholder: '至少 8 位',
  });
  const message = authError();
  const button = h('button', { type: 'submit', class: 'primary auth-submit' }, '创建族长账号');
  let busy = false;

  const form = h(
    'form',
    {
      class: 'auth-card',
      onsubmit: async (event) => {
        event.preventDefault();
        if (busy) return;
        message.hidden = true;
        busy = true;
        button.disabled = true;
        try {
          await setupAccount(username.value.trim(), display.value.trim(), password.value);
          container.hidden = true;
          await onDone?.();
        } catch (error) {
          // 初始化已经成功、只是 onDone 失败时也要让错误可见，而不是留在隐藏的容器里。
          container.hidden = false;
          showFailure(message, error);
        } finally {
          busy = false;
          button.disabled = false;
        }
      },
    },
    brand(),
    h(
      'p',
      { class: 'auth-hint' },
      '第一次使用。创建族长账号后，由族长在「成员」里给族人开账号。',
    ),
    field('用户名', username),
    field('显示名', display),
    field('口令', password),
    message,
    button,
  );

  container.append(h('div', { class: 'auth-wrap' }, form));
  username.focus();
}

function renderLogin(container, { onDone, onCancel, onSwitchMode }) {
  const username = h('input', {
    name: 'username',
    type: 'text',
    autocomplete: 'username',
    autocapitalize: 'off',
    spellcheck: 'false',
    required: true,
    placeholder: '英文、数字或 _ - .',
  });
  const password = h('input', {
    name: 'password',
    type: 'password',
    autocomplete: 'current-password',
    required: true,
    placeholder: '请输入口令',
  });
  const message = authError();
  const button = h('button', { type: 'submit', class: 'primary auth-submit' }, '登录');
  let busy = false;

  const form = h(
    'form',
    {
      class: 'auth-card auth-card--login',
      onsubmit: async (event) => {
        event.preventDefault();
        if (busy) return;
        message.hidden = true;
        busy = true;
        button.disabled = true;
        try {
          await login(username.value.trim(), password.value);
          container.hidden = true;
          await onDone?.();
        } catch (error) {
          container.hidden = false;
          showFailure(message, error);
        } finally {
          busy = false;
          button.disabled = false;
        }
      },
    },
    brand(),
    h('p', { class: 'auth-hint' }, '游客可以直接浏览族谱；登录后可参与录入与修订。'),
    field('用户名', username),
    field('口令', password),
    message,
    button,
    h(
      'div',
      { class: 'auth-alt' },
      h(
        'button',
        { type: 'button', class: 'ghost', onclick: () => onSwitchMode?.('register') },
        '申请加入',
      ),
      onCancel
        ? h(
            'button',
            { type: 'button', class: 'ghost', onclick: () => onCancel() },
            '先看看，以游客身份浏览',
          )
        : null,
    ),
  );

  container.append(h('div', { class: 'auth-wrap' }, form));
  username.focus();
}

/** 注册成功后整张卡片换成提示：此时用户还没登录，不能让表单继续提交。 */
function showRegisterSuccess(container, { message, username, onSwitchMode }) {
  const back = h(
    'button',
    { type: 'button', class: 'primary auth-submit', onclick: () => onSwitchMode?.('login') },
    '返回登录',
  );
  const card = h(
    'div',
    { class: 'auth-card auth-success', role: 'status' },
    h('div', { class: 'auth-success-mark', 'aria-hidden': 'true' }, '✓'),
    h('h1', {}, '申请已提交'),
    h('p', { class: 'auth-hint' }, message || '申请已提交，等待管理员审核。'),
    h(
      'p',
      { class: 'auth-success-note' },
      `审核通过后，请用用户名「${username}」和刚才设置的口令登录。`,
    ),
    back,
  );
  const wrap = h('div', { class: 'auth-wrap' }, card);
  const previous = container.querySelector('.auth-wrap');
  if (previous) previous.replaceWith(wrap);
  else container.append(wrap);
  back.focus();
}

function renderRegister(container, { onSwitchMode, onCancel }) {
  const username = h('input', {
    name: 'username',
    type: 'text',
    autocomplete: 'username',
    autocapitalize: 'off',
    spellcheck: 'false',
    required: true,
    maxlength: 32,
    placeholder: '英文、数字或 _ - .',
  });
  const display = h('input', {
    name: 'display_name',
    type: 'text',
    autocomplete: 'name',
    required: true,
    maxlength: 32,
    placeholder: '如：刘德明',
  });
  const password = h('input', {
    name: 'password',
    type: 'password',
    autocomplete: 'new-password',
    required: true,
    maxlength: 128,
    placeholder: '至少 8 位',
  });
  const contact = h('input', {
    name: 'contact',
    type: 'text',
    autocomplete: 'off',
    maxlength: 128,
    placeholder: '邮箱 / 微信 / 电话（可选）',
  });

  const editorRole = h('input', { type: 'radio', name: 'role', value: 'editor' });
  const viewerRole = h('input', { type: 'radio', name: 'role', value: 'viewer' });
  editorRole.checked = true; // 默认「编辑（参与录入）」

  const roleOption = (input, title, description) =>
    h(
      'label',
      { class: 'role-option' },
      input,
      h(
        'span',
        { class: 'role-option-body' },
        h('span', { class: 'role-option-title' }, title),
        h('span', { class: 'role-option-desc' }, description),
      ),
    );
  const editorOption = roleOption(editorRole, '编辑（参与录入）', '审核通过后可添加、修改族谱内容');
  const viewerOption = roleOption(viewerRole, '只读（先看看）', '审核通过后只能浏览，不能修改');
  const syncRole = () => {
    editorOption.classList.toggle('selected', editorRole.checked);
    viewerOption.classList.toggle('selected', viewerRole.checked);
  };
  editorRole.addEventListener('change', syncRole);
  viewerRole.addEventListener('change', syncRole);

  const message = authError();
  const button = h('button', { type: 'submit', class: 'primary auth-submit' }, '提交申请');
  let busy = false;

  const rejectWith = (text, target) => {
    message.textContent = text;
    message.hidden = false;
    target?.focus();
  };

  const form = h(
    'form',
    {
      class: 'auth-card auth-card--register',
      // 校验全部走同一条错误条：浏览器原生气泡在卡片里样式不统一，也不便读屏。
      novalidate: true,
      onsubmit: async (event) => {
        event.preventDefault();
        if (busy) return;
        message.hidden = true;

        const usernameValue = username.value.trim();
        const displayValue = display.value.trim();
        const passwordValue = password.value;
        const contactValue = contact.value.trim();

        if (!usernameValue) return rejectWith('请填写用户名。', username);
        if (!/^[A-Za-z0-9_.-]{2,32}$/.test(usernameValue)) {
          return rejectWith('用户名需为 2–32 位英文字母、数字或 _ - .', username);
        }
        if (!displayValue) return rejectWith('请填写显示名。', display);
        if ([...displayValue].length > 32) return rejectWith('显示名不能超过 32 个字。', display);
        if (passwordValue.length < 8) return rejectWith('口令至少需要 8 位。', password);
        if (passwordValue.length > 128) return rejectWith('口令不能超过 128 位。', password);
        if ([...contactValue].length > 128) {
          return rejectWith('联系方式不能超过 128 个字。', contact);
        }

        busy = true;
        button.disabled = true;
        try {
          const result = await api.register({
            username: usernameValue,
            display_name: displayValue,
            password: passwordValue,
            contact: contactValue || null,
            role: viewerRole.checked ? 'viewer' : 'editor',
          });
          showRegisterSuccess(container, {
            message: result?.message,
            username: usernameValue,
            onSwitchMode,
          });
        } catch (error) {
          showFailure(message, error);
          button.disabled = false;
          busy = false;
        }
      },
    },
    brand('申请加入'),
    h('p', { class: 'auth-hint' }, '填写资料并提交申请，管理员审核通过后才能登录。'),
    hintedField('用户名', username, '2–32 位，仅限英文字母、数字和 _ - .（登录用，注册后不可改）'),
    field('显示名', display),
    field('口令', password),
    hintedField('联系方式（可选）', contact, '选填，仅用于管理员联系你。'),
    h(
      'fieldset',
      { class: 'auth-role' },
      h('legend', {}, '申请身份'),
      editorOption,
      viewerOption,
    ),
    h('p', { class: 'auth-note' }, '提交后需要管理员审核；审核期间不能登录。'),
    message,
    button,
    h(
      'div',
      { class: 'auth-alt' },
      h(
        'button',
        { type: 'button', class: 'ghost', onclick: () => onSwitchMode?.('login') },
        '返回登录',
      ),
      // 从登录页点「申请加入」过来的游客，也可能只是想先看看：给他一条不注册的退路。
      onCancel
        ? h(
            'button',
            { type: 'button', class: 'ghost', onclick: () => onCancel() },
            '先看看，以游客身份浏览',
          )
        : null,
    ),
  );

  syncRole();
  container.append(h('div', { class: 'auth-wrap' }, form));
  username.focus();
}

/**
 * 渲染登录 / 初始化 / 注册界面。
 *
 * 调用者通常会反复调用它来切换模式：每次都会清空容器重建，并把焦点放到首个输入框。
 * 成功登录或初始化后，容器先隐藏，再 `await onDone()`，由调用者把应用壳层亮出来。
 *
 * @param {HTMLElement} container
 * @param {{mode?: 'login'|'setup'|'register', onDone?: Function, onCancel?: Function, onSwitchMode?: Function}} options
 */
export function renderAuthScreen(
  container,
  { mode = 'login', onDone, onCancel, onSwitchMode } = {},
) {
  clear(container);
  container.hidden = false;
  container.scrollTop = 0; // 登录屏可滚动；切换模式时回到顶部。

  if (mode === 'setup') {
    renderSetup(container, { onDone });
    return;
  }
  if (mode === 'register') {
    renderRegister(container, { onSwitchMode, onCancel });
    return;
  }
  renderLogin(container, { onDone, onCancel, onSwitchMode });
}
