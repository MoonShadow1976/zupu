use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use zupu_application::GeocodeReport;
use zupu_domain::{
    Genealogy, GenealogyId, GenealogyProfile, ParentChild, Partnership, Person, Place, PlaceProfile,
};

use crate::http::error::ApiError;
use crate::http::state::AppState;

pub async fn create(
    State(state): State<AppState>,
    Json(profile): Json<GenealogyProfile>,
) -> Result<(StatusCode, Json<Genealogy>), ApiError> {
    let genealogy = state.service.create_genealogy(profile).await?;
    Ok((StatusCode::CREATED, Json(genealogy)))
}

/// 全部谱。
///
/// 前端开页面时用它决定看哪一部：一部都没有就该去建谱，
/// 不能像以前那样一律按 id=1 去取——那会把新装的系统卡在 404 上。
pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<Genealogy>>, ApiError> {
    Ok(Json(state.service.genealogies().await?))
}

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Genealogy>, ApiError> {
    Ok(Json(state.service.genealogy(GenealogyId::new(id)).await?))
}

pub async fn create_place(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(profile): Json<PlaceProfile>,
) -> Result<(StatusCode, Json<Place>), ApiError> {
    let place = state
        .service
        .create_place(GenealogyId::new(id), profile)
        .await?;
    Ok((StatusCode::CREATED, Json(place)))
}

pub async fn list_places(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Vec<Place>>, ApiError> {
    Ok(Json(state.service.places_of(GenealogyId::new(id)).await?))
}

/// 地点输入的解析入口：body 就是完整 PlaceProfile；已有同名地点复用，否则创建。
pub async fn resolve_place(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(profile): Json<PlaceProfile>,
) -> Result<Json<Place>, ApiError> {
    Ok(Json(
        state
            .service
            .resolve_place(GenealogyId::new(id), profile)
            .await?,
    ))
}

/// 整部谱的骨架：谱头 + 全部成员 + 全部世系边 + 全部伴侣关系。
#[derive(Debug, Serialize)]
pub struct GenealogyGraph {
    pub genealogy: Genealogy,
    pub persons: Vec<Person>,
    pub links: Vec<ParentChild>,
    pub partnerships: Vec<Partnership>,
}

/// 一次取回三份数据。
///
/// 前端画世系图需要“人”和“边”同时到位，分两次请求会让首屏先画出孤立的点，
/// 再等边补上，视觉上就是一次闪烁；分三次（再取谱头）则连标题都会晚一拍。
pub async fn graph(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<GenealogyGraph>, ApiError> {
    let genealogy_id = GenealogyId::new(id);
    let genealogy = state.service.genealogy(genealogy_id).await?;
    let persons = state.service.persons(genealogy_id).await?;
    let links = state.service.kinship_links(genealogy_id).await?;
    let partnerships = state.service.partnerships_of(genealogy_id).await?;
    Ok(Json(GenealogyGraph {
        genealogy,
        persons,
        links,
        partnerships,
    }))
}

#[derive(Debug, Deserialize)]
pub struct GeocodeQuery {
    #[serde(default)]
    pub dry_run: bool,
}

/// 给还没有坐标的地点补省级坐标。
///
/// 也支持试运行：批量改数据之前，先看清哪些能认、哪些认不出来。
pub async fn geocode(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(query): Query<GeocodeQuery>,
) -> Result<Json<GeocodeReport>, ApiError> {
    Ok(Json(
        state
            .service
            .geocode_places(GenealogyId::new(id), query.dry_run)
            .await?,
    ))
}
