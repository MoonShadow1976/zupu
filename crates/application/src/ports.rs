use async_trait::async_trait;
use thiserror::Error;
use zupu_domain::{
    Branch, BranchId, BranchProfile, Event, EventId, EventProfile, Feedback, FeedbackId,
    FeedbackStatus, Genealogy, GenealogyId, GenealogyProfile, KinNode, ParentChild, Partnership,
    PartnershipId, PartnershipProfile, Person, PersonId, PersonProfile, Place, PlaceId,
    PlaceProfile, ReviewState,
};

use crate::import::{ImportBatch, ImportCounts};

/// 存储层拒绝请求的方式。
///
/// 与 `DomainError` 分开，是因为二者的处置完全不同：领域错误说明“数据不对，改数据”，
/// 存储错误说明“环境出了问题，重试或修基础设施”。混在一起的话，HTTP 层就没法给出正确状态码。
#[derive(Debug, Error)]
pub enum StoreError {
    #[error("{entity} 不存在（id={id}）")]
    NotFound { entity: &'static str, id: i64 },

    #[error("唯一约束冲突：{0}")]
    Conflict(String),

    #[error("存储后端错误：{0}")]
    Backend(String),
}

/// 存储端口。
///
/// 所有方法都返回具体记录而不是 `Option`：族谱的调用方几乎总是“拿到就用”，
/// 让每个调用点都去解包 `Option` 只会制造噪音，缺记录统一由 `NotFound` 表达。
///
/// 用 `async_trait` 而不是原生 `async fn in trait`，是因为后者目前还不能用于
/// `dyn Store`，而这里需要把实现放进 `Arc<dyn Store>` 以便在测试里换成内存实现。
#[async_trait]
pub trait Store: Send + Sync + 'static {
    async fn insert_genealogy(&self, profile: &GenealogyProfile) -> Result<Genealogy, StoreError>;
    async fn genealogy(&self, id: GenealogyId) -> Result<Genealogy, StoreError>;
    /// 全部谱，按建谱顺序。
    ///
    /// 页面打开时得先知道"库里有没有谱、是哪一部"：一部都没有时要转去建谱，
    /// 而不是拿一个猜出来的 id 去撞 404。单谱的家庭用不着选择器，但"空库"必须能区分。
    async fn genealogies(&self) -> Result<Vec<Genealogy>, StoreError>;

    async fn insert_place(
        &self,
        genealogy_id: GenealogyId,
        profile: &PlaceProfile,
    ) -> Result<Place, StoreError>;
    async fn place(&self, id: PlaceId) -> Result<Place, StoreError>;
    async fn places_of(&self, genealogy_id: GenealogyId) -> Result<Vec<Place>, StoreError>;
    async fn update_place(&self, id: PlaceId, profile: &PlaceProfile) -> Result<Place, StoreError>;

    async fn insert_person(
        &self,
        genealogy_id: GenealogyId,
        profile: &PersonProfile,
        review: ReviewState,
    ) -> Result<Person, StoreError>;
    async fn person(&self, id: PersonId) -> Result<Person, StoreError>;
    async fn persons_of(&self, genealogy_id: GenealogyId) -> Result<Vec<Person>, StoreError>;
    async fn update_person(
        &self,
        id: PersonId,
        profile: &PersonProfile,
        review: ReviewState,
    ) -> Result<Person, StoreError>;
    /// 只改审核状态（核可、或编辑改动后打回待审）。
    async fn set_person_review(
        &self,
        id: PersonId,
        review: ReviewState,
    ) -> Result<Person, StoreError>;
    async fn delete_person(&self, id: PersonId) -> Result<(), StoreError>;

    async fn list_branches(&self, genealogy_id: GenealogyId) -> Result<Vec<Branch>, StoreError>;
    async fn branch(&self, id: BranchId) -> Result<Branch, StoreError>;
    async fn insert_branch(
        &self,
        genealogy_id: GenealogyId,
        profile: &BranchProfile,
    ) -> Result<Branch, StoreError>;
    /// 把房祖及其后代归到这房（不动已分到下级房的人）。
    async fn adopt_descendants(
        &self,
        founder: PersonId,
        branch: BranchId,
        previous: Option<BranchId>,
    ) -> Result<u64, StoreError>;
    /// 一键核可整部谱里所有待审的人和事。
    async fn approve_pending(&self, genealogy_id: GenealogyId) -> Result<u64, StoreError>;
    async fn delete_branch(&self, id: BranchId) -> Result<(), StoreError>;

    async fn set_person_branch(
        &self,
        id: PersonId,
        branch: Option<BranchId>,
    ) -> Result<Person, StoreError>;

