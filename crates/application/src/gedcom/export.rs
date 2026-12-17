//! GEDCOM 导出。
//!
//! 与导入是同一份规则的镜像：导入能认的标签，导出也写；导出写的，导入也认。
//! 这一点靠 `round_trip` 测试守住——一张谱导出去再导回来，人数、世系边、生卒年
//! 必须原样还在。族谱数据要活几十年，能不能带走比能不能导入更重要。
//!
//! 自定义标签（GEDCOM 用 `_` 前缀表示厂商扩展，这是规范内的做法）：
//! - `_GENERATION`：世次，标准里没有这个字段，而中文族谱离了它没法排序
//! - `_ORIGDATE`：纪年原文（“清宣统三年”），DATE 里只有换算后的公历
//! - `_LATI` / `_LONG` / `_PREC`：坐标与精度，标准 PLAC 只有地名
//! - `_REL`：伴侣 / 分居 / 未记等 GEDCOM 标准没有的配偶关系状态

use std::collections::{HashMap, HashSet};

use zupu_domain::{
    Event, EventId, EventKind, Genealogy, ParentChild, ParentRole, PartialDate, Partnership,
    PartnershipKind, Person, PersonId, Place, PlaceId, RelationKind, Sex,
};

pub struct ExportInput<'a> {
    pub genealogy: &'a Genealogy,
    pub persons: &'a [Person],
    pub links: &'a [ParentChild],
    pub partnerships: &'a [Partnership],
    pub places: &'a [Place],
    pub events: &'a [Event],
}

/// GEDCOM 对单行长度有建议上限，超了有些工具会截断。
/// 取 200 而不是 255，是给层号、标签和空格留余量。
const MAX_LINE: usize = 200;

/// 复姓表。
///
/// 拆姓名只为让 `NAME` 符合 GEDCOM 的 `名 /姓/` 写法以便和其它软件互通；
/// 拆错了也不会丢信息——本项目的导入是按原顺序拼回去的。
const COMPOUND_SURNAMES: [&str; 22] = [
    "欧阳", "司马", "上官", "诸葛", "东方", "皇甫", "尉迟", "公孙", "慕容", "长孙", "宇文", "司徒",
    "令狐", "夏侯", "端木", "澹台", "公冶", "宗政", "濮阳", "淳于", "申屠", "钟离",
];

pub fn export(input: &ExportInput<'_>) -> String {
    let mut writer = Writer::new();
    let places: HashMap<PlaceId, &Place> =
        input.places.iter().map(|place| (place.id, place)).collect();
    let mut events: HashMap<PersonId, Vec<&Event>> = HashMap::new();
    for event in input.events {
        events.entry(event.person_id).or_default().push(event);
    }
    // 婚姻日期已经落在 FAM 的 MARR 上；挂在个人名下的同一条婚姻事件不再重复导出，
    // 否则别的软件（以及我们自己再导入时）会看到两段婚姻。
    let skipped_events = skipped_marriage_events(input.partnerships, &events);

    write_head(&mut writer, input.genealogy);

    // 先算家庭，才能在每个成员记录里写出 `FAMC`——过继关系挂在孩子这一侧。
    let families = build_families(input.persons, input.links, input.partnerships);
    let mut memberships: HashMap<PersonId, Vec<(usize, RelationKind)>> = HashMap::new();
    for (index, family) in families.iter().enumerate() {
        for (child, kind) in &family.children {
            memberships.entry(*child).or_default().push((index, *kind));
        }
    }

    for person in input.persons {
        write_individual(
            &mut writer,
            person,
            &places,
            events.get(&person.id).map(Vec::as_slice).unwrap_or(&[]),
            memberships
                .get(&person.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]),
            &skipped_events,
        );
    }

    for (index, family) in families.iter().enumerate() {
        write_family(&mut writer, index, family, input.partnerships, &places);
    }

    writer.line(0, "TRLR", "");
    writer.finish()
}

fn write_head(writer: &mut Writer, genealogy: &Genealogy) {
    writer.line(0, "HEAD", "");
    writer.line(1, "SOUR", "zupu");
    writer.line(2, "VERS", env!("CARGO_PKG_VERSION"));
    writer.line(2, "NAME", "zupu");
    writer.line(1, "GEDC", "");
    writer.line(2, "VERS", "5.5.1");
    writer.line(2, "FORM", "LINEAGE-LINKED");
    writer.line(1, "CHAR", "UTF-8");
    // 谱名、堂号这类信息 GEDCOM 标准里没有位置，塞进 SOUR 的自定义标签里，
    // 至少别的工具忽略它时不会报错。
    writer.text(1, "NOTE", &genealogy.profile.title);
    if let Some(hall) = &genealogy.profile.hall_name {
        writer.line(2, "_HALL", hall);
    }
    if let Some(commandery) = &genealogy.profile.commandery {
        writer.line(2, "_JUNWANG", commandery);
    }
}

