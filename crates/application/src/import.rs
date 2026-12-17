//! 导入批次：把解析结果装配成本项目的数据形状，并在落库前做结构校验。
//!
//! 批次内部用**序号**互相引用（第几个地点、第几个人），因为真实 id 要等插入之后才存在。
//! 这是全项目唯一允许用裸下标表示实体引用的地方——它只活在一次导入的生命周期里，
//! 不会泄漏到接口或存储层。

use std::collections::{HashMap, HashSet, VecDeque};

use serde::Serialize;
use zupu_domain::{
    DomainError, EventProfile, ParentChild, ParentRole, PartnershipKind, PartnershipProfile,
    PersonId, PersonProfile, PlaceProfile, RelationKind, find_cycle, is_ancestor,
};

use crate::gedcom::{ParsedGedcom, ParsedPlace};

#[derive(Debug, Default)]
pub struct ImportBatch {
    pub places: Vec<PlaceProfile>,
    pub persons: Vec<ImportPerson>,
    pub links: Vec<ImportLink>,
    pub partnerships: Vec<ImportPartnership>,
}

#[derive(Debug, Clone)]
pub struct ImportPerson {
    pub profile: PersonProfile,
    pub birth_place: Option<usize>,
    pub death_place: Option<usize>,
    pub burial_place: Option<usize>,
    pub events: Vec<ImportEvent>,
}

#[derive(Debug, Clone)]
pub struct ImportEvent {
    pub profile: EventProfile,
    pub place: Option<usize>,
}

#[derive(Debug, Clone, Copy)]
pub struct ImportLink {
    pub parent: usize,
    pub child: usize,
    pub role: ParentRole,
    pub kind: RelationKind,
}

