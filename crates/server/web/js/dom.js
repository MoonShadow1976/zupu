// 极小的 DOM 构造工具。
//
// 不用框架也不手拼 innerHTML：族谱里的名字、字号、事略全是用户输入，
// 拼字符串就是把 XSS 的门自己打开。这里所有文本都走 createTextNode。

export function h(tag, props = {}, ...children) {
  const node = document.createElement(tag);

  for (const [key, value] of Object.entries(props)) {
    if (value === null || value === undefined || value === false) continue;
    if (key === 'class') node.className = value;
    else if (key === 'dataset') Object.assign(node.dataset, value);
    else if (key.startsWith('on')) node.addEventListener(key.slice(2).toLowerCase(), value);
    else if (value === true) node.setAttribute(key, '');
    else node.setAttribute(key, String(value));
  }

  for (const child of children.flat(Infinity)) {
    if (child === null || child === undefined || child === false) continue;
    node.append(child instanceof Node ? child : document.createTextNode(String(child)));
  }
  return node;
}

export const svg = (tag, props = {}, ...children) => {
  const node = document.createElementNS('http://www.w3.org/2000/svg', tag);
  for (const [key, value] of Object.entries(props)) {
    if (value === null || value === undefined || value === false) continue;
    node.setAttribute(key, String(value));
  }
  for (const child of children.flat(Infinity)) {
    if (child === null || child === undefined || child === false) continue;
    node.append(child instanceof Node ? child : document.createTextNode(String(child)));
  }
  return node;
};

export function clear(node) {
  node.replaceChildren();
  return node;
}

/** 表单字段。返回 { label, input }，label 包住 input 以便点标签聚焦。 */
export function field(labelText, input) {
  const label = h('label', { class: 'field' }, h('span', {}, labelText), input);
  return label;
}
