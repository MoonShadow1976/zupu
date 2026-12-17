use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use serde::Deserialize;
use zupu_domain::{Feedback, FeedbackId, FeedbackStatus};

use crate::http::auth::{ClientIp, CurrentUser};
use crate::http::error::ApiError;
use crate::http::state::AppState;

#[derive(Debug, Deserialize)]
pub struct SubmitRequest {
    pub content: String,
    #[serde(default)]
    pub contact: Option<String>,
    #[serde(default)]
    pub page: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateRequest {
    pub status: FeedbackStatus,
    /// 省略 = 保留原回复；空串 = 清空；其余 = 覆盖。
    #[serde(default)]
    pub reply: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct BatchRequest {
    pub ids: Vec<i64>,
    pub status: FeedbackStatus,
    #[serde(default)]
    pub reply: Option<String>,
}

/// 游客也能提反馈；IP 由守卫写进 ClientIp，这里只用于限流。
pub async fn submit(
    State(state): State<AppState>,
    Extension(ip): Extension<ClientIp>,
    Json(body): Json<SubmitRequest>,
) -> Result<(StatusCode, Json<Feedback>), ApiError> {
    let feedback = state
        .service
        .submit_feedback(body.content, body.contact, body.page, &ip.0)
        .await?;
    Ok((StatusCode::CREATED, Json(feedback)))
}

pub async fn list(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
) -> Result<Json<Vec<Feedback>>, ApiError> {
    current.require_keeper()?;
    Ok(Json(state.service.feedback_list().await?))
}

pub async fn update(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path(id): Path<i64>,
    Json(body): Json<UpdateRequest>,
) -> Result<Json<Feedback>, ApiError> {
    current.require_keeper()?;
    Ok(Json(
        state
            .service
            .update_feedback(FeedbackId::new(id), body.status, body.reply)
            .await?,
    ))
}

pub async fn batch(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Json(body): Json<BatchRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    current.require_keeper()?;
    let ids: Vec<FeedbackId> = body.ids.into_iter().map(FeedbackId::new).collect();
    let updated = state
        .service
        .batch_update_feedback(&ids, body.status, body.reply)
        .await?;
    Ok(Json(serde_json::json!({ "updated": updated })))
}
