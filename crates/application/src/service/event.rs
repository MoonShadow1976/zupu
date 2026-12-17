use zupu_domain::{Event, EventId, EventProfile, ReviewState};

use super::ZupuService;
use crate::actor::Actor;
use crate::admin::AdminError;
use crate::error::ServiceError;

impl ZupuService {
    /// 整体替换事件内容。
    ///
    /// 和成员一样用整体替换而不是打补丁：`EventProfile` 里的可选字段区分不了
    /// “不改”和“清空”，要支持部分更新就得再引一层补丁类型，而事件编辑本来就是一次填完的表格。
    pub async fn update_event(
        &self,
        id: EventId,
        profile: EventProfile,
        actor: Actor,
    ) -> Result<Event, ServiceError> {
        let existing = self.store.event(id).await?;
        let person = self.store.person(existing.person_id).await?;
        if !actor.may_edit(&person) {
            return Err(AdminError::OutOfBranch.into());
        }
        profile.validate()?;
        let event = self
            .store
            .update_event(id, &profile, ReviewState::for_actor(actor.auto_approve()))
            .await?;
        // 编辑改了事件内容，宿主人物同样退回待审，族长才能在人物详情里一键核可。
        super::relation::mark_changed(self, person.id, actor.auto_approve()).await?;
        Ok(event)
    }

    pub async fn delete_event(&self, id: EventId, actor: Actor) -> Result<(), ServiceError> {
        let existing = self.store.event(id).await?;
        let person = self.store.person(existing.person_id).await?;
        if !actor.may_edit(&person) {
            return Err(AdminError::OutOfBranch.into());
        }
        self.store.delete_event(id).await?;
        super::relation::mark_changed(self, person.id, actor.auto_approve()).await?;
        Ok(())
    }
}
