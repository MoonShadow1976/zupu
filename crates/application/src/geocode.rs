//! 离线地名定位。
//!
//! 三级匹配，精度如实标注：
//! 1. **地级市**（`吉安府` → 吉安市）——中文族谱里的"府/州"绝大多数能对上今天的地级市；
//! 2. **县区**（`庐陵县` → 查不到就算了，今天它叫吉安县）；
//! 3. **省级**（表里带"直隶""奉天"这类旧称）。
//!
//! 顺序就是精度顺序，也是命中率的顺序：古地名和今地名对不上是常态
//! （庐陵县今天叫吉安县），所以真正管用的是地级这一层——它把误差从 150 km 级
//! 压到 30 km 级，而不是假装知道村口那棵树的坐标。
//!
//! 数据是一张 242 KB 的静态表（地级 475 + 县级 2728），首次使用时解析一次。
//! 不接在线 geocoder：族谱服务常跑在家里的 NAS 上，断网是常态而不是异常。

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;
use zupu_domain::CoordPrecision;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fix {
    pub lat: f64,
    pub lng: f64,
    pub precision: CoordPrecision,
}

/// 省级定位表：省名（含常见旧称）+ 省会坐标。
///
/// 用带字段名的结构而不是裸元组：第一版写成 `("江西", 115.89, 28.68)` 之后
/// 取用时把经纬度读反了，115.89 落在合法纬度范围外却不报错，只让所有江西的先人
/// 漂到印度洋。字段名让这种错误不可能再发生。
struct Anchor {
    name: &'static str,
    lng: f64,
    lat: f64,
}

const GAZETTEER: [Anchor; 40] = [
    Anchor {
        name: "内蒙古",
        lng: 111.75,
        lat: 40.84,
    },
    Anchor {
        name: "黑龙江",
        lng: 126.53,
        lat: 45.80,
    },
    Anchor {
        name: "察哈尔",
        lng: 111.75,
        lat: 40.84,
    },
    Anchor {
        name: "绥远",
        lng: 111.75,
        lat: 40.84,
    },
    Anchor {
        name: "北京",
        lng: 116.41,
        lat: 39.90,
    },
    Anchor {
        name: "天津",
        lng: 117.20,
        lat: 39.13,
    },
    Anchor {
        name: "河北",
        lng: 114.51,
        lat: 38.04,
    },
    Anchor {
        name: "直隶",
        lng: 114.51,
        lat: 38.04,
    },
    Anchor {
        name: "热河",
        lng: 117.96,
        lat: 40.95,
    },
    Anchor {
        name: "山西",
        lng: 112.55,
        lat: 37.87,
    },
    Anchor {
        name: "辽宁",
        lng: 123.43,
        lat: 41.81,
    },
    Anchor {
        name: "奉天",
        lng: 123.43,
        lat: 41.81,
    },
    Anchor {
        name: "吉林",
        lng: 125.32,
        lat: 43.82,
    },
    Anchor {
        name: "上海",
        lng: 121.47,
        lat: 31.23,
    },
    Anchor {
        name: "江苏",
        lng: 118.80,
        lat: 32.06,
    },
    Anchor {
        name: "浙江",
        lng: 120.15,
        lat: 30.27,
    },
    Anchor {
        name: "安徽",
        lng: 117.28,
        lat: 31.86,
    },
    Anchor {
        name: "福建",
        lng: 119.30,
        lat: 26.08,
    },
    Anchor {
        name: "江西",
        lng: 115.89,
        lat: 28.68,
    },
    Anchor {
        name: "山东",
        lng: 117.00,
        lat: 36.65,
    },
    Anchor {
        name: "河南",
        lng: 113.63,
        lat: 34.75,
    },
    Anchor {
        name: "湖北",
        lng: 114.31,
        lat: 30.59,
    },
    Anchor {
        name: "湖南",
        lng: 112.94,
        lat: 28.23,
    },
    Anchor {
        name: "广东",
        lng: 113.26,
        lat: 23.13,
    },
    Anchor {
        name: "广西",
        lng: 108.37,
        lat: 22.82,
    },
    Anchor {
        name: "海南",
        lng: 110.20,
        lat: 20.04,
    },
    Anchor {
        name: "重庆",
        lng: 106.55,
        lat: 29.56,
    },
    Anchor {
        name: "四川",
        lng: 104.07,
        lat: 30.57,
    },
    Anchor {
        name: "西康",
        lng: 104.07,
        lat: 30.57,
    },
    Anchor {
        name: "贵州",
        lng: 106.63,
        lat: 26.65,
    },
    Anchor {
        name: "云南",
        lng: 102.83,
        lat: 24.88,
    },
    Anchor {
        name: "西藏",
        lng: 91.13,
        lat: 29.65,
    },
    Anchor {
        name: "陕西",
        lng: 108.94,
        lat: 34.34,
    },
    Anchor {
        name: "甘肃",
        lng: 103.83,
        lat: 36.06,
    },
    Anchor {
        name: "青海",
        lng: 101.78,
        lat: 36.62,
    },
    Anchor {
        name: "宁夏",
        lng: 106.23,
        lat: 38.49,
    },
    Anchor {
        name: "新疆",
        lng: 87.62,
        lat: 43.79,
    },
    Anchor {
        name: "台湾",
        lng: 121.52,
        lat: 25.03,
    },
    Anchor {
        name: "香港",
        lng: 114.17,
        lat: 22.32,
    },
    Anchor {
        name: "澳门",
        lng: 113.55,
        lat: 22.20,
    },
];

