// 数据交换：导出 GEDCOM / CSV / TXT，导入 GEDCOM / CSV。
//
// 导出直接用 <a download> 交给浏览器下载，不在 JS 里缓冲整份文件——大族谱可能几十 MB。
// 导入先试运行：解析报告能提前暴露坏引用和告警，确认后才真正写库。
// 写库不可撤销（导入会新增记录），所以成功后锁住按钮，避免同一份文件被重复导入。

import { h, field } from './dom.js';
import { api } from './api.js';
import { closeDialog, errorBar, openDialog } from './dialog.js';
import { store } from './store.js';

const MAX_IMPORT_BYTES = 32 * 1024 * 1024;

const EXPORTS = [
  {
    format: 'gedcom',
    name: 'GEDCOM',
    tag: '可导入',
    description: '通用族谱格式，可备份，也可导入其它族谱软件。',
  },
  {
    format: 'csv',
    name: 'CSV',
    tag: '可导入',
    description: 'Excel / 表格交换格式，一行一人；不包含自定义事件。',
  },
  {
    format: 'txt',
    name: 'TXT',
    tag: '仅导出',
    description: '家谱阅读本，仅供阅读，不能导入。',
  },
];

function formatBytes(bytes) {
  if (!Number.isFinite(bytes) || bytes < 0) return '';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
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
 * 导入 / 导出对话框。
 *
 * @param {{onDone?: (report: object) => any, onError?: (message: string) => void}} [options]
 *   onDone 只在真正写入成功后调用（试运行不调用）；由调用者刷新界面、关闭对话框或提示。
 *   onError 在导入请求失败时回调（错误同时保留在对话框的错误条里）。
 */
export function openDataDialog({ onDone, onError } = {}) {
  const error = errorBar();
  const notice = noticeBar();

  const reportNode = h('div', {
    class: 'data-report',
    'aria-live': 'polite',
    hidden: true,
  });

  // ── 导出 ─────────────────────────────────────────────
  const exportHref = (format) => {
    if (store.genealogyId === null || store.genealogyId === undefined) return null;
    try {
      return api.exportUrl(store.genealogyId, format) || null;
    } catch {
      return null;
    }
  };
  const exportLink = (entry) => {
    const href = exportHref(entry.format);
    const children = [
      h(
        'span',
        { class: 'data-export-head' },
        h('span', { class: 'data-export-name' }, entry.name),
        h(
          'span',
          { class: `data-export-tag${entry.format === 'txt' ? ' is-readonly' : ''}` },
          entry.tag,
        ),
      ),
      h('span', { class: 'data-export-desc' }, entry.description),
      h('span', { class: 'data-export-download' }, '下载 ↓'),
    ];
    // 正常一定有谱；没有谱时不做成假链接，免得点了得到 404。
    return href
      ? h(
          'a',
          {
            class: 'data-export-link',
            href,
            download: true,
            'data-format': entry.format,
          },
          children,
        )
      : h(
          'span',
          { class: 'data-export-link is-disabled', 'aria-disabled': 'true' },
          children,
        );
  };
  const exportSection = h(
    'section',
    { class: 'data-section', 'aria-labelledby': 'data-export-title' },
    h(
      'div',
      { class: 'panel-head' },
      h('h3', { class: 'panel-title', id: 'data-export-title' }, '导出族谱'),
    ),
    h(
      'p',
      { class: 'hint' },
      store.genealogy?.title
        ? `当前族谱：${store.genealogy.title}。选择格式下载备份。`
        : '选择格式下载备份。',
    ),
    h('div', { class: 'data-export-list' }, EXPORTS.map(exportLink)),
  );

  // ── 导入 ─────────────────────────────────────────────
  const formatSelect = h(
    'select',
    { name: 'import_format', onchange: onFormatChange },
    h('option', { value: 'gedcom' }, 'GEDCOM（.ged / .gedcom / .txt）'),
    h('option', { value: 'csv' }, 'CSV（.csv）'),
  );
  const fileInput = h('input', {
    type: 'file',
    name: 'import_file',
    accept: '.ged,.gedcom,.txt,.csv,text/plain,text/csv',
    onchange: onChooseFile,
  });
  const fileStatus = h('p', { class: 'data-file-status', role: 'status' }, '');
  const dryButton = h(
    'button',
    { type: 'button', class: 'primary', disabled: true, onclick: () => runImport(true) },
    '先试运行',
  );
  const confirmButton = h(
    'button',
    { type: 'button', class: 'ghost data-confirm', disabled: true, onclick: () => runImport(false) },
    '确认导入',
  );

  const importSection = h(
    'section',
    { class: 'data-section', 'aria-labelledby': 'data-import-title' },
    h(
      'div',
      { class: 'panel-head' },
      h('h3', { class: 'panel-title', id: 'data-import-title' }, '导入族谱'),
    ),
    h(
      'p',
      { class: 'hint' },
      '支持 GEDCOM 与 CSV，单个文件不超过 32 MB。建议先「先试运行」查看报告，确认无误后再导入；TXT 阅读本仅供阅读，不能导入。',
    ),
    h(
      'div',
      { class: 'data-fields' },
      field('导入格式', formatSelect),
      field('选择文件', fileInput),
    ),
    fileStatus,
    h(
      'div',
      { class: 'data-import-actions' },
      h('span', { class: 'data-import-note' }, '试运行只解析，不会写入族谱'),
      dryButton,
      confirmButton,
    ),
    reportNode,
  );

  // ── 状态与行为 ───────────────────────────────────────
  let loadedText = null;
  let loadedName = '';
  let reading = false;
  let busy = false;
  let imported = false;
  let readToken = 0;

  function showError(message) {
    notice.hide();
    error.show(message);
    error.node.scrollIntoView?.({ block: 'nearest' });
  }

  function showNotice(message) {
    error.hide();
    notice.show(message);
  }

  function clearMessages() {
    error.hide();
    notice.hide();
  }

  function notifyError(message) {
    try {
      onError?.(message);
    } catch (caught) {
      console.error(caught);
    }
  }

  function clearReport() {
    reportNode.hidden = true;
    reportNode.replaceChildren();
  }

  function updateButtons() {
    const blocked = busy || reading;
    const hasFile = Boolean(loadedText);
    formatSelect.disabled = blocked;
    fileInput.disabled = blocked;
    dryButton.disabled = blocked || !hasFile || imported;
    confirmButton.disabled = blocked || !hasFile || imported;
  }

  function onFormatChange() {
    // 换了格式，之前读到的文本和试运行报告都不再可信，清掉重新选文件。
    readToken += 1;
    loadedText = null;
    loadedName = '';
    reading = false;
    imported = false;
    fileInput.value = '';
    fileStatus.textContent = '';
    clearReport();
    clearMessages();
    updateButtons();
  }

  async function onChooseFile() {
    const token = ++readToken;
    const file = fileInput.files?.[0] ?? null;
    loadedText = null;
    loadedName = '';
    reading = false;
    imported = false;
    fileStatus.textContent = '';
    clearReport();
    clearMessages();
    updateButtons();
    if (!file) return;

    const size = typeof file.size === 'number' ? file.size : null;
    if (size !== null && size > MAX_IMPORT_BYTES) {
      showError(`文件过大（${formatBytes(size)}），导入上限为 32 MB。`);
      fileInput.value = '';
      updateButtons();
      return;
    }

    reading = true;
    updateButtons();
    fileStatus.textContent = '正在读取文件…';
    try {
      const text = await file.text();
      if (token !== readToken) return; // 读取期间用户又换了文件：旧结果直接丢掉
      if (!text || !text.trim()) {
        fileStatus.textContent = '';
        showError('文件是空的，请选择有效的 GEDCOM 或 CSV 文件。');
        fileInput.value = '';
        return;
      }
      loadedText = text;
      loadedName = file.name || '所选文件';
      fileStatus.textContent = `已读取「${loadedName}」${size === null ? '' : `（${formatBytes(size)}）`}，可以「先试运行」或「确认导入」。`;
    } catch (caught) {
      if (token !== readToken) return;
      fileStatus.textContent = '';
      showError(`读取文件失败：${caught?.message || '请确认文件是文本格式后重试'}`);
      fileInput.value = '';
    } finally {
      if (token === readToken) {
        reading = false;
        updateButtons();
      }
    }
  }

  function renderReport(report, dryRun) {
    const counts = [
      ['人数', report?.persons],
      ['地点', report?.places],
      ['关系', report?.links],
      ['事件', report?.events],
      ['伴侣', report?.partnerships],
    ];
    const warnings = Array.isArray(report?.warnings) ? report.warnings.map((item) => String(item)) : [];
    const numberText = (value) =>
      value === null || value === undefined || value === '' ? '0' : String(value);
    reportNode.replaceChildren(
      h(
        'div',
        { class: 'data-report-head' },
        h('h3', { class: 'data-report-title' }, dryRun ? '试运行报告' : '导入完成'),
        h(
          'span',
          { class: `data-report-flag ${dryRun ? 'is-dry' : 'is-done'}` },
          dryRun ? '未写入族谱' : '已写入族谱',
        ),
      ),
      h(
        'dl',
        { class: 'data-report-stats' },
        counts.map(([label, value]) =>
          h(
            'div',
            { class: 'data-stat' },
            h('dt', {}, label),
            h('dd', {}, numberText(value)),
          ),
        ),
      ),
      warnings.length > 0
        ? h(
            'div',
            { class: 'data-warnings' },
            h('p', { class: 'data-warnings-title' }, `警告 ${warnings.length} 条`),
            h(
              'ul',
              { class: 'data-warnings-list' },
              warnings.map((warning) => h('li', {}, warning)),
            ),
          )
        : h('p', { class: 'data-no-warnings' }, '没有警告。'),
    );
    reportNode.hidden = false;
    reportNode.scrollIntoView?.({ block: 'nearest' });
  }

  async function runImport(dryRun) {
    if (!loadedText || busy || reading) return;
    clearMessages();
    busy = true;
    updateButtons();
    try {
      let report;
      try {
        report = await api.importFile(store.genealogyId, formatSelect.value, loadedText, dryRun);
      } catch (caught) {
        const message = caught?.message || '导入请求失败，请稍后再试';
        showError(message);
        notifyError(message);
        return;
      }

      if (dryRun) {
        showNotice('试运行完成：尚未写入族谱。确认报告无误后，再点「确认导入」。');
        renderReport(report, true);
        return;
      }

      imported = true;
      fileStatus.textContent = '导入完成。如需再次导入，请重新选择文件。';
      showNotice('导入完成，数据已写入当前族谱。');
      renderReport(report, false);

      if (onDone) {
        try {
          await onDone(report);
        } catch (caught) {
          // 数据已经写进去了：刷新失败要明说，别让用户以为导入没成功而再导一遍。
          const message = caught?.message || '导入已完成，但刷新界面失败，请手动刷新页面。';
          showError(message);
          notifyError(message);
        }
      }
    } finally {
      busy = false;
      updateButtons();
    }
  }

  const body = h(
    'div',
    { class: 'form-body panel-body data-body' },
    error.node,
    notice.node,
    exportSection,
    importSection,
  );

  openDialog({
    title: '导入 / 导出',
    body,
    actions: [{ label: '关闭', onClick: closeDialog }],
  });

  updateButtons();
  error.hide();
}
