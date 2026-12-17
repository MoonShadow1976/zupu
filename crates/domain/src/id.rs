use serde::{Deserialize, Serialize};

/// 强类型 ID。
///
/// 族谱里有四类实体，若全部用裸 `i64`，把 `PlaceId` 传进人员查询也能编译通过，
/// 而这类错误在 SQL 里不会报错、只会静默返回错误的行。用一个宏生成互不兼容的包装类型，
/// 成本只有一行类型定义，换来的是编译器替我们检查参数顺序。
macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(i64);

        impl $name {
            pub const fn new(raw: i64) -> Self {
                Self(raw)
            }

            /// 交给 SQL 层时用的原始值。
            pub const fn raw(self) -> i64 {
                self.0
            }
        }

        impl From<i64> for $name {
            fn from(raw: i64) -> Self {
                Self(raw)
            }
        }

        impl From<$name> for i64 {
            fn from(id: $name) -> Self {
                id.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

id_type!(
    /// 谱籍：一个家族的一部谱（谱头所在的那条记录）。
    GenealogyId
);
id_type!(
    /// 族人（谱内成员）。
    PersonId
);
id_type!(
    /// 地点：古今地名与坐标的载体。
    PlaceId
);
id_type!(
    /// 事件：某人在某时某地发生的事。
    EventId
);
id_type!(
    /// 用户：能登录这个系统的人。
    UserId
);
id_type!(
    /// 房 / 支派。
    BranchId
);
id_type!(
    /// 配偶 / 伴侣关系。
    PartnershipId
);
id_type!(
    /// 反馈 / 建议。
    FeedbackId
);