#[derive(Deserialize)]
struct RawGazetteer {
    prefectures: Vec<RawEntry>,
    counties: Vec<RawEntry>,
}

#[derive(Deserialize)]
struct RawEntry {
    name: String,
    lng: f64,
    lat: f64,
}

/// 一条可匹配的地名：原始名 + 去掉通名后的核心字（"吉安市" → "吉安"）。
struct Entry {
    core: String,
    lng: f64,
    lat: f64,
    /// 同一级里核心名是否唯一。重名的（"朝阳"既是北京的区也是辽宁的县）
    /// 宁可不用——猜错比不猜更糟。
    unique: bool,
}

struct Table {
    prefectures: Vec<Entry>,
    counties: Vec<Entry>,
}

static TABLE: OnceLock<Table> = OnceLock::new();

fn table() -> &'static Table {
    TABLE.get_or_init(|| {
        let raw: RawGazetteer = serde_json::from_str(include_str!("../data/gazetteer.json"))
            .expect("内置地名表必须是合法 JSON");
        Table {
            prefectures: entries_of(&raw.prefectures),
            counties: entries_of(&raw.counties),
        }
    })
}

fn entries_of(raw: &[RawEntry]) -> Vec<Entry> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for entry in raw {
        *counts.entry(core_name(&entry.name)).or_default() += 1;
    }
    raw.iter()
        .map(|entry| {
            let core = core_name(&entry.name);
            Entry {
                unique: counts.get(&core).copied().unwrap_or(0) == 1,
                core,
                lng: entry.lng,
                lat: entry.lat,
            }
        })
        .collect()
}

/// 剥掉行政区划通名，只留核心字。
///
/// "吉安市"/"吉安府"/"吉安县" 都归到 "吉安"，这样古地名和今地名才有机会对上。
fn core_name(name: &str) -> String {
    const SUFFIXES: [&str; 16] = [
        "自治州",
        "自治区",
        "自治县",
        "自治旗",
        "特别行政区",
        "地区",
        "盟",
        "市",
        "县",
        "区",
        "旗",
        "府",
        "州",
        "郡",
        "厅",
        "镇",
    ];
    for suffix in SUFFIXES {
        if let Some(core) = name.strip_suffix(suffix)
            && core.chars().count() >= 2
        {
            return core.to_string();
        }
    }
    name.to_string()
}

