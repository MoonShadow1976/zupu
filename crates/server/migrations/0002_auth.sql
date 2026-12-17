-- 身份、会话与审计。
--
-- 表结构第一次需要“改动已有表”之外的东西，所以从这一版开始用 PRAGMA user_version
-- 记录版本号：这个脚本只会被执行一次，里面的 CREATE / ALTER 不需要写成幂等。

CREATE TABLE IF NOT EXISTS users (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    -- 用户名统一小写存储：登录不区分大小写，避免 Admin / admin 被当成两个账号。
    username      TEXT    NOT NULL UNIQUE,
    display_name  TEXT    NOT NULL,
    -- Argon2 的 PHC 字符串，自带算法参数与盐；换参数后旧口令仍能校验。
    password_hash TEXT    NOT NULL,
    role          INTEGER NOT NULL,
    created_at    INTEGER NOT NULL,
    last_login_at INTEGER
);

CREATE TABLE IF NOT EXISTS sessions (
    token      TEXT    PRIMARY KEY,
    user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);
CREATE INDEX IF NOT EXISTS idx_sessions_expiry ON sessions(expires_at);

-- 只记“谁在什么时候动了哪个路径”，不记请求体：
-- 族谱里是生卒、住址这类个人信息，日志越少留越好。
CREATE TABLE IF NOT EXISTS audit_log (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    at      INTEGER NOT NULL,
    user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
    method  TEXT    NOT NULL,
    path    TEXT    NOT NULL,
    status  INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_audit_at ON audit_log(at);
