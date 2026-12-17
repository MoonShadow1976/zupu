use serde::{Deserialize, Serialize};

use crate::id::FeedbackId;

/// 反馈处理状态。
///
/// 用「待处理 / 处理中 / 已完成 / 不处理」四态而不是一个布尔值：
/// 用户提的建议可能要看很久、可能部分采纳，管理员需要让提交者知道进展。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackStatus {
    #[default]
    Open,
    InProgress,
    Done,
    Declined,
}

impl FeedbackStatus {
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Open => 0,
            Self::InProgress => 1,
            Self::Done => 2,
            Self::Declined => 3,
        }
    }

    pub const fn from_i64(raw: i64) -> Self {
        match raw {
            0 => Self::Open,
            1 => Self::InProgress,
            2 => Self::Done,
            _ => Self::Declined,
        }
    }
}

/// 游客/成员提交的一条反馈。`client_key`（限流用）不进入领域模型，也不对外返回。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Feedback {
    pub id: FeedbackId,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    pub status: FeedbackStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}
