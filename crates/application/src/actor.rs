//! 操作者身份（用例层的输入）。
//!
//! 业务用例不直接认识"HTTP 会话"，但需要知道"谁在改、他能改到哪"。
//! 所以只传一个角色 + 房的结构，而不是把整个 User 递下去——
//! 用例层不需要口令散列，也不该拿到它。

use zupu_domain::{BranchId, Person, Role};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Actor {
    pub role: Role,
    /// 绑定到某一房时，只能改动本房的人；`None` = 全谱可改。
    pub branch: Option<BranchId>,
}

impl Actor {
    pub fn new(role: Role, branch: Option<BranchId>) -> Self {
        Self { role, branch }
    }

    /// 族长自己录的东西不需要自己审。
    pub fn auto_approve(&self) -> bool {
        self.role == Role::Keeper
    }

    pub fn is_keeper(&self) -> bool {
        self.role == Role::Keeper
    }

    pub fn can_edit(&self) -> bool {
        self.role.can_edit()
    }

    /// 能否改动这个人。
    ///
    /// 未归房（`branch = None`）的人只有全谱编辑能动：新录的人一开始没有房，
    /// 一旦被谁认领就跟着走。这条规则让"分房"渐进生效，不需要一次把几千人分完。
    pub fn may_edit(&self, person: &Person) -> bool {
        if !self.can_edit() {
            return false;
        }
        match self.branch {
            None => true,
            Some(branch) => person.branch == Some(branch),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zupu_domain::{GenealogyId, PersonId, PersonProfile, ReviewState};

    fn person(branch: Option<i64>) -> Person {
        Person {
            id: PersonId::new(1),
            genealogy_id: GenealogyId::new(1),
            review: ReviewState::Approved,
            branch: branch.map(BranchId::new),
            profile: PersonProfile {
                name: "刘三".into(),
                sex: Default::default(),
                generation: None,
                generation_char: None,
                generation_rank: None,
                courtesy_name: None,
                art_name: None,
                birth: None,
                death: None,
                birth_place: None,
                death_place: None,
                burial_place: None,
                note: None,
            },
        }
    }

    #[test]
    fn 全谱编辑能改任何人() {
        let actor = Actor::new(Role::Editor, None);
        assert!(actor.may_edit(&person(None)));
        assert!(actor.may_edit(&person(Some(7))));
    }

    #[test]
    fn 分房编辑只能改本房() {
        let actor = Actor::new(Role::Editor, Some(BranchId::new(3)));
        assert!(actor.may_edit(&person(Some(3))));
        assert!(!actor.may_edit(&person(Some(7))));
        // 未归房的人不归他管
        assert!(!actor.may_edit(&person(None)));
    }

    #[test]
    fn 只读账号谁也改不了() {
        let actor = Actor::new(Role::Viewer, None);
        assert!(!actor.may_edit(&person(None)));
    }
}