fn write_individual(
    writer: &mut Writer,
    person: &Person,
    places: &HashMap<PlaceId, &Place>,
    events: &[&Event],
    memberships: &[(usize, RelationKind)],
    skipped_events: &HashSet<EventId>,
) {
    writer.line(0, &xref(person.id), "INDI");
    writer.line(1, "NAME", &gedcom_name(&person.profile.name));
    writer.line(1, "SEX", sex_tag(person.profile.sex));

    // 孩子引用家庭，过继的还要标 PEDI——不写的话，导出去再导回来就变成亲生。
    for (index, kind) in memberships {
        writer.line(1, "FAMC", &format!("@F{}@", index + 1));
        if *kind != RelationKind::Biological {
            let label = match kind {
                RelationKind::Adopted => "adopted",
                RelationKind::Step => "step",
                RelationKind::Foster => "foster",
                RelationKind::Biological => "birth",
            };
            writer.line(2, "PEDI", label);
        }
    }

    if let Some(generation) = person.profile.generation {
        writer.line(1, "_GENERATION", &generation.to_string());
    }
    if let Some(generation_char) = &person.profile.generation_char {
        writer.line(1, "_GENCHAR", generation_char);
    }
    if let Some(rank) = person.profile.generation_rank {
        writer.line(1, "_GENRANK", &rank.to_string());
    }
    if let Some(courtesy) = &person.profile.courtesy_name {
        writer.line(1, "NICK", courtesy);
    }
    if let Some(art) = &person.profile.art_name {
        writer.line(1, "_ARTNAME", art);
    }

    write_family_event(
        writer,
        "BIRT",
        person.profile.birth.as_ref(),
        person
            .profile
            .birth_place
            .and_then(|id| places.get(&id))
            .copied(),
        false,
    );
    write_family_event(
        writer,
        "DEAT",
        person.profile.death.as_ref(),
        person
            .profile
            .death_place
            .and_then(|id| places.get(&id))
            .copied(),
        false,
    );

    // 葬日没有成员字段，它活在一条 Burial 事件里；把它合回同一行 BURI，
    // 否则导出会让“葬于何处”和“何日葬”分裂成两条记录。
    let burial = events
        .iter()
        .find(|event| event.profile.kind == EventKind::Burial);
    if person.profile.burial_place.is_some() || burial.is_some() {
        write_family_event(
            writer,
            "BURI",
            burial.and_then(|event| event.profile.date.as_ref()),
            person
                .profile
                .burial_place
                .and_then(|id| places.get(&id))
                .copied(),
            false,
        );
    }

    if let Some(note) = &person.profile.note {
        writer.text(1, "NOTE", note);
    }

    for event in events {
        if skipped_events.contains(&event.id) {
            continue;
        }
        // 生卒葬已经在成员字段里写过，不再重复成事件。
        if matches!(
            event.profile.kind,
            EventKind::Birth | EventKind::Death | EventKind::Burial
        ) {
            continue;
        }
        writer.line(1, kind_tag(event.profile.kind), "");
        if let Some(date) = &event.profile.date {
            write_date(writer, 2, date);
        }
        if let Some(place) = event.profile.place.and_then(|id| places.get(&id)).copied() {
            write_place(writer, 2, place);
        }
        if event.profile.kind == EventKind::Other
            && let Some(title) = &event.profile.title
        {
            writer.line(2, "TYPE", title);
        }
        if let Some(description) = &event.profile.description {
            writer.text(2, "NOTE", description);
        }
    }
}

fn write_family_event(
    writer: &mut Writer,
    tag: &str,
    date: Option<&PartialDate>,
    place: Option<&Place>,
    force: bool,
) {
    if !force && date.is_none() && place.is_none() {
        return;
    }
    writer.line(1, tag, "");
    if let Some(date) = date {
        write_date(writer, 2, date);
    }
    if let Some(place) = place {
        write_place(writer, 2, place);
    }
}

