use std::str::FromStr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow};
use sqlx::{Row, SqliteConnection, SqlitePool};
use zupu_application::import::{ImportBatch, ImportCounts};
use zupu_application::{AuditEntry, AuthStore, Store, StoreError};
use zupu_domain::{
    Branch, BranchId, BranchProfile, CoordPrecision, Event, EventId, EventKind, EventProfile,
    Feedback, FeedbackId, FeedbackStatus, Genealogy, GenealogyId, GenealogyProfile, KinNode,
    ParentChild, ParentRole, PartialDate, Partnership, PartnershipId, PartnershipProfile, Person,
    PersonId, PersonProfile, Place, PlaceId, PlaceProfile, RelationKind, ReviewState, Role, Sex,
    User, UserId, UserProfile, UserStatus,
};

/// persons 表的列清单。
///
/// 只维护这一份：星号查询会在加列后静默改变 `person_from_row` 的输入，
/// 而重复写两遍列清单则会在改名时漏掉一处。
const PERSON_COLUMNS: &str = "id, genealogy_id, review, branch_id, name, sex, generation, \
     generation_char, generation_rank, courtesy_name, art_name, birth_date, death_date, \
     birth_place_id, death_place_id, burial_place_id, note";

pub struct SqliteStore {
    pool: SqlitePool,
}

impl SqliteStore {
    pub async fn connect(url: &str) -> Result<Self, StoreError> {
        // SQLite 的外键约束是连接级开关且默认关闭；
        // 不开它，删谱或删人留下的成员会变成永远查不到的孤儿行。
        let options = SqliteConnectOptions::from_str(url)
            .map_err(backend)?
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5));

        // 内存库不支持 WAL，而且它本来就只在一个连接里存在——
        // 用连接池会得到互不相干的多个空库，所以连接数必须压到 1。
        let in_memory = url.contains(":memory:");
        let options = if in_memory {
            options
        } else {
            options.journal_mode(SqliteJournalMode::Wal)
        };
        let pool = SqlitePoolOptions::new()
            .max_connections(if in_memory { 1 } else { 5 })
            .connect_with(options)
            .await
            .map_err(backend)?;

        Ok(Self { pool })
    }

    /// 建表与升级。
    ///
    /// 用 `PRAGMA user_version` 记录版本：每个脚本只跑一次，所以脚本里可以直接写
    /// `ALTER TABLE`（SQLite 没有 `ADD COLUMN IF NOT EXISTS`）。
    /// 早期那版靠“每次启动重放幂等 DDL”，在第一次需要改列时就走不下去了。
    pub async fn migrate(&self) -> Result<(), StoreError> {
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&self.pool)
            .await
            .map_err(backend)?;

        let steps: [(i64, &str); 8] = [
            (1, include_str!("../../migrations/0001_init.sql")),
            (2, include_str!("../../migrations/0002_auth.sql")),
            (3, include_str!("../../migrations/0003_review.sql")),
            (4, include_str!("../../migrations/0004_branch.sql")),
            (5, include_str!("../../migrations/0005_prefecture.sql")),
            (6, include_str!("../../migrations/0006_partnership.sql")),
            (7, include_str!("../../migrations/0007_place_admin.sql")),
            (8, include_str!("../../migrations/0008_auth_feedback.sql")),
        ];

        for (target, script) in steps {
            if version >= target {
                continue;
            }
            sqlx::raw_sql(script)
                .execute(&self.pool)
                .await
                .map_err(backend)?;
            // 语句式的 PRAGMA 不能用占位符，这里的值是编译期常量，没有注入面。
            let pragma = format!("PRAGMA user_version = {target}");
            sqlx::raw_sql(sqlx::AssertSqlSafe(pragma))
                .execute(&self.pool)
                .await
                .map_err(backend)?;
        }

        Ok(())
    }

    async fn connection(&self) -> Result<sqlx::pool::PoolConnection<sqlx::Sqlite>, StoreError> {
        self.pool.acquire().await.map_err(backend)
    }

    /// 批量改注册状态；只允许从 pending（0）流转，避免误把已激活/已拒绝的账号改掉。
    async fn set_registration_status(
        &self,
        ids: &[UserId],
        status: UserStatus,
    ) -> Result<u64, StoreError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let mut transaction = self.pool.begin().await.map_err(backend)?;
        let mut changed = 0u64;
        for id in ids {
            let result = sqlx::query("UPDATE users SET status = ? WHERE id = ? AND status = 0")
                .bind(status.as_i64())
                .bind(id.raw())
                .execute(&mut *transaction)
                .await
                .map_err(map_write)?;
            changed += result.rows_affected();
        }
        transaction.commit().await.map_err(backend)?;
        Ok(changed)
    }

    async fn feedback(&self, id: FeedbackId) -> Result<Feedback, StoreError> {
        let row = sqlx::query(
            "SELECT id, content, contact, page, status, reply, created_at, updated_at \
             FROM feedback WHERE id = ?",
        )
        .bind(id.raw())
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?
        .ok_or(not_found("feedback", id.raw()))?;
        feedback_from_row(&row)
    }
}

#[async_trait]
impl Store for SqliteStore {
    async fn insert_genealogy(&self, profile: &GenealogyProfile) -> Result<Genealogy, StoreError> {
        let result = sqlx::query(
            "INSERT INTO genealogies (title, surname, hall_name, commandery, ancestor, preface, \
             compiled_at, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&profile.title)
        .bind(profile.surname.as_deref())
        .bind(profile.hall_name.as_deref())
        .bind(profile.commandery.as_deref())
        .bind(profile.ancestor.as_deref())
        .bind(profile.preface.as_deref())
        .bind(profile.compiled_at)
        .bind(now())
        .execute(&self.pool)
        .await
        .map_err(map_write)?;

        Ok(Genealogy {
            id: GenealogyId::new(result.last_insert_rowid()),
            profile: profile.clone(),
        })
    }

    async fn genealogy(&self, id: GenealogyId) -> Result<Genealogy, StoreError> {
        let row = sqlx::query(
            "SELECT id, title, surname, hall_name, commandery, ancestor, preface, compiled_at \
             FROM genealogies WHERE id = ?",
        )
        .bind(id.raw())
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?
        .ok_or(not_found("genealogy", id.raw()))?;

        genealogy_from_row(&row)
    }

    async fn genealogies(&self) -> Result<Vec<Genealogy>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, title, surname, hall_name, commandery, ancestor, preface, compiled_at \
             FROM genealogies ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;

        rows.iter().map(genealogy_from_row).collect()
    }

    async fn insert_place(
        &self,
        genealogy_id: GenealogyId,
        profile: &PlaceProfile,
    ) -> Result<Place, StoreError> {
        let mut connection = self.connection().await?;
        let id = insert_place_on(&mut connection, genealogy_id, profile).await?;
        Ok(Place {
            id,
            genealogy_id,
            profile: profile.clone(),
        })
    }

    async fn place(&self, id: PlaceId) -> Result<Place, StoreError> {
        let row = sqlx::query(
            "SELECT id, genealogy_id, historical_name, modern_name, province_code, province_name, \
             city_code, city_name, county_code, county_name, detail, lat, lng, precision, note \
             FROM places WHERE id = ?",
        )
        .bind(id.raw())
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?
        .ok_or(not_found("place", id.raw()))?;
        place_from_row(&row)
    }

