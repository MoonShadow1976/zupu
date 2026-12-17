use serde::{Deserialize, Serialize};

use crate::error::DomainError;
use crate::id::{GenealogyId, PartnershipId, PersonId, PlaceId};
use crate::person::ensure_char_limit;
use crate::time::PartialDate;

/// 配偶 / 伴侣关系的性质。
///
/// 用「婚姻 / 伴侣 / 离异 / 分居 / 未记」而不是「妻 / 妾 / 续弦」：
/// 前者描述的是两个人之间的关系状态，不预设谁从属于谁，也不把现代家庭形态挡在门外。
/// 一段已经结束的婚姻仍然保留为一条记录，只是 `kind` 变成离异/分居并带上结束时间。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartnershipKind {
    /// 婚姻。
    #[default]
    Married,
    /// 伴侣（未登记婚姻或现代伴侣关系）。
    Partnered,
    /// 离异。
    Divorced,
    /// 分居。
    Separated,
    /// 关系存在但性质未记（GEDCOM 只有 FAM 没有 MARR 时）。
    Unknown,
}

impl PartnershipKind {
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Married => 0,
            Self::Partnered => 1,
            Self::Divorced => 2,
            Self::Separated => 3,
            Self::Unknown => 4,
        }
    }

    pub const fn from_i64(raw: i64) -> Self {
        match raw {
            0 => Self::Married,
            1 => Self::Partnered,
            2 => Self::Divorced,
            3 => Self::Separated,
            _ => Self::Unknown,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Married => "married",
            Self::Partnered => "partnered",
            Self::Divorced => "divorced",
            Self::Separated => "separated",
            Self::Unknown => "unknown",
        }
    }
}

/// 配偶关系的可编辑部分。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PartnershipProfile {
    #[serde(default)]
    pub kind: PartnershipKind,
    /// 结婚 / 开始共同生活的时间。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_date: Option<PartialDate>,
    /// 离婚 / 分居的时间。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_date: Option<PartialDate>,
    /// 结婚地或共同生活地。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<PlaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl PartnershipProfile {
    pub const MAX_NOTE_CHARS: usize = 1000;

    pub fn validate(&self) -> Result<(), DomainError> {
        if let Some(start) = &self.start_date {
            start.validate()?;
        }
        if let Some(end) = &self.end_date {
            end.validate()?;
        }
        if let (Some(start), Some(end)) = (&self.start_date, &self.end_date)
            && end.year < start.year
        {
            return Err(DomainError::PartnershipEndBeforeStart {
                start: start.year,
                end: end.year,
            });
        }
        ensure_char_limit(self.note.as_deref(), "note", Self::MAX_NOTE_CHARS)?;
        Ok(())
    }
}

/// 一段配偶关系。
///
/// `person_a` 恒小于 `person_b`，两端没有「夫 / 妻」角色。排序只是为了去重：
/// 同一对伴侣无论从谁那一侧添加，都只会落到同一条记录上。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Partnership {
    pub id: PartnershipId,
    pub genealogy_id: GenealogyId,
    pub person_a: PersonId,
    pub person_b: PersonId,
    #[serde(flatten)]
    pub profile: PartnershipProfile,
}

impl Partnership {
    /// 构造时统一两端顺序；调用方不需要记住哪一端是夫哪一端是妻。
    pub fn new(
        id: PartnershipId,
        genealogy_id: GenealogyId,
        first: PersonId,
        second: PersonId,
        profile: PartnershipProfile,
    ) -> Self {
        let (person_a, person_b) = if first.raw() <= second.raw() {
            (first, second)
        } else {
            (second, first)
        };
        Self {
            id,
            genealogy_id,
            person_a,
            person_b,
            profile,
        }
    }

    pub fn validate(&self) -> Result<(), DomainError> {
        if self.person_a == self.person_b {
            return Err(DomainError::SelfPartnership);
        }
        self.profile.validate()
    }

    pub fn includes(&self, person: PersonId) -> bool {
        self.person_a == person || self.person_b == person
    }

    /// 给定其中一人，返回另一人。
    pub fn other(&self, person: PersonId) -> Option<PersonId> {
        if self.person_a == person {
            Some(self.person_b)
        } else if self.person_b == person {
            Some(self.person_a)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 两端顺序被规范化() {
        let partnership = Partnership::new(
            PartnershipId::new(1),
            GenealogyId::new(1),
            PersonId::new(9),
            PersonId::new(3),
            PartnershipProfile::default(),
        );
        assert_eq!(partnership.person_a, PersonId::new(3));
        assert_eq!(partnership.person_b, PersonId::new(9));
        assert_eq!(partnership.other(PersonId::new(3)), Some(PersonId::new(9)));
    }

    #[test]
    fn 自己与自己不能成为配偶() {
        let partnership = Partnership::new(
            PartnershipId::new(1),
            GenealogyId::new(1),
            PersonId::new(3),
            PersonId::new(3),
            PartnershipProfile::default(),
        );
        assert_eq!(partnership.validate(), Err(DomainError::SelfPartnership));
    }

    #[test]
    fn 结束年早于开始年被拒绝() {
        let profile = PartnershipProfile {
            start_date: Some(PartialDate::year_only(1950)),
            end_date: Some(PartialDate::year_only(1940)),
            ..PartnershipProfile::default()
        };
        assert_eq!(
            profile.validate(),
            Err(DomainError::PartnershipEndBeforeStart {
                start: 1950,
                end: 1940
            })
        );
    }
}
