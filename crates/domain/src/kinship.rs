use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::error::DomainError;
use crate::id::PersonId;
use crate::person::Person;

/// 父 / 母。
///
/// 族谱以父系为主线，但母系必须单独成边：只记“某氏所出”的话，
/// 外家世系和近亲关系就永久丢失了。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParentRole {
    Father,
    Mother,
}

impl ParentRole {
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Father => 0,
            Self::Mother => 1,
        }
    }

    pub const fn from_i64(raw: i64) -> Self {
        match raw {
            0 => Self::Father,
            _ => Self::Mother,
        }
    }

    /// 另一位家长的角色。双亲关系里父/母成对出现，另一方就是相反角色。
    pub const fn opposite(self) -> Self {
        match self {
            Self::Father => Self::Mother,
            Self::Mother => Self::Father,
        }
    }
}

/// 亲子关系的性质。
///
/// 过继、承祧、抚养会与生身关系并存：一个人可以同时有生父（亲生）和嗣父（过继），
/// 所以“关系性质”是边的属性，不能用 child 上的单一 parent_id 表达，
/// 否则一旦过继，原来的生父边就会被覆盖掉。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationKind {
    /// 亲生。
    #[default]
    Biological,
    /// 过继 / 承祧。
    Adopted,
    /// 继（母再嫁、父再娶形成）。
    Step,
    /// 抚养，未入谱系。
    Foster,
}

impl RelationKind {
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Biological => 0,
            Self::Adopted => 1,
            Self::Step => 2,
            Self::Foster => 3,
        }
    }

    pub const fn from_i64(raw: i64) -> Self {
        match raw {
            0 => Self::Biological,
            1 => Self::Adopted,
            2 => Self::Step,
            _ => Self::Foster,
        }
    }
}

/// 一条世系边：`parent` 是 `child` 的父或母。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParentChild {
    pub parent: PersonId,
    pub child: PersonId,
    pub role: ParentRole,
    pub kind: RelationKind,
}

/// 世系查询结果：某个祖先/后代以及它离起点的层数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KinNode {
    pub person: Person,
    pub depth: u32,
}

impl ParentChild {
    /// 单条边自身的合法性。跨边的规则（唯一生父、成环）在下面两个函数里。
    pub fn validate(&self) -> Result<(), DomainError> {
        if self.parent == self.child {
            return Err(DomainError::SelfKinship);
        }
        Ok(())
    }
}

/// 同一 child 在同一角色下只能有一条亲生边。
///
/// 这条规则不是洁癖：一旦出现两个“生父”，后代查询会分叉，
/// 分叉之后所有的世次推算都失去唯一答案。
pub fn ensure_single_biological_parent(
    existing: &[ParentChild],
    candidate: &ParentChild,
) -> Result<(), DomainError> {
    if candidate.kind != RelationKind::Biological {
        return Ok(());
    }
    let conflict = existing.iter().any(|link| {
        link.child == candidate.child
            && link.role == candidate.role
            && link.kind == RelationKind::Biological
            && link.parent != candidate.parent
    });
    if !conflict {
        return Ok(());
    }

    let existing_parent = existing
        .iter()
        .find(|link| {
            link.child == candidate.child
                && link.role == candidate.role
                && link.kind == RelationKind::Biological
        })
        .map(|link| link.parent.raw())
        .unwrap_or_default();

    Err(DomainError::DuplicateBiologicalParent {
        existing: existing_parent,
        incoming: candidate.parent.raw(),
    })
}

/// DFS 三色标记的两色：Visiting 表示还在递归栈上，再次遇到即成环。
#[derive(Clone, Copy, PartialEq)]
enum Visit {
    Visiting,
    Done,
}

/// 找出世系图里的一个环，返回环上的路径（首尾相同）。
///
/// 单独暴露“找环”而不是只给 `detect_cycle`，是因为不同调用方要用不同的方式描述路径：
/// 交互录入时 id 有意义，导入时只有姓名有意义。算法只写一份。
pub fn find_cycle(links: &[ParentChild]) -> Option<Vec<PersonId>> {
    let mut children: HashMap<PersonId, Vec<PersonId>> = HashMap::new();
    for link in links {
        children.entry(link.parent).or_default().push(link.child);
    }

    let mut marks: HashMap<PersonId, Visit> = HashMap::new();

    for start in children.keys().copied() {
        if marks.get(&start) == Some(&Visit::Done) {
            continue;
        }
        let mut stack = vec![start];
        if let Some(cycle) = walk(start, &children, &mut marks, &mut stack) {
            return Some(cycle);
        }
    }
    None
}