    async fn places_of(&self, genealogy_id: GenealogyId) -> Result<Vec<Place>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, genealogy_id, historical_name, modern_name, province_code, province_name, \
             city_code, city_name, county_code, county_name, detail, lat, lng, precision, note \
             FROM places WHERE genealogy_id = ? ORDER BY id",
        )
        .bind(genealogy_id.raw())
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;

        rows.iter().map(place_from_row).collect()
    }

    async fn update_place(&self, id: PlaceId, profile: &PlaceProfile) -> Result<Place, StoreError> {
        let result = sqlx::query(
            "UPDATE places SET historical_name = ?, modern_name = ?, province_code = ?, \
             province_name = ?, city_code = ?, city_name = ?, county_code = ?, county_name = ?, \
             detail = ?, lat = ?, lng = ?, precision = ?, note = ? WHERE id = ?",
        )
        .bind(&profile.historical_name)
        .bind(profile.modern_name.as_deref())
        .bind(profile.province_code.as_deref())
        .bind(profile.province_name.as_deref())
        .bind(profile.city_code.as_deref())
        .bind(profile.city_name.as_deref())
        .bind(profile.county_code.as_deref())
        .bind(profile.county_name.as_deref())
        .bind(profile.detail.as_deref())
        .bind(profile.lat)
        .bind(profile.lng)
        .bind(profile.precision.as_i64())
        .bind(profile.note.as_deref())
        .bind(id.raw())
        .execute(&self.pool)
        .await
        .map_err(map_write)?;

        if result.rows_affected() == 0 {
            return Err(not_found("place", id.raw()));
        }
        self.place(id).await
    }

    async fn insert_person(
        &self,
        genealogy_id: GenealogyId,
        profile: &PersonProfile,
        review: ReviewState,
    ) -> Result<Person, StoreError> {
        let mut connection = self.connection().await?;
        let id = insert_person_on(&mut connection, genealogy_id, profile, review).await?;
        Ok(Person {
            id,
            genealogy_id,
            review,
            branch: None,
            profile: profile.clone(),
        })
    }

    async fn person(&self, id: PersonId) -> Result<Person, StoreError> {
        let sql = format!("SELECT {PERSON_COLUMNS} FROM persons WHERE id = ?");
        let row = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(id.raw())
            .fetch_optional(&self.pool)
            .await
            .map_err(backend)?
            .ok_or(not_found("person", id.raw()))?;
        person_from_row(&row)
    }

    async fn persons_of(&self, genealogy_id: GenealogyId) -> Result<Vec<Person>, StoreError> {
        let sql = format!(
            "SELECT {PERSON_COLUMNS} FROM persons WHERE genealogy_id = ? \
             ORDER BY generation IS NULL, generation, generation_rank IS NULL, generation_rank, id"
        );
        let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(genealogy_id.raw())
            .fetch_all(&self.pool)
            .await
            .map_err(backend)?;

        rows.iter().map(person_from_row).collect()
    }

    async fn update_person(
        &self,
        id: PersonId,
        profile: &PersonProfile,
        review: ReviewState,
    ) -> Result<Person, StoreError> {
        let result = sqlx::query(
            "UPDATE persons SET name = ?, sex = ?, generation = ?, generation_char = ?, \
             generation_rank = ?, courtesy_name = ?, art_name = ?, birth_date = ?, death_date = ?, \
             birth_place_id = ?, death_place_id = ?, burial_place_id = ?, note = ?, review = ?, \
             updated_at = ? WHERE id = ?",
        )
        .bind(&profile.name)
        .bind(profile.sex.as_i64())
        .bind(profile.generation)
        .bind(profile.generation_char.as_deref())
        .bind(profile.generation_rank)
        .bind(profile.courtesy_name.as_deref())
        .bind(profile.art_name.as_deref())
        .bind(encode_date(&profile.birth))
        .bind(encode_date(&profile.death))
        .bind(profile.birth_place.map(PlaceId::raw))
        .bind(profile.death_place.map(PlaceId::raw))
        .bind(profile.burial_place.map(PlaceId::raw))
        .bind(profile.note.as_deref())
        .bind(review.as_i64())
        .bind(now())
        .bind(id.raw())
        .execute(&self.pool)
        .await
        .map_err(map_write)?;

        if result.rows_affected() == 0 {
            return Err(not_found("person", id.raw()));
        }
        // 回读而不是直接用入参拼：谱归属这类字段不由调用方决定，回读能保证返回值和库内一致。
        self.person(id).await
    }

    async fn set_person_review(
        &self,
        id: PersonId,
        review: ReviewState,
    ) -> Result<Person, StoreError> {
        let result = sqlx::query("UPDATE persons SET review = ?, updated_at = ? WHERE id = ?")
            .bind(review.as_i64())
            .bind(now())
            .bind(id.raw())
            .execute(&self.pool)
            .await
            .map_err(map_write)?;

        if result.rows_affected() == 0 {
            return Err(not_found("person", id.raw()));
        }
        self.person(id).await
    }

    async fn list_branches(&self, genealogy_id: GenealogyId) -> Result<Vec<Branch>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, genealogy_id, name, founder_id, parent_id, note FROM branches \
             WHERE genealogy_id = ? ORDER BY parent_id IS NOT NULL, id",
        )
        .bind(genealogy_id.raw())
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;
        rows.iter().map(branch_from_row).collect()
    }

    async fn branch(&self, id: BranchId) -> Result<Branch, StoreError> {
        let row = sqlx::query(
            "SELECT id, genealogy_id, name, founder_id, parent_id, note FROM branches WHERE id = ?",
        )
        .bind(id.raw())
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?
        .ok_or(not_found("branch", id.raw()))?;
        branch_from_row(&row)
    }

    async fn insert_branch(
        &self,
        genealogy_id: GenealogyId,
        profile: &BranchProfile,
    ) -> Result<Branch, StoreError> {
        let result = sqlx::query(
            "INSERT INTO branches (genealogy_id, name, founder_id, parent_id, note, created_at) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(genealogy_id.raw())
        .bind(profile.name.trim())
        .bind(profile.founder.raw())
        .bind(profile.parent.map(|parent| parent.raw()))
        .bind(profile.note.as_deref())
        .bind(now())
        .execute(&self.pool)
        .await
        .map_err(map_write)?;

        Ok(Branch {
            id: BranchId::new(result.last_insert_rowid()),
            genealogy_id,
            profile: profile.clone(),
        })
    }

    async fn adopt_descendants(
        &self,
        founder: PersonId,
        branch: BranchId,
        previous: Option<BranchId>,
    ) -> Result<u64, StoreError> {
        // 只覆盖"还没归房"或"原来跟房祖同房"的人：已经分到下级房的不能被这次操作抹平。
        let sql = "WITH RECURSIVE down(id) AS ( \
                       SELECT child_id FROM parent_child WHERE parent_id = ?1 \
                       UNION SELECT pc.child_id FROM parent_child pc JOIN down ON pc.parent_id = down.id \
                   ) \
                   UPDATE persons SET branch_id = ?2 \
                   WHERE (id IN (SELECT id FROM down) OR id = ?1) \
                     AND (branch_id IS NULL OR branch_id = ?3)";
        let result = sqlx::query(sqlx::AssertSqlSafe(sql.to_string()))
            .bind(founder.raw())
            .bind(branch.raw())
            .bind(previous.map(BranchId::raw))
            .execute(&self.pool)
            .await
            .map_err(map_write)?;
        Ok(result.rows_affected())
    }

    async fn approve_pending(&self, genealogy_id: GenealogyId) -> Result<u64, StoreError> {
        // 人和事一起核：只核人不核事，故事地图还是灰的。
        let persons =
            sqlx::query("UPDATE persons SET review = 0 WHERE genealogy_id = ? AND review = 1")
                .bind(genealogy_id.raw())
                .execute(&self.pool)
                .await
                .map_err(map_write)?;
        let events =
            sqlx::query("UPDATE events SET review = 0 WHERE genealogy_id = ? AND review = 1")
                .bind(genealogy_id.raw())
                .execute(&self.pool)
                .await
                .map_err(map_write)?;
        Ok(persons.rows_affected() + events.rows_affected())
    }

    async fn delete_branch(&self, id: BranchId) -> Result<(), StoreError> {
        // 外键是 ON DELETE SET NULL：成员退回"未归房"、下级房升为一级房，
        // 不会连带删掉人和房。
        let result = sqlx::query("DELETE FROM branches WHERE id = ?")
            .bind(id.raw())
            .execute(&self.pool)
            .await
            .map_err(map_write)?;
        if result.rows_affected() == 0 {
            return Err(not_found("branch", id.raw()));
        }
        Ok(())
    }

    async fn set_person_branch(
        &self,
        id: PersonId,
        branch: Option<BranchId>,
    ) -> Result<Person, StoreError> {
        let result = sqlx::query("UPDATE persons SET branch_id = ? WHERE id = ?")
            .bind(branch.map(BranchId::raw))
            .bind(id.raw())
            .execute(&self.pool)
            .await
            .map_err(map_write)?;
        if result.rows_affected() == 0 {
            return Err(not_found("person", id.raw()));
        }
        self.person(id).await
    }

    async fn delete_person(&self, id: PersonId) -> Result<(), StoreError> {
        // 世系边与事件都挂着 ON DELETE CASCADE，删一个人不会留下悬空的边。
        let result = sqlx::query("DELETE FROM persons WHERE id = ?")
            .bind(id.raw())
            .execute(&self.pool)
            .await
            .map_err(map_write)?;

        if result.rows_affected() == 0 {
            return Err(not_found("person", id.raw()));
        }
        Ok(())
    }
    async fn insert_kinship(&self, link: &ParentChild) -> Result<(), StoreError> {
        let mut connection = self.connection().await?;
        insert_kinship_on(&mut connection, link).await
    }

    async fn replace_kinship(&self, link: &ParentChild) -> Result<(), StoreError> {
        let mut transaction = self.pool.begin().await.map_err(backend)?;
        sqlx::query("DELETE FROM parent_child WHERE child_id = ? AND role = ?")
            .bind(link.child.raw())
            .bind(link.role.as_i64())
            .execute(&mut *transaction)
            .await
            .map_err(map_write)?;
        insert_kinship_on(&mut transaction, link).await?;
        transaction.commit().await.map_err(backend)?;
        Ok(())
    }

    async fn delete_kinship(&self, link: &ParentChild) -> Result<(), StoreError> {
        let result = sqlx::query(
            "DELETE FROM parent_child WHERE parent_id = ? AND child_id = ? AND role = ?",
        )
        .bind(link.parent.raw())
        .bind(link.child.raw())
        .bind(link.role.as_i64())
        .execute(&self.pool)
        .await
        .map_err(map_write)?;

        if result.rows_affected() == 0 {
            return Err(StoreError::NotFound {
                entity: "kinship",
                id: link.child.raw(),
            });
        }
        Ok(())
    }

    async fn kinship_links(
        &self,
        genealogy_id: GenealogyId,
    ) -> Result<Vec<ParentChild>, StoreError> {
        // 只按 child 侧过滤：用例层已经禁止跨谱连线，
        // 因此 child 属于这部谱就等价于两端都属于。
        let rows = sqlx::query(
            "SELECT pc.parent_id, pc.child_id, pc.role, pc.kind FROM parent_child pc \
             JOIN persons p ON p.id = pc.child_id WHERE p.genealogy_id = ? ORDER BY pc.parent_id",
        )
        .bind(genealogy_id.raw())
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;

        rows.iter().map(link_from_row).collect()
    }

    async fn parents_of(&self, id: PersonId) -> Result<Vec<ParentChild>, StoreError> {
        let rows = sqlx::query(
            "SELECT parent_id, child_id, role, kind FROM parent_child WHERE child_id = ?",
        )
        .bind(id.raw())
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;

        rows.iter().map(link_from_row).collect()
    }

    async fn children_of(&self, id: PersonId) -> Result<Vec<ParentChild>, StoreError> {
        let rows = sqlx::query(
            "SELECT parent_id, child_id, role, kind FROM parent_child WHERE parent_id = ? ORDER BY child_id",
        )
        .bind(id.raw())
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;

        rows.iter().map(link_from_row).collect()
    }

    async fn ancestors_of(&self, id: PersonId, max_depth: u32) -> Result<Vec<KinNode>, StoreError> {
        // 递归 CTE 直接跑在邻接表上，不需要闭包表；
        // 用 UNION（而非 UNION ALL）去重，万一数据里有两条路径通到同一祖先，
        // 也只返回一次，避免前端把同一个人画两遍。
        let sql = format!(
            "WITH RECURSIVE up(id, depth) AS ( \
                 SELECT parent_id, 1 FROM parent_child WHERE child_id = ?1 \
                 UNION \
                 SELECT pc.parent_id, up.depth + 1 FROM parent_child pc \
                 JOIN up ON pc.child_id = up.id WHERE up.depth < ?2 \
             ) SELECT {}, up.depth AS depth FROM up JOIN persons p ON p.id = up.id \
             ORDER BY up.depth, p.generation, p.id",
            person_columns("p")
        );

        let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(id.raw())
            .bind(i64::from(max_depth))
            .fetch_all(&self.pool)
            .await
            .map_err(backend)?;

        rows.iter().map(kin_node).collect()
    }

    async fn descendants_of(
        &self,
        id: PersonId,
        max_depth: u32,
    ) -> Result<Vec<KinNode>, StoreError> {
        let sql = format!(
            "WITH RECURSIVE down(id, depth) AS ( \
                 SELECT child_id, 1 FROM parent_child WHERE parent_id = ?1 \
                 UNION \
                 SELECT pc.child_id, down.depth + 1 FROM parent_child pc \
                 JOIN down ON pc.parent_id = down.id WHERE down.depth < ?2 \
             ) SELECT {}, down.depth AS depth FROM down JOIN persons p ON p.id = down.id \
             ORDER BY down.depth, p.generation, p.id",
            person_columns("p")
        );

        let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(id.raw())
            .bind(i64::from(max_depth))
            .fetch_all(&self.pool)
            .await
            .map_err(backend)?;

        rows.iter().map(kin_node).collect()
    }

    async fn insert_partnership(
        &self,
        genealogy_id: GenealogyId,
        person_a: PersonId,
        person_b: PersonId,
        profile: &PartnershipProfile,
    ) -> Result<Partnership, StoreError> {
        let (person_a, person_b) = if person_a.raw() <= person_b.raw() {
            (person_a, person_b)
        } else {
            (person_b, person_a)
        };
        let mut connection = self.connection().await?;
        let id = insert_partnership_on(&mut connection, genealogy_id, person_a, person_b, profile)
            .await?;
        Ok(Partnership {
            id,
            genealogy_id,
            person_a,
            person_b,
            profile: profile.clone(),
        })
    }

    async fn partnership(&self, id: PartnershipId) -> Result<Partnership, StoreError> {
        let row = sqlx::query(
            "SELECT id, genealogy_id, person_a_id, person_b_id, kind, start_date, end_date, \
             place_id, note FROM partnerships WHERE id = ?",
        )
        .bind(id.raw())
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?
        .ok_or(not_found("partnership", id.raw()))?;
        partnership_from_row(&row)
    }

    async fn partnerships_of(
        &self,
        genealogy_id: GenealogyId,
    ) -> Result<Vec<Partnership>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, genealogy_id, person_a_id, person_b_id, kind, start_date, end_date, \
             place_id, note FROM partnerships WHERE genealogy_id = ? ORDER BY id",
        )
        .bind(genealogy_id.raw())
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;
        rows.iter().map(partnership_from_row).collect()
    }

    async fn partnerships_for(&self, person_id: PersonId) -> Result<Vec<Partnership>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, genealogy_id, person_a_id, person_b_id, kind, start_date, end_date, \
             place_id, note FROM partnerships \
             WHERE person_a_id = ?1 OR person_b_id = ?1 ORDER BY id",
        )
        .bind(person_id.raw())
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;
        rows.iter().map(partnership_from_row).collect()
    }

    async fn update_partnership(
        &self,
        id: PartnershipId,
        profile: &PartnershipProfile,
    ) -> Result<Partnership, StoreError> {
        let result = sqlx::query(
            "UPDATE partnerships SET kind = ?, start_date = ?, end_date = ?, place_id = ?, \
             note = ? WHERE id = ?",
        )
        .bind(profile.kind.as_i64())
        .bind(encode_date(&profile.start_date))
        .bind(encode_date(&profile.end_date))
        .bind(profile.place.map(PlaceId::raw))
        .bind(profile.note.as_deref())
        .bind(id.raw())
        .execute(&self.pool)
        .await
        .map_err(map_write)?;

        if result.rows_affected() == 0 {
            return Err(not_found("partnership", id.raw()));
        }
        self.partnership(id).await
    }

    async fn delete_partnership(&self, id: PartnershipId) -> Result<(), StoreError> {
        let result = sqlx::query("DELETE FROM partnerships WHERE id = ?")
            .bind(id.raw())
            .execute(&self.pool)
            .await
            .map_err(map_write)?;
        if result.rows_affected() == 0 {
            return Err(not_found("partnership", id.raw()));
        }
        Ok(())
    }

    async fn insert_event(
        &self,
        genealogy_id: GenealogyId,
        person_id: PersonId,
        profile: &EventProfile,
        review: ReviewState,
    ) -> Result<Event, StoreError> {
        let mut connection = self.connection().await?;
        let id = insert_event_on(&mut connection, genealogy_id, person_id, profile, review).await?;
        Ok(Event {
            id,
            genealogy_id,
            person_id,
            review,
            profile: profile.clone(),
        })
    }

    async fn event(&self, id: EventId) -> Result<Event, StoreError> {
        let row = sqlx::query(
            "SELECT id, genealogy_id, person_id, review, kind, date, place_id, title, description, \
             story_order FROM events WHERE id = ?",
        )
        .bind(id.raw())
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?
        .ok_or(not_found("event", id.raw()))?;
        event_from_row(&row)
    }

    async fn events_of(&self, person_id: PersonId) -> Result<Vec<Event>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, genealogy_id, person_id, review, kind, date, place_id, title, description, \
             story_order FROM events WHERE person_id = ? ORDER BY id",
        )
        .bind(person_id.raw())
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;

        rows.iter().map(event_from_row).collect()
    }

    async fn events_of_genealogy(
        &self,
        genealogy_id: GenealogyId,
    ) -> Result<Vec<Event>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, genealogy_id, person_id, review, kind, date, place_id, title, description, \
             story_order FROM events WHERE genealogy_id = ? ORDER BY id",
        )
        .bind(genealogy_id.raw())
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;

        rows.iter().map(event_from_row).collect()
    }

    async fn update_event(
        &self,
        id: EventId,
        profile: &EventProfile,
        review: ReviewState,
    ) -> Result<Event, StoreError> {
        let result = sqlx::query(
            "UPDATE events SET kind = ?, date = ?, place_id = ?, title = ?, description = ?, \
             story_order = ?, review = ? WHERE id = ?",
        )
        .bind(profile.kind.as_i64())
        .bind(encode_date(&profile.date))
        .bind(profile.place.map(PlaceId::raw))
        .bind(profile.title.as_deref())
        .bind(profile.description.as_deref())
        .bind(i64::from(profile.story_order))
        .bind(review.as_i64())
        .bind(id.raw())
        .execute(&self.pool)
        .await
        .map_err(map_write)?;

        if result.rows_affected() == 0 {
            return Err(not_found("event", id.raw()));
        }
        self.event(id).await
    }

    async fn set_events_review(
        &self,
        person_id: PersonId,
        review: ReviewState,
    ) -> Result<u64, StoreError> {
        let result =
            sqlx::query("UPDATE events SET review = ? WHERE person_id = ? AND review <> ?")
                .bind(review.as_i64())
                .bind(person_id.raw())
                .bind(review.as_i64())
                .execute(&self.pool)
                .await
                .map_err(map_write)?;
        Ok(result.rows_affected())
    }

    async fn delete_event(&self, id: EventId) -> Result<(), StoreError> {
        let result = sqlx::query("DELETE FROM events WHERE id = ?")
            .bind(id.raw())
            .execute(&self.pool)
            .await
            .map_err(map_write)?;
        if result.rows_affected() == 0 {
            return Err(not_found("event", id.raw()));
        }
        Ok(())
    }

    /// 批量导入。
    ///
    /// 整个过程放在一个事务里：导入失败时不能留下半部谱——
    /// 少了世系边的成员会让下次导入撞上“重复生父”，用户根本没法靠重试修好。
    async fn import(
        &self,
        genealogy_id: GenealogyId,
        batch: &ImportBatch,
    ) -> Result<ImportCounts, StoreError> {
        let mut transaction = self.pool.begin().await.map_err(backend)?;

        let mut place_ids = Vec::with_capacity(batch.places.len());
        for place in &batch.places {
            place_ids.push(insert_place_on(&mut transaction, genealogy_id, place).await?);
        }

        let mut person_ids = Vec::with_capacity(batch.persons.len());
        for person in &batch.persons {
            // 批次里的地点是序号，到这里才换成真实 id。
            let mut profile = person.profile.clone();
            profile.birth_place = person
                .birth_place
                .and_then(|index| place_ids.get(index).copied());
            profile.death_place = person
                .death_place
                .and_then(|index| place_ids.get(index).copied());
            profile.burial_place = person
                .burial_place
                .and_then(|index| place_ids.get(index).copied());
            let id = insert_person_on(
                &mut transaction,
                genealogy_id,
                &profile,
                ReviewState::Approved,
            )
            .await?;
            person_ids.push(id);
        }

        let mut events = 0usize;
        for (index, person) in batch.persons.iter().enumerate() {
            let person_id = *person_ids
                .get(index)
                .ok_or_else(|| StoreError::Backend("导入批次的成员序号越界".to_owned()))?;
            for event in &person.events {
                let mut profile = event.profile.clone();
                profile.place = event.place.and_then(|place| place_ids.get(place).copied());
                insert_event_on(
                    &mut transaction,
                    genealogy_id,
                    person_id,
                    &profile,
                    ReviewState::Approved,
                )
                .await?;
                events += 1;
            }
        }

        for link in &batch.links {
            let parent = *person_ids
                .get(link.parent)
                .ok_or_else(|| StoreError::Backend("导入批次的世系边越界".to_owned()))?;
            let child = *person_ids
                .get(link.child)
                .ok_or_else(|| StoreError::Backend("导入批次的世系边越界".to_owned()))?;
            insert_kinship_on(
                &mut transaction,
                &ParentChild {
                    parent,
                    child,
                    role: link.role,
                    kind: link.kind,
                },
            )
            .await?;
        }

        for partnership in &batch.partnerships {
            let first = *person_ids
                .get(partnership.a)
                .ok_or_else(|| StoreError::Backend("导入批次的配偶序号越界".to_owned()))?;
            let second = *person_ids
                .get(partnership.b)
                .ok_or_else(|| StoreError::Backend("导入批次的配偶序号越界".to_owned()))?;
            let (person_a, person_b) = if first.raw() <= second.raw() {
                (first, second)
            } else {
                (second, first)
            };
            let mut profile = partnership.profile.clone();
            profile.place = partnership
                .place
                .and_then(|place| place_ids.get(place).copied());
            insert_partnership_on(&mut transaction, genealogy_id, person_a, person_b, &profile)
                .await?;
        }

        transaction.commit().await.map_err(backend)?;

        Ok(ImportCounts {
            places: place_ids.len(),
            persons: person_ids.len(),
            links: batch.links.len(),
            partnerships: batch.partnerships.len(),
            events,
        })
    }

    async fn insert_feedback(
        &self,
        content: &str,
        contact: Option<&str>,
        page: Option<&str>,
        client_key: &str,
        window_start: i64,
        max_in_window: i64,
    ) -> Result<Option<Feedback>, StoreError> {
        // BEGIN IMMEDIATE 先拿写锁再计数：若用普通 SELECT 再 INSERT，
        // 并发请求可能同时读到 4 条，一起通过「每小时 5 条」的检查。
        let mut connection = self.connection().await?;
        sqlx::query("BEGIN IMMEDIATE")
            .execute(&mut *connection)
            .await
            .map_err(map_write)?;
        let recent: Result<i64, _> = sqlx::query_scalar(
            "SELECT COUNT(*) FROM feedback WHERE client_key = ? AND created_at >= ?",
        )
        .bind(client_key)
        .bind(window_start)
        .fetch_one(&mut *connection)
        .await;
        let recent = match recent {
            Ok(count) => count,
            Err(error) => {
                let _ = sqlx::query("ROLLBACK").execute(&mut *connection).await;
                return Err(backend(error));
            }
        };
        if recent >= max_in_window {
            let _ = sqlx::query("ROLLBACK").execute(&mut *connection).await;
            return Ok(None);
        }
        let timestamp = now();
        let inserted = sqlx::query(
            "INSERT INTO feedback (content, contact, page, client_key, status, reply, created_at, \
             updated_at) VALUES (?, ?, ?, ?, 0, NULL, ?, ?)",
        )
        .bind(content)
        .bind(contact)
        .bind(page)
        .bind(client_key)
        .bind(timestamp)
        .bind(timestamp)
        .execute(&mut *connection)
        .await;
        let inserted = match inserted {
            Ok(result) => result,
            Err(error) => {
                let _ = sqlx::query("ROLLBACK").execute(&mut *connection).await;
                return Err(map_write(error));
            }
        };
        let id = FeedbackId::new(inserted.last_insert_rowid());
        if let Err(error) = sqlx::query("COMMIT").execute(&mut *connection).await {
            let _ = sqlx::query("ROLLBACK").execute(&mut *connection).await;
            return Err(backend(error));
        }
        drop(connection);
        self.feedback(id).await.map(Some)
    }

    async fn list_feedback(&self) -> Result<Vec<Feedback>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, content, contact, page, status, reply, created_at, updated_at \
             FROM feedback ORDER BY created_at DESC, id DESC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;
        rows.iter().map(feedback_from_row).collect()
    }

    async fn update_feedback(
        &self,
        id: FeedbackId,
        status: FeedbackStatus,
        reply: Option<&str>,
    ) -> Result<Feedback, StoreError> {
        let timestamp = now();
        let result = match reply {
            // None = 保留原回复；Some("") = 清空；其余 = 覆盖。
            Some(reply) => {
                let reply = reply.trim();
                let reply = (!reply.is_empty()).then_some(reply);
                sqlx::query(
                    "UPDATE feedback SET status = ?, reply = ?, updated_at = ? WHERE id = ?",
                )
                .bind(status.as_i64())
                .bind(reply)
                .bind(timestamp)
                .bind(id.raw())
                .execute(&self.pool)
                .await
                .map_err(map_write)?
            }
            None => sqlx::query("UPDATE feedback SET status = ?, updated_at = ? WHERE id = ?")
                .bind(status.as_i64())
                .bind(timestamp)
                .bind(id.raw())
                .execute(&self.pool)
                .await
                .map_err(map_write)?,
        };
        if result.rows_affected() == 0 {
            return Err(not_found("feedback", id.raw()));
        }
        self.feedback(id).await
    }

    async fn batch_update_feedback(
        &self,
        ids: &[FeedbackId],
        status: FeedbackStatus,
        reply: Option<&str>,
    ) -> Result<u64, StoreError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let timestamp = now();
        let normalized_reply = reply.map(str::trim).filter(|text| !text.is_empty());
        let mut transaction = self.pool.begin().await.map_err(backend)?;
        let mut changed = 0u64;
        for id in ids {
            let result = match reply {
                Some(_) => sqlx::query(
                    "UPDATE feedback SET status = ?, reply = ?, updated_at = ? WHERE id = ?",
                )
                .bind(status.as_i64())
                .bind(normalized_reply)
                .bind(timestamp)
                .bind(id.raw())
                .execute(&mut *transaction)
                .await
                .map_err(map_write)?,
                None => sqlx::query("UPDATE feedback SET status = ?, updated_at = ? WHERE id = ?")
                    .bind(status.as_i64())
                    .bind(timestamp)
                    .bind(id.raw())
                    .execute(&mut *transaction)
                    .await
                    .map_err(map_write)?,
            };
            changed += result.rows_affected();
        }
        transaction.commit().await.map_err(backend)?;
        Ok(changed)
    }
}

