//! 端到端测试：真实的 Axum 路由 → 用例 → SQLite 内存库。
//!
//! 不用 mock 存储：mock 只能证明“我按预期调用了方法”，
//! 而这里想验证的是 SQL、外键约束和领域规则合起来到底对不对。

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use zupu_application::{AuthService, ZupuService};
use zupu_domain::{Role, UserProfile};
use zupu_server::http::{AppState, router};
use zupu_server::persistence::SqliteStore;

async fn store() -> Arc<SqliteStore> {
    let store = Arc::new(
        SqliteStore::connect("sqlite::memory:")
            .await
            .expect("内存库应当可以打开"),
    );
    store.migrate().await.expect("建表应当成功");
    store
}

fn build(store: Arc<SqliteStore>) -> Router {
    let service = Arc::new(ZupuService::new(store.clone()));
    let auth = Arc::new(AuthService::new(store));
    router(AppState { service, auth })
}

/// 测试用的会话注入。
///
/// 直接在请求上贴一张合法的会话 cookie，而不是让每个用例都先登录一次：
/// 业务用例该验证的是业务，身份校验由专门的鉴权用例覆盖（那里用 `anon_app`）。
#[derive(Clone)]
struct SessionCookie(String);

async fn inject_cookie(
    State(cookie): State<SessionCookie>,
    mut request: Request,
    next: Next,
) -> Response {
    request.headers_mut().insert(
        header::COOKIE,
        HeaderValue::from_str(&format!("zupu_session={}", cookie.0)).expect("cookie 合法"),
    );
    next.run(request).await
}

/// 已登录（族长）的实例。
async fn app() -> Router {
    let store = store().await;
    let auth = AuthService::new(store.clone());
    let (_user, token) = auth
        .setup(
            UserProfile {
                username: "tester".into(),
                display_name: "测试族长".into(),
                role: Role::Keeper,
                branch: None,
            },
            "test-password-123",
        )
        .await
        .expect("初始化族长");

    build(store).layer(middleware::from_fn_with_state(
        SessionCookie(token),
        inject_cookie,
    ))
}

/// 未登录的实例，用来验证鉴权本身就位。
async fn anon_app() -> Router {
    build(store().await)
}

/// 发一个带 cookie 的请求，返回 (状态, 响应头, JSON 体)。
async fn call(
    app: &Router,
    method: &str,
    uri: &str,
    body: Value,
    cookie: Option<&str>,
) -> (StatusCode, HeaderMap, Value) {
    let builder = Request::builder().method(method).uri(uri);
    let builder = match cookie {
        Some(cookie) => builder.header(header::COOKIE, cookie),
        None => builder,
    };
    let request = if body.is_null() {
        builder.body(Body::empty()).expect("请求构造")
    } else {
        builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .expect("请求构造")
    };

    let response = app.clone().oneshot(request).await.expect("路由不会失败");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("响应应当是 JSON")
    };
    (status, headers, value)
}

/// 从响应里取出会话 cookie 的 `name=value` 部分。
fn session_of(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::SET_COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .next()
        .map(str::to_owned)
}

async fn login(app: &Router, username: &str, password: &str) -> Option<String> {
    let (status, headers, _) = call(
        app,
        "POST",
        "/api/auth/login",
        json!({ "username": username, "password": password }),
        None,
    )
    .await;
    if status != StatusCode::OK {
        return None;
    }
    session_of(&headers)
}

/// 只关心状态码的请求：页面、静态资源这些不是 JSON，不能走 `call`。
async fn status_of(app: &Router, path: &str) -> StatusCode {
    let request = Request::builder()
        .uri(path)
        .body(Body::empty())
        .expect("请求构造");
    app.clone()
        .oneshot(request)
        .await
        .expect("路由不会失败")
        .status()
}

async fn send(app: &Router, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    let builder = Request::builder().method(method).uri(uri);
    let request = if body.is_null() {
        builder.body(Body::empty()).expect("请求构造")
    } else {
        builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .expect("请求构造")
    };

    let response = app.clone().oneshot(request).await.expect("路由不会失败");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("响应应当是 JSON")
    };
    (status, value)
}

/// 原始字节 POST。GEDCOM 导入收的是文件原文，不是 JSON。
async fn send_bytes(app: &Router, uri: &str, body: Vec<u8>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "text/plain; charset=utf-8")
        .body(Body::from(body))
        .expect("请求构造");

    let response = app.clone().oneshot(request).await.expect("路由不会失败");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("响应应当是 JSON")
    };
    (status, value)
}

async fn send_text(app: &Router, uri: &str, body: &str) -> (StatusCode, Value) {
    send_bytes(app, uri, body.as_bytes().to_vec()).await
}

/// 取纯文本响应（导出接口返回的不是 JSON）。
async fn get_text(app: &Router, uri: &str) -> (StatusCode, String, String) {
    let request = Request::builder()
        .uri(uri)
        .body(Body::empty())
        .expect("请求构造");
    let response = app.clone().oneshot(request).await.expect("路由不会失败");
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes();
    (
        status,
        content_type,
        String::from_utf8(bytes.to_vec()).expect("导出应当是 UTF-8"),
    )
}

