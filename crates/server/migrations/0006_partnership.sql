-- 现代家族关系：配偶 / 伴侣关系独立成表。
--
-- 旧版把妻子写在丈夫节点的「配 王氏」里，既没有独立记录，也无法表达
-- 多段婚姻、离异、再婚与配偶自己的资料。这里让配偶关系与人物、亲子关系平级：
-- 两端没有「夫/妻」角色，person_a 恒小于 person_b，避免任何一方成为另一方的附属。
--
-- 回填：同一个孩子的生父与生母，视为一段婚姻关系。老库升级后马上就有
-- 完整的夫妻与双亲，不需要用户重录。同一对父母只保留一条。

CREATE TABLE IF NOT EXISTS partnerships (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    genealogy_id INTEGER NOT NULL REFERENCES genealogies(id) ON DELETE CASCADE,
    person_a_id  INTEGER NOT NULL REFERENCES persons(id) ON DELETE CASCADE,
    person_b_id  INTEGER NOT NULL REFERENCES persons(id) ON DELETE CASCADE,
    kind         INTEGER NOT NULL DEFAULT 0,
    start_date   TEXT,
    end_date     TEXT,
    place_id     INTEGER REFERENCES places(id) ON DELETE SET NULL,
    note         TEXT,
    created_at   INTEGER NOT NULL,
    CHECK (person_a_id < person_b_id),
    UNIQUE (person_a_id, person_b_id)
);

CREATE INDEX IF NOT EXISTS idx_partnerships_genealogy ON partnerships(genealogy_id);
CREATE INDEX IF NOT EXISTS idx_partnerships_person_a ON partnerships(person_a_id);
CREATE INDEX IF NOT EXISTS idx_partnerships_person_b ON partnerships(person_b_id);

INSERT OR IGNORE INTO partnerships
    (genealogy_id, person_a_id, person_b_id, kind, created_at)
SELECT
    p.genealogy_id,
    CASE WHEN f.parent_id < m.parent_id THEN f.parent_id ELSE m.parent_id END,
    CASE WHEN f.parent_id < m.parent_id THEN m.parent_id ELSE f.parent_id END,
    0,
    CAST(strftime('%s', 'now') AS INTEGER)
FROM parent_child f
JOIN parent_child m ON m.child_id = f.child_id
JOIN persons p ON p.id = f.child_id
WHERE f.role = 0
  AND m.role = 1
  -- 只把「生父 + 生母」回填成婚姻。过继/继/抚养家长不能与另一位家长
  -- 因为共同出现在一个孩子名下就被配成夫妻——那会凭空造出假配偶。
  AND f.kind = 0
  AND m.kind = 0
  AND f.parent_id <> m.parent_id;
