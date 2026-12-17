use zupu_domain::{
    DomainError, KinNode, ParentChild, ParentRole, Person, PersonId, RelationKind, detect_cycle,
    ensure_single_biological_parent,
};

use super::ZupuService;
use super::relation::{
    AddChildOutcome, LinkParentOutcome, ensure_not_partners, infer_parent_role, mark_changed,
    resolve_target, rollback_created,
};
use crate::actor::Actor;
use crate::admin::AdminError;
use crate::error::ServiceError;

impl ZupuService {
    /// 建立一条世系边。
    ///
    /// 校验顺序是「从便宜到贵」：先比谱归属，再看单边合法性，然后查同角色生父唯一，
    /// 最后才加载整图查环。把贵的检查放最后，是因为录谱的人一次只加一条关系，
    /// 而整图遍历在几千人的谱上已经不是免费操作了。
    pub async fn link_parent(
        &self,
        child: PersonId,
        parent: PersonId,
        role: ParentRole,
        kind: RelationKind,
        actor: Actor,
    ) -> Result<ParentChild, ServiceError> {
        let child_person = self.store.person(child).await?;
        let parent_person = self.store.person(parent).await?;
        let candidate = ParentChild {
            parent,
            child,
            role,
            kind,
        };
        self.insert_parent_link(&child_person, &parent_person, candidate, actor)
            .await?;
        Ok(candidate)
    }

    /// 「添加父亲 / 母亲」：目标可以是已有成员，也可以是现场新建的成员。
    pub async fn add_parent(
        &self,
        child: PersonId,
        parent_id: Option<PersonId>,
        new_parent: Option<zupu_domain::PersonProfile>,
        role: ParentRole,
        kind: RelationKind,
        actor: Actor,
    ) -> Result<LinkParentOutcome, ServiceError> {
        let child_person = self.store.person(child).await?;
        if !actor.may_edit(&child_person) {
            return Err(AdminError::OutOfBranch.into());
        }
        let (parent_person, created_person) = resolve_target(
            self,
            child_person.genealogy_id,
            parent_id,
            new_parent,
            actor,
        )
        .await?;

        let link = ParentChild {
            parent: parent_person.id,
            child,
            role,
            kind,
        };
        if let Err(error) = self
            .insert_parent_link(&child_person, &parent_person, link, actor)
            .await
        {
            rollback_created(self, created_person.as_ref()).await;
            return Err(error);
        }

        Ok(LinkParentOutcome {
            parent: parent_person,
            link,
            created_person,
        })
    }

    /// 「更换父亲 / 母亲」：原子替换该角色下的全部父母边。
    ///
    /// 不先删再连，是因为第二步失败就会留下一个没有父亲的孩子；
    /// 存储层在同一个事务里删旧边、插新边，失败时两边都保持原状。
    pub async fn replace_parent(
        &self,
        child: PersonId,
        parent_id: Option<PersonId>,
        new_parent: Option<zupu_domain::PersonProfile>,
        role: ParentRole,
        kind: RelationKind,
        actor: Actor,
    ) -> Result<LinkParentOutcome, ServiceError> {
        let child_person = self.store.person(child).await?;
        if !actor.may_edit(&child_person) {
            return Err(AdminError::OutOfBranch.into());
        }
        let (parent_person, created_person) = resolve_target(
            self,
            child_person.genealogy_id,
            parent_id,
            new_parent,
            actor,
        )
        .await?;

        let candidate = ParentChild {
            parent: parent_person.id,
            child,
            role,
            kind,
        };
        if let Err(error) = self
            .replace_parent_link(&child_person, &parent_person, candidate, actor)
            .await
        {
            rollback_created(self, created_person.as_ref()).await;
            return Err(error);
        }

        Ok(LinkParentOutcome {
            parent: parent_person,
            link: candidate,
            created_person,
        })
    }