    async fn insert_kinship(&self, link: &ParentChild) -> Result<(), StoreError>;
    /// 原子替换某个孩子在某个角色（父/母）下的全部世系边。
    ///
    /// 「把父亲从 A 改成 B」如果拆成删一条、加一条，第二步失败就会留下没有父亲的孩子；
    /// 存储层在同一个事务里完成删除与插入，才不会出现中间状态。
    async fn replace_kinship(&self, link: &ParentChild) -> Result<(), StoreError>;
    /// 删掉一条世系边。改错父母是录入时最常见的错误，没有删边就只能删人重录。
    async fn delete_kinship(&self, link: &ParentChild) -> Result<(), StoreError>;
    async fn kinship_links(
        &self,
        genealogy_id: GenealogyId,
    ) -> Result<Vec<ParentChild>, StoreError>;
    async fn parents_of(&self, id: PersonId) -> Result<Vec<ParentChild>, StoreError>;
    async fn children_of(&self, id: PersonId) -> Result<Vec<ParentChild>, StoreError>;

    /// 逐层上溯。`max_depth` 由调用方限制，避免一部几千人的谱被一次递归查询拖垮。
    async fn ancestors_of(&self, id: PersonId, max_depth: u32) -> Result<Vec<KinNode>, StoreError>;
    async fn descendants_of(
        &self,
        id: PersonId,
        max_depth: u32,
    ) -> Result<Vec<KinNode>, StoreError>;

    async fn insert_partnership(
        &self,
        genealogy_id: GenealogyId,
        person_a: PersonId,
        person_b: PersonId,
        profile: &PartnershipProfile,
    ) -> Result<Partnership, StoreError>;
    async fn partnership(&self, id: PartnershipId) -> Result<Partnership, StoreError>;
    async fn partnerships_of(
        &self,
        genealogy_id: GenealogyId,
    ) -> Result<Vec<Partnership>, StoreError>;
    async fn partnerships_for(&self, person_id: PersonId) -> Result<Vec<Partnership>, StoreError>;
    async fn update_partnership(
        &self,
        id: PartnershipId,
        profile: &PartnershipProfile,
    ) -> Result<Partnership, StoreError>;
    async fn delete_partnership(&self, id: PartnershipId) -> Result<(), StoreError>;

    async fn insert_event(
        &self,
        genealogy_id: GenealogyId,
        person_id: PersonId,
        profile: &EventProfile,
        review: ReviewState,
    ) -> Result<Event, StoreError>;
    async fn event(&self, id: EventId) -> Result<Event, StoreError>;
    async fn events_of(&self, person_id: PersonId) -> Result<Vec<Event>, StoreError>;
    /// 整部谱的事件。导出需要一次拿全，逐个成员去查会变成 N+1。
    async fn events_of_genealogy(
        &self,
        genealogy_id: GenealogyId,
    ) -> Result<Vec<Event>, StoreError>;
    async fn update_event(
        &self,
        id: EventId,
        profile: &EventProfile,
        review: ReviewState,
    ) -> Result<Event, StoreError>;
    /// 把某人的事件整体改成同一个审核状态（核可某人时连他的事一起核）。
    async fn set_events_review(
        &self,
        person_id: PersonId,
        review: ReviewState,
    ) -> Result<u64, StoreError>;
    async fn delete_event(&self, id: EventId) -> Result<(), StoreError>;

    // ── 反馈 ──────────────────────────────────────────────
    /// 原子地「限流 + 写一条反馈」：窗口内已有 `max_in_window` 条时返回 None。
    ///
    /// 计数与插入必须在同一存储层临界区完成，否则并发突发请求会同时通过检查。
    /// `client_key` 只用于限流统计，不进入领域模型。
    async fn insert_feedback(
        &self,
        content: &str,
        contact: Option<&str>,
        page: Option<&str>,
        client_key: &str,
        window_start: i64,
        max_in_window: i64,
    ) -> Result<Option<Feedback>, StoreError>;
    async fn list_feedback(&self) -> Result<Vec<Feedback>, StoreError>;
    /// `reply = Some("")` 表示清空回复；`None` 表示保留原回复。
    async fn update_feedback(
        &self,
        id: FeedbackId,
        status: FeedbackStatus,
        reply: Option<&str>,
    ) -> Result<Feedback, StoreError>;
    async fn batch_update_feedback(
        &self,
        ids: &[FeedbackId],
        status: FeedbackStatus,
        reply: Option<&str>,
    ) -> Result<u64, StoreError>;

    /// 批量导入。
    ///
    /// 必须是**一个**方法而不是“先插地点、再插人”的若干次调用：只有把整批交给存储层，
    /// 实现方才能把它们放进同一个事务。导入失败留下半部谱，是比导入失败更坏的结局。
    async fn import(
        &self,
        genealogy_id: GenealogyId,
        batch: &ImportBatch,
    ) -> Result<ImportCounts, StoreError>;
}