#[async_trait]
impl AuthStore for SqliteStore {
    async fn user_count(&self) -> Result<i64, StoreError> {
        sqlx::query_scalar("SELECT COUNT(*) FROM users")
            .fetch_one(&self.pool)
            .await
            .map_err(backend)
    }

    async fn user_by_username(&self, username: &str) -> Result<Option<(User, String)>, StoreError> {
        let row = sqlx::query(
            "SELECT id, username, display_name, role, branch_id, contact, status, created_at, password_hash \
             FROM users WHERE username = ?",
        )
        .bind(username)
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?;

        match row {
            None => Ok(None),
            Some(row) => Ok(Some((user_from_row(&row)?, text(&row, "password_hash")?))),
        }
    }

    async fn user_by_id(&self, id: UserId) -> Result<Option<User>, StoreError> {
        let row = sqlx::query(
            "SELECT id, username, display_name, role, branch_id, contact, status, created_at \
             FROM users WHERE id = ?",
        )
        .bind(id.raw())
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?;
        row.as_ref().map(user_from_row).transpose()
    }

    async fn insert_user(
        &self,
        profile: &UserProfile,
        password_hash: &str,
        contact: Option<&str>,
        status: UserStatus,
    ) -> Result<User, StoreError> {
        let created_at = now();
        let result = sqlx::query(
            "INSERT INTO users (username, display_name, password_hash, role, branch_id, contact, \
             status, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&profile.username)
        .bind(&profile.display_name)
        .bind(password_hash)
        .bind(profile.role.as_i64())
        .bind(profile.branch.map(BranchId::raw))
        .bind(contact)
        .bind(status.as_i64())
        .bind(created_at)
        .execute(&self.pool)
        .await
        .map_err(map_write)?;

        Ok(User {
            id: UserId::new(result.last_insert_rowid()),
            profile: profile.clone(),
            contact: contact.map(str::to_owned),
            status,
            created_at,
        })
    }

    async fn insert_initial_keeper(
        &self,
        profile: &UserProfile,
        password_hash: &str,
    ) -> Result<Option<User>, StoreError> {
        let created_at = now();
        // 单条 INSERT ... SELECT ... WHERE NOT EXISTS 在 SQLite 写锁下原子执行：
        // 并发的第二个请求要么看到已有账号插 0 行，要么在 busy_timeout 内等待后插 0 行。
        let result = sqlx::query(
            "INSERT INTO users (username, display_name, password_hash, role, branch_id, contact, \
             status, created_at) SELECT ?, ?, ?, ?, NULL, NULL, 1, ? \
             WHERE NOT EXISTS (SELECT 1 FROM users)",
        )
        .bind(&profile.username)
        .bind(&profile.display_name)
        .bind(password_hash)
        .bind(profile.role.as_i64())
        .bind(created_at)
        .execute(&self.pool)
        .await
        .map_err(map_write)?;
        if result.rows_affected() == 0 {
            return Ok(None);
        }
        Ok(Some(User {
            id: UserId::new(result.last_insert_rowid()),
            profile: profile.clone(),
            contact: None,
            status: UserStatus::Active,
            created_at,
        }))
    }

    async fn list_users(&self) -> Result<Vec<User>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, username, display_name, role, branch_id, contact, status, created_at \
             FROM users WHERE status = 1 ORDER BY role, id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;
        rows.iter().map(user_from_row).collect()
    }

