//! 亲属关系的写操作共用件。
//!
//! 父母、子女、配偶三类关系在入口上长得不一样，但都要回答同样几个问题：
//! 目标是已有成员还是现场新建？操作者有没有权限？失败后刚建的新成员怎么清理？
//! 这些规则集中在这里，避免三个入口各写一份、各漏一处。

use serde::Serialize;
use zupu_domain::{
    DomainError, GenealogyId, ParentChild, ParentRole, Partnership, Person, PersonId,
    PersonProfile, ReviewState, Sex, is_ancestor,
};

use super::ZupuService;
use crate::actor::Actor;
use crate::admin::AdminError;
use crate::error::ServiceError;

/// 建立父母关系后的返回体。
#[derive(Debug, Clone, Serialize)]
pub struct LinkParentOutcome {
    pub parent: Person,
    pub link: ParentChild,
    /// 本次是否顺带新建了成员；已有成员时是 `null`。
    pub created_person: Option<Person>,
}

/// 添加子女后的返回体。
#[derive(Debug, Clone, Serialize)]
pub struct AddChildOutcome {
    pub child: Person,
    /// 本次实际写入的亲子边（可能同时包含另一位家长）。
    pub links: Vec<ParentChild>,
    pub created_person: Option<Person>,
}

/// 添加配偶后的返回体。
#[derive(Debug, Clone, Serialize)]
pub struct AddSpouseOutcome {
    pub spouse: Person,
    pub partnership: Partnership,
    pub created_person: Option<Person>,
}

/// 解析「已有成员 / 现场新建」二选一目标。
pub(super) async fn resolve_target(
    service: &ZupuService,
    genealogy_id: GenealogyId,
    existing: Option<PersonId>,
    new_profile: Option<PersonProfile>,
    actor: Actor,
) -> Result<(Person, Option<Person>), ServiceError> {
    match (existing, new_profile) {
        (Some(id), None) => {
            let person = service.store.person(id).await?;
            if person.genealogy_id != genealogy_id {
                return Err(DomainError::CrossGenealogy.into());
            }
            if !actor.may_edit(&person) {
                return Err(AdminError::OutOfBranch.into());
            }
            Ok((person, None))
        }
        (None, Some(profile)) => {
            let created = service.create_person(genealogy_id, profile, actor).await?;
            Ok((created.clone(), Some(created)))
        }
        _ => Err(DomainError::InvalidRelativeTarget.into()),
    }
}

/// 关系写入失败时，把本次刚建的成员删掉，避免留下一个谁也不认识的孤儿。
///
/// 删除本身失败也不能覆盖原始错误：用户需要看到的是关系为什么没连上。
pub(super) async fn rollback_created(service: &ZupuService, created: Option<&Person>) {
    if let Some(person) = created {
        let _ = service.store.delete_person(person.id).await;
    }
}

/// 关系被改动后，把相关成员退回未审核（族长自己改则保持已核可）。
pub(super) async fn mark_changed(
    service: &ZupuService,
    person: PersonId,
    auto_approve: bool,
) -> Result<(), ServiceError> {
    if !auto_approve {
        service
            .store
            .set_person_review(person, ReviewState::Pending)
            .await?;
    }
    Ok(())
}

/// 推断当前人物在亲子关系中的角色。
///
/// 明确传入的角色优先；否则按性别推断。双方性别都未记时默认父亲，
/// 这是录入界面里「先建起来再补」的兜底，不改变数据本身。
pub(super) fn infer_parent_role(
    anchor: &Person,
    co_parent: Option<&Person>,
    requested: Option<ParentRole>,
) -> ParentRole {
    if let Some(role) = requested {
        return role;
    }
    match anchor.profile.sex {
        Sex::Male => ParentRole::Father,
        Sex::Female => ParentRole::Mother,
        Sex::Unknown => match co_parent.map(|person| person.profile.sex) {
            Some(Sex::Male) => ParentRole::Mother,
            _ => ParentRole::Father,
        },
    }
}

/// 配偶双方不能同时是祖先与后代；否则「同代」与「下一代」两个布局约束会打架。
pub(super) async fn ensure_not_ancestor_partners(
    service: &ZupuService,
    genealogy_id: GenealogyId,
    first: PersonId,
    second: PersonId,
) -> Result<(), ServiceError> {
    let links = service.store.kinship_links(genealogy_id).await?;
    if is_ancestor(&links, first, second) || is_ancestor(&links, second, first) {
        return Err(DomainError::PartnershipBetweenAncestors.into());
    }
    Ok(())
}

/// 已经互为配偶的两个人不能再建立父母子女关系。
pub(super) async fn ensure_not_partners(
    service: &ZupuService,
    first: PersonId,
    second: PersonId,
) -> Result<(), ServiceError> {
    let partnerships = service.store.partnerships_for(first).await?;
    if partnerships
        .iter()
        .any(|partnership| partnership.includes(second))
    {
        return Err(DomainError::KinshipBetweenPartners.into());
    }
    Ok(())
}

/// 同一对成员只允许一段伴侣关系。
pub(super) async fn ensure_no_partnership(
    service: &ZupuService,
    first: PersonId,
    second: PersonId,
) -> Result<(), ServiceError> {
    let partnerships = service.store.partnerships_for(first).await?;
    if partnerships
        .iter()
        .any(|partnership| partnership.includes(second))
    {
        return Err(DomainError::DuplicatePartnership.into());
    }
    Ok(())
}
