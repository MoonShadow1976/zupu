//! 会话令牌。

use super::AuthError;

/// 会话有效期。30 天：族谱不是网银，族人一年来看两三次很正常，
/// 三天一小登只会逼出把口令写在纸上。
pub const SESSION_TTL_SECONDS: i64 = 30 * 24 * 60 * 60;

/// 32 字节随机数转十六进制。
///
/// 不引入 base64：令牌只放在 cookie 和数据库里，长度不是问题，
/// 而十六进制不区分大小写、不需要转义，省掉一类角落 bug。
pub fn new_token() -> Result<String, AuthError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| AuthError::Internal(error.to_string()))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 令牌是_64_位十六进制且不重复() {
        let a = new_token().unwrap();
        let b = new_token().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
}
