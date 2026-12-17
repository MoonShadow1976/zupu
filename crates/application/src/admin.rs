//! 管理动作被拒绝的原因。
//!
//! 单独成一个枚举而不是塞进 `AuthError`：它表达的是"业务上你不能动这一条"，
//! 与"你还没登录"不是一回事，HTTP 状态码也不同（422 而非 401）。

use thiserror::Error;

#[derive(Debug, Error)]
pub enum AdminError {
    #[error("这条记录不属于你负责的房，改不了")]
    OutOfBranch,

    #[error("房祖必须是本谱的成员")]
    FounderNotInGenealogy,
}
