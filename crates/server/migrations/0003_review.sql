-- 审核状态：0 已核可，1 未审核。
--
-- 存量数据默认 0：这一版之前录进来的都算已核可——
-- 升级之后突然冒出一整屏"未审核"，只会让族长先花两小时做无意义的点击。
ALTER TABLE persons ADD COLUMN review INTEGER NOT NULL DEFAULT 0;
ALTER TABLE events ADD COLUMN review INTEGER NOT NULL DEFAULT 0;

CREATE INDEX IF NOT EXISTS idx_persons_review ON persons(review);
