use std::collections::{HashMap, HashSet};

use serde_json::Value;
use zupu_domain::{
    DomainError, Event, EventKind, GenealogyId, Person, PersonId, Place, PlaceId, Story,
    StoryEntry, StorySource,
};

use super::ZupuService;
use crate::error::ServiceError;
use crate::geojson;
use crate::ports::StoreError;

impl ZupuService {
    /// 把「出生/去世/安葬」档案字段与事件表合成一条时间线。
    ///
    /// 生卒葬本来存在 Person 上，旧故事地图只读事件，导致最常见的地点反而不在地图上。
    /// 这里把档案字段也变成时间线条目；若用户已经手工记了同类型事件（例如从 GEDCOM
    /// 导入了 BIRT 事件），以事件为准，不再重复生成档案条目。
    pub async fn story_geojson(
        &self,
        genealogy_id: GenealogyId,
        selected: Option<Vec<PersonId>>,
    ) -> Result<Value, ServiceError> {
        let story = self.story(genealogy_id, selected).await?;
        Ok(geojson::story_feature_collection(&story, genealogy_id))
    }

    pub async fn story(
        &self,
        genealogy_id: GenealogyId,
        selected: Option<Vec<PersonId>>,
    ) -> Result<Story, ServiceError> {
        self.store.genealogy(genealogy_id).await?;
        let all_persons = self.store.persons_of(genealogy_id).await?;
        let person_index: HashMap<PersonId, Person> = all_persons
            .iter()
            .cloned()
            .map(|person| (person.id, person))
            .collect();

        let persons = match selected {
            None => all_persons,
            Some(ids) => {
                let mut seen = HashSet::new();
                let mut chosen = Vec::with_capacity(ids.len());
                for id in ids {
                    if !seen.insert(id) {
                        continue;
                    }
                    let Some(person) = person_index.get(&id) else {
                        // 不存在与属于别的谱要区分：前者 404，后者是跨谱引用。
                        if self.store.person(id).await.is_ok() {
                            return Err(DomainError::CrossGenealogy.into());
                        }
                        return Err(StoreError::NotFound {
                            entity: "person",
                            id: id.raw(),
                        }
                        .into());
                    };
                    chosen.push(person.clone());
                }
                chosen
            }
        };

        let wanted: HashSet<PersonId> = persons.iter().map(|person| person.id).collect();
        let events = self.store.events_of_genealogy(genealogy_id).await?;
        let mut events_by_person: HashMap<PersonId, Vec<Event>> = HashMap::new();
        for event in events {
            if wanted.contains(&event.person_id) {
                events_by_person
                    .entry(event.person_id)
                    .or_default()
                    .push(event);
            }
        }
        let places: HashMap<PlaceId, Place> = self
            .store
            .places_of(genealogy_id)
            .await?
            .into_iter()
            .map(|place| (place.id, place))
            .collect();

        let mut entries = Vec::new();
        for person in &persons {
            let person_events = events_by_person.remove(&person.id).unwrap_or_default();
            let has_event =
                |kind: EventKind| person_events.iter().any(|event| event.profile.kind == kind);

            let profile_fields = [
                (
                    "birth",
                    EventKind::Birth,
                    person.profile.birth.clone(),
                    person.profile.birth_place,
                    0,
                ),
                (
                    "death",
                    EventKind::Death,
                    person.profile.death.clone(),
                    person.profile.death_place,
                    1,
                ),
                (
                    "burial",
                    EventKind::Burial,
                    None,
                    person.profile.burial_place,
                    2,
                ),
            ];
            for (key, kind, date, place_id, order) in profile_fields {
                if has_event(kind) || (date.is_none() && place_id.is_none()) {
                    continue;
                }
                entries.push(StoryEntry {
                    key: format!("profile:{}:{key}", person.id.raw()),
                    person_id: person.id,
                    person_name: person.profile.name.clone(),
                    source: StorySource::Profile,
                    kind,
                    date,
                    place: place_id.and_then(|id| places.get(&id).cloned()),
                    title: None,
                    description: None,
                    event_id: None,
                    story_order: order,
                });
            }
            for event in person_events {
                entries.push(StoryEntry {
                    key: format!("event:{}", event.id.raw()),
                    person_id: person.id,
                    person_name: person.profile.name.clone(),
                    source: StorySource::Event,
                    kind: event.profile.kind,
                    date: event.profile.date.clone(),
                    place: event.profile.place.and_then(|id| places.get(&id).cloned()),
                    title: event.profile.title.clone(),
                    description: event.profile.description.clone(),
                    event_id: Some(event.id),
                    story_order: event.profile.story_order,
                });
            }
        }

        Ok(Story::new(persons, entries))
    }
}