    /// 「添加子女」：可同时连上另一位家长，目标可以是已有成员或现场新建成员。
    pub async fn add_child(
        &self,
        parent: PersonId,
        child_id: Option<PersonId>,
        new_child: Option<zupu_domain::PersonProfile>,
        co_parent_id: Option<PersonId>,
        role: Option<ParentRole>,
        kind: RelationKind,
        actor: Actor,
    ) -> Result<AddChildOutcome, ServiceError> {
        let anchor = self.store.person(parent).await?;
        if !actor.may_edit(&anchor) {
            return Err(AdminError::OutOfBranch.into());
        }

        let co_parent = match co_parent_id {
            Some(id) => {
                if id == parent {
                    return Err(DomainError::SelfKinship.into());
                }
                let person = self.store.person(id).await?;
                if person.genealogy_id != anchor.genealogy_id {
                    return Err(DomainError::CrossGenealogy.into());
                }
                if !actor.may_edit(&person) {
                    return Err(AdminError::OutOfBranch.into());
                }
                Some(person)
            }
            None => None,
        };

        let (child, created_person) =
            resolve_target(self, anchor.genealogy_id, child_id, new_child, actor).await?;
        if child.id == anchor.id || co_parent.as_ref().is_some_and(|other| other.id == child.id) {
            rollback_created(self, created_person.as_ref()).await;
            return Err(DomainError::SelfKinship.into());
        }

        let anchor_role = infer_parent_role(&anchor, co_parent.as_ref(), role);
        let mut candidates = vec![ParentChild {
            parent: anchor.id,
            child: child.id,
            role: anchor_role,
            kind,
        }];
        if let Some(other) = &co_parent {
            candidates.push(ParentChild {
                parent: other.id,
                child: child.id,
                role: anchor_role.opposite(),
                kind,
            });
        }

        if let Err(error) = self.insert_child_links(&child, &candidates, actor).await {
            rollback_created(self, created_person.as_ref()).await;
            return Err(error);
        }

        let child = self.store.person(child.id).await?;
        // 回读后的 child 才带着继承到的房与最新审核状态；新建时返回它，别返回连关系前的快照。
        let created_person = created_person.map(|_| child.clone());
        Ok(AddChildOutcome {
            child,
            links: candidates,
            created_person,
        })
    }

    /// 解除一条世系边。
    ///
    /// 录错父母是最常见的错误（把祖孙接反、把兄弟认成父子），
    /// 没有删边就只能删人重录，而删人会连带删掉他名下的事件。
    pub async fn unlink_parent(
        &self,
        child: PersonId,
        parent: PersonId,
        role: ParentRole,
        actor: Actor,
    ) -> Result<(), ServiceError> {
        let child_person = self.store.person(child).await?;
        if !actor.may_edit(&child_person) {
            return Err(AdminError::OutOfBranch.into());
        }
        // 只看 (parent, child, role) 是否存在，kind 不参与匹配——主键本来也不含 kind。
        let exists = self
            .store
            .parents_of(child)
            .await?
            .iter()
            .any(|existing| existing.parent == parent && existing.role == role);
        if !exists {
            let parent_person = self.store.person(parent).await?;
            return Err(DomainError::ImportInconsistent(format!(
                "「{}」与「{}」之间没有这条关系",
                child_person.profile.name, parent_person.profile.name
            ))
            .into());
        }

        self.store
            .delete_kinship(&ParentChild {
                parent,
                child,
                role,
                kind: RelationKind::Biological,
            })
            .await?;
        mark_changed(self, child, actor.auto_approve()).await?;
        Ok(())
    }

    pub async fn parents_of(&self, id: PersonId) -> Result<Vec<ParentChild>, ServiceError> {
        self.store.person(id).await?;
        Ok(self.store.parents_of(id).await?)
    }

    /// 整部谱的世系边。
    ///
    /// 世系图的绘制需要全量边才能算出层级；按人逐条取会让前端做 N 次请求，
    /// 而一部族谱的边数在千人规模下也只是万级，一次取完更简单。
    pub async fn kinship_links(
        &self,
        genealogy_id: zupu_domain::GenealogyId,
    ) -> Result<Vec<ParentChild>, ServiceError> {
        self.store.genealogy(genealogy_id).await?;
        Ok(self.store.kinship_links(genealogy_id).await?)
    }

    pub async fn children_of(&self, id: PersonId) -> Result<Vec<ParentChild>, ServiceError> {
        self.store.person(id).await?;
        Ok(self.store.children_of(id).await?)
    }

    pub async fn ancestors_of(
        &self,
        id: PersonId,
        depth: Option<u32>,
    ) -> Result<Vec<KinNode>, ServiceError> {
        self.store.person(id).await?;
        Ok(self
            .store
            .ancestors_of(id, Self::clamp_depth(depth))
            .await?)
    }

    pub async fn descendants_of(
        &self,
        id: PersonId,
        depth: Option<u32>,
    ) -> Result<Vec<KinNode>, ServiceError> {
        self.store.person(id).await?;
        Ok(self
            .store
            .descendants_of(id, Self::clamp_depth(depth))
            .await?)
    }

