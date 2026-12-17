use axum::Json;
use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use serde::Deserialize;
use zupu_application::{AddChildOutcome, LinkParentOutcome};
use zupu_domain::{KinNode, ParentChild, ParentRole, PersonId, PersonProfile, RelationKind};

use crate::http::auth::CurrentUser;
use crate::http::error::ApiError;
use crate::http::router::DepthQuery;
use crate::http::state::AppState;

/// 添加父母关系的请求。
///
/// `parent_id` 与 `new_parent` 二选一：前者关联已有成员，后者现场新建。
/// `kind` 可省略，默认亲生；旧客户端显式传 `kind` 仍然兼容。
#[derive(Debug, Deserialize)]
pub struct LinkRequest {
    #[serde(default)]
    pub parent_id: Option<i64>,
    #[serde(default)]
    pub new_parent: Option<PersonProfile>,
    pub role: ParentRole,
    #[serde(default)]
    pub kind: Option<RelationKind>,
}

/// 更换父亲 / 母亲的请求；角色由路径给出。
#[derive(Debug, Deserialize)]
pub struct ReplaceParentRequest {
    #[serde(default)]
    pub parent_id: Option<i64>,
    #[serde(default)]
    pub new_parent: Option<PersonProfile>,
    #[serde(default)]
    pub kind: Option<RelationKind>,
}

#[derive(Debug, Deserialize)]
pub struct AddChildRequest {
    #[serde(default)]
    pub child_id: Option<i64>,
    #[serde(default)]
    pub new_child: Option<PersonProfile>,
    #[serde(default)]
    pub co_parent_id: Option<i64>,
    /// 当前人物在这段亲子关系中的角色；省略时按性别推断。
    #[serde(default)]
    pub role: Option<ParentRole>,
    #[serde(default)]
    pub kind: Option<RelationKind>,
}

#[derive(Debug, Deserialize)]
pub struct UnlinkQuery {
    pub role: ParentRole,
}

/// 添加父亲 / 母亲。
pub async fn link(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path(child): Path<i64>,
    Json(body): Json<LinkRequest>,
) -> Result<(StatusCode, Json<LinkParentOutcome>), ApiError> {
    let outcome = state
        .service
        .add_parent(
            PersonId::new(child),
            body.parent_id.map(PersonId::new),
            body.new_parent,
            body.role,
            body.kind.unwrap_or_default(),
            current.to_actor()?,
        )
        .await?;
    Ok((StatusCode::CREATED, Json(outcome)))
}

/// 更换父亲 / 母亲：原子替换该角色下的全部父母边。
pub async fn replace(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path((child, role)): Path<(i64, ParentRole)>,
    Json(body): Json<ReplaceParentRequest>,
) -> Result<Json<LinkParentOutcome>, ApiError> {
    let outcome = state
        .service
        .replace_parent(
            PersonId::new(child),
            body.parent_id.map(PersonId::new),
            body.new_parent,
            role,
            body.kind.unwrap_or_default(),
            current.to_actor()?,
        )
        .await?;
    Ok(Json(outcome))
}

/// 添加子女，可同时连上另一位家长。
pub async fn add_child(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path(parent): Path<i64>,
    Json(body): Json<AddChildRequest>,
) -> Result<(StatusCode, Json<AddChildOutcome>), ApiError> {
    let outcome = state
        .service
        .add_child(
            PersonId::new(parent),
            body.child_id.map(PersonId::new),
            body.new_child,
            body.co_parent_id.map(PersonId::new),
            body.role,
            body.kind.unwrap_or_default(),
            current.to_actor()?,
        )
        .await?;
    Ok((StatusCode::CREATED, Json(outcome)))
}

/// 解除一条世系边。路径里是孩子，查询参数指明是父还是母。
pub async fn unlink(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path((child, parent)): Path<(i64, i64)>,
    Query(query): Query<UnlinkQuery>,
) -> Result<StatusCode, ApiError> {
    state
        .service
        .unlink_parent(
            PersonId::new(child),
            PersonId::new(parent),
            query.role,
            current.to_actor()?,
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_parents(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Vec<ParentChild>>, ApiError> {
    Ok(Json(state.service.parents_of(PersonId::new(id)).await?))
}

pub async fn list_children(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Vec<ParentChild>>, ApiError> {
    Ok(Json(state.service.children_of(PersonId::new(id)).await?))
}

pub async fn ancestors(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(query): Query<DepthQuery>,
) -> Result<Json<Vec<KinNode>>, ApiError> {
    Ok(Json(
        state
            .service
            .ancestors_of(PersonId::new(id), query.depth)
            .await?,
    ))
}

pub async fn descendants(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(query): Query<DepthQuery>,
) -> Result<Json<Vec<KinNode>>, ApiError> {
    Ok(Json(
        state
            .service
            .descendants_of(PersonId::new(id), query.depth)
            .await?,
    ))
}
