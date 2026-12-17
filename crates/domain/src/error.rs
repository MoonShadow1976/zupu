use thiserror::Error;

/// 领域层只拒绝“这条数据本身不成立”的输入。
///
/// 找不到记录、连接断开、并发冲突属于上层关注点，不进这个枚举——
/// 否则领域规则会和基础设施错误混在一起，测试时无法区分“规则拒绝”与“环境坏了”。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DomainError {
    #[error("{field} 不能为空")]
    Blank { field: &'static str },

    #[error("{field} 超过 {max} 个字符")]
    TooLong { field: &'static str, max: usize },

    #[error("{field} 超出允许范围：{value}")]
    OutOfRange { field: &'static str, value: i64 },

    #[error("月份必须在 1..=12，收到 {0}")]
    InvalidMonth(u8),

    #[error("日必须在 1..=31，收到 {0}")]
    InvalidDay(u8),

    #[error("填了 {field} 就必须补全上一级时间单位（月需有年，日需有月）")]
    IncompleteDate { field: &'static str },

    #[error("卒年 {death} 早于生年 {birth}，请核对谱书")]
    DeathBeforeBirth { birth: i32, death: i32 },

    #[error("纬度必须在 -90..=90、经度必须在 -180..=180，且两者必须同时给出")]
    InvalidCoordinate,

    #[error("成员不能与自身建立亲属关系")]
    SelfKinship,

    #[error("同一个人不能同时是孩子的父亲和母亲")]
    ParentInBothRoles,

    #[error("成员不能与自己建立配偶关系")]
    SelfPartnership,

    #[error("这两人已经是配偶关系")]
    DuplicatePartnership,

    #[error("配偶关系结束年 {end} 早于开始年 {start}，请核对")]
    PartnershipEndBeforeStart { start: i32, end: i32 },

    #[error("配偶双方不能同时是直系血亲（祖先与后代）")]
    PartnershipBetweenAncestors,

    #[error("配偶双方不能再建立父母子女关系，请先解除配偶关系")]
    KinshipBetweenPartners,

    #[error("请指定一位已有成员，或提供新成员资料（二选一）")]
    InvalidRelativeTarget,

    #[error("同一 child 只能有一位生父：已有 {existing}，又试图加入 {incoming}")]
    DuplicateBiologicalParent { existing: i64, incoming: i64 },

    #[error("这条世系关系已存在（{parent} -> {child}）")]
    DuplicateKinship { parent: i64, child: i64 },

    #[error("两个成员不属于同一部谱，不能建立世系关系")]
    CrossGenealogy,

    #[error("世系成环（{path}），通常是祖孙接反了")]
    KinshipCycle { path: String },

    #[error("导入文件里没有任何成员记录（INDI）")]
    EmptyGedcom,

    /// 导入时发现的、用一句人话说得清的批级问题。
    ///
    /// 单个成员的错误可以靠告警带过，但结构性错误（成环、重复边）必须整体拒绝——
    /// 这些错误会让人物索引和世次推算永久错位，不能靠“先导进来再说”糊过去。
    #[error("{0}")]
    ImportInconsistent(String),

    #[error("用户名只能由 2–32 个英文字母、数字或 _ - . 组成")]
    InvalidUsername,

    #[error("口令至少需要 8 位")]
    WeakPassword,

    #[error("口令最长 128 位")]
    PasswordTooLong,
}
