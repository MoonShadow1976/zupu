use std::net::SocketAddr;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("{key} 不是合法的监听地址：{value}")]
    InvalidAddr { key: &'static str, value: String },
}

/// 运行配置。只从环境变量读取，不引入配置文件：
/// 目前的配置项少到用命令行就够了，多一层解析就多一处需要维护的地方。
pub struct Config {
    pub addr: SocketAddr,
    pub database: String,
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        // 默认只监听回环地址。族谱里有大量生卒、住址等个人信息，
        // 在还没有鉴权之前，默认对外监听等于把家谱挂在公网上。
        let raw_addr = std::env::var("ZUPU_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".to_owned());
        let addr = raw_addr.parse().map_err(|_| ConfigError::InvalidAddr {
            key: "ZUPU_ADDR",
            value: raw_addr.clone(),
        })?;

        let database = std::env::var("ZUPU_DB").unwrap_or_else(|_| "zupu.db".to_owned());

        Ok(Self { addr, database })
    }
}
