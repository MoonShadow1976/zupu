use zupu_domain::{DomainError, GenealogyId};

use super::ZupuService;
use crate::error::ServiceError;
use crate::gedcom;
use crate::import::{self, ImportSummary};

impl ZupuService {
    /// 导入一份 GEDCOM。
    ///
    /// `dry_run` 不是调试开关，而是这个功能的一半用处：拿到别人导出的谱，
    /// 先看清会导入多少人、多少处引用坏了、多少人卒年早于生年，再决定要不要落库。
    pub async fn import_gedcom(
        &self,
        genealogy_id: GenealogyId,
        source: &str,
        dry_run: bool,
    ) -> Result<ImportSummary, ServiceError> {
        // 先确认谱存在，否则整批数据会撞外键而不是给出“谱不存在”。
        self.store.genealogy(genealogy_id).await?;

        let (batch, warnings) = import::build(gedcom::parse(source));
        if batch.persons.is_empty() {
            return Err(DomainError::EmptyGedcom.into());
        }
        import::validate(&batch)?;

        let counts = if dry_run {
            batch.counts()
        } else {
            self.store.import(genealogy_id, &batch).await?
        };

        Ok(ImportSummary {
            dry_run,
            counts,
            warnings,
        })
    }
}