/// 写一条 FAM 记录，并把伴侣关系上的婚姻/离异信息放回 FAM 级标签。
fn write_family(
    writer: &mut Writer,
    index: usize,
    family: &Family,
    partnerships: &[Partnership],
    places: &HashMap<PlaceId, &Place>,
) {
    writer.line(0, &format!("@F{}@", index + 1), "FAM");
    if let Some(father) = family.father {
        writer.line(1, "HUSB", &xref(father));
    }
    if let Some(mother) = family.mother {
        writer.line(1, "WIFE", &xref(mother));
    }
    for (child, _) in &family.children {
        writer.line(1, "CHIL", &xref(*child));
    }

    let Some(partnership) = family
        .partnership
        .and_then(|position| partnerships.get(position))
    else {
        return;
    };
    let place = partnership
        .profile
        .place
        .and_then(|id| places.get(&id))
        .copied();
    let kind = partnership.profile.kind;

    // 婚姻：没有日期和地点也要写一个空 MARR，否则再导入时会退化成「未记」。
    // 已离异/分居但保留开始时间的，MARR 仍然写出，DIV 或 _REL 说明结局。
    if kind == PartnershipKind::Married
        || partnership.profile.start_date.is_some()
        || place.is_some()
    {
        write_family_event(
            writer,
            "MARR",
            partnership.profile.start_date.as_ref(),
            place,
            true,
        );
    }
    if kind == PartnershipKind::Divorced {
        writer.line(1, "DIV", "");
        if let Some(end) = &partnership.profile.end_date {
            write_date(writer, 2, end);
        }
    } else if let Some(end) = &partnership.profile.end_date {
        // 分居 / 伴侣关系结束不是 GEDCOM 的 DIV，用自定义标签保留结束日期。
        writer.line(1, "_END", "");
        write_date(writer, 2, end);
    }
    if kind != PartnershipKind::Married {
        writer.line(1, "_REL", kind.as_str());
    }
}

/// 找出已经由 FAM 的 MARR 表达的婚姻事件，避免在个人名下重复导出。
fn skipped_marriage_events(
    partnerships: &[Partnership],
    events: &HashMap<PersonId, Vec<&Event>>,
) -> HashSet<EventId> {
    let mut skipped = HashSet::new();
    for partnership in partnerships {
        let mut candidates: Vec<&Event> = Vec::new();
        for person in [partnership.person_a, partnership.person_b] {
            if let Some(list) = events.get(&person) {
                candidates.extend(list.iter().copied());
            }
        }
        let matched = candidates.into_iter().find(|event| {
            event.profile.kind == EventKind::Marriage
                && event.profile.date == partnership.profile.start_date
                && event.profile.place == partnership.profile.place
                && event.profile.description == partnership.profile.note
                && !skipped.contains(&event.id)
        });
        if let Some(event) = matched {
            skipped.insert(event.id);
        }
    }
    skipped
}

fn write_date(writer: &mut Writer, level: usize, date: &PartialDate) {
    writer.line(level, "DATE", &gedcom_date(date));
    // 换算出来的公历年可能不准，原文才是可追溯的一手材料。
    if let Some(original) = &date.original {
        writer.line(level, "_ORIGDATE", original);
    }
}

fn write_place(writer: &mut Writer, level: usize, place: &Place) {
    writer.line(level, "PLAC", &place.profile.historical_name);
    if let (Some(lat), Some(lng)) = (place.profile.lat, place.profile.lng) {
        writer.line(level + 1, "_LATI", &format!("{lat:.6}"));
        writer.line(level + 1, "_LONG", &format!("{lng:.6}"));
        writer.line(
            level + 1,
            "_PREC",
            &place.profile.precision.as_i64().to_string(),
        );
    }
}

/// 一条家庭记录：一对父母 + 他们的孩子（带关系性质）。
struct Family {
    father: Option<PersonId>,
    mother: Option<PersonId>,
    children: Vec<(PersonId, RelationKind)>,
    /// 对应 `ExportInput::partnerships` 的下标；没有伴侣关系的家庭为 None。
    partnership: Option<usize>,
}

