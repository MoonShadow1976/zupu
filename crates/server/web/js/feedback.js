// 反馈建议箱：游客/成员提交，族长回复并批量处理。
//
// 游客也会打开这个对话框，所以模块不依赖 session；是否显示「处理反馈」由调用者传入的
// isKeeper 决定（服务端仍会独立判权）。限流按 IP 在服务端做，429 的中文消息原样显示。
// 族长默认落在「处理反馈」：管理员来这个窗口，多半是来处理而不是来提建议的。

import { h, field } from './dom.js';
import { api } from './api.js';
import { closeDialog, errorBar, openDialog } from './dialog.js';

const MAX_CONTENT = 2000;
const MAX_CONTACT = 128;
const MAX_REPLY = 2000;

const STATUS_LABELS = {
  open: '待处理',
  in_progress: '处理中',
  done: '已完成',
  declined: '不处理',
};
const STATUS_OPTIONS = ['open', 'in_progress', 'done', 'declined'];

function formatTime(seconds) {
  const date = new Date(Number(seconds) * 1000);
  return Number.isNaN(date.getTime()) ? '—' : date.toLocaleString('zh-CN', { hour12: false });
}

/** 当前页面地址，随反馈一起提交，方便管理员定位问题。 */
function currentPage() {
  const loc = globalThis.location;
  return `${loc?.pathname ?? ''}${loc?.search ?? ''}`.slice(0, 512);
}

function noticeBar() {
  const node = h('p', { class: 'form-notice', role: 'status', hidden: true });
  return {
    node,
    show(text) {
      node.textContent = text;
      node.hidden = false;
    },
    hide() {
      node.hidden = true;
      node.textContent = '';
    },
  };
}

/**
 * 反馈建议对话框。
 *
 * @param {{isKeeper?: boolean}} [options]
 */
