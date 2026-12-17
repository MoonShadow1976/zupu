// 第一次使用：库里还没有谱时先建谱。
//
// 谱名与堂号是这部谱的"谱头"，顶栏标题、导出文件名都取自它；目前没有改谱头的入口，
// 所以这一步填的东西会一直用下去。谱是数据的容器——没有谱，录人也无处可挂。
//
// 编辑也能建谱（服务端的写权限就是这么划的），只读账号看到的是一句说明，
// 而不是一个必然 403 的表单。

import { h, field, clear } from './dom.js';
import { api } from './api.js';

/**
 * @param {HTMLElement} container
 * @param {{canCreate: boolean, guest?: boolean, onCreated: (genealogy: object) => void, onSignOut: Function}} options
 */
export function renderGenealogyScreen(container, { canCreate, guest = false, onCreated, onSignOut }) {
  clear(container);
  container.hidden = false;

  const wrap = (card) => h('div', { class: 'auth-wrap' }, card);

  if (!canCreate) {
    container.append(
      wrap(
        h(
          'div',
          { class: 'auth-card' },
          h('h1', {}, '族谱'),
          h(
            'p',
            { class: 'auth-hint' },
            guest
              ? '这部服务还没有谱。请让族长登录后先建谱。'
              : '这部服务还没有谱。请让族长先建谱，再由族长在「成员」里给你开账号。',
          ),
          h(
            'button',
            { type: 'button', class: 'ghost', onclick: onSignOut },
            guest ? '登录 / 注册' : '退出登录',
          ),
        ),
      ),
    );
    return;
  }

  const title = h('input', {
    name: 'title',
    type: 'text',
    required: true,
    autocomplete: 'off',
    placeholder: '如：彭城刘氏六修族谱',
  });
  const hall = h('input', {
    name: 'hall_name',
    type: 'text',
    autocomplete: 'off',
    placeholder: '如：彭城堂（可不填）',
  });
  const message = h('p', { class: 'auth-error', hidden: true });
  const button = h('button', { type: 'submit', class: 'primary' }, '建谱');

  const submit = async (event) => {
    event.preventDefault();
    message.hidden = true;
    button.disabled = true;
    try {
      const genealogy = await api.createGenealogy({
        title: title.value,
        hall_name: hall.value.trim() || null,
      });
      onCreated(genealogy);
    } catch (error) {
      message.textContent = error.message;
      message.hidden = false;
      button.disabled = false;
    }
  };

  container.append(
    wrap(
      h(
        'form',
        { class: 'auth-card', onsubmit: submit },
        h('h1', {}, '建谱'),
        h(
          'p',
          { class: 'auth-hint' },
          '账号已经建好，还差这部谱本身。之后录的族人都挂在这部谱下。',
        ),
        field('谱名', title),
        field('堂号', hall),
        message,
        button,
      ),
    ),
  );

  title.focus();
}
