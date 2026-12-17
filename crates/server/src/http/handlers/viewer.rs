use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};

/// 故事地图与录谱界面。
///
/// 全部文件直接 `include_str!` 进二进制，而不是走静态目录服务：
/// 这个应用只有自己家族用，部署时少一个“忘拷 web 目录”的失败模式。
/// 代价是改前端要重新编译——等它长到值得单独构建时再换。
///
/// 前端也没有任何构建步骤：原生 ES 模块 + 手绘 SVG，`cargo build` 即完整产物。
const INDEX: &str = include_str!("../../../web/index.html");
const STYLESHEET: &str = include_str!("../../../web/app.css");
const TREE_CSS: &str = include_str!("../../../web/css/tree.css");
const DETAIL_CSS: &str = include_str!("../../../web/css/detail.css");
const FORMS_CSS: &str = include_str!("../../../web/css/forms.css");
const MAIN_JS: &str = include_str!("../../../web/js/main.js");
const API_JS: &str = include_str!("../../../web/js/api.js");
const AUTH_JS: &str = include_str!("../../../web/js/auth.js");
const SETUP_JS: &str = include_str!("../../../web/js/setup.js");
const USERS_JS: &str = include_str!("../../../web/js/users.js");
const DIALOG_JS: &str = include_str!("../../../web/js/dialog.js");
const STORE_JS: &str = include_str!("../../../web/js/store.js");
const DOM_JS: &str = include_str!("../../../web/js/dom.js");
const DATA_JS: &str = include_str!("../../../web/js/data.js");
const FEEDBACK_JS: &str = include_str!("../../../web/js/feedback.js");
const TREE_JS: &str = include_str!("../../../web/js/tree.js");
const MAP_CONFIG_JS: &str = include_str!("../../../web/js/map-config.js");
const BASEMAP_STYLES_JS: &str = include_str!("../../../web/js/basemap-styles.js");
const MAP_JS: &str = include_str!("../../../web/js/map.js");
const DETAIL_JS: &str = include_str!("../../../web/js/detail.js");
const EDITOR_JS: &str = include_str!("../../../web/js/editor.js");
const RELATIONS_JS: &str = include_str!("../../../web/js/relations.js");
const PLACE_JS: &str = include_str!("../../../web/js/place.js");
const AUTH_CSS: &str = include_str!("../../../web/css/auth.css");
const PLACE_CSS: &str = include_str!("../../../web/css/place.css");
const MAP_CSS: &str = include_str!("../../../web/css/map.css");

// 地图引擎本地 vendor：不走 CDN，离线时至少 JS/CSS 能加载；
// 在线底图瓦片与行政区划数据仍需要网络或随二进制内嵌的 GeoJSON。
const MAPLIBRE_JS: &str = include_str!("../../../web/vendor/maplibre-gl.js");
const MAPLIBRE_CSS: &str = include_str!("../../../web/vendor/maplibre-gl.css");
const MAPLIBRE_LICENSE: &str = include_str!("../../../web/vendor/LICENSE");
// 全国县级边界接近 7MB，随二进制内嵌：地图是核心功能，不能因为忘拷 web/data 就白屏。
// 代价是编译变慢；以后要更新行政区划时重跑 scripts/build-geodata.mjs 再编译即可。
const CHINA_ADMIN_JSON: &str = include_str!("../../../web/data/china-admin.json");
const CHINA_COUNTIES_GEOJSON: &str = include_str!("../../../web/data/china-counties.geojson");

pub async fn index() -> Html<String> {
    Html(INDEX.to_owned())
}

/// 静态资源。
///
/// 用一张显式的表而不是递归遍历目录：要暴露哪些文件应当是看得见的决定，
/// 而不是“目录里有什么就发什么”。
pub async fn asset(Path(path): Path<String>) -> Response {
    match lookup(&path) {
        Some((content_type, body)) => (
            [(header::CONTENT_TYPE, HeaderValue::from_static(content_type))],
            body,
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

fn lookup(path: &str) -> Option<(&'static str, &'static str)> {
    const JS: &str = "text/javascript; charset=utf-8";
    Some(match path {
        "app.css" => ("text/css; charset=utf-8", STYLESHEET),
        "css/tree.css" => ("text/css; charset=utf-8", TREE_CSS),
        "css/detail.css" => ("text/css; charset=utf-8", DETAIL_CSS),
        "css/forms.css" => ("text/css; charset=utf-8", FORMS_CSS),
        "css/auth.css" => ("text/css; charset=utf-8", AUTH_CSS),
        "css/place.css" => ("text/css; charset=utf-8", PLACE_CSS),
        "css/map.css" => ("text/css; charset=utf-8", MAP_CSS),
        "js/main.js" => (JS, MAIN_JS),
        "js/api.js" => (JS, API_JS),
        "js/auth.js" => (JS, AUTH_JS),
        "js/setup.js" => (JS, SETUP_JS),
        "js/users.js" => (JS, USERS_JS),
        "js/dialog.js" => (JS, DIALOG_JS),
        "js/store.js" => (JS, STORE_JS),
        "js/dom.js" => (JS, DOM_JS),
        "js/data.js" => (JS, DATA_JS),
        "js/feedback.js" => (JS, FEEDBACK_JS),
        "js/tree.js" => (JS, TREE_JS),
        "js/map-config.js" => (JS, MAP_CONFIG_JS),
        "js/basemap-styles.js" => (JS, BASEMAP_STYLES_JS),
        "js/map.js" => (JS, MAP_JS),
        "js/detail.js" => (JS, DETAIL_JS),
        "js/editor.js" => (JS, EDITOR_JS),
        "js/relations.js" => (JS, RELATIONS_JS),
        "js/place.js" => (JS, PLACE_JS),
        "vendor/maplibre-gl.js" => (JS, MAPLIBRE_JS),
        "vendor/maplibre-gl.css" => ("text/css; charset=utf-8", MAPLIBRE_CSS),
        "vendor/LICENSE" => ("text/plain; charset=utf-8", MAPLIBRE_LICENSE),
        "data/china-admin.json" => ("application/json; charset=utf-8", CHINA_ADMIN_JSON),
        "data/china-counties.geojson" => (
            "application/geo+json; charset=utf-8",
            CHINA_COUNTIES_GEOJSON,
        ),
        _ => return None,
    })
}
