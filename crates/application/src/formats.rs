//! CSV 与 TXT 两种“非 GEDCOM”格式，以及格式枚举 / 导出文件描述。
//!
//! 三者的分工：
//! - GEDCOM：完整往返，事件、关系性质、坐标都在；见 [`crate::gedcom`]。
//! - CSV：表格交换。一行一人，列固定。它**不承载**自定义事件、关系性质（过继/继/抚养）、
//!   配偶关系类型（离异/分居/伴侣）、坐标与行政区，也不承载 `PartialDate.approximate`。
//!   这些损失是格式取舍，不是遗漏；需要完整往返请用 GEDCOM。
//! - TXT：给人读的谱书读本，只导出、不导入。
//!
//! 本模块全是纯函数，不碰 Store / HTTP；用例编排见 `service/formats.rs`。

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use zupu_domain::{
    CoordPrecision, DomainError, Event, Genealogy, GenealogyId, ParentChild, ParentRole,
    PartialDate, Partnership, PartnershipKind, Person, PersonId, Place, PlaceId, PlaceProfile,
    RelationKind, Sex,
};

use crate::import::{ImportBatch, ImportLink, ImportPartnership, ImportPerson};

/// CSV 表头，顺序即导出列顺序；导入按表头名识别，与顺序无关。
pub const CSV_COLUMNS: [&str; 23] = [
    "编号",
    "姓名",
    "性别",
    "世次",
    "字辈",
    "排行",
    "字",
    "号",
    "出生年",
    "出生月",
    "出生日",
    "出生纪年",
    "出生地",
    "去世年",
    "去世月",
    "去世日",
    "去世纪年",
    "去世地",
    "安葬地",
    "简介",
    "父亲",
    "母亲",
    "配偶",
];

/// TXT 读本里分隔谱头与人物段落的横线。
const TXT_RULE: &str = "════════════════════════════════════════════════════════════";

// ---------------------------------------------------------------------------
// 格式枚举与导出文件
// ---------------------------------------------------------------------------

/// 导出的目标格式。`gedcom` / `csv` / `txt` 既是路由参数，也是附件扩展名。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Gedcom,
    Csv,
    Txt,
}

impl ExportFormat {
    /// 解析路由参数。大小写与首尾空白不敏感；其余写法一律视为未知格式。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "gedcom" => Some(Self::Gedcom),
            "csv" => Some(Self::Csv),
            "txt" => Some(Self::Txt),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Gedcom => "gedcom",
            Self::Csv => "csv",
            Self::Txt => "txt",
        }
    }

    /// 响应 `Content-Type`。三种都显式带 `charset=utf-8`：
    /// 不带时，部分工具会把中文当 Latin-1，CSV 在 Excel 里尤其明显。
    pub const fn content_type(self) -> &'static str {
        match self {
            Self::Gedcom | Self::Txt => "text/plain; charset=utf-8",
            Self::Csv => "text/csv; charset=utf-8",
        }
    }

    /// 附件名 `zupu-{id}.{gedcom|csv|txt}`（注意 GEDCOM 用 `.gedcom` 而不是旧版的 `.ged`）。
    pub fn filename(self, genealogy_id: GenealogyId) -> String {
        format!("zupu-{genealogy_id}.{}", self.as_str())
    }
}

/// 导入的源格式。TXT 只导出，所以刻意不在这里出现。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportFormat {
    Gedcom,
    Csv,
}

impl ImportFormat {
    /// 解析路由参数。`txt` 返回 `None`，由调用方给出“仅支持导出”的专门提示。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "gedcom" => Some(Self::Gedcom),
            "csv" => Some(Self::Csv),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Gedcom => "gedcom",
            Self::Csv => "csv",
        }
    }
}

/// 给 HTTP 层直接放进 400 响应体的提示；service 层也复用同一句，避免两处口径不一致。
pub fn unsupported_export_message(raw: &str) -> String {
    let raw = raw.trim();
    let shown = if raw.is_empty() { "（空）" } else { raw };
    format!("不支持的数据格式：{shown}（导出支持 gedcom、csv、txt）")
}

/// 给 HTTP 层直接放进 400 响应体的提示；`txt` 单独说明“只导出”。
pub fn unsupported_import_message(raw: &str) -> String {
    let raw = raw.trim();
    if raw.eq_ignore_ascii_case("txt") {
        return "TXT 是仅供阅读的导出格式，不支持导入；请使用 gedcom 或 csv".to_owned();
    }
    let shown = if raw.is_empty() { "（空）" } else { raw };
    format!("不支持的数据格式：{shown}（导入支持 gedcom、csv）")
}

/// 一次导出的完整响应描述，HTTP 层照着填响应头与正文即可。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportFile {
    /// 完整的 `Content-Type`（含 charset）。
    pub content_type: &'static str,
    /// 附件文件名，如 `zupu-1.csv`。只含数字与固定扩展名，可安全放进 `Content-Disposition`。
    pub filename: String,
    pub body: String,
}

/// 导出所需的整部谱快照（借用）。
///
/// 与 `gedcom::ExportInput` 形状一致，但独立命名：CSV/TXT 不应被 GEDCOM 的
/// 字段调整牵着走。三种格式拿到的是同一次读取的快照（见 `service/export.rs`）。
#[derive(Debug, Clone, Copy)]
pub struct ExportData<'a> {
    pub genealogy: &'a Genealogy,
    pub persons: &'a [Person],
    pub links: &'a [ParentChild],
    pub partnerships: &'a [Partnership],
    pub places: &'a [Place],
    pub events: &'a [Event],
}

// ---------------------------------------------------------------------------
// 公共小工具
// ---------------------------------------------------------------------------

/// 地点展示名：`historical_name` → `modern_name` → 行政区链 + 详细地址。
///
/// 正常入库的数据经 `PlaceProfile::normalize()` 后 `historical_name` 已补齐；
/// 这里仍做回退，是为了兼容规范前的老记录，以及任何绕开 normalize 的只读路径。
pub fn place_display_name(profile: &PlaceProfile) -> String {
    let historical = profile.historical_name.trim();
    if !historical.is_empty() {
        return historical.to_owned();
    }
    if let Some(modern) = profile.modern_name.as_deref() {
        let modern = modern.trim();
        if !modern.is_empty() {
            return modern.to_owned();
        }
    }
    // `admin_chain()` 已按 省+市+区县+detail 拼好，并处理了直辖市合成名重复。
    profile.admin_chain().trim().to_owned()
}

fn non_empty_trimmed(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty()).then_some(value)
}

fn sex_label(sex: Sex) -> &'static str {
    match sex {
        Sex::Male => "男",
        Sex::Female => "女",
        Sex::Unknown => "未记",
    }
}

/// 导入时接受 `male/female/unknown/M/F/男/女/未记`（忽略大小写与空白）。
/// 空单元格是“未填”，直接按未记处理且不告警；其余无法识别的值由调用方告警。
fn parse_sex_cell(raw: &str) -> Option<Sex> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "unknown" | "u" | "未记" | "未知" | "不详" => Some(Sex::Unknown),
        "m" | "male" | "男" => Some(Sex::Male),
        "f" | "female" | "女" => Some(Sex::Female),
        _ => None,
    }
}

/// 亲子关系性质的中文后缀；亲生不写后缀（最常用，写出来只会让正文变吵）。
fn relation_suffix(kind: RelationKind) -> &'static str {
    match kind {
        RelationKind::Biological => "",
        RelationKind::Adopted => "过继",
        RelationKind::Step => "继",
        RelationKind::Foster => "抚养",
    }
}

/// 同角色出现多条边时的取舍顺序：CSV 只有一列“父亲/母亲”，先保住亲生关系；
/// 过继/继/抚养父母请用 GEDCOM 才能完整导出。
fn relation_priority(kind: RelationKind) -> u8 {
    match kind {
        RelationKind::Biological => 0,
        RelationKind::Adopted => 1,
        RelationKind::Step => 2,
        RelationKind::Foster => 3,
    }
}

fn partnership_kind_label(kind: PartnershipKind) -> &'static str {
    match kind {
        PartnershipKind::Married => "婚姻",
        PartnershipKind::Partnered => "伴侣",
        PartnershipKind::Divorced => "离异",
        PartnershipKind::Separated => "分居",
        PartnershipKind::Unknown => "关系未记",
    }
}

/// 把多行文本压成一行（事件标题/描述、备注放进单行条目时用）。
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---------------------------------------------------------------------------
// 导出：上下文
// ---------------------------------------------------------------------------

/// 把散落的切片整理成按 id / 姓名 / 关系可查的视图；CSV 与 TXT 共用，保证两种导出
/// 的排序、消歧、地点名与关系取舍完全一致。
struct ExportContext<'a> {
    /// 已按 世次（未记最后）→ 出生年（未记最后）→ 编号 排序。
    persons: Vec<&'a Person>,
    by_id: HashMap<PersonId, &'a Person>,
    /// 每人一个序号，用于把父母/配偶/子女也按谱书顺序排列。
    order: HashMap<PersonId, usize>,
    places: HashMap<PlaceId, &'a Place>,
    /// 姓名 → 人数。仅当同名不唯一时，关系列才写 `姓名(编号)`。
    name_counts: HashMap<String, usize>,
    links: &'a [ParentChild],
    partnerships: &'a [Partnership],
    events_by_person: HashMap<PersonId, Vec<&'a Event>>,
}

/// 导出的稳定顺序：世次升序（未记最后）→ 出生年升序（未记最后）→ 编号升序。
///
/// 不直接用 `persons_of` 的返回顺序：存储层顺序取决于索引/查询计划，同一份数据换个
/// 索引就可能变；按谱书习惯（世次优先）排，CSV 与 TXT 读到的也是同一个顺序。
fn export_order(persons: &[Person]) -> Vec<&Person> {
    let mut ordered: Vec<&Person> = persons.iter().collect();
    ordered.sort_by_key(|person| {
        let generation = person.profile.generation;
        let birth_year = person.profile.birth.as_ref().map(|date| date.year);
        (
            generation.is_none(),
            generation.unwrap_or_default(),
            birth_year.is_none(),
            birth_year.unwrap_or_default(),
            person.id.raw(),
        )
    });
    ordered
}

impl<'a> ExportContext<'a> {
    fn new(data: ExportData<'a>) -> Self {
        let persons = export_order(data.persons);
        let by_id: HashMap<PersonId, &'a Person> = data
            .persons
            .iter()
            .map(|person| (person.id, person))
            .collect();
        let order: HashMap<PersonId, usize> = persons
            .iter()
            .enumerate()
            .map(|(index, person)| (person.id, index))
            .collect();
        let places: HashMap<PlaceId, &'a Place> =
            data.places.iter().map(|place| (place.id, place)).collect();
        let mut name_counts: HashMap<String, usize> = HashMap::new();
        for person in data.persons {
            *name_counts
                .entry(person.profile.name.trim().to_owned())
                .or_insert(0) += 1;
        }
        let mut events_by_person: HashMap<PersonId, Vec<&'a Event>> = HashMap::new();
        for event in data.events {
            events_by_person
                .entry(event.person_id)
                .or_default()
                .push(event);
        }
        Self {
            persons,
            by_id,
            order,
            places,
            name_counts,
            links: data.links,
            partnerships: data.partnerships,
            events_by_person,
        }
    }

    fn order_of(&self, person_id: PersonId) -> usize {
        self.order.get(&person_id).copied().unwrap_or(usize::MAX)
    }

    fn place_name(&self, place_id: Option<PlaceId>) -> String {
        place_id
            .and_then(|id| self.places.get(&id))
            .map(|place| place_display_name(&place.profile))
            .unwrap_or_default()
    }

    /// 关系列里怎么称呼一个人：同名不唯一时写 `姓名(编号)`，唯一时只写姓名。
    ///
    /// 不唯一却只写姓名，导入端只能判为“重名歧义”并跳过；编号只在本次导出文件内
    /// 有意义（就是导出时的内部 id），导入时会先按本文件的 `编号` 列解析。
    fn person_ref(&self, person: &Person) -> String {
        let name = person.profile.name.trim();
        // 即使同名只有一人，末尾形如“(数字)”的姓名也要强制带编号：
        // 否则导入端会把姓名里的括号数字误当成消歧编号，指向另一行。
        let suffix_looks_like_id = split_id_suffix(name).1.is_some();
        if self.name_counts.get(name).copied().unwrap_or(0) > 1 || suffix_looks_like_id {
            format!("{name}({})", person.id.raw())
        } else {
            name.to_owned()
        }
    }

    /// CSV 父亲/母亲列只能放一个人：优先亲生，其次过继、继、抚养；同类按编号升序，
    /// 与数据库返回顺序无关。没被选中的其他父母在 CSV 里无法表达（请用 GEDCOM）。
    fn parent(&self, child: PersonId, role: ParentRole) -> Option<&'a Person> {
        self.links
            .iter()
            .filter(|link| link.child == child && link.role == role)
            .filter_map(|link| {
                self.by_id
                    .get(&link.parent)
                    .copied()
                    .map(|person| (relation_priority(link.kind), link.parent.raw(), person))
            })
            .min_by_key(|(priority, parent_id, _)| (*priority, *parent_id))
            .map(|(_, _, person)| person)
    }

    /// 配偶（去重、按编号升序）。CSV 不区分关系类型，TXT 才带类型/时间/地点。
    fn partners(&self, person_id: PersonId) -> Vec<&'a Person> {
        let mut partner_ids: Vec<PersonId> = self
            .partnerships
            .iter()
            .filter_map(|partnership| partnership.other(person_id))
            .collect();
        partner_ids.sort_by_key(|id| id.raw());
        partner_ids.dedup();
        partner_ids
            .into_iter()
            .filter_map(|id| self.by_id.get(&id).copied())
            .collect()
    }

    /// 某人的事件，按“有日期在前、无日期最后；时间升序；同年按 story_order、编号”排序。
    /// 与 `domain::StoryEntry` 的时间规则一致，TXT 与故事地图读到的先后不会互相打架。
    fn events_for(&self, person_id: PersonId) -> Vec<&'a Event> {
        let mut events = self
            .events_by_person
            .get(&person_id)
            .cloned()
            .unwrap_or_default();
        events.sort_by_key(|event| {
            (
                event
                    .profile
                    .date
                    .as_ref()
                    .map_or(i64::MAX, PartialDate::sort_key),
                event.profile.story_order,
                event.id.raw(),
            )
        });
        events
    }

    /// 某人的伴侣关系记录（TXT 用），按对方的谱书顺序、对方编号、关系编号排序。
    fn partnership_records(&self, person_id: PersonId) -> Vec<&'a Partnership> {
        let mut records: Vec<&'a Partnership> = self
            .partnerships
            .iter()
            .filter(|partnership| {
                partnership.person_a == person_id || partnership.person_b == person_id
            })
            .collect();
        records.sort_by_key(|partnership| {
            let other = if partnership.person_a == person_id {
                partnership.person_b
            } else {
                partnership.person_a
            };
            (self.order_of(other), other.raw(), partnership.id.raw())
        });
        records
    }
}

