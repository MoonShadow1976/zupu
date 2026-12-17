-- 结构化行政区 + 详细地址。
--
-- 旧版地点只有「古地名 + 可选今地名 + 坐标」，地图只能按坐标画点、无法按县做区域高亮。
-- 这里把标准行政区链（省/市/区县 code 与名称）和详细地址拆开存，历史地名仍保留在
-- historical_name：老谱里的「江西吉安府庐陵县」不能被强行替换成今天的标准名。
-- 旧数据这些列留空；地图会用坐标判断所属县，编辑地点时可重新选择标准行政区。

ALTER TABLE places ADD COLUMN province_code TEXT;
ALTER TABLE places ADD COLUMN province_name TEXT;
ALTER TABLE places ADD COLUMN city_code TEXT;
ALTER TABLE places ADD COLUMN city_name TEXT;
ALTER TABLE places ADD COLUMN county_code TEXT;
ALTER TABLE places ADD COLUMN county_name TEXT;
ALTER TABLE places ADD COLUMN detail TEXT;

CREATE INDEX IF NOT EXISTS idx_places_county ON places(county_code);
