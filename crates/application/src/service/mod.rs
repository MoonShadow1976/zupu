mod branch;
mod event;
mod export;
mod feedback;
mod formats;
mod genealogy;
mod import;
mod kinship;
mod partnership;
mod person;
mod place;
mod relation;
mod story;

use std::sync::Arc;

use crate::ports::Store;

pub use place::GeocodeReport;
pub use relation::{AddChildOutcome, AddSpouseOutcome, LinkParentOutcome};

/// 世系查询默认上溯/下探的层数。
///
/// 取 8 是因为中文族谱的世系表常见“五世一图”，8 层足以覆盖一次浏览，
/// 更深的查询要求调用方显式声明——默认值不该把整部谱捞出来。
pub const DEFAULT_DEPTH: u32 = 8;

/// 递归查询的硬上限。SQLite 的递归 CTE 没有天然护栏，
/// 一旦数据里有意外的长链，不设上限的查询会把内存吃光。
pub const MAX_DEPTH: u32 = 32;

/// 用例入口。所有对外操作都是它的方法，实现按主题拆在 `service/` 下的各文件里。
pub struct ZupuService {
    store: Arc<dyn Store>,
}

impl ZupuService {
    pub fn new(store: Arc<dyn Store>) -> Self {
        Self { store }
    }

    pub(crate) fn clamp_depth(depth: Option<u32>) -> u32 {
        depth.unwrap_or(DEFAULT_DEPTH).clamp(1, MAX_DEPTH)
    }
}
