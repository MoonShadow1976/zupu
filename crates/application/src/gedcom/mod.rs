//! GEDCOM 导入解析（5.5.1 / 7.0 的一个子集）。
//!
//! 只认中文族谱真正用得上的部分：成员、家庭、姓名、性别、生卒葬、日期、地点，
//! 以及迁徙/婚嫁/任职这类事件。刻意不追求完整规范——完整解析器要处理来源引用、
//! 多媒体、提交者、结构校验，这些和“把谱搬进来”没有关系，代价远大于收益。
//!
//! 解析错误不抛异常，而是尽量救回能救的记录并累积告警：
//! 导入别人的导出文件时，一条坏行不该让整份谱作废。

mod date;
pub mod export;
mod line;

use zupu_domain::{CoordPrecision, EventKind, PartialDate, RelationKind, Sex};

pub use date::parse_date;
pub use export::{ExportInput, export};

/// 解析结果。`families` 本身不入库，只用来推导世系边和婚姻事件。
#[derive(Debug, Default)]
pub struct ParsedGedcom {
    pub individuals: Vec<Individual>,
    pub families: Vec<Family>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Individual {
    pub xref: String,
    pub name: String,
    pub sex: Sex,
    pub birth: Option<PartialDate>,
    pub birth_place: Option<ParsedPlace>,
    pub death: Option<PartialDate>,
    pub death_place: Option<ParsedPlace>,
    pub burial_place: Option<ParsedPlace>,
    /// GEDCOM 没有世次字段，个别中文导出工具会用 `_GENERATION` 自定义标签补上。
    pub generation: Option<i32>,
    pub note: Option<String>,
    /// 生卒葬之外的人生事件。生卒葬的信息进了成员字段，不在这里重复。
    pub events: Vec<ParsedEvent>,
    /// 通过 `FAMC` + `PEDI` 声明的非亲生家庭关系（过继/继/抚养）。
    /// 不记的话，继子会被当成亲生，整条世系的含义就变了。
    pub family_relations: Vec<(String, RelationKind)>,
}

/// 解析出来的地点。
///
/// 标准 GEDCOM 的 `PLAC` 只有地名，坐标要靠厂商扩展标签（本项目用 `_LATI`/`_LONG`/`_PREC`）。
/// 没有坐标时 `precision` 保持 `Unknown`——那是“只有名字”的诚实表达。
#[derive(Debug, Clone)]
pub struct ParsedPlace {
    pub name: String,
    pub lat: Option<f64>,
    pub lng: Option<f64>,
    pub precision: CoordPrecision,
}

#[derive(Debug, Clone, Default)]
pub struct Family {
    pub xref: String,
    pub husband: Option<String>,
    pub wife: Option<String>,
    pub children: Vec<String>,
    pub marriage: Option<ParsedEvent>,
    /// 离异事件。时间写入伴侣关系的 `end_date`，不单独成为人物事件。
    pub divorce: Option<ParsedEvent>,
    /// 非离异关系（分居/伴侣等）的结束日期，用自定义标签 `_END` 保留。
    pub end_date: Option<PartialDate>,
    /// 厂商扩展标签 `_REL`：伴侣/分居等 GEDCOM 标准没有的状态。
    pub relation: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ParsedEvent {
    pub kind: EventKind,
    pub date: Option<PartialDate>,
    pub place: Option<ParsedPlace>,
    /// 只有落到 `EventKind::Other` 时才有值，用来保留原始标签名或 `TYPE` 的值。
    pub title: Option<String>,
    pub note: Option<String>,
}

pub fn parse(source: &str) -> ParsedGedcom {
    let mut warnings = Vec::new();
    let nodes = line::build(source, &mut warnings);
    let mut parsed = ParsedGedcom {
        warnings,
        ..ParsedGedcom::default()
    };

    for node in &nodes {
        match node.tag.as_str() {
            "INDI" => {
                if let Some(xref) = &node.xref {
                    let individual = interpret_individual(xref, node, &mut parsed.warnings);
                    parsed.individuals.push(individual);
                }
            }
            "FAM" => {
                if let Some(xref) = &node.xref {
                    parsed.families.push(interpret_family(xref, node));
                }
            }
            "HEAD" => check_encoding(node, &mut parsed.warnings),
            // SUBN/SOUR/OBJE/REPO/NOTE 等与族谱内容无关，直接忽略。
            _ => {}
        }
    }

    parsed
}

fn interpret_individual(xref: &str, node: &line::Node, warnings: &mut Vec<String>) -> Individual {
    let mut individual = Individual {
        xref: xref.to_string(),
        name: String::new(),
        sex: Sex::Unknown,
        birth: None,
        birth_place: None,
        death: None,
        death_place: None,
        burial_place: None,
        generation: None,
        note: None,
        events: Vec::new(),
        family_relations: Vec::new(),
    };

    for child in &node.children {
        match child.tag.as_str() {
            "NAME" if individual.name.is_empty() => individual.name = full_name(child),
            "SEX" => individual.sex = parse_sex(&child.value),
            "BIRT" => {
                let (date, place) = date_and_place(child);
                individual.birth = date;
                individual.birth_place = place;
            }
            "DEAT" => {
                let (date, place) = date_and_place(child);
                individual.death = date;
                individual.death_place = place;
            }
            "BURI" => {
                let (date, place) = date_and_place(child);
                individual.burial_place = place.clone();
                // 成员表没有“葬日”字段，有日期就顺手留一条事件，
                // 否则这条时间信息在导入时就被静默丢掉了。
                if date.is_some() {
                    individual.events.push(ParsedEvent {
                        kind: EventKind::Burial,
                        date,
                        place,
                        title: None,
                        note: None,
                    });
                }
            }
            "NOTE" => {
                let text = child.value.trim();
                if !text.is_empty() {
                    individual.note = Some(text.to_string());
                }
            }
            "_GENERATION" | "GENERATION" => {
                individual.generation = child.value.trim().parse().ok();
            }
            "FAMC" => {
                // PEDI 挂在 FAMC 下面：说明这条亲子边是过继/继/抚养，而不是亲生。
                // 标准值还有 birth/biological；缺省或 birth 都按亲生处理，不必单独记。
                let xref = child.value.trim();
                if !xref.is_empty() {
                    let pedi = child
                        .children
                        .iter()
                        .find(|grand| grand.tag == "PEDI")
                        .map(|grand| grand.value.trim().to_ascii_lowercase());
                    let kind = match pedi.as_deref() {
                        Some("adopted") => RelationKind::Adopted,
                        Some("step") => RelationKind::Step,
                        Some("foster") => RelationKind::Foster,
                        _ => RelationKind::Biological,
                    };
                    if kind != RelationKind::Biological {
                        individual.family_relations.push((xref.to_string(), kind));
                    }
                }
            }
            _ => {
                if let Some(kind) = event_kind(&child.tag) {
                    let (date, place) = date_and_place(child);
                    individual.events.push(ParsedEvent {
                        kind,
                        date,
                        place,
                        // EVEN 是通用事件标签，真正的类型写在 TYPE 里；
                        // 连 TYPE 都没有时就把标签名带上，免得事件变成无名记录。
                        title: (kind == EventKind::Other)
                            .then(|| type_of(child).unwrap_or_else(|| child.tag.clone())),
                        note: note_of(child),
                    });
                }
            }
        }
    }

    if individual.name.is_empty() {
        // 空名讳在库里是非法值，但为了一个漏填的 NAME 丢掉整条记录更糟。
        // 用记录号占位，让用户导入后一眼看出哪条需要补。
        individual.name = format!("未记名（{}）", xref.trim_matches('@'));
        warnings.push(format!("{xref} 缺少 NAME，已用占位名"));
    }

    individual
}

fn interpret_family(xref: &str, node: &line::Node) -> Family {
    let mut family = Family {
        xref: xref.to_string(),
        ..Family::default()
    };

    for child in &node.children {
        match child.tag.as_str() {
            "HUSB" => family.husband = Some(child.value.trim().to_string()),
            "WIFE" => family.wife = Some(child.value.trim().to_string()),
            "CHIL" => family.children.push(child.value.trim().to_string()),
            "MARR" => {
                let (date, place) = date_and_place(child);
                family.marriage = Some(ParsedEvent {
                    kind: EventKind::Marriage,
                    date,
                    place,
                    title: None,
                    note: note_of(child),
                });
            }
            "DIV" => {
                let (date, place) = date_and_place(child);
                family.divorce = Some(ParsedEvent {
                    kind: EventKind::Marriage,
                    date,
                    place,
                    title: None,
                    note: note_of(child),
                });
            }
            "_REL" => {
                let value = child.value.trim().to_ascii_lowercase();
                if !value.is_empty() {
                    family.relation = Some(value);
                }
            }
            "_END" => {
                let (date, _) = date_and_place(child);
                family.end_date = date;
            }
            _ => {}
        }
    }

    family
}

/// `NAME` 的解释。
///
/// GEDCOM 的规范写法是 `John /Smith/`，斜杠里是姓、斜杠外是名，而中文谱常写成
/// `刘 /德明/` 或干脆 `刘德明`。这里不猜“斜杠内外谁是姓”——中文姓名本来就是
/// 姓在名前，按原顺序拼回去即可；只有 GIVN/SURN 子标签存在时才用结构化信息。
fn full_name(node: &line::Node) -> String {
    let mut surname = None;
    let mut given = None;
    for child in &node.children {
        match child.tag.as_str() {
            "SURN" => surname = Some(child.value.trim().to_string()),
            "GIVN" => given = Some(child.value.trim().to_string()),
            _ => {}
        }
    }

    match (surname, given) {
        (Some(surname), Some(given)) => format!("{surname}{given}"),
        (Some(surname), None) => surname,
        (None, Some(given)) => given,
        (None, None) => node
            .value
            .replace('/', "")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(""),
    }
}

fn parse_sex(value: &str) -> Sex {
    match value.trim().to_ascii_uppercase().as_str() {
        "M" | "MALE" => Sex::Male,
        "F" | "FEMALE" => Sex::Female,
        _ => Sex::Unknown,
    }
}

/// 事件标签到本项目事件类型的映射。
///
/// 映射表是“有损”的：GEDCOM 有几十种事件标签，我们只有 8 种类型。
/// 没被识别的标签落到 `Other` 并保留原始标签名，宁可显示得粗一点，也不要丢事件。
fn event_kind(tag: &str) -> Option<EventKind> {
    Some(match tag {
        "RESI" | "EMIG" | "IMMI" => EventKind::Migration,
        "MARR" | "DIV" => EventKind::Marriage,
        "OCCU" => EventKind::Appointment,
        "EDUC" | "GRAD" => EventKind::Honor,
        "EVEN" | "CENS" | "PROB" | "WILL" | "CHR" | "BAPM" | "CONF" | "RETI" | "ADOP" => {
            EventKind::Other
        }
        _ => return None,
    })
}

fn date_and_place(node: &line::Node) -> (Option<PartialDate>, Option<ParsedPlace>) {
    let mut date = None;
    let mut original = None;
    let mut place = None;
    for child in &node.children {
        match child.tag.as_str() {
            "DATE" => date = parse_date(&child.value),
            // 纪年原文放在自定义标签里：DATE 只能表达公历，中文年号塞不进去。
            "_ORIGDATE" => {
                let text = child.value.trim();
                if !text.is_empty() {
                    original = Some(text.to_string());
                }
            }
            "PLAC" => place = parse_place(child),
            _ => {}
        }
    }

    // `_ORIGDATE` 可能排在 DATE 前面，所以等整轮扫完再合，而不是边扫边赋。
    if let (Some(date), Some(original)) = (date.as_mut(), original) {
        date.original = Some(original);
    }
    (date, place)
}

fn parse_place(node: &line::Node) -> Option<ParsedPlace> {
    let name = node.value.trim();
    if name.is_empty() {
        return None;
    }

    let mut lat = None;
    let mut lng = None;
    let mut declared = None;
    for child in &node.children {
        match child.tag.as_str() {
            "_LATI" => lat = child.value.trim().parse::<f64>().ok(),
            "_LONG" => lng = child.value.trim().parse::<f64>().ok(),
            "_PREC" => {
                declared = child
                    .value
                    .trim()
                    .parse::<i64>()
                    .ok()
                    .map(CoordPrecision::from_i64);
            }
            _ => {}
        }
    }

    // 半个坐标比没有坐标更糟：地图库会把它画到 0 度经线上。
    let (lat, lng, precision) = match (lat, lng) {
        (Some(lat), Some(lng)) => (
            Some(lat),
            Some(lng),
            // 别家软件只给坐标不给精度时按县级算：这是中文族谱最现实的可达精度。
            declared.unwrap_or(CoordPrecision::County),
        ),
        _ => (None, None, CoordPrecision::Unknown),
    };

    Some(ParsedPlace {
        name: name.to_string(),
        lat,
        lng,
        precision,
    })
}

fn type_of(node: &line::Node) -> Option<String> {
    node.children
        .iter()
        .find(|child| child.tag == "TYPE")
        .map(|child| child.value.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn note_of(node: &line::Node) -> Option<String> {
    node.children
        .iter()
        .find(|child| child.tag == "NOTE")
        .map(|child| child.value.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn check_encoding(head: &line::Node, warnings: &mut Vec<String>) {
    for child in &head.children {
        if child.tag != "CHAR" {
            continue;
        }
        let declared = child.value.trim().to_ascii_uppercase();
        if declared != "UTF-8" && declared != "UTF8" {
            warnings.push(format!(
                "文件声明的字符集是 {declared}，本导入只按 UTF-8 解码，中文可能已经是乱码"
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
0 HEAD
1 CHAR UTF-8
0 @I1@ INDI
1 NAME 刘守业
1 SEX M
1 BIRT
2 DATE 1860
2 PLAC 江西吉安府庐陵县
0 @I2@ INDI
1 NAME 刘 /宗仁/
1 SEX M
1 _GENERATION 2
0 @I3@ INDI
1 NAME 刘德明
1 SEX M
1 BIRT
2 DATE 12 MAR 1911
2 PLAC 江西吉安府庐陵县
1 DEAT
2 DATE 1998
2 PLAC 江西吉安
1 NOTE 谱载：少颖悟，工书法。
0 @F1@ FAM
1 HUSB @I1@
1 CHIL @I2@
0 @F2@ FAM
1 HUSB @I2@
1 CHIL @I3@
1 MARR
2 DATE 1935
0 TRLR
";

    #[test]
    fn 读出成员与家庭() {
        let parsed = parse(SAMPLE);
        assert_eq!(parsed.individuals.len(), 3);
        assert_eq!(parsed.families.len(), 2);
        assert_eq!(parsed.families[0].children, vec!["@I2@"]);
    }

    #[test]
    fn 姓名去掉斜杠并按原顺序拼接() {
        let parsed = parse(SAMPLE);
        assert_eq!(parsed.individuals[0].name, "刘守业");
        assert_eq!(parsed.individuals[1].name, "刘宗仁");
    }

    #[test]
    fn 生日与生地落到字段上() {
        let parsed = parse(SAMPLE);
        let third = &parsed.individuals[2];
        assert_eq!(third.birth.as_ref().map(|d| d.year), Some(1911));
        assert_eq!(
            third.birth_place.as_ref().map(|place| place.name.as_str()),
            Some("江西吉安府庐陵县")
        );
        assert_eq!(
            third.death_place.as_ref().map(|place| place.name.as_str()),
            Some("江西吉安")
        );
        assert_eq!(third.note.as_deref(), Some("谱载：少颖悟，工书法。"));
    }

    #[test]
    fn 自定义世次标签被读出() {
        let parsed = parse(SAMPLE);
        assert_eq!(parsed.individuals[1].generation, Some(2));
        assert_eq!(parsed.individuals[0].generation, None);
    }

    #[test]
    fn 婚姻事件挂在家庭上() {
        let parsed = parse(SAMPLE);
        let marriage = parsed.families[1].marriage.as_ref().unwrap();
        assert_eq!(marriage.kind, EventKind::Marriage);
        assert_eq!(marriage.date.as_ref().map(|d| d.year), Some(1935));
    }

    #[test]
    fn 续行被合并进上一条的值() {
        let parsed = parse("0 @I1@ INDI\n1 NAME 刘\n2 CONC 德明\n");
        assert_eq!(parsed.individuals[0].name, "刘德明");
    }

    #[test]
    fn 缺名讳时用占位名并告警() {
        let parsed = parse("0 @I9@ INDI\n1 SEX M\n");
        assert_eq!(parsed.individuals[0].name, "未记名（I9）");
        assert!(parsed.warnings.iter().any(|w| w.contains("NAME")));
    }
}
