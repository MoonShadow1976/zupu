use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use zupu_domain::{Branch, BranchId, BranchProfile, GenealogyId};

use crate::http::auth::CurrentUser;
use crate::http::error::ApiError;
use crate::http::state::AppState;

pub async fn list(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Vec<Branch>>, ApiError> {
    Ok(Json(
        state.service.list_branches(GenealogyId::new(id)).await?,
    ))
}

/// 建房：把某位祖先定成房祖，他和他的后代归入这一房。
///
/// 只有族长能做——建房等于划定权限边界，让编辑自己划等于让他们自己扩权。
pub async fn create(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path(id): Path<i64>,
    Json(profile): Json<BranchProfile>,
) -> Result<(StatusCode, Json<Branch>), ApiError> {
    let branch = state
        .service
        .create_branch(GenealogyId::new(id), profile, current.to_actor()?)
        .await?;
    Ok((StatusCode::CREATED, Json(branch)))
}

pub async fn assign_user_branch(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path(id): Path<i64>,
    Json(body): Json<AssignBranchRequest>,
) -> Result<Json<zupu_domain::User>, ApiError> {
    current.require_keeper()?;
    Ok(Json(
        state
            .auth
            .assign_branch(zupu_domain::UserId::new(id), body.branch.map(BranchId::new))
            .await?,
    ))
}

#[derive(Debug, serde::Deserialize)]
pub struct AssignBranchRequest {
    #[serde(default)]
    pub branch: Option<i64>,
}

/// 一键核可整部谱的待审记录。
pub async fn approve_pending(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path(id): Path<i64>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let approved = state
        .service
        .approve_all_pending(GenealogyId::new(id), current.to_actor()?)
        .await?;
    Ok(Json(serde_json::json!({ "approved": approved })))
}

/// 删房。成员退回"未归房"，下级房升为一级房。
pub async fn remove(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    state
        .service
        .delete_branch(BranchId::new(id), current.to_actor()?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
