-- 族谱库表结构。
--
-- 两个结构性决定：
-- 1) 世系用边表（parent_child）而不是在 persons 上挂 parent_id。
--    过继/承祧会让一个人同时拥有生父和嗣父，单一 parent_id 表达不了，
--    而一旦为了“改正”去覆盖字段，生身来源就永久丢失了。
-- 2) 日期以 TEXT 存 PartialDate 的 JSON，而不是拆成年/月/日三列。
--    时间线一次只加载一个人的事件（几十条量级），排序在内存里做就够；
--    等真出现“全谱按年代检索”的需求，再加衍生排序列，不必现在就为它牺牲可读性。

CREATE TABLE IF NOT EXISTS genealogies (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    title       TEXT    NOT NULL,
    surname     TEXT,
    hall_name   TEXT,
    commandery  TEXT,
    ancestor    TEXT,
    preface     TEXT,
    compiled_at INTEGER,
    created_at  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS places (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    genealogy_id    INTEGER NOT NULL REFERENCES genealogies(id) ON DELETE CASCADE,
    historical_name TEXT    NOT NULL,
    modern_name     TEXT,
    lat             REAL,
    lng             REAL,
    precision       INTEGER NOT NULL DEFAULT 0,
    note            TEXT,
    created_at      INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_places_genealogy ON places(genealogy_id);

CREATE TABLE IF NOT EXISTS persons (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    genealogy_id    INTEGER NOT NULL REFERENCES genealogies(id) ON DELETE CASCADE,
    name            TEXT    NOT NULL,
    sex             INTEGER NOT NULL DEFAULT 0,
    generation      INTEGER,
    generation_char TEXT,
    generation_rank INTEGER,
    courtesy_name   TEXT,
    art_name        TEXT,
    birth_date      TEXT,
    death_date      TEXT,
    birth_place_id  INTEGER REFERENCES places(id) ON DELETE SET NULL,
    death_place_id  INTEGER REFERENCES places(id) ON DELETE SET NULL,
    burial_place_id INTEGER REFERENCES places(id) ON DELETE SET NULL,
    note            TEXT,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

-- 谱书浏览和“世系图”都先按世次、再按排行取人，这个复合索引直接支撑列表页。
CREATE INDEX IF NOT EXISTS idx_persons_lineage
    ON persons(genealogy_id, generation, generation_rank);

CREATE TABLE IF NOT EXISTS parent_child (
    parent_id INTEGER NOT NULL REFERENCES persons(id) ON DELETE CASCADE,
    child_id  INTEGER NOT NULL REFERENCES persons(id) ON DELETE CASCADE,
    role      INTEGER NOT NULL,
    kind      INTEGER NOT NULL,
    -- 主键不含 kind：同一个人不能既是某人的生父又是他的过继父，
    -- 那种情况是“两个父亲”而不是“一条关系有四种性质”。
    PRIMARY KEY (parent_id, child_id, role),
    CHECK (parent_id <> child_id)
);

CREATE INDEX IF NOT EXISTS idx_parent_child_child ON parent_child(child_id);

CREATE TABLE IF NOT EXISTS events (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    genealogy_id INTEGER NOT NULL REFERENCES genealogies(id) ON DELETE CASCADE,
    person_id    INTEGER NOT NULL REFERENCES persons(id) ON DELETE CASCADE,
    kind         INTEGER NOT NULL DEFAULT 7,
    date         TEXT,
    place_id     INTEGER REFERENCES places(id) ON DELETE SET NULL,
    title        TEXT,
    description  TEXT,
    story_order  INTEGER NOT NULL DEFAULT 0,
    created_at   INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_events_person ON events(person_id);
