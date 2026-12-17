//! 数据导入导出 handler。
//!
//! 路由由 `router.rs` 注册：
//! - `GET  /api/genealogies/{id}/export/{format}` → [`export`]
//! - `POST /api/genealogies/{id}/import/{format}` → [`import`]
//!
//! 写权限（editor/keeper）与 CSRF 校验由 `http::auth::guard` 统一负责，handler 不再
//! 额外取 `CurrentUser`——沿用既有 `handlers/import.rs` 的做法，避免两处判定。

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use zupu_application::ImportSummary;
use zupu_application::formats::{
    ExportFormat, ImportFormat, unsupported_export_message, unsupported_import_message,
};
use zupu_domain::GenealogyId;

use crate::http::error::ApiError;
use crate::http::state::AppState;

/// 导入的查询参数：`?dry_run=true` 只解析、校验并返回报告，不落库。
#[derive(Debug, Deserialize, Default)]
pub struct ImportQuery {
    #[serde(default)]
    pub dry_run: bool,
}

/// 导出 GEDCOM / CSV / TXT。
///
/// 正文是文件本身（不是 JSON 包装）：浏览器点链接即下载，curl 也能直接 `-o` 存盘。
/// 附件名固定 `zupu-{id}.{gedcom|csv|txt}`，`Content-Type` 由格式决定（见
/// `formats::ExportFormat::content_type`）。
pub async fn export(
    State(state): State<AppState>,
    Path((id, format)): Path<(i64, String)>,
) -> Result<Response, ApiError> {
    // 未知格式（含 typo / 旧式 .ged 之类）是请求错误 → 400，而不是让它落成 422/500。
    let Some(parsed) = ExportFormat::parse(&format) else {
        return Err(ApiError::bad_request(unsupported_export_message(&format)));
    };

    let file = state
        .service
        .export_data(GenealogyId::new(id), parsed.as_str())
        .await?;

    let content_type = file.content_type;
    // 文件名只含数字 id 与固定扩展名，正常不会失败；防御式处理非法 HeaderValue。
    let disposition = HeaderValue::from_str(&format!("attachment; filename=\"{}\"", file.filename))
        .unwrap_or_else(|_| HeaderValue::from_static("attachment"));

    let mut response = file.body.into_response();
    let headers = response.headers_mut();
    // 覆盖 `String::into_response()` 默认的 text/plain：CSV 必须是 text/csv，
    // 并显式带 charset，避免部分工具/Excel 按 Latin-1 解码中文。
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(header::CONTENT_DISPOSITION, disposition);
    Ok(response)
}

/// 导入 GEDCOM / CSV。
///
/// 请求体是文件原文（`text/plain; charset=utf-8` 的 UTF-8 文本），不是 JSON、也不是
/// multipart。这里用 `Bytes` 而不是 `String` extractor：后者对非 UTF-8 会直接抛 axum
/// 自己的纯文本 400，破坏全站统一的 JSON 错误格式 `{code, message}`；自己解码后才能
/// 返回 `ApiError::bad_request`。路由需挂 `DefaultBodyLimit::max(...)`（如 32MB），
/// 否则 axum 默认 2MB 上限会先把大谱挡掉。
/// 返回与 GEDCOM 导入相同的 `ImportSummary`：`{dry_run, places, persons, links,
/// partnerships, events, warnings}`。
pub async fn import(
    State(state): State<AppState>,
    Path((id, format)): Path<(i64, String)>,
    Query(query): Query<ImportQuery>,
    body: Bytes,
) -> Result<Json<ImportSummary>, ApiError> {
    // `txt` 与未知格式都在这里直接 400（TXT 只导出；消息会单独说明）。
    let Some(parsed) = ImportFormat::parse(&format) else {
        return Err(ApiError::bad_request(unsupported_import_message(&format)));
    };

    // 与旧 handlers/import.rs 一致：文件按 UTF-8 解码，失败返回统一的 JSON 400。
    let source = std::str::from_utf8(&body)
        .map_err(|_| ApiError::bad_request("导入文件不是合法的 UTF-8 文本"))?;

    let summary = state
        .service
        .import_data(GenealogyId::new(id), parsed.as_str(), source, query.dry_run)
        .await?;
    Ok(Json(summary))
}