/// 世系必须是有向无环图。
///
/// 环通常来自两次手误的叠加（A 是 B 的父，后来又录成 B 是 A 的父），
/// 单看每一条边都合法，只有整图才能发现。这里用 DFS 三色标记，顺带把环上的路径
/// 带进错误信息，否则录谱的人根本不知道该改哪一条。
pub fn detect_cycle(links: &[ParentChild]) -> Result<(), DomainError> {
    match find_cycle(links) {
        None => Ok(()),
        Some(cycle) => {
            let path = cycle
                .iter()
                .map(|id| id.raw().to_string())
                .collect::<Vec<_>>()
                .join(" -> ");
            Err(DomainError::KinshipCycle { path })
        }
    }
}

/// 判断 `ancestor` 是否是 `descendant` 的祖先（父或母任一路径）。
///
/// 配偶关系与亲子关系分别成表，但两者会共同决定家族树的分层：
/// 一对配偶不能同时是祖先与后代，否则「同代」与「下一代」这两个约束会打架。
/// 这里沿亲子边做广度优先，只用于写操作的合法性检查和导入校验。
pub fn is_ancestor(links: &[ParentChild], ancestor: PersonId, descendant: PersonId) -> bool {
    use std::collections::{HashSet, VecDeque};

    let mut children: HashMap<PersonId, Vec<PersonId>> = HashMap::new();
    for link in links {
        children.entry(link.parent).or_default().push(link.child);
    }

    let mut seen = HashSet::new();
    let mut queue = VecDeque::new();
    queue.push_back(ancestor);
    while let Some(node) = queue.pop_front() {
        for &child in children.get(&node).into_iter().flatten() {
            if child == descendant {
                return true;
            }
            if seen.insert(child) {
                queue.push_back(child);
            }
        }
    }
    false
}

fn walk(
    node: PersonId,
    children: &HashMap<PersonId, Vec<PersonId>>,
    marks: &mut HashMap<PersonId, Visit>,
    stack: &mut Vec<PersonId>,
) -> Option<Vec<PersonId>> {
    match marks.get(&node) {
        Some(Visit::Done) => return None,
        Some(Visit::Visiting) => {
            let start = stack.iter().position(|p| *p == node).unwrap_or(0);
            let mut cycle = stack[start..].to_vec();
            cycle.push(node);
            return Some(cycle);
        }
        None => {}
    }

    marks.insert(node, Visit::Visiting);
    stack.push(node);
    for child in children.get(&node).into_iter().flatten() {
        if let Some(cycle) = walk(*child, children, marks, stack) {
            return Some(cycle);
        }
    }
    stack.pop();
    marks.insert(node, Visit::Done);
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(parent: i64, child: i64, role: ParentRole, kind: RelationKind) -> ParentChild {
        ParentChild {
            parent: PersonId::new(parent),
            child: PersonId::new(child),
            role,
            kind,
        }
    }

    #[test]
    fn 两个生父被拒绝() {
        let existing = vec![link(1, 3, ParentRole::Father, RelationKind::Biological)];
        let candidate = link(2, 3, ParentRole::Father, RelationKind::Biological);
        assert_eq!(
            ensure_single_biological_parent(&existing, &candidate),
            Err(DomainError::DuplicateBiologicalParent {
                existing: 1,
                incoming: 2
            })
        );
    }

    #[test]
    fn 过继父与生父可以并存() {
        let existing = vec![link(1, 3, ParentRole::Father, RelationKind::Biological)];
        let candidate = link(2, 3, ParentRole::Father, RelationKind::Adopted);
        assert!(ensure_single_biological_parent(&existing, &candidate).is_ok());
    }

    #[test]
    fn 环被检出并给出一条路径() {
        let links = vec![
            link(1, 2, ParentRole::Father, RelationKind::Biological),
            link(2, 3, ParentRole::Father, RelationKind::Biological),
            link(3, 1, ParentRole::Father, RelationKind::Biological),
        ];
        let err = detect_cycle(&links).unwrap_err();
        assert!(matches!(err, DomainError::KinshipCycle { .. }), "{err:?}");
    }

    #[test]
    fn 正常三代不成环() {
        let links = vec![
            link(1, 2, ParentRole::Father, RelationKind::Biological),
            link(2, 3, ParentRole::Father, RelationKind::Biological),
        ];
        assert!(detect_cycle(&links).is_ok());
    }

    #[test]
    fn 祖先判断跨父系与母系() {
        let links = vec![
            link(1, 2, ParentRole::Father, RelationKind::Biological),
            link(3, 2, ParentRole::Mother, RelationKind::Biological),
            link(2, 4, ParentRole::Father, RelationKind::Biological),
        ];
        assert!(is_ancestor(&links, PersonId::new(1), PersonId::new(4)));
        assert!(is_ancestor(&links, PersonId::new(3), PersonId::new(4)));
        assert!(!is_ancestor(&links, PersonId::new(4), PersonId::new(1)));
        assert!(!is_ancestor(&links, PersonId::new(1), PersonId::new(1)));
    }
}
