use std::sync::Arc;

use zupu_application::{AuthService, ZupuService};

/// 处理器共享的上下文。
///
/// 只放两个服务句柄：连接池、配置这些东西不该出现在处理器签名里，
/// 否则每个 handler 都能绕过用例层直接写 SQL，分层就名存实亡了。
#[derive(Clone)]
pub struct AppState {
    pub service: Arc<ZupuService>,
    pub auth: Arc<AuthService>,
}
