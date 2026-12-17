use serde::{Deserialize, Serialize};

use crate::error::DomainError;
use crate::id::{GenealogyId, PersonId, PlaceId};
use crate::time::PartialDate;

/// 性别。`Unknown` 是一等状态而不是缺省值：
/// 老谱里女性常只记“某氏”，没有性别字段时“未录入”和“本来就没有”必须能区分。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sex {
    #[default]
    Unknown,
    Male,
    Female,
}

impl Sex {
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Unknown => 0,
            Self::Male => 1,
            Self::Female => 2,
        }
    }

    pub const fn from_i64(raw: i64) -> Self {
        match raw {
            1 => Self::Male,
            2 => Self::Female,
            _ => Self::Unknown,
        }
    }
}

/// 成员的可编辑部分。
///
/// 与 `Person` 分开，是为了让“还没入库的数据”在类型上就不是 `Person`——
/// 身份（id）由存储层分配，把 id 塞进同一个结构会留下一个“id 是占位符”的
/// 合法状态，而族谱数据要活几十年，不能靠约定记住哪个 0 是假的。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersonProfile {
    /// 名讳。
    pub name: String,
    #[serde(default)]
    pub sex: Sex,
    /// 世次，自始祖起算，始祖为 1。族谱的分支排序几乎全靠它。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<i32>,
    /// 字辈用字（派名用字），如“德”。同一世次的人共用同一个字。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_char: Option<String>,
    /// 同辈排行。长幼次序，允许重复（不同分支各自排行）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_rank: Option<i32>,
    /// 字。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub courtesy_name: Option<String>,
    /// 号。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub birth: Option<PartialDate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub death: Option<PartialDate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub birth_place: Option<PlaceId>,
    /// 卒地。和葬地分开：客死他乡而归葬故里，在族谱里是两件事。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub death_place: Option<PlaceId>,
    /// 葬地。中文族谱里葬地常常比现居地更有追溯价值，因此单列而不是写进 `note`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub burial_place: Option<PlaceId>,
    /// 事略：谱书里附在该人名下的小传。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl PersonProfile {
    pub const MAX_NAME_CHARS: usize = 64;

    pub fn validate(&self) -> Result<(), DomainError> {
        ensure_not_blank(&self.name, "name")?;
        ensure_char_limit(Some(&self.name), "name", Self::MAX_NAME_CHARS)?;
        // 字辈用字通常一个字，个别支谱用两字；上限放宽到 4 只是为了拦住误把整句塞进来。
        ensure_char_limit(self.generation_char.as_deref(), "generation_char", 4)?;
        ensure_char_limit(
            self.courtesy_name.as_deref(),
            "courtesy_name",
            Self::MAX_NAME_CHARS,
        )?;
        ensure_char_limit(self.art_name.as_deref(), "art_name", Self::MAX_NAME_CHARS)?;

        if let Some(generation) = self.generation
            && generation < 1
        {
            return Err(DomainError::OutOfRange {
                field: "generation",
                value: i64::from(generation),
            });
        }

        for date in [self.birth.as_ref(), self.death.as_ref()]
            .into_iter()
            .flatten()
        {
            date.validate()?;
        }

        // 生卒倒置几乎一定是录入错误；这里只比年份，精确到日的矛盾留给谱书校勘。
        if let (Some(birth), Some(death)) = (&self.birth, &self.death)
            && death.year < birth.year
        {
            return Err(DomainError::DeathBeforeBirth {
                birth: birth.year,
                death: death.year,
            });
        }

        Ok(())
    }
}

/// 已入库的成员。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Person {
    pub id: PersonId,
    pub genealogy_id: GenealogyId,
    /// 审核状态。不放进 `PersonProfile`：它是记录的元信息，不该由客户端提交。
    pub review: crate::review::ReviewState,
    /// 所属房。由祖先链推出后冗余在这里——每次判权都跑递归查询太贵。
    pub branch: Option<crate::id::BranchId>,
    /// 摊平后对外就是扁平 JSON，而代码里仍然把“身份”和“内容”分开。
    #[serde(flatten)]
    pub profile: PersonProfile,
}

pub(crate) fn ensure_not_blank(value: &str, field: &'static str) -> Result<(), DomainError> {
    if value.trim().is_empty() {
        return Err(DomainError::Blank { field });
    }
    Ok(())
}

/// 按字符数而非字节数限制长度，否则十来个汉字就会撞上以字节计的旧上限。
pub(crate) fn ensure_char_limit(
    value: Option<&str>,
    field: &'static str,
    max: usize,
) -> Result<(), DomainError> {
    match value {
        Some(text) if text.chars().count() > max => Err(DomainError::TooLong { field, max }),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str) -> PersonProfile {
        PersonProfile {
            name: name.into(),
            sex: Sex::Male,
            generation: Some(1),
            generation_char: Some("德".into()),
            generation_rank: Some(1),
            courtesy_name: None,
            art_name: None,
            birth: None,
            death: None,
            birth_place: None,
            death_place: None,
            burial_place: None,
            note: None,
        }
    }

    #[test]
    fn 空名讳被拒绝() {
        assert_eq!(
            profile("   ").validate(),
            Err(DomainError::Blank { field: "name" })
        );
    }

    #[test]
    fn 卒年早于生年被拒绝() {
        let mut p = profile("刘德明");
        p.birth = Some(PartialDate::year_only(1900));
        p.death = Some(PartialDate::year_only(1899));
        assert_eq!(
            p.validate(),
            Err(DomainError::DeathBeforeBirth {
                birth: 1900,
                death: 1899
            })
        );
    }

    #[test]
    fn 六十四个汉字的名讳合法() {
        let name = "刘".repeat(64);
        assert!(profile(&name).validate().is_ok());
    }
}
