//! 族谱领域核心。
//!
//! 这一层刻意不依赖 Axum / SQLx / chrono：族谱的规则（一个人只能有一位生父、
//! 世系不能成环、生卒年不能倒置）必须能在没有数据库和网络的情况下被测试。
//! 唯一的“外部”依赖是 serde，用于让领域类型直接成为 API 的表示——见 `person` 模块的说明。

pub mod auth;
pub mod branch;
pub mod error;
pub mod event;
pub mod feedback;
pub mod genealogy;
pub mod id;
pub mod kinship;
pub mod partnership;
pub mod person;
pub mod place;
pub mod review;
pub mod story;
pub mod time;

pub use auth::{Role, User, UserProfile, UserStatus, validate_password};
pub use branch::{Branch, BranchProfile};
pub use error::DomainError;
pub use event::{Event, EventKind, EventProfile};
pub use feedback::{Feedback, FeedbackStatus};
pub use genealogy::{Genealogy, GenealogyProfile};
pub use id::{
    BranchId, EventId, FeedbackId, GenealogyId, PartnershipId, PersonId, PlaceId, UserId,
};
pub use kinship::{
    KinNode, ParentChild, ParentRole, RelationKind, detect_cycle, ensure_single_biological_parent,
    find_cycle, is_ancestor,
};
pub use partnership::{Partnership, PartnershipKind, PartnershipProfile};
pub use person::{Person, PersonProfile, Sex};
pub use place::{CoordPrecision, Place, PlaceProfile};
pub use review::ReviewState;
pub use story::{Story, StoryEntry, StorySource};
pub use time::PartialDate;
