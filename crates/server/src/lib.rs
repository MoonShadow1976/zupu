//! 适配器与装配层。
//!
//! 单独做成库而不是全塞进 `main.rs`：集成测试要用同一套路由，
//! 而 `main` 只保留“读配置、建连接、起服务”这几行。

pub mod config;
pub mod http;
pub mod persistence;
