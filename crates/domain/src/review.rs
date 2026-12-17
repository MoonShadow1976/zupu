//! 审核状态。
//!
//! 族人录进来的东西**立刻可见**，只是标成"未审核"。
//! 不做"审完才可见"：录入的人第二天看不到自己填的名字，只会以为没存上，然后再填一遍。
//! 可见性和可信度是两件事，这里分开处理——看得见，但知道它还没被族长核可。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewState {
    /// 族长已核可，或由族长本人录入。
    Approved,
    /// 族人录入、待族长核可。
    Pending,
}

impl ReviewState {
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Approved => 0,
            Self::Pending => 1,
        }
    }

    pub const fn from_i64(raw: i64) -> Self {
        if raw == 1 {
            Self::Pending
        } else {
            Self::Approved
        }
    }

    /// 由"操作者是否族长"推出状态。
    ///
    /// 族长自己录的东西不需要自己审——那只会制造一批永远等不到审核的记录。
    pub const fn for_actor(auto_approve: bool) -> Self {
        if auto_approve {
            Self::Approved
        } else {
            Self::Pending
        }
    }

    pub const fn is_pending(self) -> bool {
        matches!(self, Self::Pending)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Approved => "已核可",
            Self::Pending => "未审核",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 族长录入直接核可() {
        assert_eq!(ReviewState::for_actor(true), ReviewState::Approved);
        assert_eq!(ReviewState::for_actor(false), ReviewState::Pending);
    }

    #[test]
    fn 数据库往返() {
        for state in [ReviewState::Approved, ReviewState::Pending] {
            assert_eq!(ReviewState::from_i64(state.as_i64()), state);
        }
    }
}
