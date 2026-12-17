use serde::{Deserialize, Serialize};

use crate::error::DomainError;
use crate::id::{EventId, GenealogyId, PersonId, PlaceId};
use crate::person::ensure_char_limit;
use crate::time::PartialDate;

/// 事件类型。
///
/// 只保留族谱里真正会写进谱的几类。刻意不做成可自由配置的表：
/// 类型一旦可配置，故事地图的图例、筛选和统计就都没法写死了。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Birth,
    Death,
    Marriage,
    /// 迁徙 / 迁居。这是故事地图最想表达的一类事件。
    Migration,
    Appointment,
    /// 科举、功名。
    Honor,
    Burial,
    #[default]
    Other,
}

impl EventKind {
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Birth => 0,
            Self::Death => 1,
            Self::Marriage => 2,
            Self::Migration => 3,
            Self::Appointment => 4,
            Self::Honor => 5,
            Self::Burial => 6,
            Self::Other => 7,
        }
    }

    pub const fn from_i64(raw: i64) -> Self {
        match raw {
            0 => Self::Birth,
            1 => Self::Death,
            2 => Self::Marriage,
            3 => Self::Migration,
            4 => Self::Appointment,
            5 => Self::Honor,
            6 => Self::Burial,
            _ => Self::Other,
        }
    }

    /// 中文标签放在领域层：这是族谱的固有词汇，不是界面翻译。
    pub const fn label(self) -> &'static str {
        match self {
            Self::Birth => "出生",
            Self::Death => "去世",
            Self::Marriage => "婚嫁",
            Self::Migration => "迁徙",
            Self::Appointment => "任职",
            Self::Honor => "功名",
            Self::Burial => "葬",
            Self::Other => "其他",
        }
    }
}

/// 事件的可编辑部分。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EventProfile {
    #[serde(default)]
    pub kind: EventKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<PartialDate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<PlaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 同一时间粒度内的叙事顺序。
    ///
    /// 有了它，同一年发生的“中举”和“赴任”才能稳定地按史料顺序播放，
    /// 而不是由数据库的返回顺序决定——后者在分页或索引变化后会悄悄改变故事。
    #[serde(default)]
    pub story_order: i32,
}

impl EventProfile {
    pub fn validate(&self) -> Result<(), DomainError> {
        if let Some(date) = &self.date {
            date.validate()?;
        }
        ensure_char_limit(self.title.as_deref(), "title", 128)?;
        ensure_char_limit(self.description.as_deref(), "description", 4096)?;
        Ok(())
    }
}

/// 已入库的事件。
///
/// 事件此刻只挂在个人名下。要支持“家族事件”，应该是给 subject 增加一个枚举分支，
/// 而不是在 person 上再加一个冗余字段。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub id: EventId,
    pub genealogy_id: GenealogyId,
    pub person_id: PersonId,
    /// 审核状态。与成员同一套规则：族人录的先标未审核。
    pub review: crate::review::ReviewState,
    #[serde(flatten)]
    pub profile: EventProfile,
}
