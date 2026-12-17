use zupu_domain::{Event, EventProfile, GenealogyId, Person, PersonId, PersonProfile, ReviewState};

use super::ZupuService;
use crate::actor::Actor;
use crate::admin::AdminError;
use crate::error::ServiceError;

impl ZupuService {
    /// 录入成员。
    ///
    /// 审核状态与归属房都由操作者决定：族长录的直接核可，分房编辑录的直接归本房。
    pub async fn create_person(
        &self,
        genealogy_id: GenealogyId,
        mut profile: PersonProfile,
        actor: Actor,
    ) -> Result<Person, ServiceError> {
        self.store.genealogy(genealogy_id).await?;
        // 名讳前后的空白几乎总是粘贴带来的，留着会让“刘德明”和“刘德明 ”变成两个人。
        profile.name = profile.name.trim().to_owned();
        profile.validate()?;

        let mut person = self
            .store
            .insert_person(
                genealogy_id,
                &profile,
                ReviewState::for_actor(actor.auto_approve()),
            )
            .await?;
        // 分房编辑新录的人直接归本房，否则他会落在"未归房"，连录入者自己也动不了。
        if let Some(branch) = actor.branch {
            person = self
                .store
                .set_person_branch(person.id, Some(branch))
                .await?;
        }
        Ok(person)
    }

    pub async fn person(&self, id: PersonId) -> Result<Person, ServiceError> {
        Ok(self.store.person(id).await?)
    }

    pub async fn persons(&self, genealogy_id: GenealogyId) -> Result<Vec<Person>, ServiceError> {
        self.store.genealogy(genealogy_id).await?;
        Ok(self.store.persons_of(genealogy_id).await?)
    }

    pub async fn update_person(
        &self,
        id: PersonId,
        mut profile: PersonProfile,
        actor: Actor,
    ) -> Result<Person, ServiceError> {
        let existing = self.store.person(id).await?;
        if !actor.may_edit(&existing) {
            return Err(AdminError::OutOfBranch.into());
        }

        profile.name = profile.name.trim().to_owned();
        profile.validate()?;
        // 编辑改动一条已核可的记录，它会退回未审核：改动本身就需要重新看一眼。
        Ok(self
            .store
            .update_person(id, &profile, ReviewState::for_actor(actor.auto_approve()))
            .await?)
    }

    /// 核可一个人——连同他名下的事件一起。
    ///
    /// 人和事是一起被审核的：单独核可一条"迁居"而不核可他本人很别扭，
    /// 而分开操作只会让族长多点几次。
    pub async fn approve_person(&self, id: PersonId) -> Result<Person, ServiceError> {
        let person = self
            .store
            .set_person_review(id, ReviewState::Approved)
            .await?;
        self.store
            .set_events_review(id, ReviewState::Approved)
            .await?;
        Ok(person)
    }

    /// 删除成员。世系边与事件靠外键 ON DELETE CASCADE 一并清掉。
    pub async fn delete_person(&self, id: PersonId) -> Result<(), ServiceError> {
        Ok(self.store.delete_person(id).await?)
    }

    pub async fn add_event(
        &self,
        person_id: PersonId,
        profile: EventProfile,
        actor: Actor,
    ) -> Result<Event, ServiceError> {
        // 事件的谱归属取自其宿主成员，而不是让调用方再传一次：
        // 同一个值有两个来源时，早晚会出现两者不一致的记录。
        let person = self.store.person(person_id).await?;
        if !actor.may_edit(&person) {
            return Err(AdminError::OutOfBranch.into());
        }
        profile.validate()?;
        let event = self
            .store
            .insert_event(
                person.genealogy_id,
                person_id,
                &profile,
                ReviewState::for_actor(actor.auto_approve()),
            )
            .await?;
        // 事件是人物审阅的一部分：编辑给已核可的人记了一件事，人物本身也要退回待审，
        // 否则这条待审事件没有核可入口（详情横幅与顶栏待审数都看人物的 review）。
        super::relation::mark_changed(self, person_id, actor.auto_approve()).await?;
        Ok(event)
    }

    pub async fn events_of(&self, person_id: PersonId) -> Result<Vec<Event>, ServiceError> {
        // 先查人再查事件，是为了让“没有这个成员”返回 404 而不是空数组。
        self.store.person(person_id).await?;
        let mut events = self.store.events_of(person_id).await?;
        // 事件明细（详情页时间线）与故事地图用同一套时间顺序；无日期排最后。
        events.sort_by_key(|event| {
            (
                event
                    .profile
                    .date
                    .as_ref()
                    .map_or(i64::MAX, |date| date.sort_key()),
                event.profile.story_order,
                event.id.raw(),
            )
        });
        Ok(events)
    }
}