    /// 插入一条父母边；调用方已完成目标解析，这里负责图规则与写库。
    async fn insert_parent_link(
        &self,
        child_person: &Person,
        parent_person: &Person,
        candidate: ParentChild,
        actor: Actor,
    ) -> Result<(), ServiceError> {
        if child_person.genealogy_id != parent_person.genealogy_id {
            return Err(DomainError::CrossGenealogy.into());
        }
        if !actor.may_edit(child_person) || !actor.may_edit(parent_person) {
            return Err(AdminError::OutOfBranch.into());
        }
        candidate.validate()?;
        ensure_not_partners(self, candidate.child, candidate.parent).await?;

        let existing = self.store.parents_of(candidate.child).await?;
        // 同一个人不能既是父亲又是母亲：先拦在应用层，避免前端把母亲选成父亲。
        if existing
            .iter()
            .any(|link| link.parent == candidate.parent && link.role != candidate.role)
        {
            return Err(DomainError::ParentInBothRoles.into());
        }
        ensure_single_biological_parent(&existing, &candidate)?;

        let mut proposed = self.store.kinship_links(child_person.genealogy_id).await?;
        if proposed.iter().any(|link| {
            link.parent == candidate.parent
                && link.child == candidate.child
                && link.role == candidate.role
        }) {
            return Err(DomainError::DuplicateKinship {
                parent: candidate.parent.raw(),
                child: candidate.child.raw(),
            }
            .into());
        }
        proposed.push(candidate);
        detect_cycle(&proposed)?;

        self.store.insert_kinship(&candidate).await?;
        self.inherit_branch(candidate.child, candidate.parent)
            .await?;
        mark_changed(self, candidate.child, actor.auto_approve()).await?;
        Ok(())
    }

    /// 替换某角色下的全部父母边。
    async fn replace_parent_link(
        &self,
        child_person: &Person,
        parent_person: &Person,
        candidate: ParentChild,
        actor: Actor,
    ) -> Result<(), ServiceError> {
        if child_person.genealogy_id != parent_person.genealogy_id {
            return Err(DomainError::CrossGenealogy.into());
        }
        if !actor.may_edit(child_person) || !actor.may_edit(parent_person) {
            return Err(AdminError::OutOfBranch.into());
        }
        candidate.validate()?;
        ensure_not_partners(self, candidate.child, candidate.parent).await?;

        let mut proposed: Vec<ParentChild> = self
            .store
            .kinship_links(child_person.genealogy_id)
            .await?
            .into_iter()
            .filter(|link| !(link.child == candidate.child && link.role == candidate.role))
            .collect();
        if proposed.iter().any(|link| {
            link.parent == candidate.parent
                && link.child == candidate.child
                && link.role != candidate.role
        }) {
            return Err(DomainError::ParentInBothRoles.into());
        }
        ensure_single_biological_parent(&proposed, &candidate)?;
        proposed.push(candidate);
        detect_cycle(&proposed)?;

        self.store.replace_kinship(&candidate).await?;
        self.inherit_branch(candidate.child, candidate.parent)
            .await?;
        mark_changed(self, candidate.child, actor.auto_approve()).await?;
        Ok(())
    }

    /// 同时写入一个或多个亲子边；新建子女失败时会由调用方清理人物。
    ///
    /// 先把全部候选边放进整图做一次校验，再逐条写库。两条边里第二条几乎不可能
    /// 在预检通过后失败；万一失败，回滚已插入的边，不留下半对父母。
    async fn insert_child_links(
        &self,
        child: &Person,
        candidates: &[ParentChild],
        actor: Actor,
    ) -> Result<(), ServiceError> {
        let existing = self.store.parents_of(child.id).await?;
        let mut proposed = self.store.kinship_links(child.genealogy_id).await?;

        for candidate in candidates {
            candidate.validate()?;
            if candidate.child != child.id {
                return Err(DomainError::ImportInconsistent(
                    "候选亲子边与目标孩子不一致".to_owned(),
                )
                .into());
            }
            let parent = self.store.person(candidate.parent).await?;
            if parent.genealogy_id != child.genealogy_id {
                return Err(DomainError::CrossGenealogy.into());
            }
            if !actor.may_edit(&parent) || !actor.may_edit(child) {
                return Err(AdminError::OutOfBranch.into());
            }
            ensure_not_partners(self, candidate.child, candidate.parent).await?;
            if proposed.iter().any(|link| {
                link.parent == candidate.parent
                    && link.child == candidate.child
                    && link.role != candidate.role
            }) {
                return Err(DomainError::ParentInBothRoles.into());
            }
            ensure_single_biological_parent(&existing, candidate)?;
            if proposed.iter().any(|link| {
                link.parent == candidate.parent
                    && link.child == candidate.child
                    && link.role == candidate.role
            }) {
                return Err(DomainError::DuplicateKinship {
                    parent: candidate.parent.raw(),
                    child: candidate.child.raw(),
                }
                .into());
            }
            proposed.push(*candidate);
        }
        detect_cycle(&proposed)?;

        let mut inserted = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            match self.store.insert_kinship(candidate).await {
                Ok(()) => inserted.push(*candidate),
                Err(error) => {
                    for link in &inserted {
                        let _ = self.store.delete_kinship(link).await;
                    }
                    return Err(error.into());
                }
            }
        }

        for candidate in candidates {
            self.inherit_branch(candidate.child, candidate.parent)
                .await?;
        }
        mark_changed(self, child.id, actor.auto_approve()).await?;
        Ok(())
    }
}