// ---------------------------------------------------------------------------
// handler 级测试：只挂本模块的两条路由，验证 Path / Query / 正文 extractor 与响应头。
// 登录、写权限与 CSRF 由 auth guard 统一处理，不属于这里的覆盖范围。
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::Router;
    use axum::body::Body;
    use axum::extract::DefaultBodyLimit;
    use axum::http::{HeaderMap, Method, Request, StatusCode};
    use axum::routing::{get, post};
    use http_body_util::BodyExt;
    use serde_json::Value;
    use tower::ServiceExt;
    use zupu_application::{AuthService, ZupuService};
    use zupu_domain::{GenealogyId, GenealogyProfile};

    use super::*;
    use crate::persistence::SqliteStore;

    /// 三行 CSV：刘父与王母成婚，刘子是他们唯一的儿子。
    /// 期望：3 人、2 地点（江西甲/江西乙）、2 条亲缘边、1 段配偶、0 事件。
    const CSV_SAMPLE: &str = "\
编号,姓名,性别,世次,父亲,母亲,配偶,出生年,出生地
1,刘父,男,1,,,王母,1900,江西甲
2,王母,女,1,,,刘父,1902,江西乙
3,刘子,男,2,刘父(1),王母(2),,1925,江西甲
";

    /// 迷你 app：只挂数据交换两条路由（与 Lead 在 router.rs 注册的路径/方法一致）。
    /// 不套 auth guard——这里验证的是 handler 的提取器与响应头，鉴权由 Lead 的 API 测试覆盖。
    async fn test_app() -> (Arc<ZupuService>, GenealogyId, Router) {
        let store = Arc::new(
            SqliteStore::connect("sqlite::memory:")
                .await
                .expect("内存库应可打开"),
        );
        store.migrate().await.expect("建表应成功");
        let service = Arc::new(ZupuService::new(store.clone()));
        let auth = Arc::new(AuthService::new(store));
        let genealogy = service
            .create_genealogy(GenealogyProfile {
                title: "彭城刘氏测试谱".into(),
                hall_name: Some("彭城堂".into()),
                ..GenealogyProfile::default()
            })
            .await
            .expect("建谱应成功");
        let app = Router::new()
            .route("/api/genealogies/{id}/export/{format}", get(export))
            .route(
                "/api/genealogies/{id}/import/{format}",
                post(import).layer(DefaultBodyLimit::max(32 * 1024 * 1024)),
            )
            .with_state(AppState {
                service: service.clone(),
                auth,
            });
        (service, genealogy.id, app)
    }

    async fn call(
        app: &Router,
        method: Method,
        uri: &str,
        body: Option<Vec<u8>>,
    ) -> (StatusCode, HeaderMap, Vec<u8>) {
        let mut builder = Request::builder().method(method).uri(uri);
        if body.is_some() {
            builder = builder.header(header::CONTENT_TYPE, "text/plain; charset=utf-8");
        }
        let request = builder
            .body(body.map_or_else(Body::empty, Body::from))
            .expect("构造请求");
        let response = app.clone().oneshot(request).await.expect("路由不应失败");
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("读取响应体")
            .to_bytes()
            .to_vec();
        (status, headers, bytes)
    }

    async fn get_text(app: &Router, uri: &str) -> (StatusCode, HeaderMap, String) {
        let (status, headers, bytes) = call(app, Method::GET, uri, None).await;
        (
            status,
            headers,
            String::from_utf8(bytes).expect("导出响应应为 UTF-8"),
        )
    }

    async fn post_text(app: &Router, uri: &str, body: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
        call(app, Method::POST, uri, Some(body.as_bytes().to_vec())).await
    }

    fn json(bytes: &[u8]) -> Value {
        serde_json::from_slice(bytes).expect("响应应为 JSON")
    }

    fn header<'a>(headers: &'a HeaderMap, name: header::HeaderName) -> &'a str {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
    }

    #[tokio::test]
    async fn csv导入导出与三种格式下载的端到端往返() {
        let (service, gid, app) = test_app().await;

        // 1) dry_run：报告正确，不落库。
        let (status, _, bytes) = post_text(
            &app,
            &format!("/api/genealogies/{gid}/import/csv?dry_run=true"),
            CSV_SAMPLE,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let report = json(&bytes);
        assert_eq!(report["dry_run"], true);
        assert_eq!(report["persons"], 3);
        assert_eq!(report["places"], 2);
        assert_eq!(report["links"], 2);
        assert_eq!(report["partnerships"], 1);
        assert_eq!(report["events"], 0);
        assert_eq!(report["warnings"], serde_json::json!([]));
        assert!(
            service.persons(gid).await.unwrap().is_empty(),
            "dry_run 不应落库"
        );

        // 2) 正式导入：写库，`dry_run=false`。
        let (status, _, bytes) = post_text(
            &app,
            &format!("/api/genealogies/{gid}/import/csv"),
            CSV_SAMPLE,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let report = json(&bytes);
        assert_eq!(report["dry_run"], false);
        assert_eq!(report["persons"], 3);
        assert_eq!(service.persons(gid).await.unwrap().len(), 3);

        // 3) CSV 下载：text/csv + charset + attachment 文件名 + UTF-8 BOM。
        let (status, headers, body) =
            get_text(&app, &format!("/api/genealogies/{gid}/export/csv")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            header(&headers, header::CONTENT_TYPE),
            "text/csv; charset=utf-8"
        );
        assert_eq!(
            header(&headers, header::CONTENT_DISPOSITION),
            format!("attachment; filename=\"zupu-{gid}.csv\"")
        );
        assert!(body.starts_with('\u{feff}'), "CSV 必须带 UTF-8 BOM");
        assert!(body.contains("编号,姓名,性别"), "{body}");
        let names = ["刘父", "王母", "刘子"];
        let mut last = 0;
        for name in names {
            let at = body.find(name).unwrap_or_else(|| panic!("CSV 缺少 {name}"));
            assert!(at >= last, "CSV 应按世次/出生年/编号排序：{body}");
            last = at;
        }

        // 4) TXT 下载：text/plain + 谱名/人物/父母/配偶/子女。
        let (status, headers, body) =
            get_text(&app, &format!("/api/genealogies/{gid}/export/txt")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            header(&headers, header::CONTENT_TYPE),
            "text/plain; charset=utf-8"
        );
        assert_eq!(
            header(&headers, header::CONTENT_DISPOSITION),
            format!("attachment; filename=\"zupu-{gid}.txt\"")
        );
        assert!(body.starts_with("《彭城刘氏测试谱》"), "{body:.120}");
        assert!(body.contains("【第1世】刘父（男，1900年生）"), "{body}");
        assert!(body.contains("    父：刘父\n    母：王母"), "{body}");
        assert!(body.contains("王母（婚姻）"), "{body}");
        assert!(body.contains("  子女：\n    刘子"), "{body}");

        // 5) GEDCOM 下载：text/plain + `.gedcom` 附件名，正文是既有 GEDCOM 导出逻辑。
        let (status, headers, body) =
            get_text(&app, &format!("/api/genealogies/{gid}/export/gedcom")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            header(&headers, header::CONTENT_TYPE),
            "text/plain; charset=utf-8"
        );
        assert_eq!(
            header(&headers, header::CONTENT_DISPOSITION),
            format!("attachment; filename=\"zupu-{gid}.gedcom\"")
        );
        assert!(body.starts_with("0 HEAD"), "{body:.80}");
        // GEDCOM 的 NAME 按 `姓 /名/` 写（既有导出逻辑），所以不能直接搜连写的“刘父”。
        assert!(body.contains("NAME 刘 /父/"), "{body}");
        assert!(body.contains("0 @I1@ INDI"), "{body}");
        assert!(body.contains("0 @F1@ FAM"), "{body}");
        assert!(body.contains("0 TRLR"), "{body}");

        // 6) GEDCOM 路由确实走 import_data → import_gedcom：导出物试运行成功且不重复落库。
        let (status, _, bytes) = post_text(
            &app,
            &format!("/api/genealogies/{gid}/import/gedcom?dry_run=true"),
            &body,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let report = json(&bytes);
        assert_eq!(report["dry_run"], true);
        assert_eq!(report["persons"], 3);
        assert_eq!(report["links"], 2);
        assert_eq!(report["partnerships"], 1);
        assert_eq!(
            service.persons(gid).await.unwrap().len(),
            3,
            "GEDCOM 试运行不应重复落库"
        );
    }

    #[tokio::test]
    async fn 非法格式与非法csv返回统一的json错误() {
        let (service, gid, app) = test_app().await;

        let (status, _, bytes) = call(
            &app,
            Method::GET,
            &format!("/api/genealogies/{gid}/export/pdf"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let error = json(&bytes);
        assert_eq!(error["code"], "bad_request");
        let message = error["message"].as_str().unwrap();
        assert!(
            message.contains("不支持的数据格式") && message.contains("gedcom、csv、txt"),
            "{message}"
        );

        // TXT 只导出：导入返回 400 且说明原因。
        let (status, _, bytes) = post_text(
            &app,
            &format!("/api/genealogies/{gid}/import/txt"),
            "anything",
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let error = json(&bytes);
        assert_eq!(error["code"], "bad_request");
        assert!(
            error["message"].as_str().unwrap().contains("不支持导入"),
            "{error}"
        );

        let (status, _, bytes) = post_text(
            &app,
            &format!("/api/genealogies/{gid}/import/xml"),
            "anything",
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(json(&bytes)["code"], "bad_request");

        // 非 UTF-8 正文：必须是 JSON 400（与旧 GEDCOM 导入一致，而非 axum 的纯文本 400）。
        let (status, _, bytes) = call(
            &app,
            Method::POST,
            &format!("/api/genealogies/{gid}/import/csv"),
            Some(vec![0xff, 0xfe, 0x00, 0x01]),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let error = json(&bytes);
        assert_eq!(error["code"], "bad_request");
        assert!(
            error["message"].as_str().unwrap().contains("UTF-8"),
            "{error}"
        );

        // 空 CSV → 422 域错误，消息明确。
        let (status, _, bytes) =
            post_text(&app, &format!("/api/genealogies/{gid}/import/csv"), "").await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let error = json(&bytes);
        assert_eq!(error["code"], "invalid");
        assert!(
            error["message"].as_str().unwrap().contains("CSV 文件为空"),
            "{error}"
        );

        // 缺姓名列。
        let (status, _, bytes) = post_text(
            &app,
            &format!("/api/genealogies/{gid}/import/csv"),
            "编号,父亲\n1,刘大\n",
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            json(&bytes)["message"].as_str().unwrap().contains("姓名"),
            "{bytes:?}"
        );

        // 只有表头：没有有效人物行，必须明确报错而不是“成功导入 0 人”。
        let (status, _, bytes) = post_text(
            &app,
            &format!("/api/genealogies/{gid}/import/csv"),
            "编号,姓名\n",
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            json(&bytes)["message"]
                .as_str()
                .unwrap()
                .contains("没有任何有效的人物记录"),
            "{bytes:?}"
        );

        // 结构错误（成环）整体拒绝，422，且消息用姓名说话。
        let (status, _, bytes) = post_text(
            &app,
            &format!("/api/genealogies/{gid}/import/csv"),
            "编号,姓名,父亲\n1,甲,乙(2)\n2,乙,甲(1)\n",
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let message = json(&bytes)["message"].as_str().unwrap().to_owned();
        assert!(
            message.contains("世系成环") && message.contains("甲") && message.contains("乙"),
            "{message}"
        );

        assert!(
            service.persons(gid).await.unwrap().is_empty(),
            "所有失败导入都不应落库"
        );

        // 谱不存在 → 404（格式合法时）。
        let (status, _, _) =
            call(&app, Method::GET, "/api/genealogies/99999/export/csv", None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _, _) = post_text(
            &app,
            "/api/genealogies/99999/import/csv?dry_run=true",
            CSV_SAMPLE,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // 格式不对就是 400，先于“谱不存在”，不泄露资源是否存在。
        let (status, _, _) =
            call(&app, Method::GET, "/api/genealogies/99999/export/pdf", None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}
