use thiserror::Error;
use zupu_domain::DomainError;

use crate::admin::AdminError;
use crate::auth::AuthError;
use crate::ports::StoreError;

/// 用例执行失败的原因。
///
/// 分三类：规则不成立、存储没给到、身份没通过。
/// HTTP 层据此映射 422 / 404 / 500 与 401 / 403，不在这里提前决定状态码——
/// 否则用例层就被绑死在一个协议上了。
#[derive(Debug, Error)]
pub enum ServiceError {
    #[error(transparent)]
    Domain(#[from] DomainError),

    #[error(transparent)]
    Store(#[from] StoreError),

    #[error(transparent)]
    Auth(#[from] AuthError),

    #[error(transparent)]
    Admin(#[from] AdminError),

    /// 游客反馈/注册等公开写接口的频率限制；不是权限问题，HTTP 层映射成 429。
    #[error("{0}")]
    RateLimited(String),
}

impl ServiceError {
    pub fn is_missing(&self) -> bool {
        matches!(self, Self::Store(StoreError::NotFound { .. }))
    }
}
