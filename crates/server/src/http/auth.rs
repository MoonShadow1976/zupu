//! 会话 cookie 与请求守卫。
//!
//! 鉴权放在 HTTP 层而不是业务用例里：业务代码不认识"当前用户"，
//! 因此换协议（CLI、gRPC）时换掉这个文件就够了。

use axum::extract::ConnectInfo;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use std::net::SocketAddr;
use zupu_application::SESSION_TTL_SECONDS;
use zupu_domain::{Role, User};

use super::error::ApiError;
use super::state::AppState;

pub const SESSION_COOKIE: &str = "zupu_session";

/// 提交反馈时的客户端标识（只用于限流，不写入审计/响应）。
///
/// 反向代理后真实 IP 在 X-Forwarded-For 的第一个；直连则取 TCP 连接地址。
/// 这个标识不是安全边界：伪造它最多绕过每小时 5 条的防刷限制，管理员审核仍在后面。
#[derive(Clone, Debug)]
pub struct ClientIp(pub String);

/// 当前请求的登录用户。
///
/// 即使没登录也会插入一个 `None` 的版本，处理函数就不必区分"没这个扩展"和"没登录"。
#[derive(Clone, Debug)]
pub struct CurrentUser(pub Option<User>);

impl CurrentUser {
    /// 取当前用户；守卫放行后这里理论上总是 Some，取不到说明路由配错了。
    pub fn actor(&self) -> Result<&User, ApiError> {
        self.0.as_ref().ok_or(ApiError::Unauthorized)
    }

    /// 转成用例层的操作者身份。ranch 决定这个账号能改到哪一房。
    pub fn to_actor(&self) -> Result<zupu_application::Actor, ApiError> {
        let user = self.actor()?;
        Ok(zupu_application::Actor::new(
            user.profile.role,
            user.profile.branch,
        ))
    }

    /// 族长自己录的东西不需要自己审。
    pub fn auto_approve(&self) -> bool {
        matches!(
            self.0.as_ref().map(|user| user.profile.role),
            Some(Role::Keeper)
        )
    }

    pub fn require_keeper(&self) -> Result<&User, ApiError> {
        let actor = self.actor()?;
        if !actor.profile.role.can_manage_users() {
            return Err(ApiError::Forbidden("只有族长能执行这个操作".into()));
        }
        Ok(actor)
    }
}

pub fn session_cookie(token: &str) -> String {
    // HttpOnly：JS 读不到，XSS 也偷不走会话。
    // SameSite=Lax：跨站表单提交不带 cookie，挡住绝大多数 CSRF；
    // 不加 Secure 是因为这套东西默认跑在 http://127.0.0.1 或家里的内网，
    // 上了 TLS 就应该补上（注释写在 README 里）。
    format!(
        "{SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={SESSION_TTL_SECONDS}"
    )
}

pub fn clear_cookie() -> String {
    format!("{SESSION_COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
}

fn read_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    raw.split(';')
        .filter_map(|pair| pair.split_once('='))
        .find(|(key, _)| key.trim() == name)
        .map(|(_, value)| value.trim().to_owned())
}

/// 从请求头里取出当前会话令牌。
pub fn read_session_token(headers: &HeaderMap) -> Option<String> {
    read_cookie(headers, SESSION_COOKIE)
}

/// 无需登录即可访问的路径。
fn is_public(path: &str) -> bool {
    path == "/"
        || path == "/health"
        || path.starts_with("/static/")
        || path.starts_with("/api/auth/")
}

fn is_write(method: &Method) -> bool {
    matches!(
        *method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    )
}

fn client_ip(headers: &HeaderMap, request: &Request) -> String {
    if let Some(ip) = headers
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .filter(|ip| !ip.is_empty())
    {
        return ip.to_owned();
    }
    if let Some(ip) = headers
        .get("x-real-ip")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|ip| !ip.is_empty())
    {
        return ip.to_owned();
    }
    request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| addr.ip().to_string())
        .unwrap_or_else(|| "unknown".to_owned())
}

/// 同源校验。
///
/// SameSite=Lax 已经挡住跨站表单，但同站的子域（比如另一个运行在别人的机器上的页面）
/// 仍可能发起请求；浏览器对写请求一定会带 Origin，对不上就拒。
/// 没有 Origin 的多半是 curl / 脚本，这类客户端本来就不受 CSRF 影响。
fn same_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    else {
        return true;
    };
    let Some(host) = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    origin
        .split_once("://")
        .map(|(_, rest)| rest == host)
        .unwrap_or(false)
}

pub async fn guard(State(state): State<AppState>, mut request: Request, next: Next) -> Response {
    let path = request.uri().path().to_owned();
    let method = request.method().clone();
    let ip = client_ip(request.headers(), &request);

    let token = read_cookie(request.headers(), SESSION_COOKIE);
    let user = match token.as_deref() {
        Some(token) => state.auth.authenticate(token).await.ok().flatten(),
        None => None,
    };

    let public = is_public(&path);
    let read_only = matches!(method, Method::GET | Method::HEAD);
    // 游客也能提交反馈；注册在 /api/auth/ 下，本身是公开路径。
    let guest_write = path == "/api/feedback" && method == Method::POST;

    if !public && !read_only && !guest_write {
        let Some(user) = user.clone() else {
            return unauthorized();
        };
        if !user.profile.role.can_edit() {
            return forbidden("当前账号只有查看权限");
        }
    }
    if is_write(&method) && !same_origin(request.headers()) {
        return forbidden("跨站请求被拒绝");
    }

    request.extensions_mut().insert(CurrentUser(user.clone()));
    request.extensions_mut().insert(ClientIp(ip));
    let response = next.run(request).await;

    // 只记录改动：读请求会把审计表撑爆，而"谁看过"不是这个系统关心的事。
    if is_write(&method) && response.status().is_success() {
        let _ = state
            .auth
            .record_audit(
                user.as_ref().map(|user| user.id),
                method.as_str(),
                &path,
                response.status().as_u16(),
            )
            .await;
    }

    response
}

pub fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        axum::Json(json!({ "code": "unauthorized", "message": "请先登录" })),
    )
        .into_response()
}

pub fn forbidden(message: &str) -> Response {
    (
        StatusCode::FORBIDDEN,
        axum::Json(json!({ "code": "forbidden", "message": message })),
    )
        .into_response()
}