// ---------------------------------------------------------------------------
// CSV 导出
// ---------------------------------------------------------------------------

/// 导出 CSV（含 UTF-8 BOM）。
///
/// 为什么加 BOM：Excel 双击打开 UTF-8 CSV 时若没有 BOM，常按系统 ANSI 解码，中文全成
/// 乱码；代价只是文件开头多三个字节，所有现代解析器与 `parse_csv` 都会剥掉它。
///
/// 排序：世次（未记最后）→ 出生年（未记最后）→ 编号，与 TXT 读本一致。
/// 关系列：同名不唯一时写 `姓名(编号)`；`配偶` 多人用 `|` 分隔；CSV 无关系类型列，
/// 导出也不写类型（导入统一按婚姻、亲生处理）。
pub fn export_csv(data: ExportData<'_>) -> String {
    let context = ExportContext::new(data);
    let mut writer = csv::WriterBuilder::new().from_writer(Vec::new());
    // 写进内存 Vec 不会失败；即便 csv 未来返回错误，也不在纯函数里 panic，下面按空输出兜底。
    let _ = writer.write_record(CSV_COLUMNS);

    for &person in &context.persons {
        let profile = &person.profile;
        let birth = profile.birth.as_ref();
        let death = profile.death.as_ref();
        let father = context
            .parent(person.id, ParentRole::Father)
            .map(|parent| context.person_ref(parent))
            .unwrap_or_default();
        let mother = context
            .parent(person.id, ParentRole::Mother)
            .map(|parent| context.person_ref(parent))
            .unwrap_or_default();
        let spouses = context
            .partners(person.id)
            .into_iter()
            .map(|partner| context.person_ref(partner))
            .collect::<Vec<_>>()
            .join("|");

        let record: Vec<String> = vec![
            person.id.raw().to_string(),
            profile.name.trim().to_owned(),
            sex_label(profile.sex).to_owned(),
            profile
                .generation
                .map(|value| value.to_string())
                .unwrap_or_default(),
            profile
                .generation_char
                .as_deref()
                .and_then(non_empty_trimmed)
                .unwrap_or_default()
                .to_owned(),
            profile
                .generation_rank
                .map(|value| value.to_string())
                .unwrap_or_default(),
            profile
                .courtesy_name
                .as_deref()
                .and_then(non_empty_trimmed)
                .unwrap_or_default()
                .to_owned(),
            profile
                .art_name
                .as_deref()
                .and_then(non_empty_trimmed)
                .unwrap_or_default()
                .to_owned(),
            birth.map(|date| date.year.to_string()).unwrap_or_default(),
            birth
                .and_then(|date| date.month)
                .map(|value| value.to_string())
                .unwrap_or_default(),
            birth
                .and_then(|date| date.day)
                .map(|value| value.to_string())
                .unwrap_or_default(),
            birth
                .and_then(|date| date.original.as_deref())
                .unwrap_or_default()
                .to_owned(),
            context.place_name(profile.birth_place),
            death.map(|date| date.year.to_string()).unwrap_or_default(),
            death
                .and_then(|date| date.month)
                .map(|value| value.to_string())
                .unwrap_or_default(),
            death
                .and_then(|date| date.day)
                .map(|value| value.to_string())
                .unwrap_or_default(),
            death
                .and_then(|date| date.original.as_deref())
                .unwrap_or_default()
                .to_owned(),
            context.place_name(profile.death_place),
            context.place_name(profile.burial_place),
            profile.note.clone().unwrap_or_default(),
            father,
            mother,
            spouses,
        ];
        // 导出给 Excel 的双刃剑：单元格以 = + - @ 开头会被当公式执行，故前置单引号。
        // 仅在导出侧加；导入侧的 strip_csv_guard 会剥掉这层标记以保持往返。
        let record: Vec<String> = record.into_iter().map(guard_csv_formula).collect();
        let _ = writer.write_record(&record);
    }

    let bytes = writer.into_inner().unwrap_or_default();
    let mut out = String::with_capacity(bytes.len() + 3);
    out.push('\u{feff}');
    if let Ok(text) = String::from_utf8(bytes) {
        out.push_str(&text);
    }
    out
}

/// 防 CSV 公式注入：Excel 会把以 = + - @ 开头的文本单元格当公式执行。
/// 以空白开头再跟公式字符也一并防护；前置单引号是 Excel 的文本转义习惯写法。
fn guard_csv_formula(value: String) -> String {
    let risky = value
        .chars()
        .find(|ch| !ch.is_whitespace())
        .is_some_and(|ch| matches!(ch, '=' | '+' | '-' | '@'))
        || value.starts_with('\t')
        || value.starts_with('\r');
    if risky { format!("'{value}") } else { value }
}

/// 导入时还原导出侧 guard_csv_formula 加的单引号；外部文件里普通的 `'=...` 不会被误处理。
fn strip_csv_guard(raw: &str) -> &str {
    let Some(rest) = raw.strip_prefix('\'') else {
        return raw;
    };
    let risky = rest
        .chars()
        .find(|ch| !ch.is_whitespace())
        .is_some_and(|ch| matches!(ch, '=' | '+' | '-' | '@'))
        || rest.starts_with('\t')
        || rest.starts_with('\r');
    if risky { rest } else { raw }
}

// ---------------------------------------------------------------------------
// CSV 导入
// ---------------------------------------------------------------------------

/// 解析 CSV 并装配 `ImportBatch`。
///
/// 规则（与 `docs/redesign-v2.md` 对齐，边界处都“告警后尽量导入”，不 panic）：
/// - 按表头名识别列，顺序无关；只要求有 `姓名` 列，其余缺列按空值处理，未知列忽略。
/// - 一行一人；姓名为空 → 跳过该行并告警。
/// - `编号` 只用于本文件内的关系消歧（导出时就是内部 id），不会写进新库；
///   非数字、负数或重复的编号不能参与消歧，分别告警。
/// - 关系引用：先认末尾 `(数字)` 且该编号在本文件中唯一存在 → 指向该行；
///   编号不存在 → 回退按姓名在本文件内唯一匹配；编号重复 → 判歧义跳过。
///   姓名找不到 / 同名多人 / 引用自己 / 编号重复 → 告警并跳过该关系，不影响该行导入。
///   配偶用 `|`（也容忍全角 `｜`）分隔，成对去重、与书写顺序无关。
/// - 日期按字段修复：年无效 → 整条日期忽略；月无效 → 只留年（日一并忽略）；
///   日无效或没有月 → 只丢日；有月/日/纪年却没有年 → 整条忽略。每种都告警。
/// - 地点按展示名去重（同名的出生地/去世地/安葬地共用一个地点），只建
///   `historical_name`，`precision=unknown`，**不 geocode**。
/// - 关系性质统一为亲生（父母）/ 婚姻（配偶）；CSV 没有这两列，属于格式取舍。
/// - 世次、字辈、排行、字、号、简介、纪年原文都按列原样写入；世次为空保持 None，
///   不替用户猜（别家的 CSV 可能根本没有世次列）。
/// - 空文件、缺 `姓名` 列、没有任何有效人物行由本函数或 service 返回明确错误
///   （`DomainError::ImportInconsistent`，HTTP 层映射 422）；结构性问题（成环、同人
///   既父又母、配偶是直系血亲等）留给 `import::validate` 整体拒绝。
///
/// 返回值里的 warnings 是给人看的：每条都带行号与姓名（能拿到时），说明为什么跳过。
pub fn parse_csv(source: &str) -> Result<(ImportBatch, Vec<String>), DomainError> {
    // 导出带 BOM；导入必须先剥掉，否则第一列表头会变成 "\u{feff}编号" 之类而认不出。
    // trim_start 顺带容忍文件开头空行/空白（不含字段语义：表头之前的空白不是数据）。
    let source = source
        .strip_prefix('\u{feff}')
        .unwrap_or(source)
        .trim_start();
    if source.is_empty() {
        return Err(DomainError::ImportInconsistent(
            "CSV 文件为空：没有表头，也没有人物记录".to_owned(),
        ));
    }

    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        // 列数不齐是别家表格的常态（尾部空列被省略/额外多出备注列），
        // 交给逐行逻辑判断，而不是整份文件报错。
        .flexible(true)
        .from_reader(source.as_bytes());

    let headers = reader
        .headers()
        .map_err(|error| DomainError::ImportInconsistent(format!("CSV 表头解析失败：{error}")))?
        .clone();
    let header_count = headers.len();

    let mut columns: HashMap<String, usize> = HashMap::new();
    let mut warnings: Vec<String> = Vec::new();
    for (index, raw) in headers.iter().enumerate() {
        // 单独再剥一次 BOM：有的工具在表头单元格里也留一份。
        let name = raw.trim().trim_start_matches('\u{feff}').to_owned();
        if name.is_empty() {
            continue;
        }
        if columns.contains_key(&name) {
            warnings.push(format!(
                "CSV 表头「{name}」重复出现，仅采用第一次出现的那一列"
            ));
            continue;
        }
        columns.insert(name, index);
    }
    if !columns.contains_key("姓名") {
        return Err(DomainError::ImportInconsistent(format!(
            "CSV 缺少必需的「姓名」列，无法识别人物（表头应包含：{}）",
            CSV_COLUMNS.join(",")
        )));
    }

    let mut batch = ImportBatch::default();
    let mut place_index: HashMap<String, usize> = HashMap::new();
    let mut rows: Vec<ParsedRow> = Vec::new();
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    // `Some(index)`：编号唯一指向该人物；`None`：编号在文件里重复，不再可用于消歧。
    let mut by_id: HashMap<i64, Option<usize>> = HashMap::new();

    for (record_index, record) in reader.records().enumerate() {
        let record = match record {
            Ok(record) => record,
            Err(error) => {
                // 引号未闭合之类的问题通常只毁一条记录，跳过它继续读后续行。
                warnings.push(format!(
                    "CSV 第 {} 条数据记录解析失败（{error}），已跳过该行",
                    record_index + 1
                ));
                continue;
            }
        };
        // position().line() 是文件真实行号（含表头、含多行引号字段），告警里用户能按图索骥。
        let line = record
            .position()
            .map(|position| position.line())
            .unwrap_or((record_index + 2) as u64);
        if record.len() > header_count {
            warnings.push(format!(
                "第{line}行有 {} 列，多于表头的 {header_count} 列，多出的内容已忽略",
                record.len()
            ));
        }

        let name = strip_csv_guard(cell(&record, &columns, "姓名").trim());
        if name.is_empty() {
            warnings.push(format!("第{line}行：姓名为空，已跳过该行"));
            continue;
        }
        let name = name.to_owned();

        let sex_raw = cell(&record, &columns, "性别").trim();
        let sex = match parse_sex_cell(sex_raw) {
            Some(sex) => sex,
            None => {
                warnings.push(format!(
                    "第{line}行「{name}」：性别「{sex_raw}」无法识别，已按「未记」处理"
                ));
                Sex::Unknown
            }
        };

        let generation = match parse_optional_i32(
            cell(&record, &columns, "世次"),
            "世次",
            line,
            &name,
            &mut warnings,
        ) {
            Some(value) if value < 1 => {
                warnings.push(format!(
                    "第{line}行「{name}」：世次「{value}」应为正整数，已忽略该字段"
                ));
                None
            }
            generation => generation,
        };
        let generation_rank = parse_optional_i32(
            cell(&record, &columns, "排行"),
            "排行",
            line,
            &name,
            &mut warnings,
        );

        let generation_char = strip_csv_guard(cell(&record, &columns, "字辈").trim())
            .to_owned()
            .into_non_empty();
        let courtesy_name = strip_csv_guard(cell(&record, &columns, "字").trim())
            .to_owned()
            .into_non_empty();
        let art_name = strip_csv_guard(cell(&record, &columns, "号").trim())
            .to_owned()
            .into_non_empty();
        let note_raw = strip_csv_guard(cell(&record, &columns, "简介"));
        let note = if note_raw.trim().is_empty() {
            None
        } else {
            Some(note_raw.to_owned())
        };

        let birth = parse_date_cells(
            line,
            &name,
            "出生",
            cell(&record, &columns, "出生年"),
            cell(&record, &columns, "出生月"),
            cell(&record, &columns, "出生日"),
            cell(&record, &columns, "出生纪年"),
            &mut warnings,
        );
        let death = parse_date_cells(
            line,
            &name,
            "去世",
            cell(&record, &columns, "去世年"),
            cell(&record, &columns, "去世月"),
            cell(&record, &columns, "去世日"),
            cell(&record, &columns, "去世纪年"),
            &mut warnings,
        );

        let birth_place = intern_place_name(
            strip_csv_guard(cell(&record, &columns, "出生地")),
            &mut batch.places,
            &mut place_index,
        );
        let death_place = intern_place_name(
            strip_csv_guard(cell(&record, &columns, "去世地")),
            &mut batch.places,
            &mut place_index,
        );
        let burial_place = intern_place_name(
            strip_csv_guard(cell(&record, &columns, "安葬地")),
            &mut batch.places,
            &mut place_index,
        );

        let index = batch.persons.len();
        let declared_id =
            parse_declared_id(cell(&record, &columns, "编号"), line, &name, &mut warnings);

        batch.persons.push(ImportPerson {
            profile: zupu_domain::PersonProfile {
                name: name.clone(),
                sex,
                generation,
                generation_char,
                generation_rank,
                courtesy_name,
                art_name,
                birth,
                death,
                // 地点引用走批次序号；真正的 PlaceId 由 Store::import 回填。
                birth_place: None,
                death_place: None,
                burial_place: None,
                note,
            },
            birth_place,
            death_place,
            burial_place,
            // CSV 不承载自定义事件。
            events: Vec::new(),
        });
        by_name.entry(name.clone()).or_default().push(index);

        if let Some(id) = declared_id {
            match by_id.entry(id) {
                Entry::Vacant(slot) => {
                    slot.insert(Some(index));
                }
                Entry::Occupied(mut slot) => {
                    slot.insert(None);
                    warnings.push(format!(
                        "第{line}行「{name}」：编号 {id} 与前面的行重复，该编号不能用于关系消歧"
                    ));
                }
            }
        }

        rows.push(ParsedRow {
            line,
            index,
            name,
            father: cell(&record, &columns, "父亲").trim().to_owned(),
            mother: cell(&record, &columns, "母亲").trim().to_owned(),
            spouses: cell(&record, &columns, "配偶").trim().to_owned(),
        });
    }

    // 第二遍解析关系：此时所有行都已入索引，前向/后向引用都能解析。
    let mut partnership_pairs: HashSet<(usize, usize)> = HashSet::new();
    for row in &rows {
        for (raw, role, field) in [
            (row.father.as_str(), ParentRole::Father, "父亲"),
            (row.mother.as_str(), ParentRole::Mother, "母亲"),
        ] {
            let raw = raw.trim();
            if raw.is_empty() {
                continue;
            }
            match resolve_reference(raw, row.index, &by_id, &by_name) {
                Ok(parent) => batch.links.push(ImportLink {
                    parent,
                    child: row.index,
                    role,
                    // CSV 没有关系性质列：父亲/母亲一律按亲生关系导入。
                    kind: RelationKind::Biological,
                }),
                Err(reason) => warnings.push(format!(
                    "第{}行「{}」的{field}「{raw}」：{reason}，已跳过该关系",
                    row.line, row.name
                )),
            }
        }

        // 配偶可多人：`|` 分隔（顺手容忍全角 `｜`）。空段忽略。
        let spouse_refs: Vec<&str> = row
            .spouses
            .split(['|', '｜'])
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        for raw in spouse_refs {
            match resolve_reference(raw, row.index, &by_id, &by_name) {
                Ok(partner) => {
                    // 小序号在前：与 Store::import 对“小 id 在前”的约定一致，也方便去重。
                    let pair = if row.index < partner {
                        (row.index, partner)
                    } else {
                        (partner, row.index)
                    };
                    // 同一对配偶无论写在一方、双方还是重复出现，只建一段关系。
                    if partnership_pairs.insert(pair) {
                        batch.partnerships.push(ImportPartnership {
                            a: pair.0,
                            b: pair.1,
                            // CSV 无关系类型列：默认婚姻；无时间、无地点、无备注。
                            profile: zupu_domain::PartnershipProfile {
                                kind: PartnershipKind::Married,
                                ..zupu_domain::PartnershipProfile::default()
                            },
                            place: None,
                        });
                    }
                }
                Err(reason) => warnings.push(format!(
                    "第{}行「{}」的配偶「{raw}」：{reason}，已跳过该关系",
                    row.line, row.name
                )),
            }
        }
    }

    // 与 GEDCOM 导入同一口径：生卒倒置是源数据的问题，保留并告警，不整体拒绝。
    for person in &batch.persons {
        if let (Some(birth), Some(death)) = (&person.profile.birth, &person.profile.death)
            && death.year < birth.year
        {
            warnings.push(format!(
                "「{}」卒年（{}）早于生年（{}），已原样导入，请核对源数据",
                person.profile.name, death.year, birth.year
            ));
        }
    }

    Ok((batch, warnings))
}

