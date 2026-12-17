//! 身份与角色。
//!
//! 放在领域层而不是"Web 层的一个中间件"，是因为角色不只是一个 HTTP 状态码：
//! “谁能改族谱”是这门业务自己的规矩，和用什么协议访问无关。
//! 口令散列、会话存储这些属于实现细节，不在这里。

use serde::{Deserialize, Serialize};

use crate::error::DomainError;
use crate::id::UserId;

/// 角色。
///
/// 只分三级，因为族谱协作的现实就是三类人：
/// 主持修谱的（改数据、管人）、参与补录的（改数据）、其他族人（只看）。
/// 再细的权限（按分支授权）等真有人抱怨了再说。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// 族长 / 管理员：既能改谱，也能管账号。
    Keeper,
    /// 编辑：能录人、录事、改资料。
    Editor,
    /// 只读：能看不能改。
    Viewer,
}

impl Role {
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Keeper => 0,
            Self::Editor => 1,
            Self::Viewer => 2,
        }
    }

    pub const fn from_i64(raw: i64) -> Self {
        match raw {
            0 => Self::Keeper,
            1 => Self::Editor,
            _ => Self::Viewer,
        }
    }

    /// 能否修改族谱内容。
    pub const fn can_edit(self) -> bool {
        matches!(self, Self::Keeper | Self::Editor)
    }

    /// 能否管理系统里的其它账号。
    pub const fn can_manage_users(self) -> bool {
        matches!(self, Self::Keeper)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Keeper => "族长",
            Self::Editor => "编辑",
            Self::Viewer => "只读",
        }
    }
}

/// 账号状态。
///
/// 自助注册的账号先进 `Pending`，族长批量审核后变 `Active`；`Rejected` 保留记录，
/// 既让申请人知道结果，也避免同一用户名被反复注册骚扰。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserStatus {
    Pending,
    #[default]
    Active,
    Rejected,
}

impl UserStatus {
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Pending => 0,
            Self::Active => 1,
            Self::Rejected => 2,
        }
    }

    pub const fn from_i64(raw: i64) -> Self {
        match raw {
            0 => Self::Pending,
            1 => Self::Active,
            _ => Self::Rejected,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserProfile {
    /// 登录名。用户名是"在对数表里找谁"的键，所以只允许 ASCII，避免同形字冒充。
    pub username: String,
    /// 显示名，可以用中文真名。
    pub display_name: String,
    pub role: Role,
    /// 只负责某一房时填这里：该账号只能改动本房的人。空 = 全谱可改。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<crate::id::BranchId>,
}

impl UserProfile {
    pub const MIN_USERNAME_CHARS: usize = 2;
    pub const MAX_USERNAME_CHARS: usize = 32;
    pub const MAX_DISPLAY_NAME_CHARS: usize = 32;

    pub fn validate(&self) -> Result<(), DomainError> {
        let username = self.username.trim();
        if !(Self::MIN_USERNAME_CHARS..=Self::MAX_USERNAME_CHARS)
            .contains(&username.chars().count())
        {
            return Err(DomainError::InvalidUsername);
        }
        // 只允许 ASCII 字母数字与 _-.: 同形字（如 Cyrillic а）冒充管理员是真实存在的攻击面。
        if !username
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        {
            return Err(DomainError::InvalidUsername);
        }

        let display = self.display_name.trim();
        if display.is_empty() || display.chars().count() > Self::MAX_DISPLAY_NAME_CHARS {
            return Err(DomainError::Blank {
                field: "display_name",
            });
        }

        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub id: UserId,
    #[serde(flatten)]
    pub profile: UserProfile,
    /// 联系方式：可选，仅用于管理员联系申请人/反馈人。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact: Option<String>,
    pub status: UserStatus,
    pub created_at: i64,
}

pub const MIN_PASSWORD_CHARS: usize = 8;
pub const MAX_PASSWORD_CHARS: usize = 128;

/// 口令强度。
///
/// 只卡长度，不强制大小写数字符号的组合规则：那类规则在现实中只会逼出
/// `Password1!` 这种更好猜的口令，真正管用的是长度和唯一性。
pub fn validate_password(password: &str) -> Result<(), DomainError> {
    let length = password.chars().count();
    if length < MIN_PASSWORD_CHARS {
        return Err(DomainError::WeakPassword);
    }
    if length > MAX_PASSWORD_CHARS {
        return Err(DomainError::PasswordTooLong);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(username: &str, display: &str) -> UserProfile {
        UserProfile {
            username: username.into(),
            display_name: display.into(),
            role: Role::Editor,
            branch: None,
        }
    }

    #[test]
    fn 用户名只接受_ascii() {
        assert!(profile("liu_deming", "刘德明").validate().is_ok());
        assert_eq!(
            profile("刘德明", "刘德明").validate(),
            Err(DomainError::InvalidUsername)
        );
        // 西里尔字母 а 与拉丁 a 同形，必须拦掉
        assert_eq!(
            profile("аdmin", "管理员").validate(),
            Err(DomainError::InvalidUsername)
        );
    }

    #[test]
    fn 用户名长度受限() {
        assert_eq!(
            profile("a", "甲").validate(),
            Err(DomainError::InvalidUsername)
        );
        assert!(profile(&"a".repeat(32), "甲").validate().is_ok());
        assert_eq!(
            profile(&"a".repeat(33), "甲").validate(),
            Err(DomainError::InvalidUsername)
        );
    }

    #[test]
    fn 口令至少八位() {
        assert_eq!(validate_password("1234567"), Err(DomainError::WeakPassword));
        assert!(validate_password("12345678").is_ok());
    }
}