/// 从伴侣关系与世系边重建 FAM 记录。
///
/// 先为每段伴侣关系建一个 FAM（即使还没有子女），再把孩子挂到对应父母的 FAM 下。
/// 一个孩子的父母边按「关系性质」分组：亲生父母、嗣父母、继父母、养父母各自成为一个
/// FAMC 关系；否则「生父 + 生母 + 嗣父」里嗣父会在导出时被丢掉。每条 FAMC 上的
/// `PEDI` 保留该组的关系性质。
fn build_families(
    persons: &[Person],
    links: &[ParentChild],
    partnerships: &[Partnership],
) -> Vec<Family> {
    let groups: HashMap<PersonId, Vec<(Option<PersonId>, Option<PersonId>, RelationKind)>> =
        persons
            .iter()
            .map(|person| (person.id, child_parent_groups(links, person.id)))
            .collect();

    // 从孩子已有的父/母边反推每对伴侣在 GEDCOM 里的 HUSB/WIFE 角色：
    // 双方性别相同或未记时，靠性别猜会把父/母对调；曾经一起出现在孩子边上的，
    // 以实际角色为准。
    let mut pair_roles: HashMap<(PersonId, PersonId), (PersonId, PersonId)> = HashMap::new();
    for child_groups in groups.values() {
        for (father, mother, _) in child_groups {
            if let (Some(father), Some(mother)) = (father, mother) {
                pair_roles
                    .entry(canonical_pair(*father, *mother))
                    .or_insert((*father, *mother));
            }
        }
    }

    let people: HashMap<PersonId, &Person> =
        persons.iter().map(|person| (person.id, person)).collect();
    let mut families: Vec<Family> = Vec::new();
    let mut index: HashMap<(Option<PersonId>, Option<PersonId>), usize> = HashMap::new();

    for (partnership_index, partnership) in partnerships.iter().enumerate() {
        let pair = canonical_pair(partnership.person_a, partnership.person_b);
        let (father, mother) = pair_roles
            .get(&pair)
            .copied()
            .unwrap_or_else(|| gedcom_parents(partnership, &people));
        let key = (Some(father), Some(mother));
        if index.contains_key(&key) {
            continue;
        }
        index.insert(key, families.len());
        families.push(Family {
            father: Some(father),
            mother: Some(mother),
            children: Vec::new(),
            partnership: Some(partnership_index),
        });
    }

    for person in persons {
        let Some(child_groups) = groups.get(&person.id) else {
            continue;
        };
        for (father, mother, kind) in child_groups {
            if father.is_none() && mother.is_none() {
                continue;
            }
            let position = *index.entry((*father, *mother)).or_insert_with(|| {
                families.push(Family {
                    father: *father,
                    mother: *mother,
                    children: Vec::new(),
                    partnership: None,
                });
                families.len() - 1
            });
            families[position].children.push((person.id, *kind));
        }
    }

    families
}

fn canonical_pair(first: PersonId, second: PersonId) -> (PersonId, PersonId) {
    if first.raw() <= second.raw() {
        (first, second)
    } else {
        (second, first)
    }
}

/// 伴侣没有共同子女可参照时，按性别决定 HUSB / WIFE；无法判断时保持 person_a 在前。
fn gedcom_parents(
    partnership: &Partnership,
    people: &HashMap<PersonId, &Person>,
) -> (PersonId, PersonId) {
    let first = partnership.person_a;
    let second = partnership.person_b;
    let first_sex = people.get(&first).map(|person| person.profile.sex);
    let second_sex = people.get(&second).map(|person| person.profile.sex);
    match (first_sex, second_sex) {
        (Some(Sex::Male), Some(Sex::Female)) => (first, second),
        (Some(Sex::Female), Some(Sex::Male)) => (second, first),
        (Some(Sex::Male), _) => (first, second),
        (_, Some(Sex::Male)) => (second, first),
        (Some(Sex::Female), _) => (second, first),
        (_, Some(Sex::Female)) => (first, second),
        _ => (first, second),
    }
}

/// 把某个孩子的父母边按关系性质分组，每组最多取一位父亲、一位母亲。
///
/// 一组对应一条 FAMC 关系：生父 + 生母是一组，嗣父（可能再加嗣母）是另一组。
fn child_parent_groups(
    links: &[ParentChild],
    child: PersonId,
) -> Vec<(Option<PersonId>, Option<PersonId>, RelationKind)> {
    let mut groups: Vec<(RelationKind, Option<PersonId>, Option<PersonId>)> = Vec::new();
    for link in links.iter().filter(|link| link.child == child) {
        let entry = match groups.iter_mut().find(|(kind, ..)| *kind == link.kind) {
            Some(entry) => entry,
            None => {
                groups.push((link.kind, None, None));
                groups.last_mut().expect("刚刚推入分组")
            }
        };
        match link.role {
            ParentRole::Father => entry.1 = entry.1.or(Some(link.parent)),
            ParentRole::Mother => entry.2 = entry.2.or(Some(link.parent)),
        }
    }
    groups.sort_by_key(|(kind, ..)| relation_kind_rank(*kind));
    groups
        .into_iter()
        .map(|(kind, father, mother)| (father, mother, kind))
        .collect()
}

fn relation_kind_rank(kind: RelationKind) -> u8 {
    match kind {
        RelationKind::Biological => 0,
        RelationKind::Adopted => 1,
        RelationKind::Step => 2,
        RelationKind::Foster => 3,
    }
}

fn xref(id: PersonId) -> String {
    format!("@I{}@", id.raw())
}