#[derive(Debug, Clone)]
pub struct ImportPartnership {
    /// 两端是人物序号，落库前会规范成小 id 在前。
    pub a: usize,
    pub b: usize,
    pub profile: PartnershipProfile,
    /// 结婚地点在批次地点表里的序号；落库时换成真实 id。
    pub place: Option<usize>,
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct ImportCounts {
    pub places: usize,
    pub persons: usize,
    pub links: usize,
    pub partnerships: usize,
    pub events: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportSummary {
    pub dry_run: bool,
    #[serde(flatten)]
    pub counts: ImportCounts,
    pub warnings: Vec<String>,
}

impl ImportBatch {
    pub fn counts(&self) -> ImportCounts {
        ImportCounts {
            places: self.places.len(),
            persons: self.persons.len(),
            links: self.links.len(),
            partnerships: self.partnerships.len(),
            events: self.persons.iter().map(|person| person.events.len()).sum(),
        }
    }
}

/// 装配。永不失败：所有能修的毛病都就地修掉并记告警，结构性问题留给 `validate`。
pub fn build(parsed: ParsedGedcom) -> (ImportBatch, Vec<String>) {
    let ParsedGedcom {
        individuals,
        families,
        mut warnings,
    } = parsed;

    let mut places: Vec<PlaceProfile> = Vec::new();
    let mut place_index: HashMap<String, usize> = HashMap::new();
    let mut persons: Vec<ImportPerson> = Vec::with_capacity(individuals.len());
    let mut by_xref: HashMap<String, usize> = HashMap::new();
    let mut declared: Vec<Option<i32>> = Vec::with_capacity(individuals.len());

    for individual in &individuals {
        let birth_place = intern_place(
            individual.birth_place.as_ref(),
            &mut places,
            &mut place_index,
        );
        let death_place = intern_place(
            individual.death_place.as_ref(),
            &mut places,
            &mut place_index,
        );
        let burial_place = intern_place(
            individual.burial_place.as_ref(),
            &mut places,
            &mut place_index,
        );

        let mut events = Vec::with_capacity(individual.events.len());
        for event in &individual.events {
            let place = intern_place(event.place.as_ref(), &mut places, &mut place_index);
            events.push(ImportEvent {
                profile: EventProfile {
                    kind: event.kind,
                    date: event.date.clone(),
                    place: None,
                    title: event.title.clone(),
                    description: event.note.clone(),
                    story_order: 0,
                },
                place,
            });
        }

        by_xref.insert(individual.xref.clone(), persons.len());
        declared.push(individual.generation);
        persons.push(ImportPerson {
            profile: PersonProfile {
                name: individual.name.clone(),
                sex: individual.sex,
                // 世次要等世系边建好之后才知道，先留空。
                generation: None,
                generation_char: None,
                generation_rank: None,
                courtesy_name: None,
                art_name: None,
                birth: individual.birth.clone(),
                death: individual.death.clone(),
                // 地点引用走序号，成员字段里的 PlaceId 由存储层回填。
                birth_place: None,
                death_place: None,
                burial_place: None,
                note: individual.note.clone(),
            },
            birth_place,
            death_place,
            burial_place,
            events,
        });
    }

    // 孩子 -> 家庭 -> 关系性质（过继/继/抚养）。建边时用它决定这条边是亲生还是别的。
    let mut family_relations: HashMap<&str, HashMap<&str, RelationKind>> = HashMap::new();
    for individual in &individuals {
        for (family, kind) in &individual.family_relations {
            family_relations
                .entry(individual.xref.as_str())
                .or_default()
                .insert(family.as_str(), *kind);
        }
    }

    let mut links = Vec::new();
    let mut partnerships: Vec<ImportPartnership> = Vec::new();
    let mut partnership_pairs: HashSet<(usize, usize)> = HashSet::new();
    let mut dangling = 0usize;
    for family in &families {
        let mut parents: Vec<(usize, ParentRole)> = Vec::new();
        for (xref, role) in [
            (family.husband.as_deref(), ParentRole::Father),
            (family.wife.as_deref(), ParentRole::Mother),
        ] {
            match xref.and_then(|xref| by_xref.get(xref)) {
                Some(&index) => parents.push((index, role)),
                // FAM 里引用了不存在的 @I…@ 是导出文件的常见残缺，跳过这一端即可。
                None if xref.is_some() => dangling += 1,
                None => {}
            }
        }

        for child_xref in &family.children {
            let Some(&child) = by_xref.get(child_xref) else {
                dangling += 1;
                continue;
            };
            // PEDI 声明了这个孩子是被过继/继/抚养进这一房的，边上的性质要照实记。
            let kind = family_relations
                .get(child_xref.as_str())
                .and_then(|families| families.get(family.xref.as_str()))
                .copied()
                .unwrap_or(RelationKind::Biological);
            for &(parent, role) in &parents {
                links.push(ImportLink {
                    parent,
                    child,
                    role,
                    kind,
                });
            }
        }

        // HUSB + WIFE 组成一段伴侣关系；只有一方家长时是单亲家庭，不造配偶。
        let father = parents
            .iter()
            .find(|(_, role)| *role == ParentRole::Father)
            .map(|(index, _)| *index);
        let mother = parents
            .iter()
            .find(|(_, role)| *role == ParentRole::Mother)
            .map(|(index, _)| *index);
        if let (Some(father), Some(mother)) = (father, mother) {
            if father == mother {
                warnings.push(format!(
                    "家庭 {} 的 HUSB 与 WIFE 是同一个人（{}），未建立配偶关系",
                    family.xref, persons[father].profile.name
                ));
            } else {
                let pair = if father < mother {
                    (father, mother)
                } else {
                    (mother, father)
                };
                if partnership_pairs.insert(pair) {
                    let kind = family
                        .relation
                        .as_deref()
                        .and_then(parse_partnership_kind)
                        .unwrap_or_else(|| {
                            if family.divorce.is_some() {
                                PartnershipKind::Divorced
                            } else if family.marriage.is_some() {
                                PartnershipKind::Married
                            } else {
                                // 只有 FAM 没有 MARR：承认夫妻关系，但不替源文件编造婚姻性质。
                                PartnershipKind::Unknown
                            }
                        });
                    let start_date = family
                        .marriage
                        .as_ref()
                        .and_then(|event| event.date.clone());
                    let end_date = family
                        .divorce
                        .as_ref()
                        .and_then(|event| event.date.clone())
                        .or_else(|| family.end_date.clone());
                    let place = family
                        .marriage
                        .as_ref()
                        .and_then(|event| event.place.as_ref())
                        .and_then(|place| intern_place(Some(place), &mut places, &mut place_index));
                    let profile = PartnershipProfile {
                        kind,
                        start_date,
                        end_date,
                        place: None,
                        note: family
                            .marriage
                            .as_ref()
                            .and_then(|event| event.note.clone()),
                    };
                    if let Err(error) = profile.validate() {
                        warnings.push(format!(
                            "家庭 {} 的婚姻日期存在问题（{error}），已原样导入，请核对源数据",
                            family.xref
                        ));
                    }
                    partnerships.push(ImportPartnership {
                        a: pair.0,
                        b: pair.1,
                        profile,
                        place,
                    });
                } else {
                    warnings.push(format!(
                        "家庭 {} 的夫妻关系与前面的家庭重复，已保留先出现的一条",
                        family.xref
                    ));
                }
            }
        }
    }

    // 婚姻事件没有成员字段可放，只能挂在丈夫名下（无丈夫时挂妻子）。
    for family in &families {
        let Some(marriage) = &family.marriage else {
            continue;
        };
        let subject = family
            .husband
            .as_deref()
            .and_then(|xref| by_xref.get(xref))
            .or_else(|| family.wife.as_deref().and_then(|xref| by_xref.get(xref)));
        let Some(&subject) = subject else {
            continue;
        };
        let place = intern_place(marriage.place.as_ref(), &mut places, &mut place_index);
        persons[subject].events.push(ImportEvent {
            profile: EventProfile {
                kind: marriage.kind,
                date: marriage.date.clone(),
                place: None,
                title: marriage.title.clone(),
                description: marriage.note.clone(),
                story_order: 0,
            },
            place,
        });
    }

    if dangling > 0 {
        warnings.push(format!(
            "有 {dangling} 处 FAM 引用指向文件里不存在的记录，相关世系已跳过"
        ));
    }

    let generations = assign_generations(&declared, &links);
    for (person, generation) in persons.iter_mut().zip(generations) {
        person.profile.generation = Some(generation);
    }

    // 导入是原样搬运他人的数据，不套用领域校验：
    // 卒年早于生年说明源数据本身有问题，保留它并告警，比拒绝导入更有用。
    for person in &persons {
        if let (Some(birth), Some(death)) = (&person.profile.birth, &person.profile.death)
            && death.year < birth.year
        {
            warnings.push(format!(
                "「{}」卒年（{}）早于生年（{}），已原样导入，请核对源数据",
                person.profile.name, death.year, birth.year
            ));
        }
    }

    (
        ImportBatch {
            places,
            persons,
            links,
            partnerships,
        },
        warnings,
    )
}

/// 结构校验。
///
/// 这些问题会让人物索引和世次推算永久错位，靠告警糊不过去，只能整体拒绝。
/// 错误信息里一律用姓名而不是序号——用户手上只有 GEDCOM 文件，没有我们的下标。
pub fn validate(batch: &ImportBatch) -> Result<(), DomainError> {
    let edges = edges_of(batch);
    let name = |index: usize| {
        batch
            .persons
            .get(index)
            .map_or("（未知成员）", |person| person.profile.name.as_str())
    };

    for edge in &edges {
        if edge.parent == edge.child {
            return Err(DomainError::ImportInconsistent(format!(
                "「{}」不能是自己的父/母",
                name(edge.parent.raw() as usize)
            )));
        }
    }

    let mut seen = HashSet::new();
    for edge in &edges {
        if !seen.insert((edge.parent.raw(), edge.child.raw(), edge.role)) {
            return Err(DomainError::ImportInconsistent(format!(
                "「{}」与「{}」的世系关系在文件里重复出现",
                name(edge.parent.raw() as usize),
                name(edge.child.raw() as usize)
            )));
        }
    }

    let mut partner_pairs = HashSet::new();
    for partnership in &batch.partnerships {
        if partnership.a >= batch.persons.len() || partnership.b >= batch.persons.len() {
            return Err(DomainError::ImportInconsistent(format!(
                "家庭里的夫妻引用指向了文件里不存在的成员序号（{} / {}）",
                partnership.a, partnership.b
            )));
        }
        if partnership.a == partnership.b {
            return Err(DomainError::ImportInconsistent(format!(
                "「{}」不能与自己组成家庭",
                name(partnership.a)
            )));
        }
        let pair = if partnership.a < partnership.b {
            (partnership.a, partnership.b)
        } else {
            (partnership.b, partnership.a)
        };
        if !partner_pairs.insert(pair) {
            return Err(DomainError::ImportInconsistent(format!(
                "「{}」与「{}」的夫妻关系在文件里重复出现",
                name(pair.0),
                name(pair.1)
            )));
        }
        let first = PersonId::new(partnership.a as i64);
        let second = PersonId::new(partnership.b as i64);
        if is_ancestor(&edges, first, second) || is_ancestor(&edges, second, first) {
            return Err(DomainError::ImportInconsistent(format!(
                "「{}」与「{}」既是配偶又是直系血亲，无法同时确定代际",
                name(partnership.a),
                name(partnership.b)
            )));
        }
    }

    let mut biological: HashMap<(i64, ParentRole), i64> = HashMap::new();
    for edge in &edges {
        if edge.kind != RelationKind::Biological {
            continue;
        }
        let key = (edge.child.raw(), edge.role);
        match biological.get(&key) {
            Some(&existing) if existing != edge.parent.raw() => {
                return Err(DomainError::ImportInconsistent(format!(
                    "「{}」在文件里出现了两位{}：{} 与 {}",
                    name(edge.child.raw() as usize),
                    match edge.role {
                        ParentRole::Father => "生父",
                        ParentRole::Mother => "生母",
                    },
                    name(existing as usize),
                    name(edge.parent.raw() as usize),
                )));
            }
            _ => {
                biological.insert(key, edge.parent.raw());
            }
        }
    }

    // 同一个人不能既是孩子的父亲又是母亲：CSV 的“父亲/母亲”两列填了同一个名字、
    // 或 GEDCOM 把同一个 xref 同时写进 HUSB 和 WIFE 时会造出这种边。它不是重复边，
    // 而是角色冲突（`ParentRole` 在图上无法表达同一个人身兼两角），只能整体拒绝。
    let mut parents_by_child: HashMap<i64, (HashSet<i64>, HashSet<i64>)> = HashMap::new();
    for edge in &edges {
        let roles = parents_by_child.entry(edge.child.raw()).or_default();
        match edge.role {
            ParentRole::Father => {
                roles.0.insert(edge.parent.raw());
            }
            ParentRole::Mother => {
                roles.1.insert(edge.parent.raw());
            }
        }
    }
    let mut role_conflicts: Vec<(i64, i64)> = Vec::new();
    for (child, (fathers, mothers)) in &parents_by_child {
        for parent in fathers.intersection(mothers) {
            role_conflicts.push((*parent, *child));
        }
    }
    role_conflicts.sort_unstable();
    if let Some(&(parent, child)) = role_conflicts.first() {
        return Err(DomainError::ImportInconsistent(format!(
            "「{}」同时是「{}」的父亲和母亲，同一个人不能身兼两角",
            name(parent as usize),
            name(child as usize),
        )));
    }

    if let Some(cycle) = find_cycle(&edges) {
        let path = cycle
            .iter()
            .map(|id| name(id.raw() as usize).to_string())
            .collect::<Vec<_>>()
            .join(" → ");
        return Err(DomainError::ImportInconsistent(format!("世系成环：{path}")));
    }

    Ok(())
}

/// 用序号伪造 `PersonId` 后交给领域层的校验函数。
///
/// 那些函数只把 id 当作不透明键来比较，因此不需要为了校验先造一批假实体。
fn edges_of(batch: &ImportBatch) -> Vec<ParentChild> {
    batch
        .links
        .iter()
        .map(|link| ParentChild {
            parent: PersonId::new(link.parent as i64),
            child: PersonId::new(link.child as i64),
            role: link.role,
            kind: link.kind,
        })
        .collect()
}

fn parse_partnership_kind(raw: &str) -> Option<PartnershipKind> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "married" | "marriage" => Some(PartnershipKind::Married),
        "partnered" | "partner" => Some(PartnershipKind::Partnered),
        "divorced" | "divorce" => Some(PartnershipKind::Divorced),
        "separated" | "separation" => Some(PartnershipKind::Separated),
        "unknown" => Some(PartnershipKind::Unknown),
        _ => None,
    }
}