/// 在历史地名里找一个落脚点。
pub fn locate(historical_name: &str) -> Option<Fix> {
    let text = historical_name.trim();
    if text.is_empty() {
        return None;
    }

    // 先看县区再看地级？不——先看谁匹配得更长，长度相同才按"紧跟的通名"判。
    let county = best_match(text, &table().counties);
    let prefecture = best_match(text, &table().prefectures);

    let chosen = match (county, prefecture) {
        (Some(county), Some(prefecture)) => {
            if county.1 > prefecture.1 {
                Some((county.0, CoordPrecision::County))
            } else if prefecture.1 > county.1 {
                Some((prefecture.0, CoordPrecision::Prefecture))
            } else {
                // 同长度（比如"吉安府"与"吉安县"都能落到的"吉安"），看紧跟的字。
                let marker = text.chars().nth(county.2 + county.1).unwrap_or(' ');
                if matches!(marker, '县' | '区' | '旗') {
                    Some((county.0, CoordPrecision::County))
                } else {
                    Some((prefecture.0, CoordPrecision::Prefecture))
                }
            }
        }
        (Some(county), None) => Some((county.0, CoordPrecision::County)),
        (None, Some(prefecture)) => Some((prefecture.0, CoordPrecision::Prefecture)),
        (None, None) => None,
    };

    if let Some((entry, precision)) = chosen {
        return Some(Fix {
            lat: entry.lat,
            lng: entry.lng,
            precision,
        });
    }

    // 最后退到省级：至少让先人落在正确的省里。
    let mut candidates: Vec<&Anchor> = GAZETTEER.iter().collect();
    candidates.sort_by_key(|anchor| std::cmp::Reverse(anchor.name.chars().count()));
    candidates
        .into_iter()
        .find(|anchor| text.contains(anchor.name))
        .map(|anchor| Fix {
            lat: anchor.lat,
            lng: anchor.lng,
            precision: CoordPrecision::Province,
        })
}

/// 返回 (条目, 核心字长度, 起始字符位置)。
fn best_match<'a>(text: &str, entries: &'a [Entry]) -> Option<(&'a Entry, usize, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let mut best: Option<(&Entry, usize, usize)> = None;

    for entry in entries {
        if !entry.unique {
            continue;
        }
        let core: Vec<char> = entry.core.chars().collect();
        if core.len() < 2 {
            continue;
        }
        for start in 0..chars.len().saturating_sub(core.len() - 1) {
            if chars[start..start + core.len()] == core[..] {
                let better = match best {
                    None => true,
                    Some((_, length, _)) => core.len() > length,
                };
                if better {
                    best = Some((entry, core.len(), start));
                }
                break;
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 府对到地级市() {
        let fix = locate("江西吉安府庐陵县").unwrap();
        assert_eq!(fix.precision, CoordPrecision::Prefecture);
        // 吉安市在江西中部
        assert!((fix.lng - 114.99).abs() < 0.5, "lng={}", fix.lng);
        assert!((fix.lat - 27.11).abs() < 0.5, "lat={}", fix.lat);
    }

    #[test]
    fn 今县名能落到县级() {
        let fix = locate("江西省吉安县").unwrap();
        assert_eq!(fix.precision, CoordPrecision::County);
    }

    #[test]
    fn 古县名对不上时退到地级() {
        // 庐陵县今天叫吉安县，县名匹配落空，但"吉安府"能对上吉安市
        let fix = locate("吉安府庐陵县").unwrap();
        assert_eq!(fix.precision, CoordPrecision::Prefecture);
    }

    #[test]
    fn 只有省名时落到省级() {
        let fix = locate("江西").unwrap();
        assert_eq!(fix.precision, CoordPrecision::Province);
    }

    #[test]
    fn 旧省称仍可用() {
        let fix = locate("直隶顺天府").unwrap();
        // 顺天（北京）优先于直隶
        assert!(matches!(
            fix.precision,
            CoordPrecision::Prefecture | CoordPrecision::Province
        ));
    }

    #[test]
    fn 认不出就返回_none() {
        assert!(locate("某不知名之地").is_none());
        assert!(locate("").is_none());
    }

    #[test]
    fn 通名被剥掉() {
        assert_eq!(core_name("吉安市"), "吉安");
        assert_eq!(core_name("吉安县"), "吉安");
        assert_eq!(core_name("恩施土家族苗族自治州"), "恩施土家族苗族");
        assert_eq!(core_name("东"), "东");
    }
}
