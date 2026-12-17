use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderValue, header};
use axum::middleware;
use axum::response::Response;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::auth;
use super::handlers;
use super::state::AppState;

/// 世系查询的深度参数。
///
/// 不给默认值，缺省由用例层决定（`DEFAULT_DEPTH`）：
/// 默认值属于业务判断，散落在 HTTP 层迟早会和用例层各说一套。
#[derive(Debug, Deserialize)]
pub struct DepthQuery {
    pub depth: Option<u32>,
}

/// 导入请求体的上限。
///
/// axum 默认只收 2MB，而一部几千人的谱导出成 GEDCOM 轻松超过这个数；
/// 32MB 足够覆盖十万行级别，又不至于让一个坏请求把内存吃光。
const IMPORT_BODY_LIMIT: usize = 32 * 1024 * 1024;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(handlers::viewer::index))
        .route("/static/{*path}", get(handlers::viewer::asset))
        .route("/health", get(health))
        .route("/api/auth/me", get(handlers::auth::me))
        .route("/api/auth/setup", post(handlers::auth::setup))
        .route("/api/auth/login", post(handlers::auth::login))
        .route("/api/auth/register", post(handlers::auth::register))
        .route("/api/auth/logout", post(handlers::auth::logout))
        .route("/api/auth/password", post(handlers::auth::change_password))
        .route("/api/auth/audit", get(handlers::auth::audit))
        .route(
            "/api/auth/users",
            get(handlers::auth::list_users).post(handlers::auth::create_user),
        )
        .route(
            "/api/auth/registrations",
            get(handlers::auth::list_registrations),
        )
        .route(
            "/api/auth/registrations/approve",
            post(handlers::auth::approve_registrations),
        )
        .route(
            "/api/auth/registrations/reject",
            post(handlers::auth::reject_registrations),
        )
        .route(
            "/api/feedback",
            get(handlers::feedback::list).post(handlers::feedback::submit),
        )
        .route("/api/feedback/batch", post(handlers::feedback::batch))
        .route("/api/feedback/{id}", put(handlers::feedback::update))
        .route(
            "/api/genealogies",
            get(handlers::genealogy::list).post(handlers::genealogy::create),
        )
        .route("/api/genealogies/{id}", get(handlers::genealogy::get))
        .route(
            "/api/genealogies/{id}/graph",
            get(handlers::genealogy::graph),
        )
        .route(
            "/api/genealogies/{id}/branches",
            get(handlers::branch::list).post(handlers::branch::create),
        )
        .route(
            "/api/auth/users/{id}/branch",
            post(handlers::branch::assign_user_branch),
        )
        .route(
            "/api/genealogies/{id}/approve-pending",
            post(handlers::branch::approve_pending),
        )
        .route(
            "/api/branches/{id}",
            axum::routing::delete(handlers::branch::remove),
        )
        .route(
            "/api/genealogies/{id}/persons",
            get(handlers::person::list).post(handlers::person::create),
        )
        .route(
            "/api/genealogies/{id}/places",
            get(handlers::genealogy::list_places).post(handlers::genealogy::create_place),
        )
        .route(
            "/api/genealogies/{id}/places/resolve",
            post(handlers::genealogy::resolve_place),
        )
        .route(
            "/api/persons/{id}",
            get(handlers::person::get)
                .put(handlers::person::update)
                .delete(handlers::person::remove),
        )
        .route("/api/persons/{id}/approve", post(handlers::person::approve))
        .route(
            "/api/persons/{id}/parents",
            get(handlers::kinship::list_parents).post(handlers::kinship::link),
        )
        .route(
            "/api/persons/{id}/parents/{parent_id}",
            axum::routing::delete(handlers::kinship::unlink).put(handlers::kinship::replace),
        )
        .route(
            "/api/persons/{id}/children",
            get(handlers::kinship::list_children).post(handlers::kinship::add_child),
        )
        .route(
            "/api/persons/{id}/spouses",
            get(handlers::partnership::list).post(handlers::partnership::add),
        )
        .route(
            "/api/partnerships/{id}",
            put(handlers::partnership::update).delete(handlers::partnership::remove),
        )
        .route(
            "/api/persons/{id}/ancestors",
            get(handlers::kinship::ancestors),
        )
        .route(
            "/api/persons/{id}/descendants",
            get(handlers::kinship::descendants),
        )
        .route(
            "/api/persons/{id}/events",
            get(handlers::event::list).post(handlers::event::create),
        )
        .route(
            "/api/events/{id}",
            put(handlers::event::update).delete(handlers::event::remove),
        )
        .route(
            "/api/genealogies/{id}/import/{format}",
            post(handlers::data::import).layer(DefaultBodyLimit::max(IMPORT_BODY_LIMIT)),
        )
        .route(
            "/api/genealogies/{id}/export/{format}",
            get(handlers::data::export),
        )
        .route(
            "/api/genealogies/{id}/geocode",
            post(handlers::genealogy::geocode),
        )
        .route("/api/places/{id}", put(handlers::place::update))
        .route(
            "/api/genealogies/{id}/story.geojson",
            get(handlers::story::geojson),
        )
        .layer(middleware::map_response(with_utf8_charset))
        // 守卫放在最外层：先判身份再进业务，否则登录校验就成了一道可绕过的装饰。
        .layer(middleware::from_fn_with_state(state.clone(), auth::guard))
        .with_state(state)
}

/// 给所有 JSON 响应补上 `charset=utf-8`。
///
/// JSON 的默认编码本来就是 UTF-8，但 PowerShell 的 `Invoke-RestMethod`、
/// 一部分 HTTP 调试工具在没有 `charset` 参数时会退回 Latin-1，
/// 于是族谱里每个中文名讳都变成乱码——这类“看起来像数据坏了”的问题最难排查。
async fn with_utf8_charset(mut response: Response) -> Response {
    let is_json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"));
    if is_json {
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=utf-8"),
        );
    }
    response
}

/// 探活。
///
/// 不查数据库：容器编排用它对进程做重启判断，
/// 数据库短暂不可用不该触发整个服务的重启风暴。
async fn health(State(_state): State<AppState>) -> Json<Value> {
    Json(json!({ "status": "ok" }))
}
