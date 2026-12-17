use serde::{Deserialize, Serialize};

use crate::error::DomainError;
use crate::id::GenealogyId;
use crate::person::{ensure_char_limit, ensure_not_blank};

/// 谱头（谱籍）的可编辑部分。
///
/// 堂号、郡望属于“这部谱”，不属于某个族人——它们对全族取同一个值，
/// 若塞进成员表，一次续修就要改几千行，而且改漏了也无从发现。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GenealogyProfile {
    /// 谱名，如《彭城刘氏六修族谱》。
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surname: Option<String>,
    /// 堂号，如“彭城堂”。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hall_name: Option<String>,
    /// 郡望，如“彭城郡”。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commandery: Option<String>,
    /// 始祖名讳，始迁祖或受姓始祖。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ancestor: Option<String>,
    /// 谱序。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preface: Option<String>,
    /// 最近一次修谱时间（unix 秒）。中文族谱以“修”为单位，这个时间决定了谱的世代。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compiled_at: Option<i64>,
}

impl GenealogyProfile {
    pub const MAX_TITLE_CHARS: usize = 128;

    pub fn validate(&self) -> Result<(), DomainError> {
        ensure_not_blank(&self.title, "title")?;
        ensure_char_limit(Some(&self.title), "title", Self::MAX_TITLE_CHARS)?;
        ensure_char_limit(self.surname.as_deref(), "surname", 16)?;
        ensure_char_limit(self.hall_name.as_deref(), "hall_name", 32)?;
        ensure_char_limit(self.commandery.as_deref(), "commandery", 32)?;
        ensure_char_limit(self.ancestor.as_deref(), "ancestor", 64)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Genealogy {
    pub id: GenealogyId,
    #[serde(flatten)]
    pub profile: GenealogyProfile,
}
