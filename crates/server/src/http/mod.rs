//! HTTP 适配器。
//!
//! 这一层只做三件事：解析请求、调用用例、把结果序列化。
//! 任何业务判断都不应该出现在这里——需要判断时，说明用例层缺一个方法。
//! 唯一的例外是身份与权限：那是跨所有用例的横切关注点，统一在 `auth::guard` 里裁决。

mod auth;
mod error;
mod handlers;
mod router;
mod state;

pub use auth::{CurrentUser, guard};
pub use error::ApiError;
pub use router::router;
pub use state::AppState;