fn sex_tag(sex: zupu_domain::Sex) -> &'static str {
    match sex {
        zupu_domain::Sex::Male => "M",
        zupu_domain::Sex::Female => "F",
        zupu_domain::Sex::Unknown => "U",
    }
}

fn kind_tag(kind: EventKind) -> &'static str {
    match kind {
        EventKind::Birth => "BIRT",
        EventKind::Death => "DEAT",
        EventKind::Burial => "BURI",
        EventKind::Marriage => "MARR",
        EventKind::Migration => "RESI",
        EventKind::Appointment => "OCCU",
        EventKind::Honor => "EDUC",
        EventKind::Other => "EVEN",
    }
}

fn gedcom_name(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() < 2 {
        return name.to_string();
    }

    // 按字符而不是字节切：中文名一个字符三字节，按字节切片会切在字符中间直接 panic。
    let head: String = chars[..2].iter().collect();
    let surname_len = if chars.len() > 2 && COMPOUND_SURNAMES.contains(&head.as_str()) {
        2
    } else {
        1
    };

    let surname: String = chars[..surname_len].iter().collect();
    let given: String = chars[surname_len..].iter().collect();
    if given.is_empty() {
        surname
    } else {
        format!("{surname} /{given}/")
    }
}

fn gedcom_date(date: &PartialDate) -> String {
    const MONTHS: [&str; 12] = [
        "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
    ];
    let mut text = String::new();
    if date.approximate {
        text.push_str("ABT ");
    }
    if let Some(day) = date.day {
        text.push_str(&day.to_string());
        text.push(' ');
    }
    if let Some(month) = date.month {
        text.push_str(MONTHS[usize::from(month.saturating_sub(1)).min(11)]);
        text.push(' ');
    }
    text.push_str(&date.year.to_string());
    text
}

struct Writer {
    out: String,
}

impl Writer {
    fn new() -> Self {
        Self {
            out: String::with_capacity(4096),
        }
    }

    fn finish(self) -> String {
        self.out
    }

    /// 写一行 `<level> <tag> <value>`，过长的值按 CONC 续行拆开。
    fn line(&mut self, level: usize, tag: &str, value: &str) {
        if value.is_empty() {
            self.out.push_str(&format!("{level} {tag}\n"));
            return;
        }
        let chars: Vec<char> = value.chars().collect();
        let head: String = chars[..chars.len().min(MAX_LINE)].iter().collect();
        self.out.push_str(&format!("{level} {tag} {head}\n"));
        let mut offset = MAX_LINE;
        while offset < chars.len() {
            let end = (offset + MAX_LINE).min(chars.len());
            let chunk: String = chars[offset..end].iter().collect();
            self.out.push_str(&format!("{} CONC {chunk}\n", level + 1));
            offset = end;
        }
    }

    /// 写多行文本：第一行进标签本身，其余按 CONT 续行。
    fn text(&mut self, level: usize, tag: &str, value: &str) {
        let mut lines = value.split('\n');
        self.line(level, tag, lines.next().unwrap_or_default());
        for rest in lines {
            self.line(level + 1, "CONT", rest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 中文姓名按姓在前拆分() {
        assert_eq!(gedcom_name("刘德明"), "刘 /德明/");
        assert_eq!(gedcom_name("欧阳修"), "欧阳 /修/");
        assert_eq!(gedcom_name("刘"), "刘");
    }

    #[test]
    fn 日期按_gedcom_顺序输出() {
        let date = PartialDate {
            year: 1911,
            month: Some(3),
            day: Some(12),
            original: None,
            approximate: false,
        };
        assert_eq!(gedcom_date(&date), "12 MAR 1911");
    }

    #[test]
    fn 不确定的日期带_abt_前缀() {
        let date = PartialDate {
            year: 1911,
            month: None,
            day: None,
            original: Some("约宣统三年".into()),
            approximate: true,
        };
        assert_eq!(gedcom_date(&date), "ABT 1911");
    }

    #[test]
    fn 超长文本按_conc_续行() {
        let mut writer = Writer::new();
        writer.line(2, "NOTE", &"甲".repeat(MAX_LINE + 5));
        let out = writer.finish();
        assert!(out.contains("3 CONC"), "{out}");
        assert_eq!(out.lines().count(), 2);
    }

    #[test]
    fn 换行变成_cont() {
        let mut writer = Writer::new();
        writer.text(1, "NOTE", "第一行\n第二行");
        let out = writer.finish();
        assert!(out.contains("1 NOTE 第一行"));
        assert!(out.contains("2 CONT 第二行"));
    }
}
