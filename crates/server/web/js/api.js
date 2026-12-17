// 后端调用。
//
// 所有错误都在这里归一成 Error(message)，上层只管"成功拿到数据"或"弹一句人话"。
// 401 额外广播一个事件：会话过期不该让用户对着一堆失败的操作猜发生了什么。

async function request(path, options = {}) {
  const response = await fetch(path, options);
  const body = await response.json().catch(() => ({}));

  // 登录/初始化失败本来就会 401，那是"口令不对"而不是"会话过期"：
  // 如果也广播出去，登录框会被重新渲染一遍，刚写好的错误提示直接被冲掉。
  // 改口令时「当前口令不对」也是 401，但会话其实仍有效；不能把整个界面踢到登录页。
  const isAuthAttempt =
    path.startsWith('/api/auth/login')
    || path.startsWith('/api/auth/setup')
    || path.startsWith('/api/auth/password');
  if (response.status === 401 && !isAuthAttempt) {
    window.dispatchEvent(new CustomEvent('zupu:unauthorized'));
  }
  if (!response.ok) {
    throw new Error(body.message || `请求失败：HTTP ${response.status}`);
  }
  return body;
}

const get = (path) => request(path);

const send = (path, method, payload) =>
  request(path, {
    method,
    headers: { 'content-type': 'application/json; charset=utf-8' },
    body: JSON.stringify(payload ?? {}),
  });

const del = (path) => request(path, { method: 'DELETE' });

export const api = {
  /** 全部谱。开页面时靠它判断“有没有谱、是哪一部”，不能假定 id=1。 */
  genealogies: () => get('/api/genealogies'),
  createGenealogy: (profile) => send('/api/genealogies', 'POST', profile),

  /** 一次拿齐谱头、成员、世系边、伴侣关系——画家族树和详情都要用，分多次请求会让首屏闪。 */
  graph: (genealogyId) => get(`/api/genealogies/${genealogyId}/graph`),
  places: (genealogyId) => get(`/api/genealogies/${genealogyId}/places`),

  /** 输入即建地点：完整 PlaceProfile 同名复用，否则新建（缺坐标时按离线地名库自动定位）。 */
  resolvePlace: (genealogyId, profile) =>
    send(`/api/genealogies/${genealogyId}/places/resolve`, 'POST', profile),

  person: (id) => get(`/api/persons/${id}`),
  createPerson: (genealogyId, profile) =>
    send(`/api/genealogies/${genealogyId}/persons`, 'POST', profile),
  updatePerson: (id, profile) => send(`/api/persons/${id}`, 'PUT', profile),
  approvePerson: (id) => send(`/api/persons/${id}/approve`, 'POST', {}),
  deletePerson: (id) => del(`/api/persons/${id}`),

  // ── 父母 ─────────────────────────────────────────────
  // 添加（parent_id 与 new_parent 二选一）。role 为 father/mother，kind 默认 biological。
  addParent: (childId, payload) => send(`/api/persons/${childId}/parents`, 'POST', payload),
  /** 更换：原子替换该角色下的全部父母边。payload 不再带 role（role 在路径里）。 */
  setParent: (childId, role, payload) =>
    send(`/api/persons/${childId}/parents/${role}`, 'PUT', payload),
  /** 旧调用方式保留，内部走添加接口。 */
  linkParent: (childId, parentId, role, kind = 'biological') =>
    send(`/api/persons/${childId}/parents`, 'POST', { parent_id: parentId, role, kind }),
  unlinkParent: (childId, parentId, role) =>
    del(`/api/persons/${childId}/parents/${parentId}?role=${role}`),

  // ── 子女 ─────────────────────────────────────────────
  /** child_id 与 new_child 二选一；co_parent_id 可选，同时把另一位家长也连上。 */
  addChild: (parentId, payload) => send(`/api/persons/${parentId}/children`, 'POST', payload),

  // ── 配偶 / 伴侣 ──────────────────────────────────────
  spouses: (personId) => get(`/api/persons/${personId}/spouses`),
  addSpouse: (personId, payload) => send(`/api/persons/${personId}/spouses`, 'POST', payload),
  updatePartnership: (id, profile) => send(`/api/partnerships/${id}`, 'PUT', profile),
  deletePartnership: (id) => del(`/api/partnerships/${id}`),

  // ── 事件 ─────────────────────────────────────────────
  events: (personId) => get(`/api/persons/${personId}/events`),
  createEvent: (personId, profile) => send(`/api/persons/${personId}/events`, 'POST', profile),
  updateEvent: (id, profile) => send(`/api/events/${id}`, 'PUT', profile),
  deleteEvent: (id) => del(`/api/events/${id}`),

  /** 多人故事地图。persons 传 'all' 或 id 数组；服务端已按时间排序。 */
  storyGeoJson: (genealogyId, persons = 'all') => {
    const value = Array.isArray(persons) ? persons.join(',') : persons;
    return get(`/api/genealogies/${genealogyId}/story.geojson?persons=${encodeURIComponent(value)}`);
  },

  // ── 房与成员 ─────────────────────────────────────────
  branches: (genealogyId) => get(`/api/genealogies/${genealogyId}/branches`),
  createBranch: (genealogyId, profile) =>
    send(`/api/genealogies/${genealogyId}/branches`, 'POST', profile),
  deleteBranch: (id) => del(`/api/branches/${id}`),
  approvePending: (genealogyId) =>
    send(`/api/genealogies/${genealogyId}/approve-pending`, 'POST', {}),
  assignBranch: (userId, branch) => send(`/api/auth/users/${userId}/branch`, 'POST', { branch }),
  updatePlace: (id, profile) => send(`/api/places/${id}`, 'PUT', profile),

  // ── 数据交换 ─────────────────────────────────────────
  exportUrl: (genealogyId, format) =>
    `/api/genealogies/${genealogyId}/export/${encodeURIComponent(format)}`,
  importFile: (genealogyId, format, text, dryRun = false) =>
    request(
      `/api/genealogies/${genealogyId}/import/${encodeURIComponent(format)}?dry_run=${dryRun ? 'true' : 'false'}`,
      {
        method: 'POST',
        headers: { 'content-type': 'text/plain; charset=utf-8' },
        body: text,
      },
    ),

  me: () => get('/api/auth/me'),
  login: (username, password) => send('/api/auth/login', 'POST', { username, password }),
  setup: (payload) => send('/api/auth/setup', 'POST', payload),
  /** 自助注册：只提交申请，不自动登录；族长在成员对话框批量审核。 */
  register: (payload) => send('/api/auth/register', 'POST', payload),
  logout: () => send('/api/auth/logout', 'POST', {}),
  users: () => get('/api/auth/users'),
  createUser: (payload) => send('/api/auth/users', 'POST', payload),
  registrations: () => get('/api/auth/registrations'),
  approveRegistrations: (ids) =>
    send('/api/auth/registrations/approve', 'POST', { ids }),
  rejectRegistrations: (ids) =>
    send('/api/auth/registrations/reject', 'POST', { ids }),
  changePassword: (current_password, new_password) =>
    send('/api/auth/password', 'POST', { current_password, new_password }),
  audit: (limit = 50) => get(`/api/auth/audit?limit=${limit}`),

  // ── 反馈建议箱 ────────────────────────────────────────
  submitFeedback: (payload) => send('/api/feedback', 'POST', payload),
  feedback: () => get('/api/feedback'),
  updateFeedback: (id, payload) => send(`/api/feedback/${id}`, 'PUT', payload),
  batchFeedback: (payload) => send('/api/feedback/batch', 'POST', payload),
};
