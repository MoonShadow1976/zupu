//! 房 / 支派。
//!
//! 中文族谱里「房」不是一个独立的名册，而是**某个祖先名下的全部父系后裔**：
//! 长房 = 长子的后代，二房 = 次子的后代，房下面还能再分房。
//!
//! 所以房只需要记「房祖是谁」，归属由祖先链算出来；如果给每个人打一个房号，
//! 一旦改房祖，几千条标签就全错了。

use serde::{Deserialize, Serialize};

use crate::error::DomainError;
use crate::id::{BranchId, GenealogyId, PersonId};

/// 建房/改房时要提交的内容。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BranchProfile {
    /// 房名，如「长房」「三房」「某公派下」。
    pub name: String,
    /// 房祖：这一房从谁算起。
    pub founder: PersonId,
    /// 上级房。可空，表示这是一级房。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<BranchId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl BranchProfile {
    pub const MAX_NAME_CHARS: usize = 32;

    pub fn validate(&self) -> Result<(), DomainError> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err(DomainError::Blank { field: "name" });
        }
        if name.chars().count() > Self::MAX_NAME_CHARS {
            return Err(DomainError::TooLong {
                field: "name",
                max: Self::MAX_NAME_CHARS,
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Branch {
    pub id: BranchId,
    pub genealogy_id: GenealogyId,
    #[serde(flatten)]
    pub profile: BranchProfile,
}
