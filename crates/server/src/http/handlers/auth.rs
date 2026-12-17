//! 登录、初始化、账号管理。
//!
//! 这些路由在守卫眼里是"公开"的（否则登录本身就要登录），
//! 所以每个需要身份的处理器自己检查角色——这是唯一允许自行判权的地方。

use axum::Json;
use axum::extract::{Extension, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};
use zupu_application::AuditEntry;
use zupu_domain::{Role, User, UserId, UserProfile};

use crate::http::auth::{CurrentUser, clear_cookie, read_session_token, session_cookie};
use crate::http::error::ApiError;
use crate::http::state::AppState;

#[derive(Debug, Deserialize)]
pub struct SetupRequest {
    pub username: String,
    pub display_name: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct CreateUserRequest {
    pub username: String,
    pub display_name: String,
    pub password: String,
    #[serde(default = "default_role")]
    pub role: Role,
    /// 只负责某一房时填这里；空 = 全谱可改。
    #[serde(default)]
    pub branch: Option<i64>,
    /// 联系方式可选，仅族长可见，用于后续联系。
    #[serde(default)]
    pub contact: Option<String>,
}

fn default_role() -> Role {
    Role::Editor
}

#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
    pub username: String,
    pub display_name: String,
    pub password: String,
    #[serde(default)]
    pub contact: Option<String>,
    /// 自助注册只能申请编辑或只读；keeper 由初始化/族长创建，不能自助申请。
    #[serde(default = "default_role")]
    pub role: Role,
}

#[derive(Debug, Deserialize)]
pub struct RegistrationIds {
    pub ids: Vec<i64>,
}

#[derive(Debug, Deserialize)]
pub struct PasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

#[derive(Debug, Deserialize)]
pub struct AuditQuery {
    #[serde(default = "default_limit")]
    pub limit: i64,
}

fn default_limit() -> i64 {
    50
}

/// 当前会话状态。前端靠它决定先显示"初始化"、"登录"还是主界面。
pub async fn me(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
) -> Result<Json<Value>, ApiError> {
    let pending = match &current.0 {
        Some(user) => state.auth.pending_registration_count(user).await?,
        None => 0,
    };
    Ok(Json(json!({
        "user": current.0,
        "setup_required": state.auth.setup_required().await?,
        "pending_registrations": pending,
    })))
}

/// 首次初始化：建第一个账号（自动成为族长）并直接登录。
pub async fn setup(
    State(state): State<AppState>,
    Json(body): Json<SetupRequest>,
) -> Result<Response, ApiError> {
    let profile = UserProfile {
        username: body.username,
        display_name: body.display_name,
        role: Role::Keeper,
        branch: None,
    };
    let (user, token) = state.auth.setup(profile, &body.password).await?;
    Ok(with_session(user, token))
}

pub async fn login(
    State(state): State<AppState>,
    Json(body): Json<LoginRequest>,
) -> Result<Response, ApiError> {
    let (user, token) = state.auth.login(&body.username, &body.password).await?;
    Ok(with_session(user, token))
}

/// 自助注册：创建 pending 账号，不建立会话；等族长批量审核通过后才能登录。
pub async fn register(
    State(state): State<AppState>,
    Json(body): Json<RegisterRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let profile = UserProfile {
        username: body.username,
        display_name: body.display_name,
        role: body.role,
        branch: None,
    };
    state
        .auth
        .register(profile, &body.password, body.contact.as_deref())
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "message": "申请已提交，等待管理员审核" })),
    ))
}

pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if let Some(token) = read_session_token(&headers) {
        state.auth.logout(&token).await?;
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        clear_cookie().parse().expect("cookie 头合法"),
    );
    Ok(response)
}

pub async fn list_users(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
) -> Result<Json<Vec<User>>, ApiError> {
    let actor = current.0.ok_or(ApiError::Unauthorized)?;
    Ok(Json(state.auth.list_users(&actor).await?))
}

pub async fn create_user(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Json(body): Json<CreateUserRequest>,
) -> Result<(StatusCode, Json<User>), ApiError> {
    let actor = current.0.ok_or(ApiError::Unauthorized)?;
    let profile = UserProfile {
        username: body.username,
        display_name: body.display_name,
        role: body.role,
        branch: body.branch.map(zupu_domain::BranchId::new),
    };
    let user = state
        .auth
        .create_user(&actor, profile, &body.password, body.contact.as_deref())
        .await?;
    Ok((StatusCode::CREATED, Json(user)))
}

pub async fn list_registrations(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
) -> Result<Json<Vec<User>>, ApiError> {
    let actor = current.require_keeper()?;
    Ok(Json(state.auth.list_registrations(actor).await?))
}

pub async fn approve_registrations(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Json(body): Json<RegistrationIds>,
) -> Result<Json<Value>, ApiError> {
    let actor = current.require_keeper()?;
    let ids: Vec<UserId> = body.ids.into_iter().map(UserId::new).collect();
    let approved = state.auth.approve_registrations(actor, &ids).await?;
    Ok(Json(json!({ "approved": approved })))
}

pub async fn reject_registrations(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Json(body): Json<RegistrationIds>,
) -> Result<Json<Value>, ApiError> {
    let actor = current.require_keeper()?;
    let ids: Vec<UserId> = body.ids.into_iter().map(UserId::new).collect();
    let rejected = state.auth.reject_registrations(actor, &ids).await?;
    Ok(Json(json!({ "rejected": rejected })))
}

/// 改自己的口令。成功后会换发新会话，旧令牌全部作废。
pub async fn change_password(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Json(body): Json<PasswordRequest>,
) -> Result<Response, ApiError> {
    let actor = current.0.ok_or(ApiError::Unauthorized)?;
    let token = state
        .auth
        .change_password(&actor, &body.current_password, &body.new_password)
        .await?;

    let user = state
        .auth
        .authenticate(&token)
        .await?
        .ok_or(ApiError::Unauthorized)?;
    Ok(with_session(user, token))
}

pub async fn audit(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Query(query): Query<AuditQuery>,
) -> Result<Json<Vec<AuditEntry>>, ApiError> {
    let actor = current.0.ok_or(ApiError::Unauthorized)?;
    Ok(Json(state.auth.recent_audit(&actor, query.limit).await?))
}

/// 登录成功的响应体：用户信息 + 会话 cookie。
fn with_session(user: User, token: String) -> Response {
    let mut response = Json(json!({ "user": user })).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        session_cookie(&token).parse().expect("cookie 头合法"),
    );
    response
}