/// 校验通过 CSV 导入的人物行。保留原始关系引用，等全部行入索引后再解析。
struct ParsedRow {
    line: u64,
    index: usize,
    name: String,
    father: String,
    mother: String,
    spouses: String,
}

/// 取一列单元格；列缺失或本行字段不足时按空串处理。
fn cell<'a>(
    record: &'a csv::StringRecord,
    columns: &HashMap<String, usize>,
    name: &str,
) -> &'a str {
    columns
        .get(name)
        .and_then(|&index| record.get(index))
        .unwrap_or("")
}

trait IntoNonEmpty {
    fn into_non_empty(self) -> Option<String>;
}

impl IntoNonEmpty for String {
    fn into_non_empty(self) -> Option<String> {
        if self.is_empty() { None } else { Some(self) }
    }
}

/// 可选整数字段：空 → None；非整数 → 告警并 None（不毁掉整行）。
fn parse_optional_i32(
    raw: &str,
    field: &str,
    line: u64,
    name: &str,
    warnings: &mut Vec<String>,
) -> Option<i32> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    match raw.parse::<i32>() {
        Ok(value) => Some(value),
        Err(_) => {
            warnings.push(format!(
                "第{line}行「{name}」：{field}「{raw}」不是整数，已忽略该字段"
            ));
            None
        }
    }
}

/// `编号` 只接受非负整数：它是本文件内的消歧键，负数/文字无法写进 `姓名(编号)` 引用。
fn parse_declared_id(raw: &str, line: u64, name: &str, warnings: &mut Vec<String>) -> Option<i64> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    match raw.parse::<i64>() {
        Ok(id) if id >= 0 => Some(id),
        _ => {
            warnings.push(format!(
                "第{line}行「{name}」：编号「{raw}」不是非负整数，不能用于关系消歧（该行仍会导入）"
            ));
            None
        }
    }
}

/// 解析出生 / 去世的 年、月、日、纪年 四个单元格。
///
/// 原则：一个坏片段只丢它自己（以及依赖它的更细粒度），不因为月份打错就丢掉可用的年份；
/// 但“有月无年”“有日无月”这种失去依附的片段必须丢掉并告警，因为无法构成合法日期。
fn parse_date_cells(
    line: u64,
    name: &str,
    label: &'static str,
    year_raw: &str,
    month_raw: &str,
    day_raw: &str,
    original_raw: &str,
    warnings: &mut Vec<String>,
) -> Option<PartialDate> {
    let year_raw = year_raw.trim();
    let month_raw = month_raw.trim();
    let day_raw = day_raw.trim();
    let original_raw = original_raw.trim();

    if year_raw.is_empty() {
        // 没有年就无法构造 PartialDate（纪年原文也只是原文，不能拿来换算）；
        // 若还填了月/日/纪年，说明用户本来想写日期，必须说清为什么被丢掉。
        if !month_raw.is_empty() || !day_raw.is_empty() || !original_raw.is_empty() {
            warnings.push(format!(
                "第{line}行「{name}」：填了{label}的月/日/纪年却没有{label}年，已忽略该{label}日期"
            ));
        }
        return None;
    }

    let Ok(year) = year_raw.parse::<i32>() else {
        warnings.push(format!(
            "第{line}行「{name}」：{label}年「{year_raw}」不是整数，已忽略整个{label}日期"
        ));
        return None;
    };

    let mut month: Option<u8> = None;
    if !month_raw.is_empty() {
        match month_raw.parse::<u8>() {
            Ok(value) if (1..=12).contains(&value) => month = Some(value),
            _ => {
                let also_day = if day_raw.is_empty() { "" } else { "及该日" };
                warnings.push(format!(
                    "第{line}行「{name}」：{label}月「{month_raw}」无效（应为 1-12），已忽略该月{also_day}"
                ));
            }
        }
    }

    let mut day: Option<u8> = None;
    if !day_raw.is_empty() {
        if month.is_some() {
            match day_raw.parse::<u8>() {
                Ok(value) if (1..=31).contains(&value) => day = Some(value),
                _ => warnings.push(format!(
                    "第{line}行「{name}」：{label}日「{day_raw}」无效（应为 1-31），已忽略该日"
                )),
            }
        } else if month_raw.is_empty() {
            // 月单元格空着却填了日：日失去依附，不能猜一个月份。
            warnings.push(format!(
                "第{line}行「{name}」：填了{label}日却没有{label}月，已忽略该日"
            ));
        }
        // 月单元格非空但无效：上一条告警已把该日一并说明，不重复刷屏。
    }

    Some(PartialDate {
        year,
        month,
        day,
        // 纪年原文是追溯依据：即便月/日被修掉，只要年份还在就保留原文。
        original: non_empty_trimmed(original_raw).map(str::to_owned),
        // CSV 没有“约/待考”列：近似标记无法往返（需要在 CSV 里保留请用 GEDCOM）。
        approximate: false,
    })
}

/// 地点按展示名去重，只保留名称；不查坐标、不自动 geocode、不填行政区。
///
/// 同一地名在出生地/去世地/安葬地以及不同人之间共用一个批次地点序号。
fn intern_place_name(
    raw: &str,
    places: &mut Vec<PlaceProfile>,
    index: &mut HashMap<String, usize>,
) -> Option<usize> {
    let name = raw.trim();
    if name.is_empty() {
        return None;
    }
    if let Some(&existing) = index.get(name) {
        return Some(existing);
    }
    let position = places.len();
    places.push(PlaceProfile {
        historical_name: name.to_owned(),
        precision: CoordPrecision::Unknown,
        ..PlaceProfile::default()
    });
    index.insert(name.to_owned(), position);
    Some(position)
}

/// 拆出末尾 `(数字)` / `（数字）` 形式的消歧编号。
///
/// 只有“整段括号里全是数字”才算编号：`张三(阿三)` 这种姓名里的括号仍然是姓名本身。
/// 返回 `(去掉编号的姓名部分, 数字文本)`；没有编号时返回 `(原文, None)`。
fn split_id_suffix(raw: &str) -> (&str, Option<&str>) {
    let raw = raw.trim();
    let Some(without_close) = raw.strip_suffix(')').or_else(|| raw.strip_suffix('）')) else {
        return (raw, None);
    };
    let Some(open_at) = without_close.rfind(['(', '（']) else {
        return (raw, None);
    };
    let after_open = &without_close[open_at..];
    let digits = after_open
        .strip_prefix('(')
        .or_else(|| after_open.strip_prefix('（'))
        .unwrap_or("")
        .trim();
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return (raw, None);
    }
    (without_close[..open_at].trim(), Some(digits))
}

enum NameMatch {
    Unique(usize),
    SelfOnly,
    Ambiguous(usize),
    Missing,
}

fn match_name(name: &str, self_index: usize, by_name: &HashMap<String, Vec<usize>>) -> NameMatch {
    match by_name.get(name) {
        None => NameMatch::Missing,
        Some(candidates) if candidates.len() == 1 => {
            if candidates[0] == self_index {
                NameMatch::SelfOnly
            } else {
                NameMatch::Unique(candidates[0])
            }
        }
        Some(candidates) => NameMatch::Ambiguous(candidates.len()),
    }
}

/// 把 `父亲/母亲/配偶` 单元格解析成“本文件内第几个人”（返回人物序号）。
///
/// 解析顺序按契约：先认末尾 `(数字)` 且该编号在本文件中**唯一**存在；否则按姓名在
/// 本文件内唯一匹配。几个刻意的边界：
/// - 编号存在但重复 → 明确告警跳过，不再拿姓名碰运气（用户写了编号，就该按编号算）。
/// - 编号不存在 → 先拿完整原文当姓名试（姓名本身可能以 `(数字)` 结尾），再拿去掉编号
///   的姓名部分试；两者都找不到/不唯一才告警。
/// - 同名多人且没有可用编号 → 告警歧义并跳过；引用自己 → 告警跳过。
/// - 失败原因由 `Err(String)` 返回，调用方拼上行号、字段名和姓名。
fn resolve_reference(
    raw: &str,
    self_index: usize,
    by_id: &HashMap<i64, Option<usize>>,
    by_name: &HashMap<String, Vec<usize>>,
) -> Result<usize, String> {
    let raw = strip_csv_guard(raw.trim());
    if raw.is_empty() {
        return Err("引用为空".to_owned());
    }
    let (base, suffix) = split_id_suffix(raw);

    // 先按完整原文找唯一姓名：有人真的叫「张三(1)」，不应被尾部括号误当编号。
    // 导出侧对这类姓名也会强制写成 姓名(编号)，避免歧义。
    if suffix.is_some() {
        if let NameMatch::Unique(index) = match_name(raw, self_index, by_name) {
            return Ok(index);
        }
    }

    if let Some(digits) = suffix {
        if let Ok(id) = digits.parse::<i64>() {
            match by_id.get(&id) {
                Some(Some(index)) => {
                    return if *index == self_index {
                        Err("不能引用自己".to_owned())
                    } else {
                        Ok(*index)
                    };
                }
                Some(None) => {
                    return Err(format!("编号 {id} 在本文件中出现多次，无法确定指谁"));
                }
                // 编号不存在：按契约回退到姓名匹配。
                None => {}
            }
        }

        // 完整原文优先：有人姓名真的带括号数字（例：`刘(123)`），且该编号不在文件里。
        let full = match_name(raw, self_index, by_name);
        if let NameMatch::Unique(index) = full {
            return Ok(index);
        }
        let by_base = match_name(base, self_index, by_name);
        if let NameMatch::Unique(index) = by_base {
            return Ok(index);
        }

        let shown = if base.is_empty() { raw } else { base };
        return Err(match by_base {
            NameMatch::Ambiguous(count) => format!(
                "编号 {digits} 不在本文件中，且姓名「{shown}」有 {count} 位同名成员，无法唯一确定"
            ),
            NameMatch::SelfOnly => "编号不在本文件中，且该姓名指向自己，不能引用自己".to_owned(),
            NameMatch::Missing | NameMatch::Unique(_) => match full {
                NameMatch::SelfOnly => {
                    "编号不在本文件中，且该姓名指向自己，不能引用自己".to_owned()
                }
                NameMatch::Ambiguous(count) => format!(
                    "编号 {digits} 不在本文件中，且姓名「{shown}」有 {count} 位同名成员，无法唯一确定"
                ),
                _ => format!("编号 {digits} 不在本文件中，按姓名「{shown}」也找不到"),
            },
        });
    }

    match match_name(raw, self_index, by_name) {
        NameMatch::Unique(index) => Ok(index),
        NameMatch::SelfOnly => Err("不能引用自己".to_owned()),
        NameMatch::Ambiguous(count) => Err(format!(
            "姓名「{raw}」在本文件中有 {count} 位同名成员，无法唯一确定；请写成「姓名(编号)」"
        )),
        NameMatch::Missing => Err(format!("姓名「{raw}」在本文件中找不到")),
    }
}

