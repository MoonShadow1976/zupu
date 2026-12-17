use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use serde::Deserialize;
use zupu_application::AddSpouseOutcome;
use zupu_domain::{Partnership, PartnershipId, PartnershipProfile, PersonId, PersonProfile};

use crate::http::auth::CurrentUser;
use crate::http::error::ApiError;
use crate::http::state::AppState;

/// 添加配偶。`spouse_id` 与 `new_spouse` 二选一；关系资料平铺在顶层。
#[derive(Debug, Deserialize)]
pub struct AddSpouseRequest {
    #[serde(default)]
    pub spouse_id: Option<i64>,
    #[serde(default)]
    pub new_spouse: Option<PersonProfile>,
    #[serde(flatten)]
    pub profile: PartnershipProfile,
}

pub async fn list(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Vec<Partnership>>, ApiError> {
    Ok(Json(state.service.spouses_of(PersonId::new(id)).await?))
}

pub async fn add(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path(person): Path<i64>,
    Json(body): Json<AddSpouseRequest>,
) -> Result<(StatusCode, Json<AddSpouseOutcome>), ApiError> {
    let outcome = state
        .service
        .add_spouse(
            PersonId::new(person),
            body.spouse_id.map(PersonId::new),
            body.new_spouse,
            body.profile,
            current.to_actor()?,
        )
        .await?;
    Ok((StatusCode::CREATED, Json(outcome)))
}

pub async fn update(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path(id): Path<i64>,
    Json(profile): Json<PartnershipProfile>,
) -> Result<Json<Partnership>, ApiError> {
    Ok(Json(
        state
            .service
            .update_partnership(PartnershipId::new(id), profile, current.to_actor()?)
            .await?,
    ))
}

pub async fn remove(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    state
        .service
        .delete_partnership(PartnershipId::new(id), current.to_actor()?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
