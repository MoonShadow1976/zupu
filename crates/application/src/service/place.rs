use serde::Serialize;
use zupu_domain::{GenealogyId, Place, PlaceId, PlaceProfile};

use super::ZupuService;
use crate::error::ServiceError;
use crate::geocode;

#[derive(Debug, Clone, Serialize)]
pub struct GeocodeReport {
    pub dry_run: bool,
    /// 本次补上坐标的地点。
    pub resolved: Vec<String>,
    /// 认不出来的地点。列出来而不是只报个数，是因为这些正是需要人工补坐标的。
    pub unresolved: Vec<String>,
}

impl ZupuService {
    /// 输入即得地点：已有同名地点直接复用，否则创建并尝试离线定位。
    ///
    /// 表单里出生地、事件地点都是「省市区级联 + 详细地址 + 可选地图选点」，
    /// 这里按 `historical_name` 去重。旧地名（如"江西吉安府庐陵县"）原样保留为别名，
    /// 行政区码只用于新式标准地名与地图高亮，两者可以共存。
    pub async fn resolve_place(
        &self,
        genealogy_id: GenealogyId,
        mut profile: PlaceProfile,
    ) -> Result<Place, ServiceError> {
        self.store.genealogy(genealogy_id).await?;
        profile.normalize();
        profile.validate()?;

        if let Some(existing) = self
            .store
            .places_of(genealogy_id)
            .await?
            .into_iter()
            .find(|place| place.profile.historical_name == profile.historical_name)
        {
            return Ok(existing);
        }

        auto_locate(&mut profile);
        Ok(self.store.insert_place(genealogy_id, &profile).await?)
    }

    /// 给还没有坐标的地点补上省级坐标。
    ///
    /// 只处理完全没有坐标的地点：人工补过的县级/村级坐标比省级质心可信得多，
    /// 不能被一次批量操作冲掉——那种“帮你优化”反而是数据事故。
    pub async fn geocode_places(
        &self,
        genealogy_id: GenealogyId,
        dry_run: bool,
    ) -> Result<GeocodeReport, ServiceError> {
        self.store.genealogy(genealogy_id).await?;
        let places = self.store.places_of(genealogy_id).await?;

        let mut report = GeocodeReport {
            dry_run,
            resolved: Vec::new(),
            unresolved: Vec::new(),
        };

        for mut place in places {
            let Some(fix) = geocode::locate(&place.profile.historical_name) else {
                report.unresolved.push(place.profile.historical_name);
                continue;
            };

            // 只往更准的方向升级：人工标过的县级/村级坐标不会被地级覆盖，
            // 而"当年只到省"的记录能在换到更好的地名库之后自动变准。
            if fix.precision.as_i64() <= place.profile.precision.as_i64() {
                continue;
            }

            place.profile.lat = Some(fix.lat);
            place.profile.lng = Some(fix.lng);
            place.profile.precision = fix.precision;
            if !dry_run {
                self.store.update_place(place.id, &place.profile).await?;
            }
            report.resolved.push(place.profile.historical_name);
        }

        Ok(report)
    }

    /// 手工改地点。机器认不出来的地名，最终还是要靠人补。
    pub async fn update_place(
        &self,
        id: PlaceId,
        mut profile: PlaceProfile,
    ) -> Result<Place, ServiceError> {
        profile.normalize();
        profile.validate()?;
        Ok(self.store.update_place(id, &profile).await?)
    }
}

/// 没给坐标时尝试用内置地名库定位；人工坐标一律不覆盖。
pub(super) fn auto_locate(profile: &mut PlaceProfile) {
    if profile.lat.is_some() || profile.lng.is_some() {
        return;
    }
    if let Some(fix) = geocode::locate(&profile.historical_name) {
        profile.lat = Some(fix.lat);
        profile.lng = Some(fix.lng);
        profile.precision = fix.precision;
    }
}
