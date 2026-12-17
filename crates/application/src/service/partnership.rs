//! 配偶 / 伴侣关系的用例。

use zupu_domain::{
    DomainError, GenealogyId, Partnership, PartnershipId, PartnershipProfile, PersonId,
    PersonProfile,
};

use super::ZupuService;
use super::relation::{
    AddSpouseOutcome, ensure_no_partnership, ensure_not_ancestor_partners, mark_changed,
    resolve_target, rollback_created,
};
use crate::actor::Actor;
use crate::admin::AdminError;
use crate::error::ServiceError;

impl ZupuService {
    pub async fn partnerships_of(
        &self,
        genealogy_id: GenealogyId,
    ) -> Result<Vec<Partnership>, ServiceError> {
        self.store.genealogy(genealogy_id).await?;
        Ok(self.store.partnerships_of(genealogy_id).await?)
    }

    /// 某人的全部配偶关系。用于详情页与接口。
    pub async fn spouses_of(&self, person_id: PersonId) -> Result<Vec<Partnership>, ServiceError> {
        self.store.person(person_id).await?;
        Ok(self.store.partnerships_for(person_id).await?)
    }

    /// 添加配偶：目标可以是已有成员，也可以是现场新建的成员。
    pub async fn add_spouse(
        &self,
        person: PersonId,
        spouse_id: Option<PersonId>,
        new_spouse: Option<PersonProfile>,
        profile: PartnershipProfile,
        actor: Actor,
    ) -> Result<AddSpouseOutcome, ServiceError> {
        let anchor = self.store.person(person).await?;
        if !actor.may_edit(&anchor) {
            return Err(AdminError::OutOfBranch.into());
        }

        let (spouse, created_person) =
            resolve_target(self, anchor.genealogy_id, spouse_id, new_spouse, actor).await?;

        let saved = self
            .insert_partnership(anchor, spouse.clone(), profile, actor)
            .await;
        match saved {
            Ok(partnership) => Ok(AddSpouseOutcome {
                spouse,
                partnership,
                created_person,
            }),
            Err(error) => {
                rollback_created(self, created_person.as_ref()).await;
                Err(error)
            }
        }
    }

    /// 修改一段配偶关系的资料（类型、日期、地点、备注）。
    pub async fn update_partnership(
        &self,
        id: PartnershipId,
        profile: PartnershipProfile,
        actor: Actor,
    ) -> Result<Partnership, ServiceError> {
        let existing = self.store.partnership(id).await?;
        let first = self.store.person(existing.person_a).await?;
        let second = self.store.person(existing.person_b).await?;
        if !actor.may_edit(&first) || !actor.may_edit(&second) {
            return Err(AdminError::OutOfBranch.into());
        }
        profile.validate()?;

        let updated = self.store.update_partnership(id, &profile).await?;
        mark_changed(self, first.id, actor.auto_approve()).await?;
        mark_changed(self, second.id, actor.auto_approve()).await?;
        Ok(updated)
    }

    /// 解除配偶关系。只删关系，不删人物、不删子女。
    pub async fn delete_partnership(
        &self,
        id: PartnershipId,
        actor: Actor,
    ) -> Result<(), ServiceError> {
        let existing = self.store.partnership(id).await?;
        let first = self.store.person(existing.person_a).await?;
        let second = self.store.person(existing.person_b).await?;
        if !actor.may_edit(&first) || !actor.may_edit(&second) {
            return Err(AdminError::OutOfBranch.into());
        }

        self.store.delete_partnership(id).await?;
        mark_changed(self, first.id, actor.auto_approve()).await?;
        mark_changed(self, second.id, actor.auto_approve()).await?;
        Ok(())
    }

    async fn insert_partnership(
        &self,
        anchor: zupu_domain::Person,
        spouse: zupu_domain::Person,
        profile: PartnershipProfile,
        actor: Actor,
    ) -> Result<Partnership, ServiceError> {
        if anchor.id == spouse.id {
            return Err(DomainError::SelfPartnership.into());
        }
        if !actor.may_edit(&spouse) {
            return Err(AdminError::OutOfBranch.into());
        }
        ensure_no_partnership(self, anchor.id, spouse.id).await?;
        ensure_not_ancestor_partners(self, anchor.genealogy_id, anchor.id, spouse.id).await?;

        let normalized = Partnership::new(
            PartnershipId::new(0),
            anchor.genealogy_id,
            anchor.id,
            spouse.id,
            profile.clone(),
        );
        normalized.validate()?;

        let partnership = self
            .store
            .insert_partnership(
                anchor.genealogy_id,
                normalized.person_a,
                normalized.person_b,
                &profile,
            )
            .await?;
        mark_changed(self, anchor.id, actor.auto_approve()).await?;
        mark_changed(self, spouse.id, actor.auto_approve()).await?;
        Ok(partnership)
    }
}
