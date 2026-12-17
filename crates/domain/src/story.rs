use serde::{Deserialize, Serialize};

use crate::event::EventKind;
use crate::id::{EventId, PersonId};
use crate::person::Person;
use crate::place::Place;
use crate::time::PartialDate;

/// 时间线条目的来源。
///
/// 出生/去世/安葬本来存在 Person 字段里，事件表只存其它经历；故事地图要把两者
/// 放在同一根时间轴上，所以必须标明来源，前端才能区分「档案字段」与「事件」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorySource {
    Profile,
    Event,
}

/// 时间线上的一个时刻。由人物档案字段或一条事件生成。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoryEntry {
    /// 稳定唯一键：`profile:{person}:{birth|death|burial}` 或 `event:{event_id}`。
    /// MapLibre 点击/播放都靠它定位，不能用数组下标（多人合并后下标会变）。
    pub key: String,
    pub person_id: PersonId,
    pub person_name: String,
    pub source: StorySource,
    pub kind: EventKind,
    pub date: Option<PartialDate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_id: Option<EventId>,
    /// 同一时间粒度内的叙事顺序：事件用自己的 `story_order`，档案字段用 0。
    pub story_order: i32,
}

impl StoryEntry {
    /// 有坐标才画得到地图上，返回 (地点, (纬度, 经度))。
    pub fn located(&self) -> Option<(&Place, (f64, f64))> {
        let place = self.place.as_ref()?;
        let lat = place.profile.lat?;
        let lng = place.profile.lng?;
        Some((place, (lat, lng)))
    }

    /// 时间排序键：日期升序；无日期排最后；同年按叙事顺序、人物 id、key 兜底，
    /// 保证同一份数据每次生成的故事顺序完全一致。
    fn sort_key(&self) -> (i64, i32, i64, String) {
        (
            self.date.as_ref().map_or(i64::MAX, |date| date.sort_key()),
            self.story_order,
            self.person_id.raw(),
            self.key.clone(),
        )
    }
}

/// 多个人物合并后的故事地图数据源。
///
/// 不落库：每次按「选中的人物 + 他们的档案字段 + 事件」现算；
/// 排序规则放在领域层，HTTP、GeoJSON、测试都拿到同一个顺序。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Story {
    pub persons: Vec<Person>,
    pub entries: Vec<StoryEntry>,
}

impl Story {
    pub fn new(persons: Vec<Person>, mut entries: Vec<StoryEntry>) -> Self {
        entries.sort_by_key(StoryEntry::sort_key);
        Self { persons, entries }
    }

    /// 有坐标的条目。故事地图能播放的只有这些。
    pub fn located_entries(&self) -> impl Iterator<Item = &StoryEntry> {
        self.entries
            .iter()
            .filter(|entry| entry.located().is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::*;
    use crate::person::{PersonProfile, Sex};
    use crate::review::ReviewState;
    use crate::time::PartialDate;

    fn person(id: i64) -> Person {
        Person {
            id: PersonId::new(id),
            genealogy_id: GenealogyId::new(1),
            review: ReviewState::Approved,
            branch: None,
            profile: PersonProfile {
                name: format!("人物{id}"),
                sex: Sex::Male,
                generation: Some(3),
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
            },
        }
    }

    fn entry(key: &str, person: i64, year: Option<i32>, order: i32) -> StoryEntry {
        StoryEntry {
            key: key.into(),
            person_id: PersonId::new(person),
            person_name: format!("人物{person}"),
            source: StorySource::Event,
            kind: EventKind::Migration,
            date: year.map(PartialDate::year_only),
            place: None,
            title: None,
            description: None,
            event_id: None,
            story_order: order,
        }
    }

    #[test]
    fn 时间线按年份排序且无日期排最后() {
        let story = Story::new(
            vec![person(1)],
            vec![
                entry("event:1", 1, None, 0),
                entry("event:2", 1, Some(1950), 0),
                entry("event:3", 1, Some(1930), 0),
            ],
        );
        let keys: Vec<&str> = story
            .entries
            .iter()
            .map(|entry| entry.key.as_str())
            .collect();
        assert_eq!(keys, vec!["event:3", "event:2", "event:1"]);
    }

    #[test]
    fn 同年事件按叙事顺序排() {
        let story = Story::new(
            vec![person(1)],
            vec![
                entry("event:1", 1, Some(1950), 5),
                entry("event:2", 1, Some(1950), 1),
            ],
        );
        let keys: Vec<&str> = story
            .entries
            .iter()
            .map(|entry| entry.key.as_str())
            .collect();
        assert_eq!(keys, vec!["event:2", "event:1"]);
    }

    #[test]
    fn 多人同一时间按人物稳定排序() {
        let story = Story::new(
            vec![person(1), person(2)],
            vec![
                entry("event:9", 2, Some(1950), 0),
                entry("event:8", 1, Some(1950), 0),
            ],
        );
        let ids: Vec<i64> = story
            .entries
            .iter()
            .map(|entry| entry.person_id.raw())
            .collect();
        assert_eq!(ids, vec![1, 2]);
    }
}
