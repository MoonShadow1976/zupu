-- 自助注册与反馈建议箱。
--
-- 1) 注册不能直接拿到写权限：新账号先进入 pending，由族长批量审核后才激活。
--    被拒绝（rejected）的账号保留记录，避免同一用户名被反复注册骚扰。
--    已有账号 migrate 时一律 active，不改变现有登录。
-- 2) 联系方式是可选字段，只给管理员联系申请人/反馈人用。
-- 3) 反馈表记录提交者 IP（仅用于每小时限流，不对外返回）；游客也能提交。

ALTER TABLE users ADD COLUMN status INTEGER NOT NULL DEFAULT 1;
ALTER TABLE users ADD COLUMN contact TEXT;

CREATE INDEX IF NOT EXISTS idx_users_status ON users(status);

CREATE TABLE IF NOT EXISTS feedback (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    content    TEXT    NOT NULL,
    contact    TEXT,
    page       TEXT,
    -- 只用于限流；不放进 API 返回体。
    client_key TEXT    NOT NULL,
    -- 0 待处理 1 处理中 2 已完成 3 不处理
    status     INTEGER NOT NULL DEFAULT 0,
    reply      TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_feedback_client_created ON feedback(client_key, created_at);
CREATE INDEX IF NOT EXISTS idx_feedback_created ON feedback(created_at);
