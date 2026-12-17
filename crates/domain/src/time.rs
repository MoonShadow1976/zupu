use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::error::DomainError;

/// 族谱纪年。
///
/// 这里不引入 chrono：族谱里的日期绝大多数只精确到“年”，大量还带“约”“待考”，
/// 或者原文是“清光绪二十年甲午”这种需要人工换算的年号——日历库能表达的“精确时刻”
/// 反而是数据里最罕见的一种。所以采用“归一化公历年 + 原始文本”的结构：
/// 排序只需要一个整数键，而原文保留了唯一可信的一手材料。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartialDate {
    /// 折算后的公历年。年号纪年靠人工换算，因此这个值允许不准。
    pub year: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub month: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day: Option<u8>,
    /// 原始纪年文本，如“清光绪二十年甲午”。换算可能出错，原文是追溯依据。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<String>,
    /// 约/待考。保留不确定本身，避免把“大约”渲染成确定的时间点。
    #[serde(default)]
    pub approximate: bool,
}

impl PartialDate {
    /// 只知年份是最常见的输入形态。
    pub const fn year_only(year: i32) -> Self {
        Self {
            year,
            month: None,
            day: None,
            original: None,
            approximate: false,
        }
    }

    pub fn validate(&self) -> Result<(), DomainError> {
        if let Some(month) = self.month
            && !(1..=12).contains(&month)
        {
            return Err(DomainError::InvalidMonth(month));
        }
        if let Some(day) = self.day {
            if !(1..=31).contains(&day) {
                return Err(DomainError::InvalidDay(day));
            }
            // 有日无月是未定义的时间点，宁可拒绝也不猜一个默认月份。
            if self.month.is_none() {
                return Err(DomainError::IncompleteDate { field: "day" });
            }
        }
        Ok(())
    }

    /// 时间线排序键：年 > 月 > 日，缺项补 0。
    ///
    /// 用“位权”拼成一个 i64 而不是手写比较函数，是为了让排序键本身可以被存储、
    /// 可以在以后下推到 SQL 里；同时也避免 `Option` 参与比较时的歧义。
    pub fn sort_key(&self) -> i64 {
        i64::from(self.year) * 10_000
            + i64::from(self.month.unwrap_or(0)) * 100
            + i64::from(self.day.unwrap_or(0))
    }

    /// 展示用文本：优先原文，其次按已知精度拼一个公历表述。
    pub fn display(&self) -> String {
        if let Some(original) = &self.original {
            return original.clone();
        }
        let prefix = if self.approximate { "约" } else { "" };
        match (self.month, self.day) {
            (Some(m), Some(d)) => format!("{prefix}{}年{m}月{d}日", self.year),
            (Some(m), None) => format!("{prefix}{}年{m}月", self.year),
            _ => format!("{prefix}{}年", self.year),
        }
    }
}

impl PartialOrd for PartialDate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PartialDate {
    fn cmp(&self, other: &Self) -> Ordering {
        self.sort_key().cmp(&other.sort_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 年精度排在同年月日之前() {
        let year = PartialDate::year_only(1900);
        let month = PartialDate {
            month: Some(6),
            ..PartialDate::year_only(1900)
        };
        assert!(year < month);
    }

    #[test]
    fn 缺少月份时拒绝只有日的日期() {
        let date = PartialDate {
            day: Some(12),
            ..PartialDate::year_only(1900)
        };
        assert_eq!(
            date.validate(),
            Err(DomainError::IncompleteDate { field: "day" })
        );
    }

    #[test]
    fn 原文优先于公历拼接() {
        let date = PartialDate {
            original: Some("清光绪二十年甲午".into()),
            ..PartialDate::year_only(1894)
        };
        assert_eq!(date.display(), "清光绪二十年甲午");
    }
}
