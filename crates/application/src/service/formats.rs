//! 数据交换用例：GEDCOM / CSV / TXT 导出，GEDCOM / CSV 导入。
//!
//! 这一层只做编排：读快照、解析格式、校验、落库；格式规则与纯函数在 `crate::formats`
//! 与 `crate::gedcom` 里，不在这里重复。

use zupu_domain::{DomainError, GenealogyId};

use super::ZupuService;
use crate::error::ServiceError;
use crate::formats::{
    self, ExportFile, ExportFormat, ImportFormat, unsupported_export_message,
    unsupported_import_message,
};
use crate::import::{self, ImportSummary};

impl ZupuService {
    /// 按格式导出一部谱。
    ///
    /// - `gedcom`：走既有完整导出（事件、关系性质、坐标都在）；
    /// - `csv`：表格交换，UTF-8 BOM，一行一人（细节见 `formats::export_csv`）；
    /// - `txt`：仅供阅读的谱书读本（不承载导入）。
    ///
    /// 未知格式返回域错误（HTTP 层会先用 `ExportFormat::parse` 判成 400）；
    /// 谱不存在则沿用 `StoreError::NotFound` → 404。
    pub async fn export_data(
        &self,
        genealogy_id: GenealogyId,
        format: &str,
    ) -> Result<ExportFile, ServiceError> {
        let Some(parsed) = ExportFormat::parse(format) else {
            return Err(DomainError::ImportInconsistent(unsupported_export_message(format)).into());
        };

        let body = match parsed {
            ExportFormat::Gedcom => self.export_gedcom(genealogy_id).await?,
            ExportFormat::Csv => {
                let snapshot = self.export_snapshot(genealogy_id).await?;
                formats::export_csv(snapshot.as_data())
            }
            ExportFormat::Txt => {
                let snapshot = self.export_snapshot(genealogy_id).await?;
                formats::export_txt(snapshot.as_data())
            }
        };

        Ok(ExportFile {
            content_type: parsed.content_type(),
            filename: parsed.filename(genealogy_id),
            body,
        })
    }

    /// 按格式导入一份谱：`gedcom` 或 `csv`。
    ///
    /// `dry_run` 只解析 + 校验 + 统计，不落库；两种格式在试运行与正式导入时
    /// 走完全相同的校验路径，所以试运行通过而正式导入被拒的情况只可能来自存储层。
    /// TXT 只导出，这里与未知格式一样报错（HTTP 层会先判成 400）。
    pub async fn import_data(
        &self,
        genealogy_id: GenealogyId,
        format: &str,
        source: &str,
        dry_run: bool,
    ) -> Result<ImportSummary, ServiceError> {
        let Some(parsed) = ImportFormat::parse(format) else {
            return Err(DomainError::ImportInconsistent(unsupported_import_message(format)).into());
        };

        match parsed {
            // GEDCOM 的解析/装配/校验/落库沿用既有用例，不复制第二套。
            ImportFormat::Gedcom => self.import_gedcom(genealogy_id, source, dry_run).await,
            ImportFormat::Csv => {
                // 与 GEDCOM 导入一致：先确认谱存在，否则坏 id 会撞外键变成 500。
                self.store.genealogy(genealogy_id).await?;

                let (batch, warnings) = formats::parse_csv(source)?;
                if batch.persons.is_empty() {
                    // 只有表头、或所有行都因空姓名被跳过：给一句明确原因，不留一个 0 人的“成功”。
                    let hint = warnings
                        .first()
                        .map(|warning| format!("（{warning}）"))
                        .unwrap_or_default();
                    return Err(DomainError::ImportInconsistent(format!(
                        "CSV 文件中没有任何有效的人物记录{hint}"
                    ))
                    .into());
                }
                // 结构性错误（成环、同人既父又母、配偶是直系血亲等）整体拒绝，沿用同一校验。
                import::validate(&batch)?;

                let counts = if dry_run {
                    // 试运行不调用 Store::import；counts 与正式导入同一算法（batch.counts）。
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
    }
}