// ---------------------------------------------------------------------------
// TXT 导出（仅供阅读）
// ---------------------------------------------------------------------------

/// 导出一份给人读的家谱读本（纯文本，仅导出，不支持导入）。
///
/// 结构：谱名/堂号/郡望/始祖/谱序 → 人物（世次、出生年、编号排序）→ 结语。
/// 每个人：标题（世次、性别、生卒）→ 字号/字辈/排行 → 出生/去世/安葬 → 简介 →
/// 父母 → 配偶（关系类型、时间、地点）→ 子女 → 事件（按时间升序）。
/// 任何一项缺失就整段省略，不打印空标签、不出现 `None`/`Some`。
pub fn export_txt(data: ExportData<'_>) -> String {
    let context = ExportContext::new(data);
    let genealogy = &data.genealogy.profile;
    let mut lines: Vec<String> = Vec::new();

    let title = non_empty_trimmed(&genealogy.title).unwrap_or("未题谱名");
    lines.push(format!("《{title}》"));
    for (label, value) in [
        ("堂号", genealogy.hall_name.as_deref()),
        ("郡望", genealogy.commandery.as_deref()),
        ("始祖", genealogy.ancestor.as_deref()),
    ] {
        if let Some(text) = value.and_then(non_empty_trimmed) {
            lines.push(format!("{label}：{text}"));
        }
    }
    if let Some(preface) = genealogy.preface.as_deref().and_then(non_empty_trimmed) {
        lines.push(String::new());
        lines.push("谱序：".to_owned());
        for text in preface.lines() {
            let text = text.trim_end();
            if text.is_empty() {
                lines.push(String::new());
            } else {
                lines.push(format!("  {text}"));
            }
        }
    }

    lines.push(String::new());
    lines.push(TXT_RULE.to_owned());
    if context.persons.is_empty() {
        lines.push(String::new());
        lines.push("本谱暂未录入人物。".to_owned());
    } else {
        for &person in &context.persons {
            lines.push(String::new());
            push_txt_person(&context, &mut lines, person);
            lines.push(String::new());
            lines.push(TXT_RULE.to_owned());
        }
        lines.push(String::new());
        lines.push(format!("全谱共 {} 人。", context.persons.len()));
    }
    lines.push(String::new());
    lines.push("（本读本仅供阅读；如需重新导入，请使用 GEDCOM 或 CSV 导出文件。）".to_owned());

    let mut text = lines.join("\n");
    text.push('\n');
    text
}

fn life_span(person: &Person) -> String {
    match (&person.profile.birth, &person.profile.death) {
        (Some(birth), Some(death)) => format!("{}—{}", birth.display(), death.display()),
        (Some(birth), None) => format!("{}生", birth.display()),
        (None, Some(death)) => format!("卒于{}", death.display()),
        (None, None) => "生卒未记".to_owned(),
    }
}

fn push_life_line(lines: &mut Vec<String>, label: &str, date: Option<&PartialDate>, place: String) {
    let mut parts: Vec<String> = Vec::new();
    if let Some(date) = date {
        parts.push(date.display());
    }
    if !place.is_empty() {
        parts.push(place);
    }
    if !parts.is_empty() {
        lines.push(format!("  {label}：{}", parts.join("，")));
    }
}

