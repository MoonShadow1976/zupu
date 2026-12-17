//! SQLite 适配器。
//!
//! 这是 `zupu_application::Store` 的唯一实现，也就是“端口与适配器”里那个适配器：
//! 全部 SQL 都收在这个模块内，领域层和用例层不知道数据库长什么样。

mod sqlite;

pub use sqlite::SqliteStore;