export async function openFeedbackDialog({ isKeeper = false } = {}) {
  const error = errorBar();
  const notice = noticeBar();

  function showError(message) {
    notice.hide();
    error.show(message);
    error.node.scrollIntoView?.({ block: 'nearest' });
  }

  function showNotice(message) {
    error.hide();
    notice.show(message);
    notice.node.scrollIntoView?.({ block: 'nearest' });
  }

  function clearMessages() {
    error.hide();
    notice.hide();
  }

  // ── 提交反馈 ─────────────────────────────────────────
  const content = h('textarea', {
    name: 'content',
    rows: 5,
    maxlength: MAX_CONTENT,
    required: true,
    placeholder: '功能建议、数据纠错、使用问题……请尽量写清楚，方便我们处理。',
  });
  const counter = h('span', { class: 'feedback-counter', 'aria-hidden': 'true' }, `0 / ${MAX_CONTENT}`);
  const contactInput = h('input', {
    name: 'contact',
    type: 'text',
    autocomplete: 'off',
    maxlength: MAX_CONTACT,
    placeholder: '邮箱 / 微信 / 电话（可选）',
  });
  const submitButton = h('button', { type: 'submit', class: 'primary' }, '提交反馈');
  let submitting = false;

  const updateCounter = () => {
    counter.textContent = `${content.value.length} / ${MAX_CONTENT}`;
  };
  content.addEventListener('input', updateCounter);

  const contentField = field('反馈内容', content);
  contentField.append(counter);

  async function submitFeedback(event) {
    event.preventDefault();
    if (submitting) return;
    clearMessages();

    const text = content.value.trim();
    const contactValue = contactInput.value.trim();
    if (!text) {
      showError('请填写反馈内容。');
      content.focus();
      return;
    }
    if (text.length > MAX_CONTENT) {
      showError('反馈内容不能超过 2000 字。');
      content.focus();
      return;
    }
    if ([...contactValue].length > MAX_CONTACT) {
      showError('联系方式不能超过 128 个字。');
      contactInput.focus();
      return;
    }

    submitting = true;
    submitButton.disabled = true;
    try {
      await api.submitFeedback({
        content: text,
        contact: contactValue || null,
        page: currentPage(),
      });
      content.value = '';
      contactInput.value = '';
      updateCounter();
      showNotice(
        isKeeper
          ? '感谢反馈！已收到你的建议，可在「处理反馈」中查看。'
          : '感谢反馈！已收到你的建议。',
      );
      content.focus();
    } catch (caught) {
      // 含 429 限流的中文 message：原样展示，不自己编造提示。
      showError(caught?.message || '提交失败，请稍后再试');
    } finally {
      submitting = false;
      submitButton.disabled = false;
    }
  }

  const submitForm = h(
    'form',
    { class: 'feedback-form', novalidate: true, onsubmit: submitFeedback },
    contentField,
    field('联系方式（可选）', contactInput),
    h('div', { class: 'form-actions' }, submitButton),
  );

  const submitPane = h(
    'section',
    {
      class: 'feedback-pane feedback-submit-pane',
      id: isKeeper ? 'feedback-pane-submit' : null,
      role: isKeeper ? 'tabpanel' : null,
      'aria-labelledby': isKeeper ? 'feedback-tab-submit' : null,
    },
    h(
      'p',
      { class: 'hint' },
      '欢迎提出功能建议、数据纠错或使用问题。游客也可以提交；如留联系方式方便回复。',
    ),
    h(
      'p',
      { class: 'hint' },
      '提交时会自动附上当前页面地址，方便定位问题；同一网络每小时最多提交 5 条。',
    ),
    submitForm,
  );

  // ── 处理反馈（仅族长会看到这个面板） ─────────────────
  let items = [];
  const selected = new Set();
  let activeFilter = '';
  let loading = false;
  let busy = false;

  const filterSelect = h(
    'select',
    { class: 'feedback-filter-select', 'aria-label': '按状态筛选反馈', onchange: onFilterChange },
    h('option', { value: '' }, '全部状态'),
    STATUS_OPTIONS.map((value) => h('option', { value }, STATUS_LABELS[value])),
  );
  const totalEl = h('span', { class: 'feedback-total' }, '');
  const selectAllBox = h('input', {
    type: 'checkbox',
    'aria-label': '全选当前列表的反馈',
    onchange: onToggleAll,
  });
  const selectedCount = h('span', { class: 'selected-count' }, '已选 0 条');
  const batchStatus = h(
    'select',
    { 'aria-label': '批量处理状态' },
    STATUS_OPTIONS.map((value) => h('option', { value }, STATUS_LABELS[value])),
  );
  batchStatus.value = 'in_progress'; // 安全的默认值：批量操作不会顺手把反馈关掉。
  const batchReply = h('textarea', {
    rows: 2,
    maxlength: MAX_REPLY,
    placeholder: '批量回复（可选；留空则保留各自已有的回复）',
    'aria-label': '批量回复',
  });
  const batchButton = h(
    'button',
    { type: 'button', class: 'primary small', disabled: true, onclick: applyBatch },
    '批量处理',
  );
  const batchBar = h(
    'div',
    { class: 'feedback-batch', hidden: true },
    h(
      'div',
      { class: 'feedback-batch-row' },
      h('label', { class: 'check-all' }, selectAllBox, h('span', {}, '全选')),
      selectedCount,
      h('span', { class: 'toolbar-spacer' }),
      h(
        'label',
        { class: 'feedback-batch-status' },
        h('span', {}, '处理为'),
        batchStatus,
      ),
      batchButton,
    ),
    batchReply,
  );
  const feedbackList = h(
    'div',
    { class: 'feedback-list' },
    h('p', { class: 'empty small' }, '加载中…'),
  );

  const processPane = h(
    'section',
    {
      class: 'feedback-pane feedback-process-pane',
      id: isKeeper ? 'feedback-pane-process' : null,
      role: isKeeper ? 'tabpanel' : null,
      'aria-labelledby': isKeeper ? 'feedback-tab-process' : null,
    },
    h(
      'div',
      { class: 'feedback-toolbar' },
      h('label', { class: 'feedback-filter' }, h('span', {}, '筛选'), filterSelect),
      totalEl,
    ),
    batchBar,
    feedbackList,
  );

  submitPane.hidden = isKeeper;
  processPane.hidden = !isKeeper;

  const visibleItems = () =>
    activeFilter ? items.filter((item) => item.status === activeFilter) : items;

  function syncSelection() {
    const boxes = [...feedbackList.querySelectorAll('input[type="checkbox"][data-id]')];
    const visibleIds = new Set(boxes.map((box) => Number(box.dataset.id)));
    for (const id of [...selected]) if (!visibleIds.has(id)) selected.delete(id);

    let checked = 0;
    for (const box of boxes) {
      const id = Number(box.dataset.id);
      box.checked = selected.has(id);
      box.disabled = busy;
      if (box.checked) checked += 1;
    }

    selectAllBox.checked = boxes.length > 0 && checked === boxes.length;
    selectAllBox.indeterminate = checked > 0 && checked < boxes.length;
    selectAllBox.disabled = busy || loading || boxes.length === 0;
    selectedCount.textContent = `已选 ${selected.size} 条`;
    batchButton.disabled = busy || loading || selected.size === 0;
    batchStatus.disabled = busy || loading;
    batchReply.disabled = busy || loading;
    filterSelect.disabled = busy || loading;
    batchBar.hidden = boxes.length === 0;
  }

  function onToggleAll() {
    if (busy || loading) return;
    if (selectAllBox.checked) {
      for (const item of visibleItems()) selected.add(Number(item.id));
    } else {
      selected.clear();
    }
    syncSelection();
  }

  function onFilterChange() {
    if (busy || loading) return;
    activeFilter = filterSelect.value;
    selected.clear();
    clearMessages();
    renderFeedback();
  }

  async function loadFeedback() {
    if (loading) return false;
    loading = true;
    selected.clear();
    feedbackList.replaceChildren(h('p', { class: 'empty small' }, '加载中…'));
    totalEl.textContent = '';
    syncSelection();
    try {
      const rows = await api.feedback();
      items = Array.isArray(rows) ? rows : [];
      renderFeedback();
      return true;
    } catch (caught) {
      items = [];
      totalEl.textContent = '';
      feedbackList.replaceChildren(h('p', { class: 'empty small' }, '加载失败，请稍后重试'));
      showError(caught?.message || '加载反馈失败');
      return false;
    } finally {
      loading = false;
      syncSelection();
    }
  }

  function renderFeedback() {
    const visible = visibleItems();
    const total = items.length;
    totalEl.textContent =
      total === 0 ? '共 0 条' : activeFilter ? `显示 ${visible.length} / 共 ${total} 条` : `共 ${total} 条`;
    feedbackList.replaceChildren(
      ...(visible.length === 0
        ? [
            h(
              'p',
              { class: 'empty small' },
              total === 0 ? '暂无反馈' : '该状态下暂无反馈',
            ),
          ]
        : visible.map((item) => buildFeedbackItem(item))),
    );
    syncSelection();
  }

  function buildFeedbackItem(item) {
    const id = Number(item.id);
    const status = STATUS_LABELS[item.status] ? item.status : 'open';
    const badge = h(
      'span',
      { class: 'fb-badge', 'data-status': status },
      STATUS_LABELS[status] ?? item.status ?? '',
    );
    const replyInput = h('textarea', {
      rows: 2,
      maxlength: MAX_REPLY,
      placeholder: '写给提交者的处理说明（可选）',
    });
    replyInput.value = item.reply ?? '';
    const statusSelect = h(
      'select',
      { 'aria-label': `反馈 #${item.id} 的状态` },
      STATUS_OPTIONS.map((value) => h('option', { value }, STATUS_LABELS[value])),
    );
    statusSelect.value = status;
    const saved = h('span', { class: 'feedback-saved', role: 'status', hidden: true }, '已保存');
    const saveButton = h('button', { type: 'button', class: 'primary small' }, '保存');

    saveButton.addEventListener('click', async () => {
      if (saveButton.disabled) return;
      clearMessages();
      saved.hidden = true;
      saveButton.disabled = true;
      try {
        const nextStatus = statusSelect.value;
        const nextReply = replyInput.value.trim();
        // 回复始终显式传字符串：空串在后端表示清空回复；省略字段才是「保留原回复」。
        const updated = await api.updateFeedback(item.id, { status: nextStatus, reply: nextReply });
        if (updated && typeof updated === 'object') Object.assign(item, updated);
        item.status = updated?.status ?? nextStatus;
        item.reply = nextReply || null;
        statusSelect.value = item.status;
        replyInput.value = nextReply;
        badge.textContent = STATUS_LABELS[item.status] ?? item.status;
        badge.dataset.status = item.status;

        if (activeFilter && item.status !== activeFilter) {
          // 状态改到了当前筛选之外：重新渲染，并说明这条去哪了。
          renderFeedback();
          showNotice('已保存；该反馈已移出当前筛选。');
        } else {
          saved.hidden = false;
        }
      } catch (caught) {
        showError(caught?.message || '保存失败，请稍后再试');
      } finally {
        saveButton.disabled = false;
      }
    });

    return h(
      'article',
      { class: 'feedback-item', 'data-id': String(item.id) },
      h(
        'div',
        { class: 'feedback-item-head' },
        h(
          'label',
          { class: 'feedback-select' },
          h('input', {
            type: 'checkbox',
            'data-id': String(item.id),
            'aria-label': `选择反馈 #${item.id}`,
          }),
        ),
        badge,
        h('span', { class: 'feedback-id' }, `#${item.id}`),
        h('span', { class: 'feedback-time' }, `创建时间：${formatTime(item.created_at)}`),
      ),
      h('p', { class: 'feedback-content' }, String(item.content ?? '')),
      h(
        'div',
        { class: 'feedback-meta' },
        h('span', {}, `联系方式：${item.contact || '未留'}`),
        h('span', {}, `来源页面：${item.page || '未记录'}`),
      ),
      h(
        'label',
        { class: 'feedback-reply-field' },
        h('span', {}, '回复（可选）'),
        replyInput,
      ),
      h(
        'div',
        { class: 'feedback-item-actions' },
        h('label', { class: 'feedback-status-field' }, h('span', {}, '状态'), statusSelect),
        saveButton,
        saved,
      ),
    );
  }

  async function applyBatch() {
    if (busy || loading || selected.size === 0) return;
    clearMessages();
    const ids = [...selected];
    const status = batchStatus.value;
    const reply = batchReply.value.trim();
    const payload = { ids, status };
    if (reply) payload.reply = reply; // 留空即省略 reply：保留各自已有的回复。

    busy = true;
    syncSelection();
    try {
      const result = await api.batchFeedback(payload);
      batchReply.value = '';
      const loaded = await loadFeedback();
      if (loaded) showNotice(`已批量处理 ${result?.updated ?? ids.length} 条反馈。`);
    } catch (caught) {
      showError(caught?.message || '批量处理失败，请稍后再试');
    } finally {
      busy = false;
      syncSelection();
    }
  }

  // 单条勾选走事件委托：列表会整体重绘，逐条监听很容易在刷新后丢掉。
  feedbackList.addEventListener('change', (event) => {
    const box = event.target?.closest?.('input[type="checkbox"][data-id]');
    if (!box) return;
    const id = Number(box.dataset.id);
    if (box.checked) selected.add(id);
    else selected.delete(id);
    syncSelection();
  });

  // ── 标签页（仅族长） ─────────────────────────────────
  const submitTab = h(
    'button',
    {
      type: 'button',
      class: 'feedback-tab',
      role: 'tab',
      id: 'feedback-tab-submit',
      'aria-controls': 'feedback-pane-submit',
      'aria-selected': 'false',
      onclick: () => switchTab('submit'),
    },
    '提交反馈',
  );
  const processTab = h(
    'button',
    {
      type: 'button',
      class: 'feedback-tab',
      role: 'tab',
      id: 'feedback-tab-process',
      'aria-controls': 'feedback-pane-process',
      'aria-selected': 'true',
      onclick: () => switchTab('process'),
    },
    '处理反馈',
  );
  const tabs = isKeeper
    ? h(
        'div',
        { class: 'feedback-tabs', role: 'tablist', 'aria-label': '反馈功能' },
        submitTab,
        processTab,
      )
    : null;

  function switchTab(name) {
    if (!isKeeper) return;
    clearMessages();
    const toProcess = name === 'process';
    submitPane.hidden = toProcess;
    processPane.hidden = !toProcess;
    submitTab.setAttribute('aria-selected', String(!toProcess));
    processTab.setAttribute('aria-selected', String(toProcess));
    if (toProcess) {
      filterSelect.focus();
      // 切回来时重新拉一次：管理员可能刚在提交页提了反馈，别让列表过期。
      if (!loading) loadFeedback();
    } else {
      content.focus();
    }
  }

  const body = h(
    'div',
    { class: 'form-body panel-body feedback-body' },
    error.node,
    notice.node,
    tabs,
    submitPane,
    isKeeper ? processPane : null,
  );

  openDialog({
    title: '反馈与建议',
    body,
    actions: [{ label: '关闭', onClick: closeDialog }],
  });

  if (isKeeper) await loadFeedback();
}
