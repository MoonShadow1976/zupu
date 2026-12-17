-- 房 / 支派。
--
-- 房只记「房祖是谁」，成员归属由祖先链推出并冗余存在 persons.branch_id 上：
-- 每次判权都跑一次递归查询代价太高（写操作、列表渲染都要用到），
-- 而冗余字段只要在「建房」和「建立世系」这两处维护好，就不会漂。

CREATE TABLE IF NOT EXISTS branches (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    genealogy_id INTEGER NOT NULL REFERENCES genealogies(id) ON DELETE CASCADE,
    name         TEXT    NOT NULL,
    founder_id   INTEGER NOT NULL REFERENCES persons(id) ON DELETE CASCADE,
    parent_id    INTEGER REFERENCES branches(id) ON DELETE SET NULL,
    note         TEXT,
    created_at   INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_branches_genealogy ON branches(genealogy_id);

-- 成员属于哪一房。NULL = 还没归房（族长的直系、或尚未建房的谱）。
ALTER TABLE persons ADD COLUMN branch_id INTEGER REFERENCES branches(id) ON DELETE SET NULL;
CREATE INDEX IF NOT EXISTS idx_persons_branch ON persons(branch_id);

-- 编辑账号绑定到某一房：只能动本房的人。NULL = 全谱可改。
ALTER TABLE users ADD COLUMN branch_id INTEGER REFERENCES branches(id) ON DELETE SET NULL;
