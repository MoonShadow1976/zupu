use axum::Json;
use axum::extract::{Path, State};
use zupu_domain::{Place, PlaceId, PlaceProfile};

use crate::http::error::ApiError;
use crate::http::state::AppState;

/// 手工修改地点。
///
/// 离线定位只做到省，机器认不出来的地名最终还是要靠人补：
/// 这个端点就是给人补坐标用的，也是把 `precision` 从省抬到县/点的唯一途径。
pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(profile): Json<PlaceProfile>,
) -> Result<Json<Place>, ApiError> {
    Ok(Json(
        state
            .service
            .update_place(PlaceId::new(id), profile)
            .await?,
    ))
}
