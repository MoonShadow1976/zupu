//! 服务装配。
//!
//! 这里是唯一把具体实现（SQLite、Axum）和用例层拼在一起的地方：
//! 其余模块都只认识 trait，只有 `main` 知道谁是谁的实现。

use std::net::SocketAddr;
use std::sync::Arc;

use tracing_subscriber::EnvFilter;
use zupu_application::{AuthService, ZupuService};
use zupu_server::config::Config;
use zupu_server::http::{AppState, router};
use zupu_server::persistence::SqliteStore;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 默认 info 且不打开 sqlx 的语句级日志：族谱是读多写少的应用，
    // 每条 SQL 一行日志只会把真正需要看的事件淹掉。
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config = Config::from_env()?;
    let store = Arc::new(SqliteStore::connect(&config.database).await?);
    // 建表放在装配阶段而不是首次请求里：宁可启动失败，
    // 也不要让第一个录谱的人撞上 500。
    store.migrate().await?;

    // 同一个存储实现两个端口：族谱数据与身份数据，各走各的 trait。
    let service = Arc::new(ZupuService::new(store.clone()));
    let auth = Arc::new(AuthService::new(store.clone()));

    let listener = tokio::net::TcpListener::bind(config.addr).await?;
    tracing::info!(addr = %config.addr, database = %config.database, "zupu 已就绪");

    // 带上 TCP 连接地址：反馈限流在拿不到反向代理头时用它区分客户端。
    axum::serve(
        listener,
        router(AppState { service, auth }).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}
