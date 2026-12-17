//! 口令散列。
//!
//! 用 Argon2id 而不是"自己写个 SHA256 加盐"：口令散列是那种写错了也照样能登录、
//! 只有库被拖走那天才知道出事的东西，所以交给经过审计的实现。
//!
//! 盐值用 `getrandom` 直接取 16 字节再 b64 编码，而不是走 argon2 自带的内存随机——
//! 这样依赖面更小，且盐的来源和会话令牌是同一个（系统的 CSPRNG）。

use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};

use super::AuthError;

/// 生成 PHC 字符串（`$argon2id$v=19$m=...`），自带算法参数与盐，升级参数时旧口令仍可校验。
pub fn hash_password(password: &str) -> Result<String, AuthError> {
    let mut salt_bytes = [0u8; 16];
    getrandom::fill(&mut salt_bytes).map_err(|error| AuthError::Internal(error.to_string()))?;
    let salt = SaltString::encode_b64(&salt_bytes)
        .map_err(|error| AuthError::Internal(error.to_string()))?;

    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|error| AuthError::Internal(error.to_string()))
}

pub fn verify_password(phc: &str, password: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(phc) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 同一个口令两次散列结果不同() {
        // 盐是随机的，两次散列必然不同——相同就说明盐没生效。
        let a = hash_password("correct horse").unwrap();
        let b = hash_password("correct horse").unwrap();
        assert_ne!(a, b);
        assert!(a.starts_with("$argon2"));
    }

    #[test]
    fn 校验通过与被拒() {
        let phc = hash_password("族谱口令-2026").unwrap();
        assert!(verify_password(&phc, "族谱口令-2026"));
        assert!(!verify_password(&phc, "族谱口令-2027"));
    }

    #[test]
    fn 损坏的散列不会恐慌() {
        assert!(!verify_password("not-a-phc-string", "whatever"));
    }
}
