use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use zupu_domain::{GenealogyId, Person, PersonId, PersonProfile};

use crate::http::auth::CurrentUser;
use crate::http::error::ApiError;
use crate::http::state::AppState;

pub async fn create(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path(id): Path<i64>,
    Json(profile): Json<PersonProfile>,
) -> Result<(StatusCode, Json<Person>), ApiError> {
    let person = state
        .service
        .create_person(GenealogyId::new(id), profile, current.to_actor()?)
        .await?;
    Ok((StatusCode::CREATED, Json(person)))
}

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Person>, ApiError> {
    Ok(Json(state.service.person(PersonId::new(id)).await?))
}

pub async fn list(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Vec<Person>>, ApiError> {
    Ok(Json(state.service.persons(GenealogyId::new(id)).await?))
}

/// 整体替换成员资料。
///
/// 用 PUT 而不是 PATCH：`PersonProfile` 里的可选字段区分不了
/// “不改”和“清空”，做部分更新就必须多一层补丁类型，而族谱录入是整页提交的场景。
pub async fn update(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path(id): Path<i64>,
    Json(profile): Json<PersonProfile>,
) -> Result<Json<Person>, ApiError> {
    Ok(Json(
        state
            .service
            .update_person(PersonId::new(id), profile, current.to_actor()?)
            .await?,
    ))
}

/// 核可一个人（连同他名下的事件）。
///
/// 只有族长能核可：如果编辑能自己核可，"未审核"就只是个装饰。
pub async fn approve(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path(id): Path<i64>,
) -> Result<Json<Person>, ApiError> {
    current.require_keeper()?;
    Ok(Json(state.service.approve_person(PersonId::new(id)).await?))
}

/// 删除成员。世系边与事件会被外键级联清掉，所以只给族长。
pub async fn remove(
    State(state): State<AppState>,
    Extension(current): Extension<CurrentUser>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    current.require_keeper()?;
    state.service.delete_person(PersonId::new(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}
