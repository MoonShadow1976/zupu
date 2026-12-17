use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use zupu_domain::{Event, EventId, EventProfile, PersonId};

use crate::http::auth::CurrentUser;
use crate::http::error::ApiError;
use crate::http::state::AppState;

pub async fn create(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path(id): Path<i64>,
    Json(profile): Json<EventProfile>,
) -> Result<(StatusCode, Json<Event>), ApiError> {
    let event = state
        .service
        .add_event(PersonId::new(id), profile, current.to_actor()?)
        .await?;
    Ok((StatusCode::CREATED, Json(event)))
}

pub async fn list(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Vec<Event>>, ApiError> {
    Ok(Json(state.service.events_of(PersonId::new(id)).await?))
}

/// 整体替换事件。导入进来或者录错的事件需要能订正。
pub async fn update(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path(id): Path<i64>,
    Json(profile): Json<EventProfile>,
) -> Result<Json<Event>, ApiError> {
    Ok(Json(
        state
            .service
            .update_event(EventId::new(id), profile, current.to_actor()?)
            .await?,
    ))
}

/// 删除事件。允许编辑删——记错了一条事件却要等族长来删，录入的人会直接放弃。
pub async fn remove(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    state
        .service
        .delete_event(EventId::new(id), current.to_actor()?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
