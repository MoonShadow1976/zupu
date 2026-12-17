use serde_json::{Value, json};
use zupu_domain::{GenealogyId, Place, Story};

/// 把多人的时间线转成地图直接可吃的 GeoJSON FeatureCollection。
///
/// 没有引入 geojson crate：地图侧只需要 Point 加 properties 这个极小子集。
/// 只输出有坐标的条目——没有坐标的时刻在时间线上有意义，但画不到地图上；
/// 总数仍放在顶层 `properties.moments_total`，地图能明确告诉用户少了几条。
pub fn story_feature_collection(story: &Story, genealogy_id: GenealogyId) -> Value {
    let features: Vec<Value> = story
        .located_entries()
        .enumerate()
        .map(|(order, entry)| {
            let (place, (lat, lng)) = entry.located().expect("located_entries 只返回带坐标的点");
            json!({
                "type": "Feature",
                // GeoJSON 的坐标顺序是 [经度, 纬度]，与人类习惯的“纬度,经度”相反。
                "geometry": { "type": "Point", "coordinates": [lng, lat] },
                "properties": {
                    // 服务端排好序后给出 order，前端播放时不用再排。
                    "order": order,
                    "key": entry.key,
                    "person_id": entry.person_id.raw(),
                    "person_name": entry.person_name,
                    "source": entry.source,
                    "kind": entry.kind,
                    "label": entry.kind.label(),
                    "date": entry.date.as_ref().map(|date| date.display()),
                    "place_id": place.id.raw(),
                    "place": place.profile.historical_name,
                    "modern_place": display_modern_name(place),
                    "precision": place.profile.precision,
                    "province_code": place.profile.province_code,
                    "city_code": place.profile.city_code,
                    "county_code": place.profile.county_code,
                    "title": entry.title,
                    "description": entry.description,
                    "event_id": entry.event_id.map(|id| id.raw()),
                }
            })
        })
        .collect();

    json!({
        "type": "FeatureCollection",
        // 顶层 properties 不是 GeoJSON 规范成员，但地图库会忽略未知成员，
        // 而一次请求就带回人物与统计，省掉前端第二次请求。
        "properties": {
            "genealogy_id": genealogy_id.raw(),
            "persons": story
                .persons
                .iter()
                .map(|person| json!({
                    "id": person.id.raw(),
                    "name": person.profile.name,
                }))
                .collect::<Vec<_>>(),
            "moments_total": story.entries.len(),
            "moments_located": features.len(),
        },
        "features": features,
    })
}

fn display_modern_name(place: &Place) -> Option<String> {
    place
        .profile
        .modern_name
        .clone()
        .filter(|name| !name.trim().is_empty())
        .or_else(|| {
            let chain = place.profile.admin_chain();
            (!chain.is_empty()).then_some(chain)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zupu_domain::*;

    fn person(id: i64, name: &str) -> Person {
        Person {
            id: PersonId::new(id),
            genealogy_id: GenealogyId::new(1),
            review: ReviewState::Approved,
            branch: None,
            profile: PersonProfile {
                name: name.into(),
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

    fn place(id: i64, lat: Option<f64>, lng: Option<f64>) -> Place {
        Place {
            id: PlaceId::new(id),
            genealogy_id: GenealogyId::new(1),
            profile: PlaceProfile {
                historical_name: "江西吉安府庐陵县".into(),
                lat,
                lng,
                precision: CoordPrecision::County,
                county_code: Some("360821".into()),
                ..Default::default()
            },
        }
    }

    fn entry(id: &str, person_id: i64, place: Option<Place>, kind: EventKind) -> StoryEntry {
        StoryEntry {
            key: id.into(),
            person_id: PersonId::new(person_id),
            person_name: "刘德明".into(),
            source: StorySource::Profile,
            kind,
            date: Some(PartialDate::year_only(1880)),
            place,
            title: None,
            description: None,
            event_id: None,
            story_order: 0,
        }
    }

    #[test]
    fn 无坐标的时刻不进_features_但仍计入总数() {
        let story = Story::new(
            vec![person(7, "刘德明")],
            vec![
                entry(
                    "profile:7:birth",
                    7,
                    Some(place(3, None, None)),
                    EventKind::Birth,
                ),
                entry("profile:7:death", 7, None, EventKind::Death),
            ],
        );
        let geojson = story_feature_collection(&story, GenealogyId::new(1));
        assert_eq!(geojson["features"].as_array().unwrap().len(), 0);
        assert_eq!(geojson["properties"]["moments_total"], 2);
        assert_eq!(geojson["properties"]["moments_located"], 0);
    }

    #[test]
    fn 坐标按经度在前并带人物和县域信息() {
        let story = Story::new(
            vec![person(7, "刘德明")],
            vec![entry(
                "profile:7:birth",
                7,
                Some(place(3, Some(27.1), Some(114.9))),
                EventKind::Birth,
            )],
        );
        let geojson = story_feature_collection(&story, GenealogyId::new(1));
        let feature = &geojson["features"][0];
        assert_eq!(feature["geometry"]["coordinates"][0], 114.9);
        assert_eq!(feature["geometry"]["coordinates"][1], 27.1);
        assert_eq!(feature["properties"]["person_name"], "刘德明");
        assert_eq!(feature["properties"]["source"], "profile");
        assert_eq!(feature["properties"]["label"], "出生");
        assert_eq!(feature["properties"]["county_code"], "360821");
        assert_eq!(geojson["properties"]["persons"][0]["name"], "刘德明");
    }
}
