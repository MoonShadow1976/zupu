use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;
use serde_json::Value;
use zupu_domain::{GenealogyId, PersonId};

use crate::http::error::ApiError;
use crate::http::state::AppState;

/// `?persons=all` 或 `?persons=1,2,3`；省略等同于 all。
///
/// 页面上的「当前人物 / 家庭 / 自选 / 全部」由前端算好 id 后传过来，
/// 服务端不需要猜"家庭"的范围，只需要保证这些人属于这部谱。
#[derive(Debug, Default, Deserialize)]
pub struct StoryQuery {
    pub persons: Option<String>,
}

pub async fn geojson(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(query): Query<StoryQuery>,
) -> Result<Json<Value>, ApiError> {
    let selected = parse_persons(query.persons.as_deref())?;
    Ok(Json(
        state
            .service
            .story_geojson(GenealogyId::new(id), selected)
            .await?,
    ))
}

fn parse_persons(raw: Option<&str>) -> Result<Option<Vec<PersonId>>, ApiError> {
    let Some(text) = raw.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    if text.eq_ignore_ascii_case("all") {
        return Ok(None);
    }
    let mut ids = Vec::new();
    for part in text.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let id = part
            .parse::<i64>()
            .map_err(|_| ApiError::bad_request("persons 参数必须是 all 或逗号分隔的成员 id"))?;
        ids.push(PersonId::new(id));
    }
    Ok(Some(ids))
}
