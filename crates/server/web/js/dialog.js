// 通用模态框。
//
// 表单、账号管理、改口令、亲属关系对话框都用它，避免每处各写一套遮罩和焦点处理。

import { h, clear } from './dom.js';

let escapeHandler = null;

export function closeDialog() {
  const modal = document.getElementById('modal');
  if (!modal) return;
  clear(modal);
  modal.hidden = true;
  if (escapeHandler) {
    document.removeEventListener('keydown', escapeHandler);
    escapeHandler = null;
  }
}

/**
 * @param {{title: string, body: Node, actions?: Array<{label: string, primary?: boolean, onClick: Function}>, backdropClose?: boolean}} options
 */
export function openDialog({ title, body, actions = [], backdropClose = true }) {
  const modal = document.getElementById('modal');
  if (!modal) return null;
  clear(modal);
  modal.hidden = false;

  const titleId = 'dialog-title';
  const dialog = h(
    'div',
    { class: 'dialog', role: 'dialog', 'aria-modal': 'true', 'aria-labelledby': titleId },
    h(
      'header',
      {},
      h('h2', { id: titleId }, title),
      h('button', { type: 'button', class: 'icon', onclick: closeDialog, 'aria-label': '关闭' }, '✕'),
    ),
    body,
    actions.length > 0
      ? h(
          'footer',
          {},
          actions.map((action) => {
            const button = h(
              'button',
              {
                type: 'button',
                class: action.primary ? 'primary' : 'ghost',
                onclick: async (event) => {
                  // 异步动作只跑一次：连点两下"保存"不该提交两次。
                  if (button.dataset.busy === '1') return;
                  button.dataset.busy = '1';
                  button.disabled = true;
                  try {
                    await action.onClick(event);
                  } catch (error) {
                    // 各对话框自己负责把错误展示给用户；这里只兜底，避免未处理的 rejection。
                    console.error(error);
                  } finally {
                    if (button.isConnected) {
                      button.dataset.busy = '';
                      button.disabled = false;
                    }
                  }
                },
              },
              action.label,
            );
            return button;
          }),
        )
      : null,
  );

  modal.append(
    h('div', {
      class: 'backdrop',
      onclick: backdropClose ? closeDialog : undefined,
    }),
    dialog,
  );

  escapeHandler = (event) => {
    if (event.key === 'Escape') closeDialog();
  };
  document.addEventListener('keydown', escapeHandler);

  // 打开后把焦点放到第一个可见表单控件上；没有表单控件时聚焦对话框本身。
  // 不默认聚焦"确定"按钮：确认框里手快按回车就删数据，代价太大。
  const firstField = [...dialog.querySelectorAll('input:not([type="hidden"]), select, textarea')].find(
    (node) => !node.disabled && node.offsetParent !== null,
  );
  if (firstField) {
    firstField.focus({ preventScroll: true });
  } else {
    dialog.tabIndex = -1;
    dialog.focus({ preventScroll: true });
  }

  return dialog;
}

/** 对话框内的错误条。返回 { node, show, hide }。 */
export function errorBar() {
  const node = h('p', { class: 'form-error', role: 'alert', hidden: true });
  return {
    node,
    show(message) {
      node.textContent = message;
      node.hidden = false;
    },
    hide() {
      node.hidden = true;
    },
  };
}

/**
 * 保存动作的统一收尾：先跑 save()，失败就把错误写进 errorBar 并留在对话框里；
 * 成功后关闭对话框，再调用 onSaved（刷新页面状态）。刷新失败时数据已经落库，
 * 用 onError 提示即可，不再弹回已关闭的表单。
 */
export function submitAction({ error, save, onSaved, onError }) {
  return async () => {
    error?.hide();
    let result;
    try {
      result = await save();
    } catch (caught) {
      error?.show(caught.message);
      return;
    }
    closeDialog();
    try {
      await onSaved?.(result);
    } catch (caught) {
      onError?.(caught.message);
    }
  };
}

/**
 * 危险操作前的确认。
 *
 * 删除是删了就回不来的，所以一律多一次点击；`onConfirm` 抛错时对话框留着并显示原因。
 */
export function confirmDialog({ title, message, confirmLabel = '删除', onConfirm, onError }) {
  openDialog({
    title,
    body: h('div', { class: 'form-body' }, h('p', { class: 'hint' }, message)),
    actions: [
      { label: '取消', onClick: closeDialog },
      {
        label: confirmLabel,
        primary: true,
        onClick: async () => {
          try {
            await onConfirm();
            closeDialog();
          } catch (error) {
            if (onError) onError(error.message);
          }
        },
      },
    ],
  });
}