/// 世次推算。
///
/// GEDCOM 没有世次字段，而中文族谱的分支排序几乎全靠它。这里按父子链做一次拓扑传播：
/// 根为第 1 世，子 = 父 + 1（多父取最大）。文件里带 `_GENERATION` 的以它为准——
/// 人工标注比推算可信，尤其当文件只导出了某一个分支时，推算会把所有人压到最前几层。
fn assign_generations(declared: &[Option<i32>], links: &[ImportLink]) -> Vec<i32> {
    let count = declared.len();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut indegree = vec![0usize; count];
    for link in links {
        children[link.parent].push(link.child);
        indegree[link.child] += 1;
    }

    let mut generation: Vec<i32> = declared
        .iter()
        .map(|value| value.filter(|value| *value >= 1).unwrap_or(1))
        .collect();

    // Kahn 拓扑序，天然避开递归深度问题；成环的点会留在队列外，
    // 但那种文件在 `validate` 阶段就已经被拒绝了。
    let mut queue: VecDeque<usize> = (0..count).filter(|index| indegree[*index] == 0).collect();
    while let Some(node) = queue.pop_front() {
        for &child in &children[node] {
            generation[child] = generation[child].max(generation[node] + 1);
            indegree[child] -= 1;
            if indegree[child] == 0 {
                queue.push_back(child);
            }
        }
    }

    generation
}