    async fn list_pending_registrations(&self) -> Result<Vec<User>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, username, display_name, role, branch_id, contact, status, created_at \
             FROM users WHERE status = 0 ORDER BY created_at, id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;
        rows.iter().map(user_from_row).collect()
    }

    async fn approve_registrations(&self, ids: &[UserId]) -> Result<u64, StoreError> {
        self.set_registration_status(ids, UserStatus::Active).await
    }

    async fn reject_registrations(&self, ids: &[UserId]) -> Result<u64, StoreError> {
        self.set_registration_status(ids, UserStatus::Rejected)
            .await
    }

    async fn update_password_hash(&self, id: UserId, hash: &str) -> Result<(), StoreError> {
        let result = sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
            .bind(hash)
            .bind(id.raw())
            .execute(&self.pool)
            .await
            .map_err(map_write)?;
        if result.rows_affected() == 0 {
            return Err(not_found("user", id.raw()));
        }
        Ok(())
    }

    async fn set_user_branch(
        &self,
        id: UserId,
        branch: Option<BranchId>,
    ) -> Result<User, StoreError> {
        let result = sqlx::query("UPDATE users SET branch_id = ? WHERE id = ?")
            .bind(branch.map(BranchId::raw))
            .bind(id.raw())
            .execute(&self.pool)
            .await
            .map_err(map_write)?;
        if result.rows_affected() == 0 {
            return Err(not_found("user", id.raw()));
        }
        self.user_by_id(id)
            .await?
            .ok_or(not_found("user", id.raw()))
    }
    async fn touch_login(&self, id: UserId, at: i64) -> Result<(), StoreError> {
        sqlx::query("UPDATE users SET last_login_at = ? WHERE id = ?")
            .bind(at)
            .bind(id.raw())
            .execute(&self.pool)
            .await
            .map_err(backend)?;
        Ok(())
    }

    async fn insert_session(
        &self,
        token: &str,
        user_id: UserId,
        created_at: i64,
        expires_at: i64,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO sessions (token, user_id, created_at, expires_at) VALUES (?, ?, ?, ?)",
        )
        .bind(token)
        .bind(user_id.raw())
        .bind(created_at)
        .bind(expires_at)
        .execute(&self.pool)
        .await
        .map_err(map_write)?;
        Ok(())
    }

    async fn session_user(&self, token: &str, now: i64) -> Result<Option<User>, StoreError> {
        // 过期判断放在 SQL 里：应用层判过期会让"忘了判"成为一类静默的安全洞。
        let row = sqlx::query(
            "SELECT u.id, u.username, u.display_name, u.role, u.branch_id, u.contact, u.status, u.created_at \
             FROM sessions s JOIN users u ON u.id = s.user_id \
             WHERE s.token = ?1 AND s.expires_at > ?2 AND u.status = 1",
        )
        .bind(token)
        .bind(now)
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?;
        row.as_ref().map(user_from_row).transpose()
    }

    async fn delete_session(&self, token: &str) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM sessions WHERE token = ?")
            .bind(token)
            .execute(&self.pool)
            .await
            .map_err(backend)?;
        Ok(())
    }

    async fn delete_user_sessions(&self, user_id: UserId) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM sessions WHERE user_id = ?")
            .bind(user_id.raw())
            .execute(&self.pool)
            .await
            .map_err(backend)?;
        Ok(())
    }

    async fn purge_sessions(&self, now: i64) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
            .bind(now)
            .execute(&self.pool)
            .await
            .map_err(backend)?;
        Ok(())
    }

    async fn record_audit(
        &self,
        at: i64,
        user_id: Option<UserId>,
        method: &str,
        path: &str,
        status: u16,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO audit_log (at, user_id, method, path, status) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(at)
        .bind(user_id.map(UserId::raw))
        .bind(method)
        .bind(path)
        .bind(i64::from(status))
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(())
    }

    async fn recent_audit(&self, limit: i64) -> Result<Vec<AuditEntry>, StoreError> {
        let rows = sqlx::query(
            "SELECT a.at, a.method, a.path, a.status, u.username \
             FROM audit_log a LEFT JOIN users u ON u.id = a.user_id \
             ORDER BY a.at DESC, a.id DESC LIMIT ?",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;

        rows.iter()
            .map(|row| {
                Ok(AuditEntry {
                    at: i64_value(row, "at")?,
                    username: opt_text(row, "username")?,
                    method: text(row, "method")?,
                    path: text(row, "path")?,
                    status: i64_value(row, "status")? as u16,
                })
            })
            .collect()
    }
}

