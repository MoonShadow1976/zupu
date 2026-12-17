//! 房 / 支派的用例。

use zupu_domain::{Branch, BranchProfile, DomainError, GenealogyId, PersonId};

use super::ZupuService;
use crate::actor::Actor;
use crate::error::ServiceError;

impl ZupuService {
    pub async fn list_branches(
        &self,
        genealogy_id: GenealogyId,
    ) -> Result<Vec<Branch>, ServiceError> {
        self.store.genealogy(genealogy_id).await?;
        Ok(self.store.list_branches(genealogy_id).await?)
    }

    /// 建一房：把房祖以及他的后代归进来。
    ///
    /// 归属是冗余字段，所以建房时要把"已经存在的后代"一次性补上；
    /// 之后新录的人在建世系时自动跟随父亲。
    pub async fn create_branch(
        &self,
        genealogy_id: GenealogyId,
        profile: BranchProfile,
        actor: Actor,
    ) -> Result<Branch, ServiceError> {
        if !actor.is_keeper() {
            return Err(crate::auth::AuthError::Forbidden.into());
        }
        profile.validate()?;

        let founder = self.store.person(profile.founder).await?;
        if founder.genealogy_id != genealogy_id {
            return Err(DomainError::CrossGenealogy.into());
        }
        if let Some(parent) = profile.parent {
            let parent_branch = self.store.branch(parent).await?;
            if parent_branch.genealogy_id != genealogy_id {
                return Err(DomainError::CrossGenealogy.into());
            }
        }

        let branch = self.store.insert_branch(genealogy_id, &profile).await?;
        self.store
            .adopt_descendants(profile.founder, branch.id, founder.branch)
            .await?;
        Ok(branch)
    }

    /// 全部核可。族长一次点完，而不是一条一条点几十下。
    pub async fn approve_all_pending(
        &self,
        genealogy_id: GenealogyId,
        actor: Actor,
    ) -> Result<u64, ServiceError> {
        if !actor.is_keeper() {
            return Err(crate::auth::AuthError::Forbidden.into());
        }
        self.store.genealogy(genealogy_id).await?;
        Ok(self.store.approve_pending(genealogy_id).await?)
    }

    /// 删房。成员退回"未归房"，下级房升为一级房。
    pub async fn delete_branch(
        &self,
        id: zupu_domain::BranchId,
        actor: Actor,
    ) -> Result<(), ServiceError> {
        if !actor.is_keeper() {
            return Err(crate::auth::AuthError::Forbidden.into());
        }
        self.store.branch(id).await?;
        Ok(self.store.delete_branch(id).await?)
    }

    /// 建世系时让孩子跟随父母的房：只给尚未归房的孩子定房，不覆盖已有归属。
    ///
    /// 先连父亲再连母亲时，父亲定下的房不会被母亲那边的房覆盖；分房是权限边界，
    /// 一次补连关系不该悄悄把人挪到另一房去。
    pub(crate) async fn inherit_branch(
        &self,
        child: PersonId,
        parent: PersonId,
    ) -> Result<(), ServiceError> {
        let parent_person = self.store.person(parent).await?;
        let Some(branch) = parent_person.branch else {
            return Ok(());
        };
        let child_person = self.store.person(child).await?;
        if child_person.branch.is_some() {
            return Ok(());
        }
        self.store.set_person_branch(child, Some(branch)).await?;
        Ok(())
    }
}