/// 地名去重。
///
/// 一部谱里同一个“江西吉安府庐陵县”会出现几百次，逐条建地点会把地点表撑成垃圾场，
/// 也会让“按地点聚合”这类查询失去意义。
fn intern_place(
    place: Option<&ParsedPlace>,
    places: &mut Vec<PlaceProfile>,
    index: &mut HashMap<String, usize>,
) -> Option<usize> {
    let place = place?;
    let name = place.name.trim();
    if name.is_empty() {
        return None;
    }
    if let Some(&existing) = index.get(name) {
        return Some(existing);
    }
    let position = places.len();
    places.push(PlaceProfile {
        historical_name: name.to_string(),
        lat: place.lat,
        lng: place.lng,
        precision: place.precision,
        ..PlaceProfile::default()
    });
    index.insert(name.to_string(), position);
    Some(position)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gedcom;

    const SAMPLE: &str = "\
0 @I1@ INDI
1 NAME 刘守业
1 SEX M
0 @I2@ INDI
1 NAME 刘宗仁
1 SEX M
0 @I3@ INDI
1 NAME 刘德明
1 SEX M
1 RESI
2 DATE 1937
2 PLAC 江西吉安府庐陵县
0 @F1@ FAM
1 HUSB @I1@
1 CHIL @I2@
0 @F2@ FAM
1 HUSB @I2@
1 CHIL @I3@
1 MARR
2 DATE 1935
2 PLAC 江西吉安府庐陵县
0 TRLR
";

    #[test]
    fn 世次按父子链推算() {
        let (batch, _) = build(gedcom::parse(SAMPLE));
        let generations: Vec<i32> = batch
            .persons
            .iter()
            .map(|person| person.profile.generation.unwrap())
            .collect();
        assert_eq!(generations, vec![1, 2, 3]);
    }

    #[test]
    fn 地名去重() {
        let (batch, _) = build(gedcom::parse(SAMPLE));
        assert_eq!(batch.places.len(), 1);
    }

    #[test]
    fn 婚姻与迁居都成为事件() {
        let (batch, _) = build(gedcom::parse(SAMPLE));
        assert_eq!(batch.counts().events, 2);
        // 婚姻挂在丈夫（刘宗仁）名下
        assert_eq!(batch.persons[1].events.len(), 1);
    }

    #[test]
    fn 同一孩子两位生父被拒绝() {
        let source = "\
0 @I1@ INDI
1 NAME 甲
0 @I2@ INDI
1 NAME 乙
0 @I3@ INDI
1 NAME 丙
0 @F1@ FAM
1 HUSB @I1@
1 CHIL @I3@
0 @F2@ FAM
1 HUSB @I2@
1 CHIL @I3@
0 TRLR
";
        let (batch, _) = build(gedcom::parse(source));
        let error = validate(&batch).unwrap_err();
        assert!(error.to_string().contains("生父"), "{error}");
    }

    #[test]
    fn 过继关系被读成_adopted() {
        let source = "\
0 @I1@ INDI
1 NAME 刘父
0 @I2@ INDI
1 NAME 刘子
1 FAMC @F1@
2 PEDI adopted
0 @F1@ FAM
1 HUSB @I1@
1 CHIL @I2@
0 TRLR
";
        let (batch, _) = build(gedcom::parse(source));
        assert!(
            batch
                .links
                .iter()
                .any(|link| link.kind == RelationKind::Adopted),
            "PEDI adopted 应当让这条边变成过继：{:?}",
            batch.links
        );
    }

    #[test]
    fn pedi的继与抚养关系也被保留() {
        let source = "\
0 @I1@ INDI
1 NAME 继父
0 @I2@ INDI
1 NAME 养母
0 @I3@ INDI
1 NAME 孩子
1 FAMC @F1@
2 PEDI step
1 FAMC @F2@
2 PEDI foster
0 @F1@ FAM
1 HUSB @I1@
1 CHIL @I3@
0 @F2@ FAM
1 WIFE @I2@
1 CHIL @I3@
0 TRLR
";
        let (batch, _) = build(gedcom::parse(source));
        assert!(
            batch
                .links
                .iter()
                .any(|link| link.parent == 0 && link.child == 2 && link.kind == RelationKind::Step),
            "{:?}",
            batch.links
        );
        assert!(
            batch.links.iter().any(|link| link.parent == 1
                && link.child == 2
                && link.kind == RelationKind::Foster),
            "{:?}",
            batch.links
        );
    }

    #[test]
    fn 引用缺失的成员被跳过并告警() {
        let source = "\
0 @I1@ INDI
1 NAME 甲
0 @F1@ FAM
1 HUSB @I1@
1 CHIL @I404@
0 TRLR
";
        let (batch, warnings) = build(gedcom::parse(source));
        assert_eq!(batch.links.len(), 0);
        assert_eq!(batch.persons.len(), 1);
        assert!(
            warnings.iter().any(|warning| warning.contains("不存在")),
            "{warnings:?}"
        );
    }

    #[test]
    fn 夫妻与婚姻日期成为伴侣关系() {
        let source = "\
0 @I1@ INDI
1 NAME 刘大山
1 SEX M
0 @I2@ INDI
1 NAME 张秀兰
1 SEX F
0 @I3@ INDI
1 NAME 刘小满
0 @F1@ FAM
1 HUSB @I1@
1 WIFE @I2@
1 MARR
2 DATE 1935
2 PLAC 江西吉安府庐陵县
1 CHIL @I3@
0 TRLR
";
        let (batch, warnings) = build(gedcom::parse(source));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(batch.partnerships.len(), 1);
        let partnership = &batch.partnerships[0];
        assert_eq!((partnership.a, partnership.b), (0, 1));
        assert_eq!(partnership.profile.kind, PartnershipKind::Married);
        assert_eq!(
            partnership
                .profile
                .start_date
                .as_ref()
                .map(|date| date.year),
            Some(1935)
        );
        assert!(partnership.place.is_some());
        // 婚姻事件仍挂在丈夫名下，供故事地图使用。
        assert_eq!(batch.persons[0].events.len(), 1);
        assert_eq!(batch.persons[1].events.len(), 0);
    }

    #[test]
    fn 没有_marr_的夫妻记为未记() {
        let source = "\
0 @I1@ INDI
1 NAME 甲
0 @I2@ INDI
1 NAME 乙
0 @F1@ FAM
1 HUSB @I1@
1 WIFE @I2@
0 TRLR
";
        let (batch, _) = build(gedcom::parse(source));
        assert_eq!(batch.partnerships.len(), 1);
        assert_eq!(batch.partnerships[0].profile.kind, PartnershipKind::Unknown);
    }

    #[test]
    fn 夫妻同时是直系血亲被拒绝() {
        let source = "\
0 @I1@ INDI
1 NAME 刘父
0 @I2@ INDI
1 NAME 刘子
0 @F1@ FAM
1 HUSB @I1@
1 CHIL @I2@
0 @F2@ FAM
1 HUSB @I1@
1 WIFE @I2@
0 TRLR
";
        let (batch, _) = build(gedcom::parse(source));
        let error = validate(&batch).unwrap_err();
        assert!(error.to_string().contains("直系血亲"), "{error}");
    }
}