fn branch_from_row(row: &SqliteRow) -> Result<Branch, StoreError> {
    Ok(Branch {
        id: BranchId::new(i64_value(row, "id")?),
        genealogy_id: GenealogyId::new(i64_value(row, "genealogy_id")?),
        profile: BranchProfile {
            name: text(row, "name")?,
            founder: PersonId::new(i64_value(row, "founder_id")?),
            parent: opt_i64(row, "parent_id")?.map(BranchId::new),
            note: opt_text(row, "note")?,
        },
    })
}

fn place_from_row(row: &SqliteRow) -> Result<Place, StoreError> {
    Ok(Place {
        id: PlaceId::new(i64_value(row, "id")?),
        genealogy_id: GenealogyId::new(i64_value(row, "genealogy_id")?),
        profile: PlaceProfile {
            historical_name: text(row, "historical_name")?,
            modern_name: opt_text(row, "modern_name")?,
            province_code: opt_text(row, "province_code")?,
            province_name: opt_text(row, "province_name")?,
            city_code: opt_text(row, "city_code")?,
            city_name: opt_text(row, "city_name")?,
            county_code: opt_text(row, "county_code")?,
            county_name: opt_text(row, "county_name")?,
            detail: opt_text(row, "detail")?,
            lat: row.try_get("lat").map_err(backend)?,
            lng: row.try_get("lng").map_err(backend)?,
            precision: CoordPrecision::from_i64(i64_value(row, "precision")?),
            note: opt_text(row, "note")?,
        },
    })
}

