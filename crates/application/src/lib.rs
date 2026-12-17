//! 用例层：把领域规则编排成完整操作，并通过端口向存储层要数据。
//!
//! 这一层的全部意义在于“可以被替换”：应用层只认识 `ports::Store` 这个 trait，
//! 因此换 SQLite、换 Postgres、甚至换成本地文件都能不动业务逻辑。

pub mod actor;
pub mod admin;
pub mod auth;
pub mod error;
pub mod formats;
pub mod gedcom;
pub mod geocode;
pub mod geojson;
pub mod import;
pub mod ports;
mod service;

pub use actor::Actor;
pub use admin::AdminError;
pub use auth::{AuditEntry, AuthError, AuthService, AuthStore, SESSION_TTL_SECONDS};
pub use error::ServiceError;
pub use import::{ImportBatch, ImportCounts, ImportSummary};
pub use ports::{Store, StoreError};
pub use service::{
    AddChildOutcome, AddSpouseOutcome, DEFAULT_DEPTH, GeocodeReport, LinkParentOutcome, MAX_DEPTH,
    ZupuService,
};
