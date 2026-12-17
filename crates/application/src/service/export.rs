use zupu_domain::{Event, Genealogy, GenealogyId, ParentChild, Partnership, Person, Place};

use super::ZupuService;
use crate::error::ServiceError;
use crate::formats::ExportData;
use crate::gedcom::{self, ExportInput};

/// 一次导出所需的全谱快照。
///
/// GEDCOM、CSV、TXT 三种格式共用这一次读取：分别去查库不仅可能让同一份导出读到
/// 不同时刻的数据，也让“导出到一半失败”之类的问题更难排查。
pub(super) struct ExportSnapshot {
    pub(super) genealogy: Genealogy,
    pub(super) persons: Vec<Person>,
    pub(super) links: Vec<ParentChild>,
    pub(super) partnerships: Vec<Partnership>,
    pub(super) places: Vec<Place>,
    pub(super) events: Vec<Event>,
}

impl ExportSnapshot {
    /// GEDCOM 导出器要的借用视图。
    pub(super) fn as_gedcom(&self) -> ExportInput<'_> {
        ExportInput {
            genealogy: &self.genealogy,
            persons: &self.persons,
            links: &self.links,
            partnerships: &self.partnerships,
            places: &self.places,
            events: &self.events,
        }
    }

    /// CSV / TXT 导出器要的借用视图（字段与 GEDCOM 相同，但属于 formats 自己的类型）。
    pub(super) fn as_data(&self) -> ExportData<'_> {
        ExportData {
            genealogy: &self.genealogy,
            persons: &self.persons,
            links: &self.links,
            partnerships: &self.partnerships,
            places: &self.places,
            events: &self.events,
        }
    }
}

impl ZupuService {
    /// 一次取全整部谱的六份数据。导出是只读快照，不在这里做任何格式判断。
    pub(super) async fn export_snapshot(
        &self,
        genealogy_id: GenealogyId,
    ) -> Result<ExportSnapshot, ServiceError> {
        Ok(ExportSnapshot {
            genealogy: self.store.genealogy(genealogy_id).await?,
            persons: self.store.persons_of(genealogy_id).await?,
            links: self.store.kinship_links(genealogy_id).await?,
            partnerships: self.store.partnerships_of(genealogy_id).await?,
            places: self.store.places_of(genealogy_id).await?,
            events: self.store.events_of_genealogy(genealogy_id).await?,
        })
    }

    /// 把一部谱导成 GEDCOM 文本。
    ///
    /// 五份数据一次取全再交给纯函数渲染：导出这件事不该一边查库一边拼字符串，
    /// 那样既没法单测，也无法把整份输出当成一个原子快照。
    pub async fn export_gedcom(&self, genealogy_id: GenealogyId) -> Result<String, ServiceError> {
        let snapshot = self.export_snapshot(genealogy_id).await?;
        Ok(gedcom::export(&snapshot.as_gedcom()))
    }
}