fn feedback_from_row(row: &SqliteRow) -> Result<Feedback, StoreError> {
    Ok(Feedback {
        id: FeedbackId::new(i64_value(row, "id")?),
        content: text(row, "content")?,
        contact: opt_text(row, "contact")?,
        page: opt_text(row, "page")?,
        status: FeedbackStatus::from_i64(i64_value(row, "status")?),
        reply: opt_text(row, "reply")?,
        created_at: i64_value(row, "created_at")?,
        updated_at: i64_value(row, "updated_at")?,
    })
}

fn user_from_row(row: &SqliteRow) -> Result<User, StoreError> {
    Ok(User {
        id: UserId::new(i64_value(row, "id")?),
        profile: UserProfile {
            username: text(row, "username")?,
            display_name: text(row, "display_name")?,
            role: Role::from_i64(i64_value(row, "role")?),
            branch: opt_i64(row, "branch_id")?.map(BranchId::new),
        },
        contact: opt_text(row, "contact")?,
        status: UserStatus::from_i64(i64_value(row, "status")?),
        created_at: i64_value(row, "created_at")?,
    })
}

async fn insert_place_on(
    connection: &mut SqliteConnection,
    genealogy_id: GenealogyId,
    profile: &PlaceProfile,
) -> Result<PlaceId, StoreError> {
    let result = sqlx::query(
        "INSERT INTO places (genealogy_id, historical_name, modern_name, province_code, \
         province_name, city_code, city_name, county_code, county_name, detail, lat, lng, \
         precision, note, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(genealogy_id.raw())
    .bind(&profile.historical_name)
    .bind(profile.modern_name.as_deref())
    .bind(profile.province_code.as_deref())
    .bind(profile.province_name.as_deref())
    .bind(profile.city_code.as_deref())
    .bind(profile.city_name.as_deref())
    .bind(profile.county_code.as_deref())
    .bind(profile.county_name.as_deref())
    .bind(profile.detail.as_deref())
    .bind(profile.lat)
    .bind(profile.lng)
    .bind(profile.precision.as_i64())
    .bind(profile.note.as_deref())
    .bind(now())
    .execute(&mut *connection)
    .await
    .map_err(map_write)?;

    Ok(PlaceId::new(result.last_insert_rowid()))
}

async fn insert_person_on(
    connection: &mut SqliteConnection,
    genealogy_id: GenealogyId,
    profile: &PersonProfile,
    review: ReviewState,
) -> Result<PersonId, StoreError> {
    let timestamp = now();
    let result = sqlx::query(
        "INSERT INTO persons (genealogy_id, review, name, sex, generation, generation_char, \
         generation_rank, courtesy_name, art_name, birth_date, death_date, birth_place_id, \
         death_place_id, burial_place_id, note, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(genealogy_id.raw())
    .bind(review.as_i64())
    .bind(&profile.name)
    .bind(profile.sex.as_i64())
    .bind(profile.generation)
    .bind(profile.generation_char.as_deref())
    .bind(profile.generation_rank)
    .bind(profile.courtesy_name.as_deref())
    .bind(profile.art_name.as_deref())
    .bind(encode_date(&profile.birth))
    .bind(encode_date(&profile.death))
    .bind(profile.birth_place.map(PlaceId::raw))
    .bind(profile.death_place.map(PlaceId::raw))
    .bind(profile.burial_place.map(PlaceId::raw))
    .bind(profile.note.as_deref())
    .bind(timestamp)
    .bind(timestamp)
    .execute(&mut *connection)
    .await
    .map_err(map_write)?;

    Ok(PersonId::new(result.last_insert_rowid()))
}

async fn insert_kinship_on(
    connection: &mut SqliteConnection,
    link: &ParentChild,
) -> Result<(), StoreError> {
    sqlx::query("INSERT INTO parent_child (parent_id, child_id, role, kind) VALUES (?, ?, ?, ?)")
        .bind(link.parent.raw())
        .bind(link.child.raw())
        .bind(link.role.as_i64())
        .bind(link.kind.as_i64())
        .execute(&mut *connection)
        .await
        .map_err(map_write)?;
    Ok(())
}

async fn insert_partnership_on(
    connection: &mut SqliteConnection,
    genealogy_id: GenealogyId,
    person_a: PersonId,
    person_b: PersonId,
    profile: &PartnershipProfile,
) -> Result<PartnershipId, StoreError> {
    let result = sqlx::query(
        "INSERT INTO partnerships (genealogy_id, person_a_id, person_b_id, kind, start_date, \
         end_date, place_id, note, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(genealogy_id.raw())
    .bind(person_a.raw())
    .bind(person_b.raw())
    .bind(profile.kind.as_i64())
    .bind(encode_date(&profile.start_date))
    .bind(encode_date(&profile.end_date))
    .bind(profile.place.map(PlaceId::raw))
    .bind(profile.note.as_deref())
    .bind(now())
    .execute(&mut *connection)
    .await
    .map_err(map_write)?;

    Ok(PartnershipId::new(result.last_insert_rowid()))
}

async fn insert_event_on(
    connection: &mut SqliteConnection,
    genealogy_id: GenealogyId,
    person_id: PersonId,
    profile: &EventProfile,
    review: ReviewState,
) -> Result<EventId, StoreError> {
    let result = sqlx::query(
        "INSERT INTO events (genealogy_id, person_id, review, kind, date, place_id, title, \
         description, story_order, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(genealogy_id.raw())
    .bind(person_id.raw())
    .bind(review.as_i64())
    .bind(profile.kind.as_i64())
    .bind(encode_date(&profile.date))
    .bind(profile.place.map(PlaceId::raw))
    .bind(profile.title.as_deref())
    .bind(profile.description.as_deref())
    .bind(i64::from(profile.story_order))
    .bind(now())
    .execute(&mut *connection)
    .await
    .map_err(map_write)?;

    Ok(EventId::new(result.last_insert_rowid()))
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or_default()
}

/// 给列清单加表前缀。
///
/// CTE 里 `id` 在 `up` 和 `persons` 两边都存在，不加前缀会被 SQLite 判为歧义列；
/// 从同一份常量派生，保证加列时不会出现两处不一致。
///
/// 拼接出来的 SQL 需要 `AssertSqlSafe` 才能交给 sqlx 0.9 —— 那个包装不是格式化噪音，
/// 而是一句声明：“我审查过这段拼接，插值部分只有 `const` 列名，没有用户输入”。
/// 拼进用户数据的地方一律用 `?` 占位符，绝不走这条路。
fn person_columns(prefix: &str) -> String {
    PERSON_COLUMNS
        .split(',')
        .map(|column| format!("{prefix}.{}", column.trim()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn backend(error: sqlx::Error) -> StoreError {
    StoreError::Backend(error.to_string())
}

/// 写操作的错误分类。
///
/// 唯一约束和主键冲突是“调用方重复提交”而非故障，必须和真正的后端错误区分开，
/// 否则接口会在客户端重试时不断返回 500，把可自愈的问题伪装成事故。
fn map_write(error: sqlx::Error) -> StoreError {
    if let sqlx::Error::Database(db) = &error {
        if db.is_unique_violation() {
            return StoreError::Conflict(db.message().to_owned());
        }
        if db.is_foreign_key_violation() {
            return StoreError::Conflict(format!("外键约束不满足：{}", db.message()));
        }
    }
    backend(error)
}

fn not_found(entity: &'static str, id: i64) -> StoreError {
    StoreError::NotFound { entity, id }
}

fn i64_value(row: &SqliteRow, column: &str) -> Result<i64, StoreError> {
    row.try_get::<i64, _>(column).map_err(backend)
}

fn opt_i64(row: &SqliteRow, column: &str) -> Result<Option<i64>, StoreError> {
    row.try_get::<Option<i64>, _>(column).map_err(backend)
}

fn text(row: &SqliteRow, column: &str) -> Result<String, StoreError> {
    row.try_get::<String, _>(column).map_err(backend)
}

fn opt_text(row: &SqliteRow, column: &str) -> Result<Option<String>, StoreError> {
    row.try_get::<Option<String>, _>(column).map_err(backend)
}

/// 日期存 JSON 而不是拆列：结构变化时不需要改表，且原文和精度作为一个整体读写，
/// 不会出现“月更新了但日没更新”的半截状态。
fn encode_date(date: &Option<PartialDate>) -> Option<String> {
    date.as_ref()
        .map(|value| serde_json::to_string(value).expect("PartialDate 序列化不会失败"))
}

fn decode_date(raw: Option<String>, column: &str) -> Result<Option<PartialDate>, StoreError> {
    raw.map(|text| {
        serde_json::from_str(&text)
            .map_err(|error| StoreError::Backend(format!("{column} 解析失败：{error}")))
    })
    .transpose()
}

fn genealogy_from_row(row: &SqliteRow) -> Result<Genealogy, StoreError> {
    Ok(Genealogy {
        id: GenealogyId::new(i64_value(row, "id")?),
        profile: GenealogyProfile {
            title: text(row, "title")?,
            surname: opt_text(row, "surname")?,
            hall_name: opt_text(row, "hall_name")?,
            commandery: opt_text(row, "commandery")?,
            ancestor: opt_text(row, "ancestor")?,
            preface: opt_text(row, "preface")?,
            compiled_at: opt_i64(row, "compiled_at")?,
        },
    })
}

fn person_from_row(row: &SqliteRow) -> Result<Person, StoreError> {
    Ok(Person {
        id: PersonId::new(i64_value(row, "id")?),
        genealogy_id: GenealogyId::new(i64_value(row, "genealogy_id")?),
        review: ReviewState::from_i64(i64_value(row, "review")?),
        branch: opt_i64(row, "branch_id")?.map(BranchId::new),
        profile: PersonProfile {
            name: text(row, "name")?,
            sex: Sex::from_i64(i64_value(row, "sex")?),
            generation: opt_i64(row, "generation")?.map(|value| value as i32),
            generation_char: opt_text(row, "generation_char")?,
            generation_rank: opt_i64(row, "generation_rank")?.map(|value| value as i32),
            courtesy_name: opt_text(row, "courtesy_name")?,
            art_name: opt_text(row, "art_name")?,
            birth: decode_date(opt_text(row, "birth_date")?, "birth_date")?,
            death: decode_date(opt_text(row, "death_date")?, "death_date")?,
            birth_place: opt_i64(row, "birth_place_id")?.map(PlaceId::new),
            death_place: opt_i64(row, "death_place_id")?.map(PlaceId::new),
            burial_place: opt_i64(row, "burial_place_id")?.map(PlaceId::new),
            note: opt_text(row, "note")?,
        },
    })
}

fn link_from_row(row: &SqliteRow) -> Result<ParentChild, StoreError> {
    Ok(ParentChild {
        parent: PersonId::new(i64_value(row, "parent_id")?),
        child: PersonId::new(i64_value(row, "child_id")?),
        role: ParentRole::from_i64(i64_value(row, "role")?),
        kind: RelationKind::from_i64(i64_value(row, "kind")?),
    })
}

fn partnership_from_row(row: &SqliteRow) -> Result<Partnership, StoreError> {
    Ok(Partnership {
        id: PartnershipId::new(i64_value(row, "id")?),
        genealogy_id: GenealogyId::new(i64_value(row, "genealogy_id")?),
        person_a: PersonId::new(i64_value(row, "person_a_id")?),
        person_b: PersonId::new(i64_value(row, "person_b_id")?),
        profile: PartnershipProfile {
            kind: zupu_domain::PartnershipKind::from_i64(i64_value(row, "kind")?),
            start_date: decode_date(opt_text(row, "start_date")?, "start_date")?,
            end_date: decode_date(opt_text(row, "end_date")?, "end_date")?,
            place: opt_i64(row, "place_id")?.map(PlaceId::new),
            note: opt_text(row, "note")?,
        },
    })
}

fn kin_node(row: &SqliteRow) -> Result<KinNode, StoreError> {
    Ok(KinNode {
        person: person_from_row(row)?,
        depth: i64_value(row, "depth")? as u32,
    })
}

fn event_from_row(row: &SqliteRow) -> Result<Event, StoreError> {
    Ok(Event {
        id: EventId::new(i64_value(row, "id")?),
        genealogy_id: GenealogyId::new(i64_value(row, "genealogy_id")?),
        person_id: PersonId::new(i64_value(row, "person_id")?),
        review: ReviewState::from_i64(i64_value(row, "review")?),
        profile: EventProfile {
            kind: EventKind::from_i64(i64_value(row, "kind")?),
            date: decode_date(opt_text(row, "date")?, "date")?,
            place: opt_i64(row, "place_id")?.map(PlaceId::new),
            title: opt_text(row, "title")?,
            description: opt_text(row, "description")?,
            story_order: i64_value(row, "story_order")? as i32,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 老库升级：同一个孩子的生父与生母，应自动成为一段婚姻关系。
    ///
    /// 这是唯一一次会改存量数据的迁移；如果回填漏了，老用户打开新界面会看到
    /// 父母是父母、夫妻却是陌生人，而且不会有人主动去补录几十年前的婚姻。
    #[tokio::test]
    async fn 升级时从共同子女回填伴侣关系() {
        let store = SqliteStore::connect("sqlite::memory:")
            .await
            .expect("内存库应当可以打开");
        let legacy = [
            include_str!("../../migrations/0001_init.sql"),
            include_str!("../../migrations/0002_auth.sql"),
            include_str!("../../migrations/0003_review.sql"),
            include_str!("../../migrations/0004_branch.sql"),
            include_str!("../../migrations/0005_prefecture.sql"),
        ];
        for script in legacy {
            sqlx::raw_sql(script)
                .execute(&store.pool)
                .await
                .expect("旧版建表应当成功");
        }
        sqlx::raw_sql("PRAGMA user_version = 5")
            .execute(&store.pool)
            .await
            .expect("版本号应当可以设置");

        sqlx::raw_sql(
            "INSERT INTO genealogies (id, title, created_at) VALUES (1, '旧谱', 0); \
             INSERT INTO persons (id, genealogy_id, name, sex, created_at, updated_at) VALUES \
               (1, 1, '刘父', 1, 0, 0), (2, 1, '王母', 2, 0, 0), \
               (3, 1, '刘子', 1, 0, 0), (4, 1, '刘女', 2, 0, 0), \
               (5, 1, '嗣父', 1, 0, 0), (6, 1, '继母', 2, 0, 0); \
             INSERT INTO parent_child (parent_id, child_id, role, kind) VALUES \
               (1, 3, 0, 0), (2, 3, 1, 0), (1, 4, 0, 0), (2, 4, 1, 0), \
               /* 过继父/继母不能被配成假配偶 */ \
               (5, 3, 0, 1), (6, 4, 1, 2);",
        )
        .execute(&store.pool)
        .await
        .expect("旧数据应当可以写入");

        store.migrate().await.expect("升级应当成功");

        let partnerships = store
            .partnerships_of(GenealogyId::new(1))
            .await
            .expect("可以读取伴侣关系");
        assert_eq!(
            partnerships.len(),
            1,
            "只应回填生父 + 生母一条关系；过继父/继母不能被配成假配偶"
        );
        let partnership = &partnerships[0];
        assert_eq!(partnership.person_a, PersonId::new(1));
        assert_eq!(partnership.person_b, PersonId::new(2));
        assert_eq!(
            partnership.profile.kind,
            zupu_domain::PartnershipKind::Married
        );

        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&store.pool)
            .await
            .expect("可以读取版本号");
        assert_eq!(version, 8);
    }
}
