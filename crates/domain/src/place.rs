use serde::{Deserialize, Serialize};

use crate::error::DomainError;
use crate::id::{GenealogyId, PlaceId};
use crate::person::{ensure_char_limit, ensure_not_blank};

/// 坐标精度。
///
/// 中文族谱里的古地名大多只能落到县，把“某府某县”的县级质心直接当成事件发生点是在骗人。
/// 所以精度是数据的一部分：地图上该画点还是画面、故事播放时该缩到几级，都由它决定。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordPrecision {
    /// 只有地名，尚未配坐标。
    #[default]
    Unknown,
    /// 省级质心，仅够示意。
    Province,
    /// 地级市质心。中文族谱里的"府/州"大多能对上今天的地级市，这是最常见的一档。
    Prefecture,
    /// 县级质心。
    County,
    /// 具体地点（村落、祠堂、坟山）。
    Site,
}

impl CoordPrecision {
    pub const fn as_i64(self) -> i64 {
        match self {
            Self::Unknown => 0,
            Self::Province => 1,
            Self::Prefecture => 2,
            Self::County => 3,
            Self::Site => 4,
        }
    }

    pub const fn from_i64(raw: i64) -> Self {
        match raw {
            1 => Self::Province,
            2 => Self::Prefecture,
            3 => Self::County,
            4 => Self::Site,
            _ => Self::Unknown,
        }
    }
}

/// 地点：古今地名与坐标的载体。
///
/// 单独成表而不是把经纬度挂在事件上，是因为同一处地名在几百年间会改名、迁治、消失，
/// 需要“一个历史地名对应多个现代候选坐标”的能力。地点独立后，这种对应关系
/// 只是多一行记录，而不是一次数据迁移。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaceProfile {
    /// 古地名，如“江西吉安府庐陵县”。
    ///
    /// 也是展示名。新地点若只选了标准行政区，服务端会自动用行政区链 + 详细地址补齐，
    /// 所以 API 允许它缺省；老谱地名则原样保留，不被现代标准名覆盖。
    #[serde(default)]
    pub historical_name: String,
    /// 今地名，如“江西省吉安市吉安县”。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modern_name: Option<String>,
    /// 标准行政区链与详细地址。旧数据没有这些列（None）；地图按坐标兜底识别所属县。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub province_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub province_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub city_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub city_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub county_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub county_name: Option<String>,
    /// 村 / 街道 / 门牌等详细地址；与行政区分开，才能既做区域高亮又保留"村口那棵树"。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lat: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lng: Option<f64>,
    #[serde(default)]
    pub precision: CoordPrecision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl PlaceProfile {
    /// 把空白项归一成 None，并补齐展示名。
    ///
    /// `historical_name` 是很多现有界面/GEDCOM/CSV 的展示字段；新地点只选行政区时
    /// 由这里生成，调用方不需要记着填。别名（旧地名）一旦给出则原样保留。
    pub fn normalize(&mut self) {
        fn clean(value: Option<String>) -> Option<String> {
            value
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty())
        }

        self.historical_name = self.historical_name.trim().to_owned();
        self.modern_name = clean(self.modern_name.take());
        self.province_code = clean(self.province_code.take());
        self.province_name = clean(self.province_name.take());
        self.city_code = clean(self.city_code.take());
        self.city_name = clean(self.city_name.take());
        self.county_code = clean(self.county_code.take());
        self.county_name = clean(self.county_name.take());
        self.detail = clean(self.detail.take());
        self.note = clean(self.note.take());
        // 没有坐标就不该挂着「具体地点/县级」之类精度：否则批量 geocode 会
        // 误以为已经定位而跳过它（见 service::place::geocode_places）。
        if self.lat.is_none() && self.lng.is_none() {
            self.precision = CoordPrecision::Unknown;
        }

        let chain = self.admin_chain();
        if self.modern_name.is_none() && !chain.is_empty() {
            self.modern_name = Some(chain.clone());
        }
        if self.historical_name.is_empty() {
            self.historical_name = self
                .modern_name
                .clone()
                .filter(|text| !text.is_empty())
                .unwrap_or(chain);
        }
    }

    /// 省 + 市 + 区县 + 详细地址；相邻同名（直辖市合成市、省直辖县级市合成县）只保留一次。
    pub fn admin_chain(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        for name in [
            self.province_name.as_deref(),
            self.city_name.as_deref(),
            self.county_name.as_deref(),
            self.detail.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if parts.last().copied() != Some(name) {
                parts.push(name);
            }
        }
        parts.concat()
    }

    pub fn validate(&self) -> Result<(), DomainError> {
        ensure_not_blank(&self.historical_name, "historical_name")?;
        ensure_char_limit(Some(&self.historical_name), "historical_name", 128)?;
        ensure_char_limit(self.modern_name.as_deref(), "modern_name", 128)?;
        for (value, field) in [
            (self.province_code.as_deref(), "province_code"),
            (self.province_name.as_deref(), "province_name"),
            (self.city_code.as_deref(), "city_code"),
            (self.city_name.as_deref(), "city_name"),
            (self.county_code.as_deref(), "county_code"),
            (self.county_name.as_deref(), "county_name"),
        ] {
            ensure_char_limit(value, field, 64)?;
        }
        ensure_char_limit(self.detail.as_deref(), "detail", 256)?;
        ensure_char_limit(self.note.as_deref(), "note", 1000)?;

        match (self.lat, self.lng) {
            (Some(lat), Some(lng)) => {
                if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lng) {
                    return Err(DomainError::InvalidCoordinate);
                }
                if self.precision == CoordPrecision::Unknown {
                    // 有坐标却不标精度，前端只能猜该不该相信它，等于没给信息。
                    return Err(DomainError::Blank { field: "precision" });
                }
            }
            // 半个坐标比没有坐标更糟：地图库会把它画到 0 度经线上。
            (None, None) => {}
            _ => return Err(DomainError::InvalidCoordinate),
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub id: PlaceId,
    pub genealogy_id: GenealogyId,
    #[serde(flatten)]
    pub profile: PlaceProfile,
}