/// 建好一部谱、一个地点、一个成员，返回 (谱 id, 地点 id, 成员 id)。
async fn seed(app: &Router) -> (i64, i64, i64) {
    let (status, genealogy) = send(
        app,
        "POST",
        "/api/genealogies",
        json!({ "title": "彭城刘氏六修族谱", "hall_name": "彭城堂", "commandery": "彭城郡" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let genealogy_id = genealogy["id"].as_i64().unwrap();

    let (_, place) = send(
        app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/places"),
        json!({
            "historical_name": "江西吉安府庐陵县",
            "modern_name": "江西省吉安市吉安县",
            "lat": 27.1,
            "lng": 114.9,
            "precision": "county"
        }),
    )
    .await;
    let place_id = place["id"].as_i64().unwrap();

    let (_, person) = send(
        app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        json!({ "name": "刘德明", "sex": "male", "generation": 3, "generation_char": "德" }),
    )
    .await;
    let person_id = person["id"].as_i64().unwrap();

    (genealogy_id, place_id, person_id)
}

#[tokio::test]
async fn 故事地图按时间排序且坐标经度在前() {
    let app = app().await;
    let (genealogy_id, place_id, person_id) = seed(&app).await;

    // 故意倒序录入：时间顺序必须由服务端负责，而不是靠录入先后。
    for (year, title) in [(1949, "迁台"), (1937, "迁居吉安")] {
        let (status, _) = send(
            &app,
            "POST",
            &format!("/api/persons/{person_id}/events"),
            json!({
                "kind": "migration",
                "date": { "year": year },
                "place": place_id,
                "title": title
            }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
    }

    let (status, geojson) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/story.geojson?persons={person_id}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let features = geojson["features"].as_array().unwrap();
    assert_eq!(features.len(), 2);
    assert_eq!(features[0]["properties"]["date"], "1937年");
    assert_eq!(features[0]["properties"]["title"], "迁居吉安");
    // GeoJSON 是 [经度, 纬度]，写反了在赤道附近看不出来，在江西会偏到海里。
    assert_eq!(features[0]["geometry"]["coordinates"][0], 114.9);
    assert_eq!(features[0]["geometry"]["coordinates"][1], 27.1);
    assert_eq!(geojson["properties"]["moments_located"], 2);
    assert_eq!(geojson["properties"]["persons"][0]["id"], person_id);
}

#[tokio::test]
async fn 没有坐标的事件不出现在地图但仍在时间线上() {
    let app = app().await;
    let (genealogy_id, _, person_id) = seed(&app).await;

    send(
        &app,
        "POST",
        &format!("/api/persons/{person_id}/events"),
        json!({ "kind": "honor", "date": { "year": 1911 }, "title": "中秀才" }),
    )
    .await;

    let (_, geojson) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/story.geojson?persons={person_id}"),
        Value::Null,
    )
    .await;
    assert_eq!(geojson["features"].as_array().unwrap().len(), 0);
    assert_eq!(geojson["properties"]["moments_total"], 1);
    // 无坐标的时刻画不出来，但事件明细里当然还在。
    let (_, events) = send(
        &app,
        "GET",
        &format!("/api/persons/{person_id}/events"),
        Value::Null,
    )
    .await;
    assert_eq!(events.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn 同一角色只能有一位生父() {
    let app = app().await;
    let (genealogy_id, _, child_id) = seed(&app).await;

    let mut fathers = Vec::new();
    for name in ["刘宗仁", "刘宗义"] {
        let (_, father) = send(
            &app,
            "POST",
            &format!("/api/genealogies/{genealogy_id}/persons"),
            json!({ "name": name, "sex": "male", "generation": 2 }),
        )
        .await;
        fathers.push(father["id"].as_i64().unwrap());
    }

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/persons/{child_id}/parents"),
        json!({ "parent_id": fathers[0], "role": "father", "kind": "biological" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/persons/{child_id}/parents"),
        json!({ "parent_id": fathers[1], "role": "father", "kind": "biological" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        body["message"].as_str().unwrap().contains("生父"),
        "错误信息应当说明冲突的是生父：{body}"
    );

    // 过继父与生父并存是真实存在的族谱情形，必须放行。
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/persons/{child_id}/parents"),
        json!({ "parent_id": fathers[1], "role": "father", "kind": "adopted" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn 世系成环被拒绝() {
    let app = app().await;
    let (genealogy_id, _, grandchild_id) = seed(&app).await;

    let (_, grandparent) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        json!({ "name": "刘守业", "generation": 1 }),
    )
    .await;
    let grandparent_id = grandparent["id"].as_i64().unwrap();

    send(
        &app,
        "POST",
        &format!("/api/persons/{grandchild_id}/parents"),
        json!({ "parent_id": grandparent_id, "role": "father", "kind": "biological" }),
    )
    .await;

    // 把祖先接到后代名下，形成 1 -> 3 -> 1 的环。
    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/persons/{grandparent_id}/parents"),
        json!({ "parent_id": grandchild_id, "role": "father", "kind": "biological" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        body["message"].as_str().unwrap().contains("环"),
        "错误信息应当指出成环：{body}"
    );
}

#[tokio::test]
async fn 祖先查询按层数返回() {
    let app = app().await;
    let (genealogy_id, _, child_id) = seed(&app).await;

    let (_, father) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        json!({ "name": "刘宗仁", "generation": 2 }),
    )
    .await;
    let father_id = father["id"].as_i64().unwrap();

    send(
        &app,
        "POST",
        &format!("/api/persons/{child_id}/parents"),
        json!({ "parent_id": father_id, "role": "father", "kind": "biological" }),
    )
    .await;

    let (status, ancestors) = send(
        &app,
        "GET",
        &format!("/api/persons/{child_id}/ancestors"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let nodes = ancestors.as_array().unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0]["depth"], 1);
    assert_eq!(nodes[0]["person"]["name"], "刘宗仁");

    let (_, descendants) = send(
        &app,
        "GET",
        &format!("/api/persons/{father_id}/descendants"),
        Value::Null,
    )
    .await;
    assert_eq!(descendants.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn 世系图一次取回人与边() {
    let app = app().await;
    let (genealogy_id, _, child_id) = seed(&app).await;

    let (_, father) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        json!({ "name": "刘宗仁", "generation": 2 }),
    )
    .await;
    let father_id = father["id"].as_i64().unwrap();

    send(
        &app,
        "POST",
        &format!("/api/persons/{child_id}/parents"),
        json!({ "parent_id": father_id, "role": "father", "kind": "biological" }),
    )
    .await;

    let (status, graph) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/graph"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(graph["persons"].as_array().unwrap().len(), 2);
    assert_eq!(graph["links"].as_array().unwrap().len(), 1);
    assert_eq!(graph["genealogy"]["hall_name"], "彭城堂");
}

#[tokio::test]
async fn 无效输入返回可读的错误() {
    let app = app().await;
    let (genealogy_id, _, _) = seed(&app).await;

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        json!({ "name": "   " }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        body["message"].as_str().unwrap().contains("名讳")
            || body["message"].as_str().unwrap().contains("name"),
        "{body}"
    );
}

#[tokio::test]
async fn 找不到的记录返回_404() {
    let app = app().await;
    let (status, body) = send(&app, "GET", "/api/persons/9999", Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "not_found");
}

#[tokio::test]
async fn json_响应显式声明_utf8() {
    let app = app().await;
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .expect("请求构造"),
        )
        .await
        .expect("路由不会失败");

    // 没写 charset 时，PowerShell 这类客户端会按 Latin-1 解码，
    // 中文名讳全部变成乱码，而服务端看起来一切正常。
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    assert!(
        content_type.contains("charset=utf-8"),
        "Content-Type 缺少 charset：{content_type}"
    );
}

/// 一份最小的中文族谱导出文件。
const GEDCOM: &str = "\
0 HEAD
1 CHAR UTF-8
0 @I1@ INDI
1 NAME 刘守业
1 SEX M
0 @I2@ INDI
1 NAME 刘宗仁
1 SEX M
0 @I3@ INDI
1 NAME 刘德明
1 SEX M
1 BIRT
2 DATE 12 MAR 1911
2 PLAC 江西吉安府庐陵县
1 DEAT
2 DATE 1998
1 RESI
2 DATE 1937
2 PLAC 江西吉安府庐陵县
2 NOTE 抗战起，举家迁吉安
0 @F1@ FAM
1 HUSB @I1@
1 CHIL @I2@
0 @F2@ FAM
1 HUSB @I2@
1 CHIL @I3@
0 TRLR
";

async fn new_genealogy(app: &Router) -> i64 {
    let (status, genealogy) = send(
        app,
        "POST",
        "/api/genealogies",
        json!({ "title": "彭城刘氏六修族谱", "hall_name": "彭城堂" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    genealogy["id"].as_i64().unwrap()
}

/// 用族长会话快速建一个成员，返回 id。
async fn new_person(app: &Router, genealogy_id: i64, name: &str, sex: &str) -> i64 {
    let (status, person) = send(
        app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        json!({ "name": name, "sex": sex }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{person}");
    person["id"].as_i64().unwrap()
}

#[tokio::test]
async fn 导入_gedcom_建出成员世系与地点() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;

    let (status, summary) = send_text(
        &app,
        &format!("/api/genealogies/{genealogy_id}/import/gedcom"),
        GEDCOM,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["persons"], 3);
    assert_eq!(summary["links"], 2);
    // 同一个地名出现两次，只应建一条地点
    assert_eq!(summary["places"], 1);
    assert_eq!(summary["events"], 1);
    assert_eq!(summary["dry_run"], false);

    let (_, graph) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/graph"),
        Value::Null,
    )
    .await;
    assert_eq!(graph["persons"].as_array().unwrap().len(), 3);
    assert_eq!(graph["links"].as_array().unwrap().len(), 2);

    // 世次由父子链推算：始祖 1、其子 2、其孙 3
    let generations: Vec<i64> = graph["persons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|person| person["generation"].as_i64().unwrap())
        .collect();
    assert_eq!(generations, vec![1, 2, 3]);
}

#[tokio::test]
async fn 导入的迁徙事件进时间线但需补坐标才能上图() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;
    send_text(
        &app,
        &format!("/api/genealogies/{genealogy_id}/import/gedcom"),
        GEDCOM,
    )
    .await;

    let (_, persons) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        Value::Null,
    )
    .await;
    let deming = persons
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["name"] == "刘德明")
        .expect("应当导入刘德明");
    let person_id = deming["id"].as_i64().unwrap();

    let (_, events) = send(
        &app,
        "GET",
        &format!("/api/persons/{person_id}/events"),
        Value::Null,
    )
    .await;
    let events = events.as_array().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["kind"], "migration");
    assert_eq!(events[0]["description"], "抗战起，举家迁吉安");

    // 时间线现在还包括档案里的出生与去世：出生有地点、去世没有，共 3 个时刻；
    // 但 GEDCOM 的 PLAC 只有地名没有经纬度，所以还画不到地图上，得靠后续补坐标。
    let (status, geojson) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/story.geojson?persons={person_id}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(geojson["features"].as_array().unwrap().len(), 0);
    assert_eq!(geojson["properties"]["moments_total"], 3);
}

#[tokio::test]
async fn 试运行只报告不落库() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;

    let (status, summary) = send_text(
        &app,
        &format!("/api/genealogies/{genealogy_id}/import/gedcom?dry_run=true"),
        GEDCOM,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(summary["dry_run"], true);
    assert_eq!(summary["persons"], 3);

    let (_, persons) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        Value::Null,
    )
    .await;
    assert_eq!(
        persons.as_array().unwrap().len(),
        0,
        "试运行不应该写入任何成员"
    );
}

#[tokio::test]
async fn 导入里的世系成环被拒绝且指出是谁() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;

    let cyclic = "\
0 @I1@ INDI
1 NAME 刘宗仁
0 @I2@ INDI
1 NAME 刘德明
0 @F1@ FAM
1 HUSB @I1@
1 CHIL @I2@
0 @F2@ FAM
1 HUSB @I2@
1 CHIL @I1@
0 TRLR
";
    let (status, body) = send_text(
        &app,
        &format!("/api/genealogies/{genealogy_id}/import/gedcom"),
        cyclic,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let message = body["message"].as_str().unwrap();
    assert!(message.contains("成环"), "{message}");
    // 报错要用姓名而不是内部序号：用户手上只有 GEDCOM 文件
    assert!(message.contains("刘宗仁"), "{message}");
}

#[tokio::test]
async fn 非_utf8_的导入请求被拒绝() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;

    let (status, body) = send_bytes(
        &app,
        &format!("/api/genealogies/{genealogy_id}/import/gedcom"),
        vec![0xff, 0xfe, 0x00, 0x01],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "bad_request");
}

#[tokio::test]
async fn 事件可以被订正() {
    let app = app().await;
    let (_, place_id, person_id) = seed(&app).await;

    let (status, event) = send(
        &app,
        "POST",
        &format!("/api/persons/{person_id}/events"),
        json!({ "kind": "migration", "date": { "year": 1937 }, "place": place_id, "title": "迁居吉安" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let event_id = event["id"].as_i64().unwrap();

    let (status, updated) = send(
        &app,
        "PUT",
        &format!("/api/events/{event_id}"),
        json!({
            "kind": "migration",
            "date": { "year": 1938 },
            "place": place_id,
            "title": "迁居吉安（民国二十七年）"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["date"]["year"], 1938);
    assert_eq!(updated["title"], "迁居吉安（民国二十七年）");
}

#[tokio::test]
async fn 补坐标之后故事地图才有内容() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;
    send_text(
        &app,
        &format!("/api/genealogies/{genealogy_id}/import/gedcom"),
        GEDCOM,
    )
    .await;

    // 导入的地名只有名字没有坐标
    let (_, places) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/places"),
        Value::Null,
    )
    .await;
    assert!(places[0]["lat"].is_null(), "刚导入的地点不该自带坐标");
    let place_id = places[0]["id"].as_i64().unwrap();

    let (_, persons) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        Value::Null,
    )
    .await;
    let person_id = persons
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["name"] == "刘德明")
        .unwrap()["id"]
        .as_i64()
        .unwrap();

    let (_, before) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/story.geojson?persons={person_id}"),
        Value::Null,
    )
    .await;
    assert_eq!(before["features"].as_array().unwrap().len(), 0);

    // 离线定位只到省：江西 -> 江西省质心
    let (status, report) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/geocode"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(report["resolved"].as_array().unwrap().len(), 1);
    assert_eq!(report["unresolved"].as_array().unwrap().len(), 0);

    let (_, after) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/story.geojson?persons={person_id}"),
        Value::Null,
    )
    .await;
    let features = after["features"].as_array().unwrap();
    // 出生（档案字段）和迁徙事件落在同一个地点；去世没有地点，不在地图上。
    assert_eq!(features.len(), 2, "补上坐标后生卒档案与事件都应当能上图");
    assert_eq!(features[0]["properties"]["source"], "profile");
    assert_eq!(features[0]["properties"]["kind"], "birth");
    // "江西吉安府庐陵县" 现在能落到地级市（吉安市），不再只到省会
    assert_eq!(features[0]["properties"]["precision"], "prefecture");
    let lng = features[0]["geometry"]["coordinates"][0].as_f64().unwrap();
    assert!((lng - 114.99).abs() < 0.5, "应当是吉安市一带，实际 {lng}");

    // 人工补过的坐标不能被批量 geocode 冲掉——那种“帮你优化”其实是数据事故
    let (status, _) = send(
        &app,
        "PUT",
        &format!("/api/places/{place_id}"),
        json!({
            "historical_name": "江西吉安府庐陵县",
            "modern_name": "江西省吉安市吉安县",
            "lat": 27.11,
            "lng": 114.99,
            "precision": "site"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, report) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/geocode"),
        Value::Null,
    )
    .await;
    assert_eq!(
        report["resolved"].as_array().unwrap().len(),
        0,
        "已有坐标的地点不该被覆盖"
    );

    let (_, person) = send(
        &app,
        "GET",
        &format!("/api/persons/{person_id}"),
        Value::Null,
    )
    .await;
    let _ = person;
    let (_, places) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/places"),
        Value::Null,
    )
    .await;
    assert_eq!(places[0]["precision"], "site");
    assert_eq!(places[0]["lat"], 27.11);
}

#[tokio::test]
async fn 首页是自带底图的故事地图() {
    let app = app().await;
    let (status, content_type, html) = get_text(&app, "/").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.starts_with("text/html"), "{content_type}");
    // MapLibre 本地 vendor 加载，不依赖 CDN；旧的手绘 china.json 底图已被替换。
    assert!(html.contains("/static/vendor/maplibre-gl.js"));
    assert!(html.contains("/static/vendor/maplibre-gl.css"));
    assert!(!html.contains("window.BASEMAP="));
    assert!(html.contains("/static/js/main.js"));
    assert!(html.contains("id=\"feedback-button\""));
    assert!(html.contains("id=\"data-button\""));
}

#[tokio::test]
async fn 前端静态资源可访问且路径受限() {
    let app = app().await;

    let (status, content_type, script) = get_text(&app, "/static/js/main.js").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        content_type.starts_with("text/javascript"),
        "模块脚本必须以 JS 类型返回，否则浏览器会拒绝执行：{content_type}"
    );
    assert!(script.contains("boot()"));

    // 新版拆分出的样式与模块都必须被显式登记，漏一个就是线上白屏/无样式。
    for (path, expected_type, needle) in [
        ("/static/css/tree.css", "text/css", ".ft-node"),
        ("/static/css/detail.css", "text/css", ".person-card"),
        ("/static/css/forms.css", "text/css", ".form-section"),
        (
            "/static/js/relations.js",
            "text/javascript",
            "openSpouseDialog",
        ),
        ("/static/js/place.js", "text/javascript", "placePicker"),
        ("/static/js/map.js", "text/javascript", "renderMap"),
        ("/static/js/map-config.js", "text/javascript", "rasterStyle"),
        (
            "/static/js/feedback.js",
            "text/javascript",
            "openFeedbackDialog",
        ),
        ("/static/js/data.js", "text/javascript", "openDataDialog"),
        ("/static/css/place.css", "text/css", ".plc-"),
        ("/static/css/auth.css", "text/css", ".feedback-"),
        ("/static/css/map.css", "text/css", ".zmap-"),
        (
            "/static/vendor/maplibre-gl.js",
            "text/javascript",
            "maplibregl",
        ),
        (
            "/static/vendor/maplibre-gl.css",
            "text/css",
            ".maplibregl-map",
        ),
        (
            "/static/data/china-admin.json",
            "application/json",
            "\"provinces\"",
        ),
        (
            "/static/data/china-counties.geojson",
            "application/geo+json",
            "FeatureCollection",
        ),
    ] {
        let (status, content_type, body) = get_text(&app, path).await;
        assert_eq!(status, StatusCode::OK, "{path} 应当可访问");
        assert!(
            content_type.starts_with(expected_type),
            "{path} 类型不对：{content_type}"
        );
        assert!(body.contains(needle), "{path} 内容不对");
    }

    let (_, _, html) = get_text(&app, "/").await;
    for needle in [
        "/static/css/tree.css",
        "/static/css/detail.css",
        "/static/css/forms.css",
        "/static/css/place.css",
        "/static/css/auth.css",
        "/static/css/map.css",
        "/static/vendor/maplibre-gl.css",
        "/static/vendor/maplibre-gl.js",
        "id=\"toggle-traditional\"",
        "id=\"feedback-button\"",
        "id=\"data-button\"",
    ] {
        assert!(html.contains(needle), "首页缺少 {needle}");
    }

    let (status, _, _) = get_text(&app, "/static/js/nope.js").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn 导出再导入结构不变() {
    let app = app().await;
    let first = new_genealogy(&app).await;
    send_text(
        &app,
        &format!("/api/genealogies/{first}/import/gedcom"),
        GEDCOM,
    )
    .await;

    let (status, content_type, exported) =
        get_text(&app, &format!("/api/genealogies/{first}/export/gedcom")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.starts_with("text/plain"), "{content_type}");

    assert!(
        exported.starts_with("0 HEAD"),
        "{}",
        &exported[..40.min(exported.len())]
    );
    assert!(exported.contains("1 NAME 刘 /德明/"), "{exported}");
    assert!(exported.contains("_GENERATION 3"), "{exported}");
    assert!(exported.ends_with("0 TRLR\n"), "应当以 TRLR 收尾");

    // 导回另一部谱，人数与世系边必须原样还在
    let second = new_genealogy(&app).await;
    let (status, summary) = send_text(
        &app,
        &format!("/api/genealogies/{second}/import/gedcom"),
        &exported,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["persons"], 3);
    assert_eq!(summary["links"], 2);

    let (_, graph) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{second}/graph"),
        Value::Null,
    )
    .await;
    let generations: Vec<i64> = graph["persons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|person| person["generation"].as_i64().unwrap())
        .collect();
    assert_eq!(generations, vec![1, 2, 3], "世次应当通过 _GENERATION 保持");

    // 生卒与地名也要一起回来
    let deming = graph["persons"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["name"] == "刘德明")
        .expect("应当导入刘德明");
    assert_eq!(deming["birth"]["year"], 1911);
    assert_eq!(deming["birth"]["month"], 3);
    assert_eq!(deming["death"]["year"], 1998);
    assert!(deming["birth_place"].is_i64(), "生地应当带上");
}

#[tokio::test]
async fn 导出保留坐标与纪年原文() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;

    let (_, place) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/places"),
        json!({
            "historical_name": "江西吉安府庐陵县",
            "lat": 27.1, "lng": 114.9, "precision": "county"
        }),
    )
    .await;
    let place_id = place["id"].as_i64().unwrap();

    let (_, person) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        json!({
            "name": "刘德明",
            "birth": { "year": 1911, "month": 3, "day": 12, "original": "清宣统三年" },
            "birth_place": place_id
        }),
    )
    .await;
    let person_id = person["id"].as_i64().unwrap();
    let _ = person_id;

    let (_, _, exported) = get_text(
        &app,
        &format!("/api/genealogies/{genealogy_id}/export/gedcom"),
    )
    .await;

    assert!(exported.contains("2 DATE 12 MAR 1911"), "{exported}");
    assert!(exported.contains("2 _ORIGDATE 清宣统三年"), "{exported}");
    assert!(exported.contains("3 _LATI 27.100000"), "{exported}");
    assert!(exported.contains("3 _LONG 114.900000"), "{exported}");
    // 县级 = 3（枚举里新插了「地级市」一档）
    assert!(exported.contains("3 _PREC 3"), "{exported}");
}

// ── 现代亲属关系 ────────────────────────────────────────

#[tokio::test]
async fn 配偶关系可创建修改解除并支持多段婚姻() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;
    let liu = new_person(&app, genealogy_id, "刘德明", "male").await;
    let wang = new_person(&app, genealogy_id, "王秀英", "female").await;

    // 第一段婚姻：关联已有成员
    let (status, first) = send(
        &app,
        "POST",
        &format!("/api/persons/{liu}/spouses"),
        json!({
            "spouse_id": wang,
            "kind": "married",
            "start_date": { "year": 1940 },
            "note": "元配"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    assert_eq!(first["spouse"]["name"], "王秀英");
    assert_eq!(first["created_person"], Value::Null);
    assert_eq!(first["partnership"]["kind"], "married");
    assert_eq!(first["partnership"]["start_date"]["year"], 1940);
    // 两端按 id 规范排序，没有夫/妻角色。
    assert_eq!(
        first["partnership"]["person_a"].as_i64().unwrap(),
        liu.min(wang)
    );
    assert_eq!(
        first["partnership"]["person_b"].as_i64().unwrap(),
        liu.max(wang)
    );
    let first_id = first["partnership"]["id"].as_i64().unwrap();

    // 第二段婚姻：同一人物可以有多位配偶；新配偶现场新建
    let (status, second) = send(
        &app,
        "POST",
        &format!("/api/persons/{liu}/spouses"),
        json!({
            "new_spouse": { "name": "李桂兰", "sex": "female" },
            "kind": "partnered"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{second}");
    assert_eq!(second["created_person"]["name"], "李桂兰");
    assert_eq!(second["created_person"]["review"], "approved");
    assert_eq!(second["partnership"]["kind"], "partnered");
    let second_id = second["partnership"]["id"].as_i64().unwrap();

    // 同一对成员不能重复建立伴侣关系
    let (status, duplicate) = send(
        &app,
        "POST",
        &format!("/api/persons/{wang}/spouses"),
        json!({ "spouse_id": liu }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        duplicate["message"].as_str().unwrap().contains("配偶"),
        "{duplicate}"
    );

    // 整谱骨架一次带回伴侣关系
    let (_, graph) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/graph"),
        Value::Null,
    )
    .await;
    assert_eq!(graph["partnerships"].as_array().unwrap().len(), 2);

    // 修改一段关系：离异、结束日期、备注
    let (status, updated) = send(
        &app,
        "PUT",
        &format!("/api/partnerships/{first_id}"),
        json!({
            "kind": "divorced",
            "start_date": { "year": 1940 },
            "end_date": { "year": 1950 },
            "note": "民国三十九年离异"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["kind"], "divorced");
    assert_eq!(updated["end_date"]["year"], 1950);

    let (_, spouses) = send(
        &app,
        "GET",
        &format!("/api/persons/{liu}/spouses"),
        Value::Null,
    )
    .await;
    assert_eq!(spouses.as_array().unwrap().len(), 2);

    // 解除一段，另一段保留
    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/partnerships/{first_id}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, spouses) = send(
        &app,
        "GET",
        &format!("/api/persons/{liu}/spouses"),
        Value::Null,
    )
    .await;
    let spouses = spouses.as_array().unwrap();
    assert_eq!(spouses.len(), 1);
    assert_eq!(spouses[0]["id"], second_id);
}

#[tokio::test]
async fn 添加父母支持现场新建且更换是原子的() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;
    let child = new_person(&app, genealogy_id, "刘小满", "male").await;
    let old_father = new_person(&app, genealogy_id, "刘大山", "male").await;

    // 关联已有父亲，省略 kind 默认亲生
    let (status, outcome) = send(
        &app,
        "POST",
        &format!("/api/persons/{child}/parents"),
        json!({ "parent_id": old_father, "role": "father" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{outcome}");
    assert_eq!(outcome["link"]["kind"], "biological");
    assert_eq!(outcome["parent"]["id"], old_father);
    assert_eq!(outcome["created_person"], Value::Null);

    // 现场新建母亲
    let (status, outcome) = send(
        &app,
        "POST",
        &format!("/api/persons/{child}/parents"),
        json!({
            "new_parent": { "name": "张秀兰", "sex": "female" },
            "role": "mother"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{outcome}");
    let mother = outcome["parent"]["id"].as_i64().unwrap();
    assert_eq!(outcome["created_person"]["id"], mother);
    assert_eq!(outcome["link"]["role"], "mother");

    // 换父亲：原子替换，旧父亲边消失，但旧父亲本人还在
    let (status, outcome) = send(
        &app,
        "PUT",
        &format!("/api/persons/{child}/parents/father"),
        json!({
            "new_parent": { "name": "刘二山", "sex": "male" },
            "kind": "biological"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{outcome}");
    let new_father = outcome["parent"]["id"].as_i64().unwrap();
    assert_ne!(new_father, old_father);

    let (_, parents) = send(
        &app,
        "GET",
        &format!("/api/persons/{child}/parents"),
        Value::Null,
    )
    .await;
    let parents = parents.as_array().unwrap();
    assert_eq!(parents.len(), 2, "应当只剩一位父亲和一位母亲：{parents:?}");
    assert_eq!(
        parents
            .iter()
            .filter(|link| link["role"] == "father")
            .count(),
        1
    );
    assert_eq!(
        parents
            .iter()
            .find(|link| link["role"] == "father")
            .unwrap()["parent"],
        new_father
    );
    assert!(
        parents
            .iter()
            .any(|link| link["role"] == "mother" && link["parent"] == mother)
    );

    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/persons/{old_father}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "解除关系不应该删人");
}

#[tokio::test]
async fn 添加子女可以同时连上另一位家长() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;
    let father = new_person(&app, genealogy_id, "刘大山", "male").await;
    let mother = new_person(&app, genealogy_id, "张秀兰", "female").await;
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/persons/{father}/spouses"),
        json!({ "spouse_id": mother }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // 新子女 + 另一位家长：一对父母同时连上
    let (status, outcome) = send(
        &app,
        "POST",
        &format!("/api/persons/{father}/children"),
        json!({
            "new_child": { "name": "刘小满", "sex": "male" },
            "co_parent_id": mother,
            "role": "father"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{outcome}");
    assert_eq!(outcome["child"]["name"], "刘小满");
    assert_eq!(outcome["created_person"]["name"], "刘小满");
    let links = outcome["links"].as_array().unwrap();
    assert_eq!(links.len(), 2);
    assert!(
        links
            .iter()
            .any(|link| link["parent"] == father && link["role"] == "father")
    );
    assert!(
        links
            .iter()
            .any(|link| link["parent"] == mother && link["role"] == "mother")
    );
    let child_id = outcome["child"]["id"].as_i64().unwrap();

    let (_, parents) = send(
        &app,
        "GET",
        &format!("/api/persons/{child_id}/parents"),
        Value::Null,
    )
    .await;
    assert_eq!(parents.as_array().unwrap().len(), 2);

    // 已有成员成为子女：按母亲性别推断角色，只连一条边
    let existing = new_person(&app, genealogy_id, "刘小禾", "female").await;
    let (status, outcome) = send(
        &app,
        "POST",
        &format!("/api/persons/{mother}/children"),
        json!({ "child_id": existing }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{outcome}");
    assert_eq!(outcome["created_person"], Value::Null);
    let links = outcome["links"].as_array().unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0]["role"], "mother");
    assert_eq!(links[0]["parent"], mother);
}

#[tokio::test]
async fn 配偶不能是直系血亲也不能再成为父母子女() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;
    let parent = new_person(&app, genealogy_id, "刘父", "male").await;
    let child = new_person(&app, genealogy_id, "刘子", "male").await;
    let partner = new_person(&app, genealogy_id, "王伴", "female").await;

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/persons/{child}/parents"),
        json!({ "parent_id": parent, "role": "father" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // 父子不能成为配偶
    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/persons/{parent}/spouses"),
        json!({ "spouse_id": child }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["message"].as_str().unwrap().contains("直系"), "{body}");

    // 正常配偶
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/persons/{parent}/spouses"),
        json!({ "spouse_id": partner }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // 配偶双方不能再建立父母子女关系
    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/persons/{partner}/parents"),
        json!({ "parent_id": parent, "role": "father" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["message"].as_str().unwrap().contains("配偶"), "{body}");
}

#[tokio::test]
async fn 同一个人不能同时成为父亲和母亲() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;
    let child = new_person(&app, genealogy_id, "刘子", "male").await;
    let mother = new_person(&app, genealogy_id, "王母", "female").await;
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/persons/{child}/parents"),
        json!({ "parent_id": mother, "role": "mother" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // 添加：不能把已经在母亲位上的成员再选成父亲
    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/persons/{child}/parents"),
        json!({ "parent_id": mother, "role": "father" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        body["message"].as_str().unwrap().contains("父亲和母亲"),
        "{body}"
    );

    // 更换父亲同样不能换成孩子的母亲
    let (status, body) = send(
        &app,
        "PUT",
        &format!("/api/persons/{child}/parents/father"),
        json!({ "parent_id": mother }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        body["message"].as_str().unwrap().contains("父亲和母亲"),
        "{body}"
    );

    // 从母亲这一侧添加子女、却把母亲写成父亲，也要拒绝
    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/persons/{mother}/children"),
        json!({ "child_id": child, "role": "father" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        body["message"].as_str().unwrap().contains("父亲和母亲"),
        "{body}"
    );

    let (_, parents) = send(
        &app,
        "GET",
        &format!("/api/persons/{child}/parents"),
        Value::Null,
    )
    .await;
    assert_eq!(
        parents.as_array().unwrap().len(),
        1,
        "失败请求不应留下额外边"
    );
}

#[tokio::test]
async fn 地点输入自动定位且同名复用() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;

    let (status, first) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/places/resolve"),
        json!({ "historical_name": " 江西吉安府庐陵县 " }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["historical_name"], "江西吉安府庐陵县");
    assert_eq!(first["precision"], "prefecture");
    assert!(first["lat"].as_f64().is_some(), "应当自动补上纬度");
    assert!(first["lng"].as_f64().is_some(), "应当自动补上经度");
    let place_id = first["id"].as_i64().unwrap();

    // 同名（首尾空白不计）复用，不重复建地点
    let (status, second) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/places/resolve"),
        json!({ "historical_name": "江西吉安府庐陵县" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(second["id"], place_id);

    let (_, places) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/places"),
        Value::Null,
    )
    .await;
    assert_eq!(places.as_array().unwrap().len(), 1);

    // 直接建地点也会自动定位；显式坐标优先，不被覆盖
    let (status, auto) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/places"),
        json!({ "historical_name": "湖南长沙府" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{auto}");
    assert!(auto["lat"].as_f64().is_some());
    assert_eq!(auto["precision"], "prefecture");

    let (_, explicit) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/places"),
        json!({
            "historical_name": "某村",
            "lat": 30.1, "lng": 120.2, "precision": "site"
        }),
    )
    .await;
    assert_eq!(explicit["lat"], 30.1);
    assert_eq!(explicit["precision"], "site");

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/places/resolve"),
        json!({ "historical_name": "   " }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn gedcom夫妻关系与婚姻日期可往返() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;
    let source = "\
0 HEAD
1 CHAR UTF-8
0 @I1@ INDI
1 NAME 刘大山
1 SEX M
0 @I2@ INDI
1 NAME 张秀兰
1 SEX F
0 @I3@ INDI
1 NAME 刘小满
1 SEX M
0 @F1@ FAM
1 HUSB @I1@
1 WIFE @I2@
1 MARR
2 DATE 1935
2 PLAC 江西吉安府庐陵县
1 CHIL @I3@
0 TRLR
";
    let (status, summary) = send_text(
        &app,
        &format!("/api/genealogies/{genealogy_id}/import/gedcom"),
        source,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["persons"], 3);
    assert_eq!(summary["links"], 2);
    assert_eq!(summary["partnerships"], 1);

    let (_, graph) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/graph"),
        Value::Null,
    )
    .await;
    let partnership = &graph["partnerships"][0];
    assert_eq!(partnership["kind"], "married");
    assert_eq!(partnership["start_date"]["year"], 1935);
    assert!(partnership["place"].is_i64());

    let (_, _, exported) = get_text(
        &app,
        &format!("/api/genealogies/{genealogy_id}/export/gedcom"),
    )
    .await;
    assert!(exported.contains("1 HUSB @I1@"), "{exported}");
    assert!(exported.contains("1 WIFE @I2@"), "{exported}");
    assert!(exported.contains("1 CHIL @I3@"), "{exported}");
    // 婚姻应写在 FAM 层一次，个人名下不再重复
    assert_eq!(
        exported.matches("1 MARR\n").count(),
        1,
        "婚姻不应在个人名下重复：{exported}"
    );
    assert!(exported.contains("2 DATE 1935"), "{exported}");
    assert!(
        exported.contains("1 MARR\n2 DATE 1935\n2 PLAC 江西吉安府庐陵县"),
        "{exported}"
    );

    let second = new_genealogy(&app).await;
    let (status, summary) = send_text(
        &app,
        &format!("/api/genealogies/{second}/import/gedcom"),
        &exported,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["partnerships"], 1);
    assert_eq!(summary["events"], 1, "往返后婚姻事件不应翻倍");
    assert_eq!(summary["links"], 2);

    let (_, graph) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{second}/graph"),
        Value::Null,
    )
    .await;
    let partnership = &graph["partnerships"][0];
    assert_eq!(partnership["kind"], "married");
    assert_eq!(partnership["start_date"]["year"], 1935);
}

#[tokio::test]
async fn gedcom生父母与嗣父母并存可往返() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;
    let source = "\
0 HEAD
1 CHAR UTF-8
0 @I1@ INDI
1 NAME 刘生父
1 SEX M
0 @I2@ INDI
1 NAME 李生母
1 SEX F
0 @I3@ INDI
1 NAME 刘子
1 FAMC @F1@
1 FAMC @F2@
2 PEDI adopted
0 @I4@ INDI
1 NAME 刘嗣父
1 SEX M
0 @F1@ FAM
1 HUSB @I1@
1 WIFE @I2@
1 CHIL @I3@
0 @F2@ FAM
1 HUSB @I4@
1 CHIL @I3@
0 TRLR
";
    let (status, summary) = send_text(
        &app,
        &format!("/api/genealogies/{genealogy_id}/import/gedcom"),
        source,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["persons"], 4);
    assert_eq!(summary["links"], 3, "生父、生母、嗣父三条边都应导入");
    assert_eq!(summary["partnerships"], 1, "只有生父母是一段伴侣关系");

    let child_links = |graph: &Value| -> Vec<Value> {
        let child_id = graph["persons"]
            .as_array()
            .unwrap()
            .iter()
            .find(|person| person["name"] == "刘子")
            .unwrap()["id"]
            .as_i64()
            .unwrap();
        let name_of = |id: i64| -> String {
            graph["persons"]
                .as_array()
                .unwrap()
                .iter()
                .find(|person| person["id"] == id)
                .unwrap()["name"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        graph["links"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|link| link["child"] == child_id)
            .map(|link| {
                json!({
                    "parent": name_of(link["parent"].as_i64().unwrap()),
                    "role": link["role"],
                    "kind": link["kind"],
                })
            })
            .collect()
    };

    let (_, graph) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/graph"),
        Value::Null,
    )
    .await;
    let links = child_links(&graph);
    assert_eq!(links.len(), 3, "{links:?}");
    assert!(links.iter().any(|link| link["parent"] == "刘生父"
        && link["role"] == "father"
        && link["kind"] == "biological"));
    assert!(links.iter().any(|link| link["parent"] == "李生母"
        && link["role"] == "mother"
        && link["kind"] == "biological"));
    assert!(links.iter().any(|link| link["parent"] == "刘嗣父"
        && link["role"] == "father"
        && link["kind"] == "adopted"));

    let (_, _, exported) = get_text(
        &app,
        &format!("/api/genealogies/{genealogy_id}/export/gedcom"),
    )
    .await;
    assert!(
        exported.matches("1 FAMC").count() == 2,
        "孩子应同时挂生父母与嗣父两个 FAMC：{exported}"
    );
    assert!(exported.contains("2 PEDI adopted"), "{exported}");

    let second = new_genealogy(&app).await;
    let (status, summary) = send_text(
        &app,
        &format!("/api/genealogies/{second}/import/gedcom"),
        &exported,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["links"], 3, "往返后嗣父边不能丢");
    assert_eq!(summary["partnerships"], 1);
    let (_, graph) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{second}/graph"),
        Value::Null,
    )
    .await;
    let links = child_links(&graph);
    assert_eq!(links.len(), 3, "{links:?}");
    assert!(links.iter().any(|link| link["parent"] == "刘嗣父"
        && link["role"] == "father"
        && link["kind"] == "adopted"));
    assert!(
        links
            .iter()
            .any(|link| link["parent"] == "刘生父" && link["kind"] == "biological")
    );
    assert!(
        links
            .iter()
            .any(|link| link["parent"] == "李生母" && link["kind"] == "biological")
    );
}

#[tokio::test]
async fn gedcom保留离异关系与结束日期() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;
    let first = new_person(&app, genealogy_id, "甲", "male").await;
    let second = new_person(&app, genealogy_id, "乙", "female").await;
    let (_, added) = send(
        &app,
        "POST",
        &format!("/api/persons/{first}/spouses"),
        json!({
            "spouse_id": second,
            "kind": "partnered",
            "start_date": { "year": 1980 },
            "end_date": { "year": 1990 },
            "note": "未登记婚姻"
        }),
    )
    .await;
    let partnership_id = added["partnership"]["id"].as_i64().unwrap();
    let (status, _) = send(
        &app,
        "PUT",
        &format!("/api/partnerships/{partnership_id}"),
        json!({
            "kind": "divorced",
            "start_date": { "year": 1980 },
            "end_date": { "year": 1990 }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, _, exported) = get_text(
        &app,
        &format!("/api/genealogies/{genealogy_id}/export/gedcom"),
    )
    .await;
    assert!(exported.contains("1 DIV\n2 DATE 1990"), "{exported}");
    assert!(exported.contains("1 _REL divorced"), "{exported}");
    // 没有孩子的夫妻也要导出 FAM
    assert!(exported.contains("1 HUSB @I1@"), "{exported}");
    assert!(exported.contains("1 WIFE @I2@"), "{exported}");

    let second_genealogy = new_genealogy(&app).await;
    let (status, summary) = send_text(
        &app,
        &format!("/api/genealogies/{second_genealogy}/import/gedcom"),
        &exported,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["partnerships"], 1);
    let (_, graph) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{second_genealogy}/graph"),
        Value::Null,
    )
    .await;
    let partnership = &graph["partnerships"][0];
    assert_eq!(partnership["kind"], "divorced");
    assert_eq!(partnership["start_date"]["year"], 1980);
    assert_eq!(partnership["end_date"]["year"], 1990);
}

#[tokio::test]
async fn gedcom保留伴侣类型与结束日期() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;
    let first = new_person(&app, genealogy_id, "甲", "male").await;
    let second = new_person(&app, genealogy_id, "乙", "female").await;
    let (status, added) = send(
        &app,
        "POST",
        &format!("/api/persons/{first}/spouses"),
        json!({
            "spouse_id": second,
            "kind": "separated",
            "start_date": { "year": 1980 },
            "end_date": { "year": 1990 }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{added}");

    let (_, _, exported) = get_text(
        &app,
        &format!("/api/genealogies/{genealogy_id}/export/gedcom"),
    )
    .await;
    assert!(exported.contains("1 _REL separated"), "{exported}");
    assert!(
        exported.contains("1 _END\n2 DATE 1990"),
        "非离异关系的结束日期应通过 _END 保留：{exported}"
    );

    let second_genealogy = new_genealogy(&app).await;
    let (status, summary) = send_text(
        &app,
        &format!("/api/genealogies/{second_genealogy}/import/gedcom"),
        &exported,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["partnerships"], 1);
    let (_, graph) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{second_genealogy}/graph"),
        Value::Null,
    )
    .await;
    let partnership = &graph["partnerships"][0];
    assert_eq!(partnership["kind"], "separated");
    assert_eq!(partnership["start_date"]["year"], 1980);
    assert_eq!(
        partnership["end_date"]["year"], 1990,
        "分居关系的结束日期也必须往返保留"
    );
}

// ── 鉴权 ────────────────────────────────────────────────

const KEEPER_PASSWORD: &str = "changeme-123";

async fn setup_keeper(app: &Router) -> String {
    let (status, headers, _) = call(
        app,
        "POST",
        "/api/auth/setup",
        json!({
            "username": "liu",
            "display_name": "刘族长",
            "password": KEEPER_PASSWORD
        }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "首次初始化应当成功");
    session_of(&headers).expect("应当下发会话 cookie")
}

/// 刚初始化完的库里没有谱。
///
/// 这是首屏最容易踩的一脚：以前前端写死 id=1，建完族长账号就去取
/// `/api/genealogies/1/graph`，撞回「genealogy 不存在（id=1）」。
/// 所以"有没有谱"必须能从服务端问出来，而不是让前端猜一个 id。
#[tokio::test]
async fn 初始化后还没有谱建谱后能列出来() {
    let app = anon_app().await;
    let keeper = setup_keeper(&app).await;

    let (status, _, list) = call(&app, "GET", "/api/genealogies", Value::Null, Some(&keeper)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        list.as_array().map(Vec::len),
        Some(0),
        "空库应当是空列表：{list}"
    );

    let (status, _, created) = call(
        &app,
        "POST",
        "/api/genealogies",
        json!({ "title": "彭城刘氏六修族谱", "hall_name": "彭城堂" }),
        Some(&keeper),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (_, _, list) = call(&app, "GET", "/api/genealogies", Value::Null, Some(&keeper)).await;
    let list = list.as_array().expect("谱列表应当是数组");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["id"], created["id"]);
    assert_eq!(list[0]["title"], "彭城刘氏六修族谱");
    assert_eq!(list[0]["hall_name"], "彭城堂");

    // 游客不需要登录也能看到谱列表与谱内公开数据。
    let (status, _, guest_list) = call(&app, "GET", "/api/genealogies", Value::Null, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(guest_list.as_array().map(Vec::len), Some(1));
}

#[tokio::test]
async fn 游客可读但写操作仍需登录() {
    let app = anon_app().await;
    let keeper = setup_keeper(&app).await;
    let (_, _, created) = call(
        &app,
        "POST",
        "/api/genealogies",
        json!({ "title": "公开族谱" }),
        Some(&keeper),
    )
    .await;
    let genealogy_id = created["id"].as_i64().unwrap();

    // 读接口公开：不登录也能看谱、看人、看故事地图。
    let (status, _, graph) = call(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/graph"),
        Value::Null,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{graph}");
    let (status, _, story) = call(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/story.geojson?persons=all"),
        Value::Null,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{story}");

    // 写操作仍必须登录；游客反馈与注册是仅有的两个公开写入口。
    let (status, _, body) = call(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        json!({ "name": "冒充录入" }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["code"], "unauthorized");

    // 管理接口（成员列表、注册审核、反馈列表、审计）不因 GET 公开而泄露。
    for path in [
        "/api/auth/users",
        "/api/auth/registrations",
        "/api/auth/audit",
        "/api/feedback",
    ] {
        let (status, _, _) = call(&app, "GET", path, Value::Null, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path} 不能公开");
    }

    // 页面与静态资源必须放行，否则连登录框都打不开
    for path in ["/", "/static/js/main.js", "/health"] {
        assert_eq!(
            status_of(&app, path).await,
            StatusCode::OK,
            "{path} 应当公开"
        );
    }
}

#[tokio::test]
async fn 首次初始化建出族长并直接登录() {
    let app = anon_app().await;

    let (_, _, me) = call(&app, "GET", "/api/auth/me", Value::Null, None).await;
    assert_eq!(me["setup_required"], true);
    assert!(me["user"].is_null());

    let cookie = setup_keeper(&app).await;
    assert!(cookie.starts_with("zupu_session="));

    // 用这张 cookie 已经能进业务接口了（谱不存在是 404，不是 401）
    let (status, _, _) = call(
        &app,
        "GET",
        "/api/genealogies/1/persons",
        Value::Null,
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 初始化只能做一次，否则谁都能再造一个"族长"
    let (status, _, _) = call(
        &app,
        "POST",
        "/api/auth/setup",
        json!({ "username": "other", "display_name": "另一个", "password": KEEPER_PASSWORD }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn 并发首次初始化只能建出一个族长() {
    let app = anon_app().await;
    let payload = |index: usize| {
        json!({
            "username": format!("keeper{index}"),
            "display_name": format!("族长{index}"),
            "password": KEEPER_PASSWORD
        })
    };
    // 同时发出 4 个初始化请求：Argon2 哈希窗口足够长，没有原子判空就会各建一个族长。
    let (a, b, c, d) = tokio::join!(
        call(&app, "POST", "/api/auth/setup", payload(0), None),
        call(&app, "POST", "/api/auth/setup", payload(1), None),
        call(&app, "POST", "/api/auth/setup", payload(2), None),
        call(&app, "POST", "/api/auth/setup", payload(3), None),
    );
    let results = [a, b, c, d];
    assert_eq!(
        results
            .iter()
            .filter(|(status, _, _)| *status == StatusCode::OK)
            .count(),
        1,
        "并发初始化只能有一个成功"
    );
    assert_eq!(
        results
            .iter()
            .filter(|(status, _, _)| *status == StatusCode::CONFLICT)
            .count(),
        3,
        "其余请求应当返回冲突"
    );
    let keeper = results
        .iter()
        .find(|(status, _, _)| *status == StatusCode::OK)
        .and_then(|(_, headers, _)| session_of(headers))
        .expect("赢家应当拿到会话");
    let (status, _, users) = call(&app, "GET", "/api/auth/users", Value::Null, Some(&keeper)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(users.as_array().unwrap().len(), 1, "库里只应有一个账号");
}

#[tokio::test]
async fn 登录失败不泄露用户名是否存在() {
    let app = anon_app().await;
    setup_keeper(&app).await;

    let (status, _, wrong_password) = call(
        &app,
        "POST",
        "/api/auth/login",
        json!({ "username": "liu", "password": "wrong-password" }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _, no_such_user) = call(
        &app,
        "POST",
        "/api/auth/login",
        json!({ "username": "nobody", "password": "wrong-password" }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // 两种失败必须给出同一句话，否则登录框就成了用户名枚举器
    assert_eq!(wrong_password["message"], no_such_user["message"]);

    // 用户名大小写不敏感，避免 Admin / admin 变成两个账号
    let (status, _, _) = call(
        &app,
        "POST",
        "/api/auth/login",
        json!({ "username": "LIU", "password": KEEPER_PASSWORD }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn 改口令后旧会话立即失效() {
    let app = anon_app().await;
    let old_cookie = setup_keeper(&app).await;

    let (status, headers, _) = call(
        &app,
        "POST",
        "/api/auth/password",
        json!({ "current_password": KEEPER_PASSWORD, "new_password": "new-password-456" }),
        Some(&old_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let fresh = session_of(&headers).expect("改口令后应当换发新会话");

    let (_, _, me_old) = call(&app, "GET", "/api/auth/me", Value::Null, Some(&old_cookie)).await;
    assert!(me_old["user"].is_null(), "旧会话必须失效");

    let (_, _, me_new) = call(&app, "GET", "/api/auth/me", Value::Null, Some(&fresh)).await;
    assert_eq!(me_new["user"]["username"], "liu");

    // 新口令可用，旧口令不行
    assert!(login(&app, "liu", "new-password-456").await.is_some());
    assert!(login(&app, "liu", KEEPER_PASSWORD).await.is_none());
}

#[tokio::test]
async fn 只读账号能看不能改() {
    let app = anon_app().await;
    let keeper = setup_keeper(&app).await;

    let (status, _, genealogy) = call(
        &app,
        "POST",
        "/api/genealogies",
        json!({ "title": "测试谱" }),
        Some(&keeper),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let genealogy_id = genealogy["id"].as_i64().unwrap();

    let (status, _, _) = call(
        &app,
        "POST",
        "/api/auth/users",
        json!({
            "username": "guest",
            "display_name": "旁支族人",
            "password": "guest-pass-1",
            "role": "viewer"
        }),
        Some(&keeper),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let guest = login(&app, "guest", "guest-pass-1")
        .await
        .expect("只读账号能登录");

    let (status, _, _) = call(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        Value::Null,
        Some(&guest),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "只读账号应当能读");

    let (status, _, body) = call(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        json!({ "name": "冒充录入" }),
        Some(&guest),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "forbidden");

    // 普通成员也不能自己造账号
    let (status, _, _) = call(
        &app,
        "POST",
        "/api/auth/users",
        json!({ "username": "x", "display_name": "x", "password": "xxxxxxxx", "role": "keeper" }),
        Some(&guest),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn 跨站写请求被拒绝() {
    let app = anon_app().await;
    let keeper = setup_keeper(&app).await;

    let request = Request::builder()
        .method("POST")
        .uri("/api/genealogies")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::COOKIE, &keeper)
        .header(header::ORIGIN, "http://evil.example")
        .header(header::HOST, "127.0.0.1:8080")
        .body(Body::from(json!({ "title": "被劫持的谱" }).to_string()))
        .expect("请求构造");

    let response = app.clone().oneshot(request).await.expect("路由不会失败");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    // 同源的写请求照常放行
    let (status, _, _) = call(
        &app,
        "POST",
        "/api/genealogies",
        json!({ "title": "自己的谱" }),
        Some(&keeper),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn 写操作留下审计记录() {
    let app = anon_app().await;
    let keeper = setup_keeper(&app).await;

    call(
        &app,
        "POST",
        "/api/genealogies",
        json!({ "title": "审计谱" }),
        Some(&keeper),
    )
    .await;

    let (status, _, entries) =
        call(&app, "GET", "/api/auth/audit", Value::Null, Some(&keeper)).await;
    assert_eq!(status, StatusCode::OK);
    let list = entries.as_array().expect("审计应当是数组");
    assert!(
        list.iter().any(|entry| {
            entry["method"] == "POST"
                && entry["path"] == "/api/genealogies"
                && entry["username"] == "liu"
        }),
        "应当记下谁建了谱：{entries}"
    );

    // 只读账号看不到审计
    let (_, _, _) = call(
        &app,
        "POST",
        "/api/auth/users",
        json!({ "username": "g2", "display_name": "只读", "password": "guest-pass-2", "role": "viewer" }),
        Some(&keeper),
    )
    .await;
    let guest = login(&app, "g2", "guest-pass-2").await.unwrap();
    let (status, _, _) = call(&app, "GET", "/api/auth/audit", Value::Null, Some(&guest)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

// ── 审核 ────────────────────────────────────────────────

/// 建谱 + 一个编辑账号，返回 (谱 id, 编辑会话)。
async fn seed_editor(app: &Router, keeper: &str) -> (i64, String) {
    let (status, _, genealogy) = call(
        app,
        "POST",
        "/api/genealogies",
        json!({ "title": "审核测试谱" }),
        Some(keeper),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, _, _) = call(
        app,
        "POST",
        "/api/auth/users",
        json!({
            "username": "editor1",
            "display_name": "补录族人",
            "password": "editor-pass-1",
            "role": "editor"
        }),
        Some(keeper),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let editor = login(app, "editor1", "editor-pass-1")
        .await
        .expect("编辑账号能登录");
    (genealogy["id"].as_i64().unwrap(), editor)
}

#[tokio::test]
async fn 编辑录入默认未审核且立刻可见() {
    let app = anon_app().await;
    let keeper = setup_keeper(&app).await;
    let (genealogy_id, editor) = seed_editor(&app, &keeper).await;

    let (status, _, person) = call(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        json!({ "name": "刘三", "generation": 3 }),
        Some(&editor),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(person["review"], "pending", "编辑录入应当是未审核");
    let person_id = person["id"].as_i64().unwrap();

    // 立刻可见——藏起来只会让补录的人以为没存上，然后再填一遍
    let (status, _, list) = call(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        Value::Null,
        Some(&keeper),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .any(|each| each["id"] == person_id)
    );

    // 他名下的事件同样是未审核
    let (_, _, event) = call(
        &app,
        "POST",
        &format!("/api/persons/{person_id}/events"),
        json!({ "kind": "migration", "date": { "year": 1950 } }),
        Some(&editor),
    )
    .await;
    assert_eq!(event["review"], "pending");
}

#[tokio::test]
async fn 族长核可连人带事一起过() {
    let app = anon_app().await;
    let keeper = setup_keeper(&app).await;
    let (genealogy_id, editor) = seed_editor(&app, &keeper).await;

    let (_, _, person) = call(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        json!({ "name": "刘三" }),
        Some(&editor),
    )
    .await;
    let person_id = person["id"].as_i64().unwrap();
    call(
        &app,
        "POST",
        &format!("/api/persons/{person_id}/events"),
        json!({ "kind": "honor", "date": { "year": 1955 } }),
        Some(&editor),
    )
    .await;

    // 编辑不能自己核可，否则"未审核"就是个装饰
    let (status, _, _) = call(
        &app,
        "POST",
        &format!("/api/persons/{person_id}/approve"),
        Value::Null,
        Some(&editor),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _, approved) = call(
        &app,
        "POST",
        &format!("/api/persons/{person_id}/approve"),
        Value::Null,
        Some(&keeper),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(approved["review"], "approved");

    let (_, _, events) = call(
        &app,
        "GET",
        &format!("/api/persons/{person_id}/events"),
        Value::Null,
        Some(&keeper),
    )
    .await;
    assert_eq!(events[0]["review"], "approved", "事件应当随人一起核可");
}

#[tokio::test]
async fn 族长录入直接已核可而编辑改动退回未审核() {
    let app = anon_app().await;
    let keeper = setup_keeper(&app).await;
    let (genealogy_id, editor) = seed_editor(&app, &keeper).await;

    let (_, _, person) = call(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        json!({ "name": "刘四" }),
        Some(&keeper),
    )
    .await;
    assert_eq!(person["review"], "approved", "族长自己录的不需要自己审");
    let person_id = person["id"].as_i64().unwrap();

    let (status, _, updated) = call(
        &app,
        "PUT",
        &format!("/api/persons/{person_id}"),
        json!({ "name": "刘四（改）" }),
        Some(&editor),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["review"], "pending", "编辑改过的记录要重新看一眼");
}

#[tokio::test]
async fn 编辑改动配偶关系时双方都退回待审() {
    let app = anon_app().await;
    let keeper = setup_keeper(&app).await;
    let (genealogy_id, editor) = seed_editor(&app, &keeper).await;

    let create = |name: &str, sex: &str| {
        let app = app.clone();
        let keeper = keeper.clone();
        let uri = format!("/api/genealogies/{genealogy_id}/persons");
        let body = json!({ "name": name, "sex": sex });
        async move {
            let (status, _, person) = call(&app, "POST", &uri, body, Some(&keeper)).await;
            assert_eq!(status, StatusCode::CREATED);
            person["id"].as_i64().unwrap()
        }
    };
    let first = create("甲", "male").await;
    let second = create("乙", "female").await;

    let (status, _, added) = call(
        &app,
        "POST",
        &format!("/api/persons/{first}/spouses"),
        json!({ "spouse_id": second }),
        Some(&editor),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{added}");
    let partnership_id = added["partnership"]["id"].as_i64().unwrap();

    for id in [first, second] {
        let (_, _, person) = call(
            &app,
            "GET",
            &format!("/api/persons/{id}"),
            Value::Null,
            Some(&keeper),
        )
        .await;
        assert_eq!(person["review"], "pending", "配偶关系改动应当让双方待审");
    }

    // 族长核可后再由编辑改关系资料，双方仍会退回待审。
    for id in [first, second] {
        let (status, _, _) = call(
            &app,
            "POST",
            &format!("/api/persons/{id}/approve"),
            Value::Null,
            Some(&keeper),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    let (status, _, updated) = call(
        &app,
        "PUT",
        &format!("/api/partnerships/{partnership_id}"),
        json!({ "kind": "divorced", "end_date": { "year": 1999 } }),
        Some(&editor),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    for id in [first, second] {
        let (_, _, person) = call(
            &app,
            "GET",
            &format!("/api/persons/{id}"),
            Value::Null,
            Some(&keeper),
        )
        .await;
        assert_eq!(person["review"], "pending");
    }
}

#[tokio::test]
async fn 编辑在已核可人物下改事件会把人一起退回待审() {
    let app = anon_app().await;
    let keeper = setup_keeper(&app).await;
    let (genealogy_id, editor) = seed_editor(&app, &keeper).await;

    let (status, _, person) = call(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        json!({ "name": "刘三", "sex": "male" }),
        Some(&keeper),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let person_id = person["id"].as_i64().unwrap();
    assert_eq!(person["review"], "approved");

    // 编辑给已核可的人记一件事：事件未审核，宿主人物也要待审，
    // 否则详情没有核可入口、顶栏也不计这条。
    let (status, _, event) = call(
        &app,
        "POST",
        &format!("/api/persons/{person_id}/events"),
        json!({ "kind": "migration", "date": { "year": 1950 } }),
        Some(&editor),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{event}");
    assert_eq!(event["review"], "pending");
    let (_, _, after) = call(
        &app,
        "GET",
        &format!("/api/persons/{person_id}"),
        Value::Null,
        Some(&keeper),
    )
    .await;
    assert_eq!(after["review"], "pending", "事件待审时宿主人物也应待审");

    // 核可人物连事件一起过
    let (status, _, approved) = call(
        &app,
        "POST",
        &format!("/api/persons/{person_id}/approve"),
        Value::Null,
        Some(&keeper),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(approved["review"], "approved");
    let (_, _, events) = call(
        &app,
        "GET",
        &format!("/api/persons/{person_id}/events"),
        Value::Null,
        Some(&keeper),
    )
    .await;
    assert_eq!(events[0]["review"], "approved");

    // 编辑再改事件：事件与人物重新待审
    let event_id = event["id"].as_i64().unwrap();
    let (status, _, updated) = call(
        &app,
        "PUT",
        &format!("/api/events/{event_id}"),
        json!({ "kind": "migration", "date": { "year": 1951 } }),
        Some(&editor),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["review"], "pending");
    let (_, _, after) = call(
        &app,
        "GET",
        &format!("/api/persons/{person_id}"),
        Value::Null,
        Some(&keeper),
    )
    .await;
    assert_eq!(after["review"], "pending");

    // 族长再次核可后，编辑删除事件：删除也是改动，人物重新待审
    let (status, _, _) = call(
        &app,
        "POST",
        &format!("/api/persons/{person_id}/approve"),
        Value::Null,
        Some(&keeper),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/events/{event_id}"),
        Value::Null,
        Some(&editor),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, _, after) = call(
        &app,
        "GET",
        &format!("/api/persons/{person_id}"),
        Value::Null,
        Some(&keeper),
    )
    .await;
    assert_eq!(after["review"], "pending", "删除事件后人物应重新待审");
}

// ── 删除与改世系 ────────────────────────────────────────

#[tokio::test]
async fn 解除世系关系并且可以重连() {
    let app = app().await;
    let (genealogy_id, _, child_id) = seed(&app).await;

    let (_, father) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        json!({ "name": "刘宗仁", "generation": 2 }),
    )
    .await;
    let father_id = father["id"].as_i64().unwrap();

    send(
        &app,
        "POST",
        &format!("/api/persons/{child_id}/parents"),
        json!({ "parent_id": father_id, "role": "father", "kind": "biological" }),
    )
    .await;

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/persons/{child_id}/parents/{father_id}?role=father"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, parents) = send(
        &app,
        "GET",
        &format!("/api/persons/{child_id}/parents"),
        Value::Null,
    )
    .await;
    assert_eq!(parents.as_array().unwrap().len(), 0);

    // 解绑之后可以重新连一个父亲（这正是"录错了要能改"的场景）
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/persons/{child_id}/parents"),
        json!({ "parent_id": father_id, "role": "father", "kind": "biological" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // 再删一次同一条关系 → 数据不成立
    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/persons/{child_id}/parents/{father_id}?role=mother"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn 删除事件() {
    let app = app().await;
    let (_, place_id, person_id) = seed(&app).await;

    let (_, event) = send(
        &app,
        "POST",
        &format!("/api/persons/{person_id}/events"),
        json!({ "kind": "migration", "date": { "year": 1937 }, "place": place_id }),
    )
    .await;
    let event_id = event["id"].as_i64().unwrap();

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/events/{event_id}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, events) = send(
        &app,
        "GET",
        &format!("/api/persons/{person_id}/events"),
        Value::Null,
    )
    .await;
    assert_eq!(events.as_array().unwrap().len(), 0);

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/events/{event_id}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn 删除成员会级联清掉世系与事件() {
    let app = app().await;
    let (genealogy_id, place_id, person_id) = seed(&app).await;

    let (_, father) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        json!({ "name": "刘宗仁" }),
    )
    .await;
    let father_id = father["id"].as_i64().unwrap();
    send(
        &app,
        "POST",
        &format!("/api/persons/{person_id}/parents"),
        json!({ "parent_id": father_id, "role": "father", "kind": "biological" }),
    )
    .await;
    send(
        &app,
        "POST",
        &format!("/api/persons/{person_id}/events"),
        json!({ "kind": "migration", "date": { "year": 1937 }, "place": place_id }),
    )
    .await;

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/persons/{person_id}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/persons/{person_id}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (_, graph) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/graph"),
        Value::Null,
    )
    .await;
    assert_eq!(graph["persons"].as_array().unwrap().len(), 1, "只剩父亲");
    assert_eq!(
        graph["links"].as_array().unwrap().len(),
        0,
        "世系边应当被级联删除"
    );
}

#[tokio::test]
async fn 过继关系能导出再导入() {
    let app = app().await;
    let gene_id = new_genealogy(&app).await;

    let source = "\
0 @I1@ INDI
1 NAME 刘父
0 @I2@ INDI
1 NAME 刘子
1 FAMC @F1@
2 PEDI adopted
0 @F1@ FAM
1 HUSB @I1@
1 CHIL @I2@
0 TRLR
";
    send_text(
        &app,
        &format!("/api/genealogies/{gene_id}/import/gedcom"),
        source,
    )
    .await;

    let (_, _, exported) =
        get_text(&app, &format!("/api/genealogies/{gene_id}/export/gedcom")).await;
    assert!(
        exported.contains("2 PEDI adopted"),
        "导出必须把过继写回去，否则往返之后就变成亲生了：{exported}"
    );

    // 导回另一部谱，仍然是过继
    let second = new_genealogy(&app).await;
    send_text(
        &app,
        &format!("/api/genealogies/{second}/import/gedcom"),
        &exported,
    )
    .await;
    let (_, graph) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{second}/graph"),
        Value::Null,
    )
    .await;
    let links = graph["links"].as_array().unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0]["kind"], "adopted", "往返之后应当还是过继");
}

#[tokio::test]
async fn 只有族长能删人() {
    let app = anon_app().await;
    let keeper = setup_keeper(&app).await;
    let (genealogy_id, editor) = seed_editor(&app, &keeper).await;

    let (_, _, person) = call(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        json!({ "name": "刘三" }),
        Some(&editor),
    )
    .await;
    let person_id = person["id"].as_i64().unwrap();

    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/persons/{person_id}"),
        Value::Null,
        Some(&editor),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/persons/{person_id}"),
        Value::Null,
        Some(&keeper),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn 自助注册需族长审核且支持批量通过拒绝() {
    let app = anon_app().await;

    // 还没初始化族长时不能自助注册，否则第一个申请人没有管理员可审核。
    let (status, _, _) = call(
        &app,
        "POST",
        "/api/auth/register",
        json!({ "username": "early", "display_name": "早来者", "password": "early-pass-1" }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let keeper = setup_keeper(&app).await;

    // 自助注册不能申请族长。
    let (status, _, _) = call(
        &app,
        "POST",
        "/api/auth/register",
        json!({
            "username": "boss",
            "display_name": "想当族长",
            "password": "boss-pass-1",
            "role": "keeper"
        }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let (status, _, _) = call(
        &app,
        "POST",
        "/api/auth/register",
        json!({
            "username": "newbie",
            "display_name": "新族人",
            "password": "newbie-pass-1",
            "contact": "微信 newbie",
            "role": "editor"
        }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _, _) = call(
        &app,
        "POST",
        "/api/auth/register",
        json!({
            "username": "reader",
            "display_name": "旁观的族人",
            "password": "reader-pass-1",
            "role": "viewer"
        }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // 用户名唯一约束也覆盖待审核/被拒账号。
    let (status, _, _) = call(
        &app,
        "POST",
        "/api/auth/register",
        json!({ "username": "newbie", "display_name": "重名", "password": "another-pass-1" }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // 待审核账号口令正确也不能登录；错误提示明确，不泄露账号名是否存在之外的更多信息。
    let (status, _, body) = call(
        &app,
        "POST",
        "/api/auth/login",
        json!({ "username": "newbie", "password": "newbie-pass-1" }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "pending");

    // 待审核数量只给族长；游客 /me 恒为 0。
    let (_, _, guest_me) = call(&app, "GET", "/api/auth/me", Value::Null, None).await;
    assert_eq!(guest_me["pending_registrations"], 0);
    let (_, _, me) = call(&app, "GET", "/api/auth/me", Value::Null, Some(&keeper)).await;
    assert_eq!(me["pending_registrations"], 2);
    let (status, _, regs) = call(
        &app,
        "GET",
        "/api/auth/registrations",
        Value::Null,
        Some(&keeper),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let regs = regs.as_array().expect("待审核列表应当是数组");
    assert_eq!(regs.len(), 2);
    let newbie = regs
        .iter()
        .find(|user| user["username"] == "newbie")
        .expect("应当有待审核的新族人");
    assert_eq!(newbie["contact"], "微信 newbie");
    assert_eq!(newbie["role"], "editor");
    assert_eq!(newbie["status"], "pending");
    let ids: Vec<i64> = regs
        .iter()
        .map(|user| user["id"].as_i64().unwrap())
        .collect();

    let (status, _, result) = call(
        &app,
        "POST",
        "/api/auth/registrations/approve",
        json!({ "ids": ids }),
        Some(&keeper),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["approved"], 2);
    let (_, _, regs) = call(
        &app,
        "GET",
        "/api/auth/registrations",
        Value::Null,
        Some(&keeper),
    )
    .await;
    assert_eq!(regs.as_array().unwrap().len(), 0);

    let newbie_cookie = login(&app, "newbie", "newbie-pass-1")
        .await
        .expect("通过审核后应当能登录");
    let (_, _, me) = call(
        &app,
        "GET",
        "/api/auth/me",
        Value::Null,
        Some(&newbie_cookie),
    )
    .await;
    assert_eq!(me["user"]["status"], "active");
    assert_eq!(me["user"]["contact"], "微信 newbie");

    // 批量拒绝：被拒账号登录时给明确结果，且不再出现在现有成员列表中。
    let (_, _, _) = call(
        &app,
        "POST",
        "/api/auth/register",
        json!({ "username": "rejected", "display_name": "未通过的人", "password": "rejected-pass-1" }),
        None,
    )
    .await;
    let (_, _, regs) = call(
        &app,
        "GET",
        "/api/auth/registrations",
        Value::Null,
        Some(&keeper),
    )
    .await;
    let rejected_id = regs[0]["id"].as_i64().unwrap();
    let (status, _, result) = call(
        &app,
        "POST",
        "/api/auth/registrations/reject",
        json!({ "ids": [rejected_id] }),
        Some(&keeper),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["rejected"], 1);
    let (status, _, body) = call(
        &app,
        "POST",
        "/api/auth/login",
        json!({ "username": "rejected", "password": "rejected-pass-1" }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "rejected");
    let (_, _, users) = call(&app, "GET", "/api/auth/users", Value::Null, Some(&keeper)).await;
    assert!(
        users
            .as_array()
            .unwrap()
            .iter()
            .all(|user| user["username"] != "rejected")
    );
    // 正常创建成员时也能留联系方式。
    let (status, _, created) = call(
        &app,
        "POST",
        "/api/auth/users",
        json!({
            "username": "helper",
            "display_name": "帮忙录入",
            "password": "helper-pass-1",
            "role": "editor",
            "contact": "电话 13800000000"
        }),
        Some(&keeper),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(created["contact"], "电话 13800000000");
    assert_eq!(created["status"], "active");
}

#[tokio::test]
async fn 反馈建议箱游客可提且限流管理员可回复批量处理() {
    let app = anon_app().await;
    let keeper = setup_keeper(&app).await;

    let mut ids = Vec::new();
    for index in 0..5 {
        let (status, _, feedback) = call(
            &app,
            "POST",
            "/api/feedback",
            json!({
                "content": format!("建议 {index}：希望地图能看全家"),
                "contact": "微信 tester",
                "page": "/?g=1&view=map"
            }),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{feedback}");
        assert_eq!(feedback["status"], "open");
        assert!(feedback["reply"].is_null());
        ids.push(feedback["id"].as_i64().unwrap());
    }

    // 同一客户端每小时第 6 条会被限流，而不是无限灌库。
    let (status, _, body) = call(
        &app,
        "POST",
        "/api/feedback",
        json!({ "content": "第六条" }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["code"], "rate_limited");
    assert!(body["message"].as_str().unwrap().contains("太频繁"));

    // 游客不能查看/处理反馈；族长才能。
    let (status, _, _) = call(&app, "GET", "/api/feedback", Value::Null, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, list) = call(&app, "GET", "/api/feedback", Value::Null, Some(&keeper)).await;
    assert_eq!(status, StatusCode::OK);
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 5);
    assert_eq!(list[0]["id"], ids[4], "新反馈排在前面");
    assert_eq!(list[0]["contact"], "微信 tester");
    assert_eq!(list[0]["page"], "/?g=1&view=map");

    // 单条处理：写完成情况回复；省略 reply 保留原回复；空串清空回复。
    let (status, _, updated) = call(
        &app,
        "PUT",
        &format!("/api/feedback/{}", ids[0]),
        json!({ "status": "in_progress", "reply": "已记录，下个版本考虑" }),
        Some(&keeper),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["status"], "in_progress");
    assert_eq!(updated["reply"], "已记录，下个版本考虑");

    let (_, _, kept) = call(
        &app,
        "PUT",
        &format!("/api/feedback/{}", ids[0]),
        json!({ "status": "done" }),
        Some(&keeper),
    )
    .await;
    assert_eq!(kept["reply"], "已记录，下个版本考虑");

    let (_, _, cleared) = call(
        &app,
        "PUT",
        &format!("/api/feedback/{}", ids[0]),
        json!({ "status": "done", "reply": "" }),
        Some(&keeper),
    )
    .await;
    assert!(cleared["reply"].is_null());

    // 批量处理：可统一写回复，也可只改状态、保留各自回复。
    let (status, _, result) = call(
        &app,
        "POST",
        "/api/feedback/batch",
        json!({ "ids": [ids[1], ids[2]], "status": "done", "reply": "已采纳" }),
        Some(&keeper),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["updated"], 2);
    let (_, _, list) = call(&app, "GET", "/api/feedback", Value::Null, Some(&keeper)).await;
    for id in [ids[1], ids[2]] {
        let item = list
            .as_array()
            .unwrap()
            .iter()
            .find(|feedback| feedback["id"] == id)
            .unwrap();
        assert_eq!(item["status"], "done");
        assert_eq!(item["reply"], "已采纳");
    }

    let (status, _, result) = call(
        &app,
        "POST",
        "/api/feedback/batch",
        json!({ "ids": [ids[3]], "status": "declined" }),
        Some(&keeper),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["updated"], 1);

    // 空白内容不接受。
    let (status, _, _) = call(
        &app,
        "POST",
        "/api/feedback",
        json!({ "content": "   " }),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn 并发反馈不能绕过每小时上限() {
    let app = anon_app().await;
    async fn one(app: Router, text: String) -> StatusCode {
        let request = Request::builder()
            .method("POST")
            .uri("/api/feedback")
            .header("content-type", "application/json")
            .header("x-forwarded-for", "203.0.113.77")
            .body(Body::from(json!({ "content": text }).to_string()))
            .expect("请求构造");
        app.oneshot(request).await.expect("路由不会失败").status()
    }
    let mut tasks = Vec::new();
    for index in 0..10 {
        let app = app.clone();
        tasks.push(tokio::spawn(async move {
            one(app, format!("并发反馈 {index}")).await
        }));
    }
    let mut created = 0;
    let mut limited = 0;
    for task in tasks {
        match task.await.expect("任务不应 panic") {
            StatusCode::CREATED => created += 1,
            StatusCode::TOO_MANY_REQUESTS => limited += 1,
            other => panic!("并发反馈出现意外状态：{other}"),
        }
    }
    assert_eq!(created, 5, "并发突发也只能写进 5 条");
    assert_eq!(limited, 5, "其余请求应当 429");
}

#[tokio::test]
async fn 故事地图合并生卒葬并支持多人筛选() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;

    let (_, place_one) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/places"),
        json!({
            "historical_name": "吉安县",
            "modern_name": "江西省吉安市吉安县敦厚镇",
            "province_code": "360000", "province_name": "江西省",
            "city_code": "360800", "city_name": "吉安市",
            "county_code": "360821", "county_name": "吉安县",
            "detail": "敦厚镇",
            "lat": 27.04, "lng": 114.905, "precision": "site"
        }),
    )
    .await;
    let place_one = place_one["id"].as_i64().unwrap();
    let (_, place_two) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/places"),
        json!({ "historical_name": "南昌", "lat": 28.68, "lng": 115.86, "precision": "prefecture" }),
    )
    .await;
    let place_two = place_two["id"].as_i64().unwrap();

    let (_, first) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        json!({
            "name": "刘甲", "sex": "male", "generation": 1,
            "birth": { "year": 1901 }, "birth_place": place_one,
            "death": { "year": 1980 }, "death_place": place_two,
            "burial_place": place_one
        }),
    )
    .await;
    let first = first["id"].as_i64().unwrap();
    for payload in [
        json!({ "kind": "honor", "date": { "year": 1911 }, "title": "中秀才" }),
        json!({ "kind": "migration", "date": { "year": 1937 }, "place": place_one, "title": "迁居吉安" }),
    ] {
        let (status, _) = send(
            &app,
            "POST",
            &format!("/api/persons/{first}/events"),
            payload,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
    }

    let (_, second) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/persons"),
        json!({
            "name": "刘乙", "sex": "female", "generation": 1,
            "birth": { "year": 1905 }, "birth_place": place_two
        }),
    )
    .await;
    let second = second["id"].as_i64().unwrap();
    // 已有 birth 事件时，档案里的出生字段不再重复生成一条。
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/persons/{second}/events"),
        json!({ "kind": "birth", "date": { "year": 1905 }, "place": place_one }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, all) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/story.geojson?persons=all"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{all}");
    assert_eq!(all["properties"]["moments_total"], 6);
    assert_eq!(all["properties"]["moments_located"], 5);
    assert_eq!(all["properties"]["persons"].as_array().unwrap().len(), 2);
    let features = all["features"].as_array().unwrap();
    let kinds: Vec<&str> = features
        .iter()
        .map(|feature| feature["properties"]["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        vec!["birth", "birth", "migration", "death", "burial"]
    );
    for (index, feature) in features.iter().enumerate() {
        assert_eq!(feature["properties"]["order"], index);
    }
    // 档案字段出生：带县码、现代地名，且来源标为 profile。
    assert_eq!(features[0]["properties"]["person_name"], "刘甲");
    assert_eq!(features[0]["properties"]["source"], "profile");
    assert_eq!(features[0]["properties"]["county_code"], "360821");
    assert_eq!(
        features[0]["properties"]["modern_place"],
        "江西省吉安市吉安县敦厚镇"
    );
    assert_eq!(features[0]["properties"]["precision"], "site");
    // 刘乙的出生来自事件，县码来自事件地点（与档案出生地不同）。
    assert_eq!(features[1]["properties"]["person_name"], "刘乙");
    assert_eq!(features[1]["properties"]["source"], "event");
    assert_eq!(features[1]["properties"]["county_code"], "360821");
    // 安葬没有日期，排在最后，但仍在地图上。
    assert_eq!(features[4]["properties"]["kind"], "burial");
    assert!(features[4]["properties"]["date"].is_null());
    assert_eq!(features[4]["properties"]["source"], "profile");

    // 只看一个人：无坐标的“中秀才”计入 moments_total 但不进 features。
    let (status, only) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/story.geojson?persons={first}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(only["properties"]["moments_total"], 5);
    assert_eq!(only["properties"]["moments_located"], 4);
    assert_eq!(only["properties"]["persons"].as_array().unwrap().len(), 1);
    assert!(
        only["features"]
            .as_array()
            .unwrap()
            .iter()
            .all(|feature| feature["properties"]["person_id"] == first)
    );

    // 事件明细也按时间排序：无地点、有日期的荣誉事件照样在。
    let (_, events) = send(
        &app,
        "GET",
        &format!("/api/persons/{first}/events"),
        Value::Null,
    )
    .await;
    let event_kinds: Vec<&str> = events
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["kind"].as_str().unwrap())
        .collect();
    assert_eq!(event_kinds, vec!["honor", "migration"]);

    // 跨谱成员与不存在的成员要给出不同错误，非法 persons 参数是 400。
    let other_genealogy = new_genealogy(&app).await;
    let other_person = new_person(&app, other_genealogy, "别谱的人", "male").await;
    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/story.geojson?persons={other_person}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/story.geojson?persons=999999"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/story.geojson?persons=abc"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn 结构化地点自动补展示名并保留行政区与详细地址() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;
    let payload = json!({
        "province_code": "640000", "province_name": "宁夏回族自治区",
        "city_code": "640100", "city_name": "银川市",
        "county_code": "640104", "county_name": "兴庆区",
        "detail": "某村",
        "lat": 38.48, "lng": 106.28, "precision": "site"
    });
    let (status, place) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/places/resolve"),
        payload.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{place}");
    assert_eq!(place["historical_name"], "宁夏回族自治区银川市兴庆区某村");
    assert_eq!(place["modern_name"], "宁夏回族自治区银川市兴庆区某村");
    assert_eq!(place["province_code"], "640000");
    assert_eq!(place["city_code"], "640100");
    assert_eq!(place["county_code"], "640104");
    assert_eq!(place["detail"], "某村");
    let place_id = place["id"].as_i64().unwrap();

    // 同一地点再解析复用，不重复建。
    let (_, again) = send(
        &app,
        "POST",
        &format!("/api/genealogies/{genealogy_id}/places/resolve"),
        payload,
    )
    .await;
    assert_eq!(again["id"], place_id);

    // 更新可改历史别名、详细地址和坐标，同时保留标准行政区。
    let (status, updated) = send(
        &app,
        "PUT",
        &format!("/api/places/{place_id}"),
        json!({
            "historical_name": "旧称某庄",
            "modern_name": "宁夏回族自治区银川市兴庆区新街",
            "province_code": "640000", "province_name": "宁夏回族自治区",
            "city_code": "640100", "city_name": "银川市",
            "county_code": "640104", "county_name": "兴庆区",
            "detail": "新街",
            "lat": 38.481, "lng": 106.281, "precision": "site",
            "note": "老人口述"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["historical_name"], "旧称某庄");
    assert_eq!(updated["detail"], "新街");
    assert_eq!(updated["county_code"], "640104");
    assert_eq!(updated["lat"], 38.481);
    assert_eq!(updated["note"], "老人口述");
}

#[tokio::test]
async fn csv与txt可导出且csv能再导入() {
    let app = app().await;
    let first = new_genealogy(&app).await;
    send_text(
        &app,
        &format!("/api/genealogies/{first}/import/gedcom"),
        GEDCOM,
    )
    .await;

    let (status, content_type, csv) =
        get_text(&app, &format!("/api/genealogies/{first}/export/csv")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.starts_with("text/csv"), "{content_type}");
    // Excel 直接双击打开中文 CSV 时需要 BOM，否则常见乱码。
    assert!(csv.starts_with('\u{feff}'), "CSV 应当带 UTF-8 BOM");
    assert!(
        csv.trim_start_matches('\u{feff}')
            .starts_with("编号,姓名,性别,世次,字辈,排行,字,号,出生年,出生月,出生日,出生纪年,出生地,去世年,去世月,去世日,去世纪年,去世地,安葬地,简介,父亲,母亲,配偶"),
        "CSV 表头不符合约定：{}",
        csv.lines().next().unwrap_or_default()
    );
    assert!(csv.contains("刘德明"));
    assert!(csv.contains("1930") || csv.contains("1911"));
    assert!(csv.contains("江西吉安府庐陵县"));
    assert!(csv.contains("刘宗仁"), "应当输出父母关系");

    let (status, content_type, txt) =
        get_text(&app, &format!("/api/genealogies/{first}/export/txt")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.starts_with("text/plain"), "{content_type}");
    assert!(txt.contains("彭城刘氏六修族谱"), "TXT 应当有谱名");
    assert!(txt.contains("刘德明"));
    assert!(txt.contains("刘宗仁"));
    assert!(txt.contains("江西吉安府庐陵县"));
    assert!(txt.contains("抗战起"), "TXT 应包含事件描述");

    // TXT 仅供阅读，不能导入；未知格式是 400 而不是 500。
    let (status, body) =
        send_text(&app, &format!("/api/genealogies/{first}/import/txt"), &txt).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["message"].as_str().unwrap().contains("TXT"));
    let (status, _, _) = get_text(&app, &format!("/api/genealogies/{first}/export/json")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = send_text(&app, &format!("/api/genealogies/{first}/import/json"), "{}").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 试运行 CSV：报告人数与关系，但不落库。
    let second = new_genealogy(&app).await;
    let (status, dry) = send_text(
        &app,
        &format!("/api/genealogies/{second}/import/csv?dry_run=true"),
        &csv,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{dry}");
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["persons"], 3);
    assert_eq!(dry["links"], 2);
    assert_eq!(dry["places"], 1);
    let (_, persons) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{second}/persons"),
        Value::Null,
    )
    .await;
    assert_eq!(persons.as_array().unwrap().len(), 0);

    let (status, imported) =
        send_text(&app, &format!("/api/genealogies/{second}/import/csv"), &csv).await;
    assert_eq!(status, StatusCode::OK, "{imported}");
    assert_eq!(imported["dry_run"], false);
    assert_eq!(imported["persons"], 3);
    assert_eq!(imported["links"], 2);
    let (_, graph) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{second}/graph"),
        Value::Null,
    )
    .await;
    assert_eq!(graph["persons"].as_array().unwrap().len(), 3);
    assert_eq!(graph["links"].as_array().unwrap().len(), 2);
    let deming = graph["persons"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["name"] == "刘德明")
        .unwrap();
    assert_eq!(deming["birth"]["year"], 1911);
    assert!(deming["birth_place"].is_i64(), "出生地应当随 CSV 导入");
}

#[tokio::test]
async fn csv导入按编号消歧并告警无法解析的关系() {
    let app = app().await;
    let genealogy_id = new_genealogy(&app).await;
    let row = |fields: [&str; 23]| fields.join(",");
    let csv = [
        "编号,姓名,性别,世次,字辈,排行,字,号,出生年,出生月,出生日,出生纪年,出生地,去世年,去世月,去世日,去世纪年,去世地,安葬地,简介,父亲,母亲,配偶".to_owned(),
        row(["1", "刘三", "男", "1", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", ""]),
        row(["2", "刘三", "男", "2", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "刘三(1)", "", ""]),
        row(["3", "刘四", "男", "2", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "刘三", "", ""]),
        row(["4", "王五", "女", "2", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "刘三(1)"]),
    ]
    .join("\n");

    let (status, summary) = send_text(
        &app,
        &format!("/api/genealogies/{genealogy_id}/import/csv"),
        &csv,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["persons"], 4);
    // 刘三(1) 精确指向第一个人；光写“刘三”有两个人，歧义关系跳过并告警。
    assert_eq!(summary["links"], 1);
    assert_eq!(summary["partnerships"], 1);
    let warnings = summary["warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("刘三")),
        "重名歧义应当有警告：{warnings:?}"
    );

    let (_, graph) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{genealogy_id}/graph"),
        Value::Null,
    )
    .await;
    let persons = graph["persons"].as_array().unwrap();
    let first_liu = persons
        .iter()
        .find(|person| person["id"].as_i64().is_some() && person["name"] == "刘三")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let links = graph["links"].as_array().unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0]["parent"], first_liu);
    assert_eq!(links[0]["role"], "father");
    let partnerships = graph["partnerships"].as_array().unwrap();
    assert_eq!(partnerships.len(), 1);
    assert_eq!(partnerships[0]["kind"], "married");
}

#[tokio::test]
async fn csv导出防护公式注入并以编号区分括号姓名() {
    let app = app().await;
    let first = new_genealogy(&app).await;
    let formula_person = new_person(&app, first, "=1+1", "male").await;
    let bracket_person = new_person(&app, first, "张三(1)", "male").await;
    let child = new_person(&app, first, "孩子", "male").await;
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/persons/{child}/parents"),
        json!({ "parent_id": bracket_person, "role": "father" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, _, csv) = get_text(&app, &format!("/api/genealogies/{first}/export/csv")).await;
    assert_eq!(status, StatusCode::OK);
    // Excel 会执行以 = 开头的单元格，所以导出时要前置单引号。
    assert!(csv.contains("'=1+1"), "公式开头姓名应当被转义：{csv}");
    // 唯一但形如「姓名(数字)」的姓名也要写成 姓名(编号)，否则导入端会误当成编号。
    assert!(
        csv.contains(&format!("张三(1)({bracket_person})")),
        "括号数字姓名应当强制带编号：{csv}"
    );
    // 再导入另一部谱：公式前缀被还原，父子关系指向括号姓名本人而不是编号 1 的别人。
    let second = new_genealogy(&app).await;
    let (status, summary) =
        send_text(&app, &format!("/api/genealogies/{second}/import/csv"), &csv).await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["persons"], 3);
    assert_eq!(summary["links"], 1);
    let (_, graph) = send(
        &app,
        "GET",
        &format!("/api/genealogies/{second}/graph"),
        Value::Null,
    )
    .await;
    let persons = graph["persons"].as_array().unwrap();
    assert!(
        persons.iter().any(|person| person["name"] == "=1+1"),
        "导入应还原公式防护前缀：{persons:?}"
    );
    let bracket = persons
        .iter()
        .find(|person| person["name"] == "张三(1)")
        .expect("括号姓名应原样保留");
    let links = graph["links"].as_array().unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0]["parent"], bracket["id"], "父亲应当是张三(1)本人");
    let _ = formula_person;
}
