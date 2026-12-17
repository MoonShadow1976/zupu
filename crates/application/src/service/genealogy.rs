use zupu_domain::{Genealogy, GenealogyId, GenealogyProfile, Place, PlaceProfile};

use super::ZupuService;
use crate::error::ServiceError;

impl ZupuService {
    pub async fn create_genealogy(
        &self,
        profile: GenealogyProfile,
    ) -> Result<Genealogy, ServiceError> {
        profile.validate()?;
        Ok(self.store.insert_genealogy(&profile).await?)
    }

    pub async fn genealogy(&self, id: GenealogyId) -> Result<Genealogy, ServiceError> {
        Ok(self.store.genealogy(id).await?)
    }

    /// 全部谱。空列表就是"还没建谱"——前端据此转去建谱界面。
    pub async fn genealogies(&self) -> Result<Vec<Genealogy>, ServiceError> {
        Ok(self.store.genealogies().await?)
    }

    pub async fn create_place(
        &self,
        genealogy_id: GenealogyId,
        mut profile: PlaceProfile,
    ) -> Result<Place, ServiceError> {
        // 先确认谱存在：否则外键失败会被报成“存储出错”，
        // 而真正的原因是调用方把谱 id 写错了。
        self.store.genealogy(genealogy_id).await?;
        // 交互录入时用户通常只填地名；能离线定位就顺手补上坐标，
        // 免得刚建的地点永远是一枚没有坐标的图钉。显式给出的坐标不会被覆盖。
        profile.normalize();
        super::place::auto_locate(&mut profile);
        profile.validate()?;
        Ok(self.store.insert_place(genealogy_id, &profile).await?)
    }

    pub async fn places_of(&self, genealogy_id: GenealogyId) -> Result<Vec<Place>, ServiceError> {
        self.store.genealogy(genealogy_id).await?;
        Ok(self.store.places_of(genealogy_id).await?)
    }
}