fn push_txt_person(context: &ExportContext<'_>, lines: &mut Vec<String>, person: &Person) {
    let profile = &person.profile;
    let name = non_empty_trimmed(&profile.name).unwrap_or("未记名");
    let generation = match profile.generation {
        Some(generation) => format!("第{generation}世"),
        None => "世次未记".to_owned(),
    };
    lines.push(format!(
        "【{generation}】{name}（{}，{}）",
        sex_label(profile.sex),
        life_span(person)
    ));

    let mut alias: Vec<String> = Vec::new();
    if let Some(text) = profile.courtesy_name.as_deref().and_then(non_empty_trimmed) {
        alias.push(format!("字：{text}"));
    }
    if let Some(text) = profile.art_name.as_deref().and_then(non_empty_trimmed) {
        alias.push(format!("号：{text}"));
    }
    if !alias.is_empty() {
        lines.push(format!("  {}", alias.join("　")));
    }

    let mut rank_parts: Vec<String> = Vec::new();
    if let Some(text) = profile
        .generation_char
        .as_deref()
        .and_then(non_empty_trimmed)
    {
        rank_parts.push(format!("字辈：{text}"));
    }
    if let Some(rank) = profile.generation_rank {
        rank_parts.push(format!("排行：{rank}"));
    }
    if !rank_parts.is_empty() {
        lines.push(format!("  {}", rank_parts.join("　")));
    }

    push_life_line(
        lines,
        "出生",
        profile.birth.as_ref(),
        context.place_name(profile.birth_place),
    );
    push_life_line(
        lines,
        "去世",
        profile.death.as_ref(),
        context.place_name(profile.death_place),
    );
    let burial_place = context.place_name(profile.burial_place);
    if !burial_place.is_empty() {
        lines.push(format!("  安葬：{burial_place}"));
    }

    if let Some(note) = profile.note.as_deref().and_then(non_empty_trimmed) {
        let mut note_lines = note.lines();
        if let Some(first) = note_lines.next() {
            lines.push(format!("  简介：{first}"));
        }
        for rest in note_lines {
            if rest.trim().is_empty() {
                lines.push(String::new());
            } else {
                lines.push(format!("    {}", rest.trim_end()));
            }
        }
    }

    // 父母：来自 links。保留所有关系性质（生父 + 嗣父可以同时出现），非亲生加括号标注。
    // 排序：父在前、母在后；同角色按对方在世次表中的位置、再按编号，保证读本顺序稳定。
    let mut parents: Vec<(u8, usize, i64, &'static str, String)> = Vec::new();
    for link in context.links.iter().filter(|link| link.child == person.id) {
        let Some(parent) = context.by_id.get(&link.parent).copied() else {
            continue;
        };
        let (role_rank, role_label) = match link.role {
            ParentRole::Father => (0u8, "父"),
            ParentRole::Mother => (1u8, "母"),
        };
        let mut text = non_empty_trimmed(&parent.profile.name)
            .unwrap_or("未记名")
            .to_owned();
        let suffix = relation_suffix(link.kind);
        if !suffix.is_empty() {
            text.push_str(&format!("（{suffix}）"));
        }
        parents.push((
            role_rank,
            context.order_of(parent.id),
            parent.id.raw(),
            role_label,
            text,
        ));
    }
    parents.sort_by_key(|(role_rank, order, parent_id, _, _)| (*role_rank, *order, *parent_id));
    parents.dedup_by_key(|(role_rank, _, parent_id, _, _)| (*role_rank, *parent_id));
    if !parents.is_empty() {
        lines.push("  父母：".to_owned());
        for (_, _, _, role_label, text) in &parents {
            lines.push(format!("    {role_label}：{text}"));
        }
    }

    // 配偶：来自 partnerships，带关系类型 / 起止时间 / 地点 / 备注。
    let mut spouses: Vec<(usize, i64, i64, String)> = Vec::new();
    for partnership in context.partnership_records(person.id) {
        let Some(other_id) = partnership.other(person.id) else {
            continue;
        };
        let Some(partner) = context.by_id.get(&other_id).copied() else {
            continue;
        };
        let mut details: Vec<String> =
            vec![partnership_kind_label(partnership.profile.kind).to_owned()];
        match (
            partnership.profile.start_date.as_ref(),
            partnership.profile.end_date.as_ref(),
        ) {
            (Some(start), Some(end)) => {
                details.push(format!("{}—{}", start.display(), end.display()));
            }
            (Some(start), None) => details.push(start.display()),
            (None, Some(end)) => details.push(format!("至{}", end.display())),
            (None, None) => {}
        }
        let place = context.place_name(partnership.profile.place);
        if !place.is_empty() {
            details.push(place);
        }
        if let Some(note) = partnership
            .profile
            .note
            .as_deref()
            .and_then(non_empty_trimmed)
        {
            details.push(format!("备注：{}", one_line(note)));
        }
        let partner_name = non_empty_trimmed(&partner.profile.name).unwrap_or("未记名");
        spouses.push((
            context.order_of(other_id),
            other_id.raw(),
            partnership.id.raw(),
            format!("{partner_name}（{}）", details.join("；")),
        ));
    }
    spouses.sort_by_key(|(order, partner_id, partnership_id, _)| {
        (*order, *partner_id, *partnership_id)
    });
    spouses.dedup_by_key(|(_, partner_id, _, _)| *partner_id);
    if !spouses.is_empty() {
        lines.push("  配偶：".to_owned());
        for (_, _, _, text) in &spouses {
            lines.push(format!("    {text}"));
        }
    }

    // 子女：来自 links。同一孩子有多条同父/同母边时，优先保留亲生的那种性质。
    let mut child_kinds: HashMap<PersonId, RelationKind> = HashMap::new();
    for link in context.links.iter().filter(|link| link.parent == person.id) {
        match child_kinds.get(&link.child) {
            Some(existing) if relation_priority(*existing) <= relation_priority(link.kind) => {}
            _ => {
                child_kinds.insert(link.child, link.kind);
            }
        }
    }
    let mut children: Vec<(usize, i64, String)> = child_kinds
        .into_iter()
        .filter_map(|(child_id, kind)| {
            let child = context.by_id.get(&child_id).copied()?;
            let mut text = non_empty_trimmed(&child.profile.name)
                .unwrap_or("未记名")
                .to_owned();
            let suffix = relation_suffix(kind);
            if !suffix.is_empty() {
                text.push_str(&format!("（{suffix}）"));
            }
            Some((context.order_of(child_id), child_id.raw(), text))
        })
        .collect();
    children.sort_by_key(|(order, child_id, _)| (*order, *child_id));
    if !children.is_empty() {
        lines.push("  子女：".to_owned());
        for (_, _, text) in &children {
            lines.push(format!("    {text}"));
        }
    }

    // 事件：按时间升序，无日期最后；同年按 story_order、事件编号。
    let events = context.events_for(person.id);
    if !events.is_empty() {
        lines.push("  事件：".to_owned());
        for event in events {
            let mut parts: Vec<String> = Vec::new();
            if let Some(date) = &event.profile.date {
                parts.push(date.display());
            }
            parts.push(event.profile.kind.label().to_owned());
            if let Some(title) = event.profile.title.as_deref().and_then(non_empty_trimmed) {
                parts.push(format!("标题：{}", one_line(title)));
            }
            let place = context.place_name(event.profile.place);
            if !place.is_empty() {
                parts.push(format!("地点：{place}"));
            }
            if let Some(description) = event
                .profile
                .description
                .as_deref()
                .and_then(non_empty_trimmed)
            {
                parts.push(format!("描述：{}", one_line(description)));
            }
            lines.push(format!("    {}", parts.join("　")));
        }
    }
}

// ---------------------------------------------------------------------------
// 单元测试（纯函数，不需要 Store / HTTP）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import;
    use zupu_domain::{
        EventId, EventKind, EventProfile, GenealogyProfile, PartnershipId, PartnershipProfile,
        PersonProfile, PlaceId, ReviewState,
    };

    const PLACE_HISTORICAL: &str = "江西吉安府庐陵县";
    const PLACE_MODERN: &str = "江西省吉安市吉安县";
    const PLACE_ADMIN_CHAIN: &str = "江西省吉安市吉安县敦厚镇某村";

    fn genealogy() -> Genealogy {
        Genealogy {
            id: GenealogyId::new(1),
            profile: GenealogyProfile {
                title: "彭城刘氏六修族谱".into(),
                surname: Some("刘".into()),
                hall_name: Some("彭城堂".into()),
                commandery: Some("彭城郡".into()),
                ancestor: Some("刘守业".into()),
                preface: Some("谱序第一行：木有本，水有源。\n谱序第二行：修谱以收族。".into()),
                compiled_at: None,
            },
        }
    }

    fn profile(name: &str) -> PersonProfile {
        PersonProfile {
            name: name.into(),
            sex: Sex::Male,
            generation: None,
            generation_char: None,
            generation_rank: None,
            courtesy_name: None,
            art_name: None,
            birth: None,
            death: None,
            birth_place: None,
            death_place: None,
            burial_place: None,
            note: None,
        }
    }

    fn person(id: i64, name: &str, generation: Option<i32>) -> Person {
        Person {
            id: PersonId::new(id),
            genealogy_id: GenealogyId::new(1),
            review: ReviewState::Approved,
            branch: None,
            profile: PersonProfile {
                generation,
                ..profile(name)
            },
        }
    }

    fn place(id: i64, name: &str) -> Place {
        Place {
            id: PlaceId::new(id),
            genealogy_id: GenealogyId::new(1),
            profile: PlaceProfile {
                historical_name: name.into(),
                ..PlaceProfile::default()
            },
        }
    }

    fn link(parent: i64, child: i64, role: ParentRole, kind: RelationKind) -> ParentChild {
        ParentChild {
            parent: PersonId::new(parent),
            child: PersonId::new(child),
            role,
            kind,
        }
    }

    fn partnership(
        id: i64,
        a: i64,
        b: i64,
        kind: PartnershipKind,
        start: Option<PartialDate>,
        end: Option<PartialDate>,
        place_id: Option<i64>,
    ) -> Partnership {
        let (person_a, person_b) = if a <= b { (a, b) } else { (b, a) };
        Partnership {
            id: PartnershipId::new(id),
            genealogy_id: GenealogyId::new(1),
            person_a: PersonId::new(person_a),
            person_b: PersonId::new(person_b),
            profile: PartnershipProfile {
                kind,
                start_date: start,
                end_date: end,
                place: place_id.map(PlaceId::new),
                note: None,
            },
        }
    }

    fn event(
        id: i64,
        person_id: i64,
        kind: EventKind,
        date: Option<PartialDate>,
        title: Option<&str>,
        place_id: Option<i64>,
        description: Option<&str>,
        story_order: i32,
    ) -> Event {
        Event {
            id: EventId::new(id),
            genealogy_id: GenealogyId::new(1),
            person_id: PersonId::new(person_id),
            review: ReviewState::Approved,
            profile: EventProfile {
                kind,
                date,
                place: place_id.map(PlaceId::new),
                title: title.map(str::to_owned),
                description: description.map(str::to_owned),
                story_order,
            },
        }
    }

    fn data<'a>(
        genealogy: &'a Genealogy,
        persons: &'a [Person],
        links: &'a [ParentChild],
        partnerships: &'a [Partnership],
        places: &'a [Place],
        events: &'a [Event],
    ) -> ExportData<'a> {
        ExportData {
            genealogy,
            persons,
            links,
            partnerships,
            places,
            events,
        }
    }

    fn csv_rows(body: &str) -> Vec<HashMap<String, String>> {
        let body = body.strip_prefix('\u{feff}').unwrap_or(body);
        let mut reader = csv::Reader::from_reader(body.as_bytes());
        let headers: Vec<String> = reader
            .headers()
            .unwrap()
            .iter()
            .map(str::to_owned)
            .collect();
        reader
            .records()
            .map(|record| {
                let record = record.unwrap();
                headers
                    .iter()
                    .enumerate()
                    .map(|(index, header)| {
                        (
                            header.clone(),
                            record.get(index).unwrap_or_default().to_owned(),
                        )
                    })
                    .collect()
            })
            .collect()
    }

    fn index_of(batch: &ImportBatch, name: &str) -> usize {
        batch
            .persons
            .iter()
            .position(|person| person.profile.name == name)
            .unwrap_or_else(|| panic!("找不到人物：{name}"))
    }

    fn year_only(year: i32) -> PartialDate {
        PartialDate::year_only(year)
    }

    // ------------------------- 格式枚举与文件信息 -------------------------

    #[test]
    fn 格式解析大小写与空白不敏感且拒绝未知格式() {
        assert_eq!(ExportFormat::parse("csv"), Some(ExportFormat::Csv));
        assert_eq!(ExportFormat::parse(" GEDCOM "), Some(ExportFormat::Gedcom));
        assert_eq!(ExportFormat::parse("Txt"), Some(ExportFormat::Txt));
        assert_eq!(ExportFormat::parse("json"), None);
        assert_eq!(ExportFormat::parse("ged"), None);
        assert_eq!(ExportFormat::parse(""), None);

        assert_eq!(ImportFormat::parse("csv"), Some(ImportFormat::Csv));
        assert_eq!(ImportFormat::parse("GEDCOM"), Some(ImportFormat::Gedcom));
        assert_eq!(ImportFormat::parse("txt"), None);
        assert_eq!(ImportFormat::parse("xlsx"), None);
    }

    #[test]
    fn 附件名与内容类型符合契约() {
        let id = GenealogyId::new(7);
        assert_eq!(ExportFormat::Gedcom.filename(id), "zupu-7.gedcom");
        assert_eq!(ExportFormat::Csv.filename(id), "zupu-7.csv");
        assert_eq!(ExportFormat::Txt.filename(id), "zupu-7.txt");
        assert_eq!(
            ExportFormat::Gedcom.content_type(),
            "text/plain; charset=utf-8"
        );
        assert_eq!(
            ExportFormat::Txt.content_type(),
            "text/plain; charset=utf-8"
        );
        assert_eq!(ExportFormat::Csv.content_type(), "text/csv; charset=utf-8");
        assert!(unsupported_export_message("xml").contains("gedcom、csv、txt"));
        assert!(unsupported_import_message("txt").contains("不支持导入"));
        assert!(unsupported_import_message("xml").contains("gedcom、csv"));
    }

    // ------------------------- 地点展示名 -------------------------

    #[test]
    fn 地点展示名按历史名现代名行政区链依次回退() {
        let historical = PlaceProfile {
            historical_name: "江西吉安府庐陵县".into(),
            modern_name: Some("江西省吉安市吉安县".into()),
            province_name: Some("江西省".into()),
            ..PlaceProfile::default()
        };
        assert_eq!(place_display_name(&historical), "江西吉安府庐陵县");

        let modern = PlaceProfile {
            historical_name: "   ".into(),
            modern_name: Some("江西省吉安市吉安县".into()),
            ..PlaceProfile::default()
        };
        assert_eq!(place_display_name(&modern), "江西省吉安市吉安县");

        let admin_chain = PlaceProfile {
            historical_name: String::new(),
            modern_name: None,
            province_name: Some("江西省".into()),
            city_name: Some("吉安市".into()),
            county_name: Some("吉安县".into()),
            detail: Some("敦厚镇某村".into()),
            ..PlaceProfile::default()
        };
        assert_eq!(place_display_name(&admin_chain), PLACE_ADMIN_CHAIN);

        let empty = PlaceProfile::default();
        assert_eq!(place_display_name(&empty), "");
    }

    // ------------------------- CSV 往返 -------------------------

    /// 一份覆盖多数列与字段的测试谱：6 人、3 个地点（含两种展示名回退）、
    /// 两段婚姻、4 条亲子边，用于导出 → 解析往返。
    fn round_trip_fixture() -> (
        Genealogy,
        Vec<Person>,
        Vec<ParentChild>,
        Vec<Partnership>,
        Vec<Place>,
        Vec<Event>,
    ) {
        let genealogy = genealogy();
        let places = vec![
            place(10, PLACE_HISTORICAL),
            // 历史名为空，回退到 modern_name。
            Place {
                id: PlaceId::new(11),
                genealogy_id: GenealogyId::new(1),
                profile: PlaceProfile {
                    historical_name: "  ".into(),
                    modern_name: Some(PLACE_MODERN.into()),
                    ..PlaceProfile::default()
                },
            },
            // 历史名、现代名都为空，回退到 行政区链 + 详细地址。
            Place {
                id: PlaceId::new(12),
                genealogy_id: GenealogyId::new(1),
                profile: PlaceProfile {
                    historical_name: String::new(),
                    modern_name: None,
                    province_name: Some("江西省".into()),
                    city_name: Some("吉安市".into()),
                    county_name: Some("吉安县".into()),
                    detail: Some("敦厚镇某村".into()),
                    ..PlaceProfile::default()
                },
            },
        ];

        let mut p1 = person(1, "刘守业", Some(1));
        p1.profile.sex = Sex::Male;
        p1.profile.generation_char = Some("守".into());
        p1.profile.generation_rank = Some(1);
        p1.profile.courtesy_name = Some("守业".into());
        p1.profile.art_name = Some("松泉".into());
        p1.profile.birth = Some(PartialDate {
            year: 1860,
            month: None,
            day: None,
            original: Some("清咸丰十年".into()),
            approximate: false,
        });
        p1.profile.death = Some(year_only(1932));
        p1.profile.birth_place = Some(PlaceId::new(10));
        p1.profile.death_place = Some(PlaceId::new(11));
        p1.profile.burial_place = Some(PlaceId::new(12));
        p1.profile.note = Some("谱载：少颖悟，工书法。\n晚年课徒乡里。".into());

        let mut p2 = person(2, "刘宗仁", Some(2));
        p2.profile.birth = Some(PartialDate {
            year: 1890,
            month: Some(3),
            day: Some(12),
            original: Some("清光绪十六年".into()),
            approximate: false,
        });
        p2.profile.death = Some(year_only(1960));
        p2.profile.birth_place = Some(PlaceId::new(10));

        let mut p3 = person(3, "王氏", Some(2));
        p3.profile.sex = Sex::Female;
        p3.profile.birth = Some(year_only(1895));
        // 与刘守业、刘宗仁的出生地同名，应复用同一个批次地点序号。
        p3.profile.birth_place = Some(PlaceId::new(10));

        let mut p4 = person(4, "刘德明", Some(3));
        p4.profile.birth = Some(year_only(1911));
        p4.profile.birth_place = Some(PlaceId::new(10));
        p4.profile.note = Some("谱载：工书法，善画。".into());

        let mut p6 = person(6, "赵氏", Some(3));
        p6.profile.sex = Sex::Female;
        p6.profile.birth = Some(year_only(1915));
        p6.profile.birth_place = Some(PlaceId::new(11));

        let mut p5 = person(5, "刘小满", Some(4));
        p5.profile.birth = Some(year_only(1940));
        p5.profile.birth_place = Some(PlaceId::new(10));

        // 故意以乱序给出：导出应按世次/出生年/编号重排。
        let persons = vec![
            p5.clone(),
            p4.clone(),
            p1.clone(),
            p3.clone(),
            p6.clone(),
            p2.clone(),
        ];
        let links = vec![
            link(1, 2, ParentRole::Father, RelationKind::Biological),
            link(2, 4, ParentRole::Father, RelationKind::Biological),
            link(3, 4, ParentRole::Mother, RelationKind::Biological),
            link(4, 5, ParentRole::Father, RelationKind::Biological),
        ];
        let partnerships = vec![
            partnership(
                1,
                2,
                3,
                PartnershipKind::Married,
                Some(year_only(1910)),
                None,
                Some(10),
            ),
            partnership(
                2,
                4,
                6,
                PartnershipKind::Married,
                Some(year_only(1935)),
                None,
                Some(10),
            ),
        ];
        let events = vec![
            event(
                100,
                4,
                EventKind::Migration,
                Some(year_only(1937)),
                Some("迁居吉安"),
                Some(10),
                Some("携家迁居"),
                0,
            ),
            event(
                101,
                4,
                EventKind::Appointment,
                Some(year_only(1930)),
                Some("任县学教谕"),
                None,
                None,
                0,
            ),
        ];
        (genealogy, persons, links, partnerships, places, events)
    }

    #[test]
    fn csv导出表头与bom符合契约且按世次出生年编号排序() {
        let (g, p, l, m, pl, e) = round_trip_fixture();
        let body = export_csv(data(&g, &p, &l, &m, &pl, &e));

        assert!(body.starts_with('\u{feff}'), "CSV 必须以 UTF-8 BOM 开头");
        let header = body
            .strip_prefix('\u{feff}')
            .unwrap()
            .lines()
            .next()
            .unwrap();
        assert_eq!(header, CSV_COLUMNS.join(","));
        assert_eq!(
            header,
            "编号,姓名,性别,世次,字辈,排行,字,号,出生年,出生月,出生日,出生纪年,出生地,去世年,去世月,去世日,去世纪年,去世地,安葬地,简介,父亲,母亲,配偶"
        );

        let rows = csv_rows(&body);
        let names: Vec<&str> = rows.iter().map(|row| row["姓名"].as_str()).collect();
        // 1 世刘守业 → 2 世刘宗仁(1890)、王氏(1895) → 3 世刘德明(1911)、赵氏(1915)
        // → 4 世刘小满(1940)。输入是乱序的，输出必须稳定。
        assert_eq!(
            names,
            vec!["刘守业", "刘宗仁", "王氏", "刘德明", "赵氏", "刘小满"]
        );
        assert_eq!(rows[0]["编号"], "1");
        assert_eq!(rows[0]["性别"], "男");
        assert_eq!(rows[2]["性别"], "女");
    }

    #[test]
    fn csv导出列值正确且关系与地点展示名回退生效() {
        let (g, p, l, m, pl, e) = round_trip_fixture();
        let body = export_csv(data(&g, &p, &l, &m, &pl, &e));
        let rows = csv_rows(&body);
        let row = |name: &str| {
            rows.iter()
                .find(|row| row["姓名"] == name)
                .unwrap_or_else(|| panic!("找不到导出行：{name}"))
        };

        let p1 = row("刘守业");
        assert_eq!(p1["世次"], "1");
        assert_eq!(p1["字辈"], "守");
        assert_eq!(p1["排行"], "1");
        assert_eq!(p1["字"], "守业");
        assert_eq!(p1["号"], "松泉");
        assert_eq!(p1["出生年"], "1860");
        assert_eq!(p1["出生月"], "");
        assert_eq!(p1["出生日"], "");
        assert_eq!(p1["出生纪年"], "清咸丰十年");
        assert_eq!(p1["出生地"], PLACE_HISTORICAL);
        assert_eq!(p1["去世年"], "1932");
        assert_eq!(p1["去世地"], PLACE_MODERN, "历史名为空应回退 modern_name");
        assert_eq!(
            p1["安葬地"], PLACE_ADMIN_CHAIN,
            "历史名/现代名皆空应回退行政区链 + detail"
        );
        assert_eq!(p1["简介"], "谱载：少颖悟，工书法。\n晚年课徒乡里。");

        let p2 = row("刘宗仁");
        assert_eq!(p2["出生年"], "1890");
        assert_eq!(p2["出生月"], "3");
        assert_eq!(p2["出生日"], "12");
        assert_eq!(p2["出生纪年"], "清光绪十六年");
        assert_eq!(p2["父亲"], "刘守业");
        assert_eq!(p2["配偶"], "王氏");

        let p4 = row("刘德明");
        assert_eq!(p4["父亲"], "刘宗仁");
        assert_eq!(p4["母亲"], "王氏");
        assert_eq!(p4["配偶"], "赵氏");

        let p5 = row("刘小满");
        assert_eq!(p5["父亲"], "刘德明");
        assert_eq!(p5["母亲"], "");
        assert_eq!(p5["配偶"], "");
        assert_eq!(p5["出生地"], PLACE_HISTORICAL);
    }

    #[test]
    fn csv导出再解析往返保留人数关系配偶日期地点() {
        let (g, p, l, m, pl, e) = round_trip_fixture();
        let body = export_csv(data(&g, &p, &l, &m, &pl, &e));
        let (batch, warnings) = parse_csv(&body).expect("导出的 CSV 应可重新解析");

        assert!(warnings.is_empty(), "规范导出不应产生告警：{warnings:?}");
        assert_eq!(batch.persons.len(), 6);
        assert_eq!(batch.places.len(), 3, "三个展示名各一个地点，同名的复用");
        assert_eq!(batch.counts().persons, 6);
        assert_eq!(batch.counts().links, 4);
        assert_eq!(batch.counts().partnerships, 2);
        assert_eq!(batch.counts().events, 0, "CSV 不承载自定义事件");

        // 解析后的顺序与导出顺序一致。
        let names: Vec<&str> = batch
            .persons
            .iter()
            .map(|person| person.profile.name.as_str())
            .collect();
        assert_eq!(
            names,
            vec!["刘守业", "刘宗仁", "王氏", "刘德明", "赵氏", "刘小满"]
        );

        let p1 = &batch.persons[index_of(&batch, "刘守业")];
        assert_eq!(p1.profile.sex, Sex::Male);
        assert_eq!(p1.profile.generation, Some(1));
        assert_eq!(p1.profile.generation_char.as_deref(), Some("守"));
        assert_eq!(p1.profile.generation_rank, Some(1));
        assert_eq!(p1.profile.courtesy_name.as_deref(), Some("守业"));
        assert_eq!(p1.profile.art_name.as_deref(), Some("松泉"));
        assert_eq!(
            p1.profile.birth,
            Some(PartialDate {
                year: 1860,
                month: None,
                day: None,
                original: Some("清咸丰十年".into()),
                approximate: false,
            })
        );
        assert_eq!(p1.profile.death, Some(year_only(1932)));
        assert_eq!(
            p1.profile.note.as_deref(),
            Some("谱载：少颖悟，工书法。\n晚年课徒乡里。")
        );
        // 地点引用走 ImportPerson 的序号字段，profile 里的 PlaceId 留给 Store 回填。
        assert_eq!(p1.profile.birth_place, None);
        assert!(p1.birth_place.is_some());

        let p2 = &batch.persons[index_of(&batch, "刘宗仁")];
        assert_eq!(
            p2.profile.birth,
            Some(PartialDate {
                year: 1890,
                month: Some(3),
                day: Some(12),
                original: Some("清光绪十六年".into()),
                approximate: false,
            })
        );
        assert_eq!(p2.profile.death, Some(year_only(1960)));

        // 同名地点（10 号）在各人之间复用同一个序号。
        let p3 = &batch.persons[index_of(&batch, "王氏")];
        let p4 = &batch.persons[index_of(&batch, "刘德明")];
        let p5 = &batch.persons[index_of(&batch, "刘小满")];
        assert_eq!(p1.birth_place, p2.birth_place);
        assert_eq!(p1.birth_place, p3.birth_place);
        assert_eq!(p1.birth_place, p4.birth_place);
        assert_eq!(p1.birth_place, p5.birth_place);
        assert_ne!(p1.death_place, p1.birth_place);
        assert_ne!(p1.burial_place, p1.death_place);
        let place_name = |index: usize| batch.places[index].historical_name.as_str();
        assert_eq!(place_name(p1.birth_place.unwrap()), PLACE_HISTORICAL);
        assert_eq!(place_name(p1.death_place.unwrap()), PLACE_MODERN);
        assert_eq!(place_name(p1.burial_place.unwrap()), PLACE_ADMIN_CHAIN);
        for place in &batch.places {
            assert_eq!(place.precision, CoordPrecision::Unknown);
            assert_eq!(place.lat, None);
            assert_eq!(place.lng, None);
            assert_eq!(place.modern_name, None, "CSV 导入不做 geocode，不补现代名");
            assert_eq!(place.note, None);
        }

        // 关系：用序号核对方向与角色。
        let i1 = index_of(&batch, "刘守业");
        let i2 = index_of(&batch, "刘宗仁");
        let i3 = index_of(&batch, "王氏");
        let i4 = index_of(&batch, "刘德明");
        let i5 = index_of(&batch, "刘小满");
        let i_zhao = index_of(&batch, "赵氏");
        let has_link = |parent: usize, child: usize, role: ParentRole| {
            batch.links.iter().any(|link| {
                link.parent == parent
                    && link.child == child
                    && link.role == role
                    && link.kind == RelationKind::Biological
            })
        };
        assert_eq!(batch.links.len(), 4);
        assert!(has_link(i1, i2, ParentRole::Father));
        assert!(has_link(i2, i4, ParentRole::Father));
        assert!(has_link(i3, i4, ParentRole::Mother));
        assert!(has_link(i4, i5, ParentRole::Father));

        // 配偶：a 小 b 大，去重、默认婚姻、无地点。
        assert_eq!(batch.partnerships.len(), 2);
        let pairs: Vec<(usize, usize)> = batch
            .partnerships
            .iter()
            .map(|partnership| (partnership.a, partnership.b))
            .collect();
        let expect_pair = |x: usize, y: usize| (x.min(y), x.max(y));
        assert!(pairs.contains(&expect_pair(i2, i3)));
        assert!(pairs.contains(&expect_pair(i4, i_zhao)));
        for partnership in &batch.partnerships {
            assert!(partnership.a < partnership.b);
            assert_eq!(partnership.profile.kind, PartnershipKind::Married);
            assert_eq!(partnership.profile.start_date, None);
            assert_eq!(partnership.profile.end_date, None);
            assert_eq!(partnership.place, None);
            assert_eq!(partnership.profile.place, None);
        }

        // 结构校验应通过。
        import::validate(&batch).expect("导出的 CSV 往返批次应通过结构校验");
    }

    #[test]
    fn csv导出不承载事件且未知列不影响导入() {
        let (g, p, l, m, pl, e) = round_trip_fixture();
        let body = export_csv(data(&g, &p, &l, &m, &pl, &e));
        assert!(!body.contains("迁居吉安"), "CSV 没有事件列，不应导出事件");

        let source = "姓名,备注,编号\n张三,随便,1\n";
        let (batch, warnings) = parse_csv(source).expect("未知列应被忽略");
        assert_eq!(batch.persons.len(), 1);
        assert_eq!(batch.persons[0].profile.name, "张三");
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    // ------------------------- CSV 消歧、配偶、警告 -------------------------

    #[test]
    fn csv同名成员在关系列写姓名加编号并可被导入还原() {
        let gene = genealogy();
        let mut p1 = person(1, "刘守业", Some(1));
        p1.profile.birth = Some(year_only(1860));
        let p2 = person(2, "刘德明", Some(2));
        let p5 = person(5, "刘德明", Some(2));
        let mut p3 = person(3, "刘小满", Some(3));
        p3.profile.birth = Some(year_only(1940));
        let p4 = person(4, "王氏", Some(2));
        let p7 = person(7, "王氏", Some(2));
        let p6 = person(6, "刘大", Some(2));
        let p8 = person(8, "张氏", Some(3));
        let persons = vec![
            p8.clone(),
            p5.clone(),
            p6.clone(),
            p1.clone(),
            p2.clone(),
            p4.clone(),
            p7.clone(),
            p3.clone(),
        ];
        // 刘小满的亲生父亲是 5 号刘德明、母亲是 7 号王氏；两位同名者不能被串错。
        let links = vec![
            link(5, 3, ParentRole::Father, RelationKind::Biological),
            link(7, 3, ParentRole::Mother, RelationKind::Biological),
        ];
        // 刘大(6) 同时与两位同名的王氏（4 号、7 号）成婚；刘小满与张氏成婚。
        let partnerships = vec![
            partnership(1, 4, 6, PartnershipKind::Married, None, None, None),
            partnership(2, 6, 7, PartnershipKind::Married, None, None, None),
            partnership(3, 3, 8, PartnershipKind::Married, None, None, None),
        ];
        let places: Vec<Place> = Vec::new();
        let events: Vec<Event> = Vec::new();
        let body = export_csv(data(
            &gene,
            &persons,
            &links,
            &partnerships,
            &places,
            &events,
        ));
        let rows = csv_rows(&body);
        let row = |id: &str| {
            rows.iter()
                .find(|row| row["编号"] == id)
                .unwrap_or_else(|| panic!("找不到编号 {id} 的导出行"))
        };

        // 导出顺序：世次 → 出生年 → 编号：1, 2, 4, 5, 6, 7, 3, 8。
        let ids: Vec<&str> = rows.iter().map(|row| row["编号"].as_str()).collect();
        assert_eq!(ids, vec!["1", "2", "4", "5", "6", "7", "3", "8"]);

        // 同名重人：关系列自动带编号（编号 = 导出时的内部 id）；唯一姓名不写编号。
        assert_eq!(row("3")["父亲"], "刘德明(5)");
        assert_eq!(row("3")["母亲"], "王氏(7)");
        assert_eq!(row("3")["配偶"], "张氏", "姓名唯一时不写编号");
        assert_eq!(
            row("6")["配偶"],
            "王氏(4)|王氏(7)",
            "同名配偶逐人消歧并用 | 分隔"
        );
        assert_eq!(row("2")["姓名"], "刘德明", "姓名列本身不带编号");
        assert_eq!(row("5")["姓名"], "刘德明");
        assert_eq!(row("1")["父亲"], "");

        // 重新导入：按编号解析到正确的同名成员，配偶去重且忽略顺序。
        let (batch, warnings) = parse_csv(&body).expect("带消歧编号的 CSV 应可解析");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(batch.persons.len(), 8);

        // 解析顺序同导出：0 刘守业, 1 刘德明(2), 2 王氏(4), 3 刘德明(5),
        // 4 刘大, 5 王氏(7), 6 刘小满, 7 张氏。
        let i2 = index_of(&batch, "刘德明");
        let i5 = batch
            .persons
            .iter()
            .enumerate()
            .filter(|(_, person)| person.profile.name == "刘德明")
            .map(|(index, _)| index)
            .nth(1)
            .unwrap();
        let i4 = index_of(&batch, "王氏");
        let i7 = batch
            .persons
            .iter()
            .enumerate()
            .filter(|(_, person)| person.profile.name == "王氏")
            .map(|(index, _)| index)
            .nth(1)
            .unwrap();
        let i3 = index_of(&batch, "刘小满");
        let i6 = index_of(&batch, "刘大");
        let i8 = index_of(&batch, "张氏");
        assert_eq!((i2, i4, i5, i6, i7, i3, i8), (1, 2, 3, 4, 5, 6, 7));

        assert_eq!(batch.links.len(), 2);
        assert!(batch.links.iter().any(|l| {
            l.parent == i5
                && l.child == i3
                && l.role == ParentRole::Father
                && l.kind == RelationKind::Biological
        }));
        assert!(batch.links.iter().any(|l| {
            l.parent == i7
                && l.child == i3
                && l.role == ParentRole::Mother
                && l.kind == RelationKind::Biological
        }));
        assert!(
            !batch.links.iter().any(|l| l.parent == i2 || l.parent == i4),
            "不应串到同名的另一位刘德明/王氏"
        );

        // 3 对配偶；刘大分别与两位王氏各成一对，不会串到同名的另一位。
        assert_eq!(batch.partnerships.len(), 3);
        let pairs: HashSet<(usize, usize)> = batch
            .partnerships
            .iter()
            .map(|partnership| (partnership.a, partnership.b))
            .collect();
        let pair = |x: usize, y: usize| (x.min(y), x.max(y));
        assert!(pairs.contains(&pair(i4, i6)));
        assert!(pairs.contains(&pair(i6, i7)));
        assert!(pairs.contains(&pair(i3, i8)));

        import::validate(&batch).expect("消歧往返后的批次应通过结构校验");
    }

    #[test]
    fn csv配偶多人与全角分隔去重且忽略顺序() {
        let source = "\
姓名,配偶
刘大,王氏|赵氏
王氏,刘大
赵氏,刘大｜刘大
";
        let (batch, warnings) = parse_csv(source).expect("应可解析");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(batch.persons.len(), 3);
        assert_eq!(
            batch.partnerships.len(),
            2,
            "双向书写、重复与全角分隔都应去重"
        );
        let pairs: HashSet<(usize, usize)> = batch
            .partnerships
            .iter()
            .map(|partnership| (partnership.a, partnership.b))
            .collect();
        assert!(pairs.contains(&(0, 1)));
        assert!(pairs.contains(&(0, 2)));
        for partnership in &batch.partnerships {
            assert!(partnership.a < partnership.b);
            assert_eq!(partnership.profile.kind, PartnershipKind::Married);
            assert_eq!(partnership.place, None);
        }
        import::validate(&batch).unwrap();
    }

    #[test]
    fn csv配偶列导出用竖线连接() {
        let gene = genealogy();
        let persons = vec![
            person(1, "刘大", None),
            person(2, "王氏", None),
            person(3, "赵氏", None),
        ];
        let links: Vec<ParentChild> = Vec::new();
        let partnerships = vec![
            partnership(1, 1, 2, PartnershipKind::Married, None, None, None),
            partnership(2, 1, 3, PartnershipKind::Divorced, None, None, None),
        ];
        let places: Vec<Place> = Vec::new();
        let events: Vec<Event> = Vec::new();
        let body = export_csv(data(
            &gene,
            &persons,
            &links,
            &partnerships,
            &places,
            &events,
        ));
        let rows = csv_rows(&body);
        let row = |name: &str| rows.iter().find(|row| row["姓名"] == name).unwrap();
        assert_eq!(row("刘大")["配偶"], "王氏|赵氏");
        assert_eq!(row("王氏")["配偶"], "刘大");
        // CSV 没有关系类型列：离异关系导出后也只是普通配偶，导入时按婚姻处理（格式取舍）。
        let (batch, warnings) = parse_csv(&body).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(batch.partnerships.len(), 2);
        assert!(
            batch
                .partnerships
                .iter()
                .all(|partnership| partnership.profile.kind == PartnershipKind::Married)
        );
    }

    #[test]
    fn csv无法解析的关系逐条告警并跳过() {
        let source = "\
编号,姓名,父亲,母亲,配偶
1,刘大,,,
2,刘二,,,
3,张三,不在的人,刘大,李四
4,刘大,,,
";
        // 注意：编号 4 与编号 1 同名不同人；这里先测“找不到”，重名另测。
        let (batch, warnings) = parse_csv(source).expect("应可解析");
        assert_eq!(batch.persons.len(), 4);
        // 张三的母亲“刘大”在本文件有 2 位 → 歧义；父亲“不在的人”找不到；配偶“李四”找不到。
        assert!(
            batch.links.is_empty(),
            "三条坏引用都应跳过：{:?}",
            batch.links
        );
        assert!(batch.partnerships.is_empty());
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("第4行")
            && w.contains("父亲")
            && w.contains("不在的人")
            && w.contains("找不到")));
        assert!(warnings.iter().any(|w| w.contains("第4行")
            && w.contains("母亲")
            && w.contains("刘大")
            && w.contains("同名")));
        assert!(warnings.iter().any(|w| w.contains("第4行")
            && w.contains("配偶")
            && w.contains("李四")
            && w.contains("找不到")));
        import::validate(&batch).expect("被跳过的关系不应留下结构错误");
    }

    #[test]
    fn csv引用自己告警并跳过() {
        let source = "姓名,父亲,母亲,配偶\n张三,张三,张三,张三\n";
        let (batch, warnings) = parse_csv(source).unwrap();
        assert_eq!(batch.persons.len(), 1);
        assert!(batch.links.is_empty());
        assert!(batch.partnerships.is_empty());
        assert_eq!(
            warnings
                .iter()
                .filter(|w| w.contains("不能引用自己"))
                .count(),
            3,
            "{warnings:?}"
        );
        assert!(warnings.iter().any(|w| w.contains("父亲")));
        assert!(warnings.iter().any(|w| w.contains("母亲")));
        assert!(warnings.iter().any(|w| w.contains("配偶")));
        import::validate(&batch).unwrap();
    }

    #[test]
    fn csv编号不存在时回退按姓名唯一匹配() {
        let source = "\
编号,姓名,父亲,配偶
1,刘大,,
2,张三,刘大(999),王氏(999)
3,王氏,,
";
        let (batch, warnings) = parse_csv(source).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(batch.persons.len(), 3);
        assert_eq!(batch.links.len(), 1);
        let i_liu = index_of(&batch, "刘大");
        let i_zhang = index_of(&batch, "张三");
        assert_eq!(batch.links[0].parent, i_liu);
        assert_eq!(batch.links[0].child, i_zhang);
        assert_eq!(batch.links[0].role, ParentRole::Father);
        assert_eq!(batch.partnerships.len(), 1);
        let i_wang = index_of(&batch, "王氏");
        assert_eq!(
            (batch.partnerships[0].a, batch.partnerships[0].b),
            (i_zhang.min(i_wang), i_zhang.max(i_wang))
        );
    }

    #[test]
    fn csv编号重复则该编号不再可用于消歧() {
        let source = "\
编号,姓名,父亲
1,刘大,
1,刘二,
2,张三,刘大(1)
";
        let (batch, warnings) = parse_csv(source).unwrap();
        assert_eq!(batch.persons.len(), 3);
        assert!(batch.links.is_empty(), "重复编号应判歧义而不是随便选一个");
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("编号 1") && w.contains("重复")),
            "{warnings:?}"
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("张三") && w.contains("编号 1") && w.contains("出现多次")),
            "{warnings:?}"
        );
    }

    #[test]
    fn csv空姓名行被跳过并告警() {
        let source = "编号,姓名,父亲\n1,,刘大\n2,张三,\n";
        let (batch, warnings) = parse_csv(source).unwrap();
        assert_eq!(batch.persons.len(), 1);
        assert_eq!(batch.persons[0].profile.name, "张三");
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("第2行") && w.contains("姓名为空")),
            "{warnings:?}"
        );
        // 空姓名行没有进入 by_name，因此不会成为关系目标。
        assert!(batch.links.is_empty());
    }

    #[test]
    fn csv只有表头时返回空批次而空文件或缺姓名列返回错误() {
        let (batch, warnings) = parse_csv("编号,姓名,性别\n").expect("只有表头是合法 CSV");
        assert!(batch.persons.is_empty());
        assert!(warnings.is_empty());

        let error = parse_csv("").unwrap_err();
        assert!(error.to_string().contains("CSV 文件为空"), "{error}");
        let error = parse_csv("\u{feff}   \n\n").unwrap_err();
        assert!(error.to_string().contains("CSV 文件为空"), "{error}");

        let error = parse_csv("编号,父亲\n1,刘大\n").unwrap_err();
        assert!(
            error.to_string().contains("缺少必需的「姓名」列"),
            "{error}"
        );
    }

    #[test]
    fn csv表头顺序无关且支持bom与重名列() {
        let source = "\u{feff}父亲,姓名,编号,未知列
刘大,张三,2,忽略我
,刘大,1,x
";
        let (batch, warnings) = parse_csv(source).unwrap();
        assert_eq!(batch.persons.len(), 2);
        assert_eq!(batch.persons[0].profile.name, "张三");
        assert_eq!(batch.persons[1].profile.name, "刘大");
        assert_eq!(batch.links.len(), 1);
        assert_eq!(batch.links[0].parent, 1);
        assert_eq!(batch.links[0].child, 0);
        assert!(warnings.is_empty(), "{warnings:?}");

        let duplicate = "姓名,父亲,姓名\n张三,刘大,李四\n刘大,,\n";
        let (batch, warnings) = parse_csv(duplicate).unwrap();
        assert_eq!(batch.persons[0].profile.name, "张三", "重复表头采用第一列");
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("重复") && w.contains("姓名")),
            "{warnings:?}"
        );
    }

    #[test]
    fn csv多出的字段告警但行仍导入() {
        let source = "姓名,性别\n张三,男,多出来的一列\n";
        let (batch, warnings) = parse_csv(source).unwrap();
        assert_eq!(batch.persons.len(), 1);
        assert!(
            warnings.iter().any(|w| w.contains("多于表头")),
            "{warnings:?}"
        );
    }

    #[test]
    fn csv性别接受多种写法并忽略大小写空白() {
        let source = "\
姓名,性别
甲,男
乙,女
丙,未记
丁,M
戊,female
己, Male 
庚,unknown
辛,
壬,X
";
        let (batch, warnings) = parse_csv(source).unwrap();
        let sex = |name: &str| {
            batch
                .persons
                .iter()
                .find(|person| person.profile.name == name)
                .unwrap()
                .profile
                .sex
        };
        assert_eq!(sex("甲"), Sex::Male);
        assert_eq!(sex("乙"), Sex::Female);
        assert_eq!(sex("丙"), Sex::Unknown);
        assert_eq!(sex("丁"), Sex::Male);
        assert_eq!(sex("戊"), Sex::Female);
        assert_eq!(sex("己"), Sex::Male);
        assert_eq!(sex("庚"), Sex::Unknown);
        assert_eq!(sex("辛"), Sex::Unknown);
        assert_eq!(sex("壬"), Sex::Unknown);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("壬") && warnings[0].contains("性别"));
    }

    #[test]
    fn csv坏日期按字段降级并告警不panic() {
        let source = "\
姓名,出生年,出生月,出生日,出生纪年,去世年,去世月,去世日,去世纪年
张三,1900,13,5,清光绪,1900,2,32,
李四,1901,,15,,1902,abc,,
王五,,3,4,,,,
赵六,不是数字,2,3,,1899,1,1,
钱七,,6,,约庚寅,,
";
        let (batch, warnings) = parse_csv(source).unwrap();
        let by_name = |name: &str| {
            batch
                .persons
                .iter()
                .find(|person| person.profile.name == name)
                .unwrap()
                .profile
                .clone()
        };

        // 张三：月 13 无效 → 月、日一起丢，只留年 + 原文；日 32 无效 → 只丢日，保留月。
        let zhang = by_name("张三");
        assert_eq!(
            zhang.birth,
            Some(PartialDate {
                year: 1900,
                month: None,
                day: None,
                original: Some("清光绪".into()),
                approximate: false,
            })
        );
        assert_eq!(
            zhang.death,
            Some(PartialDate {
                year: 1900,
                month: Some(2),
                day: None,
                original: None,
                approximate: false,
            })
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("张三") && w.contains("出生月「13」") && w.contains("1-12"))
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("张三") && w.contains("去世日「32」") && w.contains("1-31"))
        );

        // 李四：有日无月 → 丢日；月 abc 无效 → 丢月，只留年。
        let li = by_name("李四");
        assert_eq!(li.birth, Some(year_only(1901)));
        assert_eq!(li.death, Some(year_only(1902)));
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("李四") && w.contains("没有出生月"))
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("李四") && w.contains("去世月「abc」"))
        );

        // 王五：有月/日却没有年 → 整条日期忽略（不猜年份）。
        let wang = by_name("王五");
        assert_eq!(wang.birth, None);
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("王五") && w.contains("却没有出生年"))
        );

        // 赵六：年不是整数 → 整条出生日期忽略；去世日期合法。
        let zhao = by_name("赵六");
        assert_eq!(zhao.birth, None);
        assert_eq!(
            zhao.death,
            Some(PartialDate {
                year: 1899,
                month: Some(1),
                day: Some(1),
                original: None,
                approximate: false,
            })
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("赵六") && w.contains("不是整数") && w.contains("出生年"))
        );

        // 钱七：只有纪年原文没有年 → 忽略日期。
        assert_eq!(by_name("钱七").birth, None);
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("钱七") && w.contains("却没有出生年"))
        );

        // 没有任何一条告警把整行丢掉：五个人都在。
        assert_eq!(batch.persons.len(), 5);
        import::validate(&batch).unwrap();
    }

    #[test]
    fn csv非法数字与世次告警但保留整行() {
        let source = "\
姓名,世次,排行,字辈,字,号,简介
甲,abc,1,德,明,松泉,简介甲
乙,0,2,,,,
丙,3,x,,,,
";
        let (batch, warnings) = parse_csv(source).unwrap();
        assert_eq!(batch.persons.len(), 3);
        let jia = &batch.persons[0].profile;
        assert_eq!(jia.generation, None);
        assert_eq!(jia.generation_rank, Some(1));
        assert_eq!(jia.generation_char.as_deref(), Some("德"));
        assert_eq!(jia.courtesy_name.as_deref(), Some("明"));
        assert_eq!(jia.art_name.as_deref(), Some("松泉"));
        assert_eq!(jia.note.as_deref(), Some("简介甲"));

        let yi = &batch.persons[1].profile;
        assert_eq!(yi.generation, None, "世次 0 不合法，忽略");
        assert_eq!(yi.generation_rank, Some(2));

        let bing = &batch.persons[2].profile;
        assert_eq!(bing.generation, Some(3));
        assert_eq!(bing.generation_rank, None, "排行 x 非整数，忽略");
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("甲") && w.contains("世次") && w.contains("不是整数"))
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("乙") && w.contains("世次") && w.contains("正整数"))
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("丙") && w.contains("排行") && w.contains("不是整数"))
        );
    }

    #[test]
    fn csv卒年早于生年只告警不拒绝() {
        let source = "姓名,出生年,去世年\n张三,1900,1890\n";
        let (batch, warnings) = parse_csv(source).unwrap();
        assert_eq!(batch.persons.len(), 1);
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("张三") && w.contains("卒年") && w.contains("早于生年")),
            "{warnings:?}"
        );
        import::validate(&batch).expect("生卒倒置沿用 GEDCOM 口径，仅告警");
    }

    // ------------------------- CSV 结构错误交给 validate 拒绝 -------------------------

    #[test]
    fn csv世系成环被validate拒绝() {
        let source = "\
编号,姓名,父亲
1,甲,乙(2)
2,乙,甲(1)
";
        let (batch, warnings) = parse_csv(source).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(batch.links.len(), 2);
        let error = import::validate(&batch).unwrap_err();
        assert!(error.to_string().contains("世系成环"), "{error}");
        assert!(
            error.to_string().contains("甲") && error.to_string().contains("乙"),
            "{error}"
        );
    }

    #[test]
    fn csv同一个人既是父亲又是母亲被validate拒绝() {
        let source = "\
编号,姓名,父亲,母亲
1,李四,
2,张三,李四(1),李四(1)
";
        let (batch, warnings) = parse_csv(source).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(batch.links.len(), 2);
        let error = import::validate(&batch).unwrap_err();
        assert!(
            error.to_string().contains("同时") && error.to_string().contains("父亲和母亲"),
            "{error}"
        );
        assert!(
            error.to_string().contains("李四") && error.to_string().contains("张三"),
            "{error}"
        );
    }

    #[test]
    fn csv配偶同时是直系血亲被validate拒绝() {
        let source = "\
编号,姓名,父亲,配偶
1,刘大,,刘二
2,刘二,刘大(1),
";
        let (batch, warnings) = parse_csv(source).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(batch.links.len(), 1);
        assert_eq!(batch.partnerships.len(), 1);
        let error = import::validate(&batch).unwrap_err();
        assert!(error.to_string().contains("直系血亲"), "{error}");
    }

    #[test]
    fn csv父亲母亲都合法时validate通过() {
        let source = "\
编号,姓名,父亲,母亲
1,刘父,
2,王母,
3,刘子,刘父(1),王母(2)
";
        let (batch, warnings) = parse_csv(source).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        import::validate(&batch).expect("正常双亲关系应通过校验");
        assert_eq!(batch.links.len(), 2);
    }

    #[test]
    fn csv导出只保留一位父亲且优先亲生() {
        let gene = genealogy();
        let persons = vec![
            person(1, "刘生父", Some(1)),
            person(2, "刘嗣父", Some(1)),
            person(3, "刘子", Some(2)),
        ];
        let links = vec![
            link(2, 3, ParentRole::Father, RelationKind::Adopted),
            link(1, 3, ParentRole::Father, RelationKind::Biological),
        ];
        let places: Vec<Place> = Vec::new();
        let events: Vec<Event> = Vec::new();
        let body = export_csv(data(&gene, &persons, &links, &[], &places, &events));
        let rows = csv_rows(&body);
        let child = rows.iter().find(|row| row["姓名"] == "刘子").unwrap();
        assert_eq!(
            child["父亲"], "刘生父",
            "CSV 只有一列父亲：优先亲生，过继关系请用 GEDCOM"
        );
        let (batch, warnings) = parse_csv(&body).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(batch.links.len(), 1);
        assert_eq!(batch.links[0].kind, RelationKind::Biological);
    }

    // ------------------------- TXT -------------------------

    /// TXT 测试谱：9 人，覆盖世次排序、生卒葬、字号、简介、双亲、过继、多配偶、
    /// 离异起止时间、子女、事件排序、无世次人物、无日期人物。
    fn txt_fixture() -> (
        Genealogy,
        Vec<Person>,
        Vec<ParentChild>,
        Vec<Partnership>,
        Vec<Place>,
        Vec<Event>,
    ) {
        let genealogy = genealogy();
        let places = vec![
            place(10, PLACE_HISTORICAL),
            Place {
                id: PlaceId::new(11),
                genealogy_id: GenealogyId::new(1),
                profile: PlaceProfile {
                    historical_name: String::new(),
                    modern_name: Some(PLACE_MODERN.into()),
                    ..PlaceProfile::default()
                },
            },
            Place {
                id: PlaceId::new(12),
                genealogy_id: GenealogyId::new(1),
                profile: PlaceProfile {
                    historical_name: String::new(),
                    modern_name: None,
                    province_name: Some("江西省".into()),
                    city_name: Some("吉安市".into()),
                    county_name: Some("吉安县".into()),
                    detail: Some("敦厚镇某村".into()),
                    ..PlaceProfile::default()
                },
            },
        ];

        let mut p1 = person(1, "刘守业", Some(1));
        p1.profile.generation_char = Some("守".into());
        p1.profile.generation_rank = Some(1);
        p1.profile.courtesy_name = Some("守业".into());
        p1.profile.art_name = Some("松泉".into());
        p1.profile.birth = Some(year_only(1860));
        p1.profile.death = Some(year_only(1932));
        p1.profile.birth_place = Some(PlaceId::new(10));
        p1.profile.death_place = Some(PlaceId::new(11));
        p1.profile.burial_place = Some(PlaceId::new(12));
        p1.profile.note = Some("谱载：少颖悟。\n晚年课徒乡里。".into());

        let mut p2 = person(2, "刘宗仁", Some(2));
        p2.profile.birth = Some(year_only(1890));
        p2.profile.death = Some(year_only(1960));
        p2.profile.birth_place = Some(PlaceId::new(10));

        let mut p3 = person(3, "王氏", Some(2));
        p3.profile.sex = Sex::Female;
        p3.profile.birth = Some(year_only(1895));
        p3.profile.birth_place = Some(PlaceId::new(10));

        let mut p4 = person(4, "刘德明", Some(3));
        p4.profile.birth = Some(year_only(1911));
        p4.profile.death = Some(year_only(1998));
        p4.profile.birth_place = Some(PlaceId::new(10));

        let p6 = person(6, "赵氏", Some(3));
        let mut p6 = p6;
        p6.profile.sex = Sex::Female;

        let mut p9 = person(9, "李氏", Some(3));
        p9.profile.sex = Sex::Female;

        let mut p5 = person(5, "刘小满", Some(4));
        p5.profile.birth = Some(year_only(1940));
        p5.profile.birth_place = Some(PlaceId::new(10));

        let p8 = person(8, "刘嗣父", Some(4));
        let p7 = person(7, "刘晚生", None);

        // 故意乱序给入，验证导出会按世次/出生年/编号重排。
        let persons = vec![
            p7.clone(),
            p5.clone(),
            p9.clone(),
            p4.clone(),
            p1.clone(),
            p8.clone(),
            p3.clone(),
            p6.clone(),
            p2.clone(),
        ];
        let links = vec![
            link(1, 2, ParentRole::Father, RelationKind::Biological),
            link(2, 4, ParentRole::Father, RelationKind::Biological),
            link(3, 4, ParentRole::Mother, RelationKind::Biological),
            link(4, 5, ParentRole::Father, RelationKind::Biological),
            link(8, 5, ParentRole::Father, RelationKind::Adopted),
        ];
        let partnerships = vec![
            partnership(
                1,
                2,
                3,
                PartnershipKind::Married,
                Some(year_only(1910)),
                None,
                Some(10),
            ),
            partnership(
                2,
                4,
                6,
                PartnershipKind::Married,
                Some(year_only(1935)),
                None,
                Some(10),
            ),
            partnership(
                3,
                4,
                9,
                PartnershipKind::Divorced,
                Some(year_only(1945)),
                Some(year_only(1955)),
                None,
            ),
        ];
        let events = vec![
            event(
                1,
                4,
                EventKind::Other,
                Some(year_only(1935)),
                Some("中举"),
                Some(10),
                Some("县试第一"),
                2,
            ),
            event(
                2,
                4,
                EventKind::Migration,
                Some(year_only(1930)),
                Some("迁居吉安"),
                Some(11),
                Some("携家迁居"),
                0,
            ),
            event(
                3,
                4,
                EventKind::Appointment,
                None,
                Some("晚年讲学"),
                None,
                None,
                0,
            ),
            event(
                4,
                4,
                EventKind::Appointment,
                Some(year_only(1930)),
                Some("任职县学"),
                None,
                None,
                1,
            ),
        ];
        (genealogy, persons, links, partnerships, places, events)
    }

    #[test]
    fn txt读本包含谱头与关键人物信息() {
        let (g, p, l, m, pl, e) = txt_fixture();
        let txt = export_txt(data(&g, &p, &l, &m, &pl, &e));

        assert!(txt.starts_with("《彭城刘氏六修族谱》"), "{txt:.200}");
        assert!(!txt.trim_start().starts_with('{'), "TXT 不应是 JSON");
        assert!(
            !txt.to_ascii_lowercase().starts_with("<!doctype"),
            "TXT 不应是 HTML"
        );
        assert!(txt.contains("堂号：彭城堂"));
        assert!(txt.contains("郡望：彭城郡"));
        assert!(txt.contains("始祖：刘守业"));
        assert!(txt.contains("谱序："));
        assert!(txt.contains("  谱序第一行：木有本，水有源。"));
        assert!(txt.contains("  谱序第二行：修谱以收族。"));
        assert!(!txt.contains("{"), "TXT 不应是 JSON");
        assert!(!txt.contains("None"), "缺少的数据不应打印成 None");
        assert!(!txt.contains("Some("), "缺少的数据不应打印成 Some(...)");

        // 每人标题、字号、字辈、排行、生卒、地点、简介。
        assert!(txt.contains("【第1世】刘守业（男，1860年—1932年）"));
        assert!(txt.contains("  字：守业　号：松泉"));
        assert!(txt.contains("  字辈：守　排行：1"));
        assert!(txt.contains("  出生：1860年，江西吉安府庐陵县"));
        assert!(txt.contains("  去世：1932年，江西省吉安市吉安县"));
        assert!(txt.contains("  安葬：江西省吉安市吉安县敦厚镇某村"));
        assert!(txt.contains("  简介：谱载：少颖悟。"));
        assert!(txt.contains("    晚年课徒乡里。"));

        // 无世次人物、无日期人物也要优雅呈现。
        assert!(txt.contains("【世次未记】刘晚生（男，生卒未记）"));
        assert!(txt.contains("【第3世】赵氏（女，生卒未记）"));
    }

    #[test]
    fn txt读本按世次出生年编号稳定排序() {
        let (g, p, l, m, pl, e) = txt_fixture();
        let txt = export_txt(data(&g, &p, &l, &m, &pl, &e));

        // 标题只出现一次，可以拿人物标题在全文中第一次出现的位置断言顺序。
        let order = [
            "【第1世】刘守业",
            "【第2世】刘宗仁",
            "【第2世】王氏",
            "【第3世】刘德明",
            "【第3世】赵氏",
            "【第3世】李氏",
            // 第 4 世里，出生年 1940 的刘小满排在无出生年的刘嗣父之前。
            "【第4世】刘小满",
            "【第4世】刘嗣父",
            "【世次未记】刘晚生",
        ];
        let mut cursor = 0usize;
        for title in order {
            let position = txt
                .find(title)
                .unwrap_or_else(|| panic!("TXT 缺少人物标题：{title}"));
            assert!(
                position >= cursor,
                "人物顺序不稳定：{title} 出现在 {position}，前一个在 {cursor}"
            );
            cursor = position;
        }
        assert!(txt.contains("全谱共 9 人。"));
    }

    #[test]
    fn txt读本包含父母配偶子女并标注关系类型与过继() {
        let (g, p, l, m, pl, e) = txt_fixture();
        let txt = export_txt(data(&g, &p, &l, &m, &pl, &e));

        // 父母（来自 links）
        assert!(txt.contains("  父母："));
        assert!(txt.contains("    父：刘守业"));
        assert!(txt.contains("    父：刘宗仁\n    母：王氏"));
        // 生父 + 嗣父并列，非亲生加标注；子女侧同样标注。
        assert!(txt.contains("    父：刘德明\n    父：刘嗣父（过继）"));
        assert!(txt.contains("    刘小满（过继）"));

        // 配偶（来自 partnerships）：关系类型、时间、地点。
        assert!(txt.contains("  配偶："));
        assert!(txt.contains("    刘宗仁（婚姻；1910年；江西吉安府庐陵县）"));
        assert!(txt.contains("    赵氏（婚姻；1935年；江西吉安府庐陵县）"));
        assert!(txt.contains("    李氏（离异；1945年—1955年）"));

        // 子女（来自 links）
        assert!(txt.contains("  子女："));
        assert!(txt.contains("    刘宗仁"));
        assert!(txt.contains("    刘德明"));
        // 赵氏没有父母/子女，但不该出现空的标签。
        assert!(!txt.contains("父母：\n\n"));
        assert!(!txt.contains("配偶：\n\n"));
        assert!(!txt.contains("子女：\n\n"));
    }

    #[test]
    fn txt读本事件按时间排序且无日期排最后() {
        let (g, p, l, m, pl, e) = txt_fixture();
        let txt = export_txt(data(&g, &p, &l, &m, &pl, &e));

        assert!(txt.contains("  事件："));
        assert!(txt.contains(
            "    1930年　迁徙　标题：迁居吉安　地点：江西省吉安市吉安县　描述：携家迁居"
        ));
        assert!(txt.contains("    1930年　任职　标题：任职县学"));
        assert!(
            txt.contains("    1935年　其他　标题：中举　地点：江西吉安府庐陵县　描述：县试第一")
        );
        assert!(txt.contains("    任职　标题：晚年讲学"));

        // 1930 的迁徙（story_order 0）→ 1930 的任职（story_order 1）→ 1935 中举
        // → 无日期的晚年讲学。
        let migration = txt.find("标题：迁居吉安").unwrap();
        let appointment = txt.find("标题：任职县学").unwrap();
        let honor = txt.find("标题：中举").unwrap();
        let undated = txt.find("标题：晚年讲学").unwrap();
        assert!(
            migration < appointment && appointment < honor && honor < undated,
            "事件应按时间升序、同年按 story_order、无日期最后：{migration}/{appointment}/{honor}/{undated}"
        );
    }

    #[test]
    fn txt空谱优雅说明而不产生空人物段() {
        let gene = genealogy();
        let persons: Vec<Person> = Vec::new();
        let links: Vec<ParentChild> = Vec::new();
        let partnerships: Vec<Partnership> = Vec::new();
        let places: Vec<Place> = Vec::new();
        let events: Vec<Event> = Vec::new();
        let txt = export_txt(data(
            &gene,
            &persons,
            &links,
            &partnerships,
            &places,
            &events,
        ));
        assert!(txt.starts_with("《彭城刘氏六修族谱》"));
        assert!(txt.contains("本谱暂未录入人物。"));
        assert!(!txt.contains("全谱共"));
        assert!(!txt.contains("【第"));
    }
}
