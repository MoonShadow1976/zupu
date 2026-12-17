# 第二轮改版：公开访问、地图 2.0、注册与反馈、数据交换

本轮目标是把系统从「家族内部录入工具」升级为「可公开参观的家族档案」：

1. 游客免登录浏览；登录只影响写操作与个人功能。
2. 出生、去世、安葬地点也进入故事地图；事件按时间排序。
3. 地点改为「省 → 市 → 区县」级联选择 + 详细地址；已有地点仍可选；可在地图上点选坐标。
4. 故事地图支持 2D / 3D 球体、全球范围、县级高亮/其余压暗、多人/全家/所有人同图、点线样式自定义。
5. 反馈建议箱：游客可提交、按 IP 限流，管理员可回复完成情况并批量处理。
6. 自助注册 + 管理员批量审核 + 可选联系方式。
7. 数据交换：GEDCOM、CSV（表格/其他平台常用）、TXT（给人阅读，仅导出）。

旧版手绘 SVG 地图、旧单人物故事接口、旧 GEDCOM 专用导入导出路径会被替换；不保留兼容层。

> **后续增补（2026-12-17 晚）**：用户要求地图标注中文；底图默认改为 OpenFreeMap 矢量街道（Liberty，中文标注优先 `name:zh-Hans/name:zh`），并增加「中文 / English」语言切换。中文模式还有明亮地图（Bright）与无标注 Esri 卫星；English 模式保留 Esri 街道/地形/卫星。以下关于 Esri 作为默认底图的段落是当时的选型记录，现状见 README「地图选型」「语言与底图」。同轮新增 GitHub Actions 自动构建与 Releases，见 README「下载可执行文件与自动构建」。

## 技术选型（含天地图结论）

- **地图引擎**：MapLibre GL JS 5.x（本地 vendor，不走 CDN）。v5 内置 `globe` 投影，
  同一个地图实例可以切换 2D/3D 球体，支持 GeoJSON 图层、数据驱动样式、点击选点，
  缩放上限由底图决定（Esri 街道/地形/卫星均为 19；矢量瓦片 z14 后超缩放），足以看到村级。
- **不直接用天地图 API 作为主方案**：天地图需要申请 Key，覆盖以中国为主，
  三维地球与自定义样式也不是它的强项；而且我们的行政区划底图来自 DataV（GCJ-02），
  与天地图（CGCS2000，近似 WGS84）叠加前仍需做坐标转换。因此选择 MapLibre + 公开全球底图
  （当时先落地 Esri；后续改为 OpenFreeMap 中文矢量底图优先并加语言切换：实测 OSM 主站会超时、Carto 现需 Key，
  Esri 无 Key 可用；OpenFreeMap 也无需 Key），统一使用 WGS84；需要天地图时可以在 `map-config.js`
  追加带 Key 的 raster 源，不必改地图逻辑。
- **坐标**：全部用 WGS84。DataV 行政区划数据（GCJ-02）在构建脚本里转成 WGS84；
  旧 `gazetteer.json` 也转成 WGS84。旧库里已有的旧坐标不做自动换算——它们多半是
  GCJ-02，若底图上偏差明显，在地点弹窗里点一下地图校准即可。
- **数据**：DataV GeoAtlas 的 GeoJSON 自带 `adcode`/`parent`/`level`/`center`，
  构建脚本递归拉取省/市/县并拼成三级树；县级边界另存一份简化后的 GeoJSON
  用于「涉及县高亮、其余县压暗」。构建结果放 `crates/server/web/data/`，构建脚本
  `scripts/build-geodata.mjs` 保留以便日后更新行政区划。

## 文件所有权（并行开发时不要越界）

Lead 负责：所有后端（除非另有说明）、`index.html`、`app.css`、`viewer.rs`、`main.js`、
`store.js`、`api.js`、`js/map-config.js`、README/截图/集成。

- `geo-data`：`scripts/build-geodata.mjs`、`web/data/china-admin.json`、
  `web/data/china-counties.geojson`、`web/vendor/maplibre-gl.*`、`application/data/gazetteer.json`（坐标转换）。
- `map-dev`：`js/map.js`、`css/map.css`（重写地图视图；可扩展 `map-config.js` 但先告知 Lead）。
- `place-dev`：`js/place.js`、`js/editor.js`、`js/relations.js`（仅地点选择相关改动）、`css/place.css`。
- `auth-dev`：`js/auth.js`、`js/users.js`、`js/feedback.js`、`js/data.js`、`css/auth.css`。
- `formats-dev`：`crates/application/src/formats*`、`crates/application/src/service/formats.rs`、
  `crates/server/src/http/handlers/data.rs`、`Cargo.toml`/`crates/application/Cargo.toml` 的 csv 依赖。
- 所有协作者都不改：`index.html`、`viewer.rs`、`app.css`、`main.js`、`store.js`、`api.js`、其他后端文件。

新文件必须由 Lead 登记到 `viewer.rs` 和 `index.html`；脚本只写约定路径。

## 后端 API

除特别说明外：**所有 GET 读取接口公开**（游客可看）；写操作需登录且为编辑/族长；
游客可写 `POST /api/auth/register`、`POST /api/feedback`（有频率限制）。
管理员接口（成员、注册审核、反馈列表、审计）只给族长。

### 1. 会话、注册与审核

`GET /api/auth/me`（公开）：

```json
{ "user": null, "setup_required": false, "pending_registrations": 0 }
```

- `user` 为登录用户或 `null`（游客）；`pending_registrations` 仅族长看到真实数量，其他人恒为 0。
- User 结构新增：`contact: string|null`、`status: "active"|"pending"|"rejected"`。
  其余字段不变：`id, username, display_name, role, branch, created_at`。

`POST /api/auth/register`（公开）：

```json
{ "username": "liu_ming", "display_name": "刘明", "password": "至少8位", "contact": "微信/邮箱/电话（可选）", "role": "editor" }
```

- `role` 只能是 `editor`（默认）或 `viewer`；传 `keeper` 返回 422。
- 不直接登录，创建 `status = pending` 的账号，返回 `201 { "message": "申请已提交，等待管理员审核" }`。
- 用户名已存在（含待审核/被拒）返回 `409`；系统未初始化返回 `409/422`。
- 登录时口令正确但 `status = pending` → `403 { "code": "pending", "message": "注册申请正在等待管理员审核" }`；
  `rejected` → `403 { "code": "rejected", "message": "注册申请未通过，请联系管理员" }`。
- 被拒绝或待审核的用户不能建立会话；session 查询必须要求 `status = active`。

族长接口：

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/auth/registrations` | 待审核申请列表（User[]，含 contact、status、role、created_at） |
| POST | `/api/auth/registrations/approve` | body `{ "ids": [1,2] }` → `{ "approved": 2 }`；按各自申请的 role 激活 |
| POST | `/api/auth/registrations/reject` | body `{ "ids": [3] }` → `{ "rejected": 1 }` |
| GET/POST | `/api/auth/users` | 现有成员列表（只返回 active）/ 新建成员；`CreateUserRequest` 增加可选 `contact` |
| GET | `/api/auth/audit` | 审计 |

### 2. 反馈建议箱

`Feedback` JSON：

```json
{
  "id": 1,
  "content": "希望增加……",
  "contact": "微信 abc（可选）",
  "page": "/?g=1&view=map",
  "status": "open",
  "reply": null,
  "created_at": 1760000000,
  "updated_at": 1760000000
}
```

`status`: `open` 待处理、`in_progress` 处理中、`done` 已完成、`declined` 不处理。

- `POST /api/feedback`（公开，游客可提）：body `{ "content": "...", "contact": "可选", "page": "可选" }`。
  - `content` 1–2000 字；`contact` ≤ 128 字；`page` ≤ 512 字。
  - **频率限制**：同一客户端（`X-Forwarded-For` 第一个 IP，取不到则连接 IP）每小时最多 5 条；
    超过返回 `429 { "code": "rate_limited", "message": "提交太频繁，每小时最多 5 条，请稍后再试" }`。
  - 成功 `201` 返回 Feedback。
- `GET /api/feedback`（仅族长）：全部反馈，按创建时间倒序。
- `PUT /api/feedback/{id}`（仅族长）：body `{ "status": "done", "reply": "已处理说明（可选）" }`，
  返回更新后的 Feedback。`reply` 空串按 `null` 存。
- `POST /api/feedback/batch`（仅族长）：body `{ "ids": [1,2], "status": "in_progress", "reply": "可选" }`
  → `{ "updated": 2 }`。提供 `reply` 时统一覆盖；省略则保留各自回复。

### 3. 地点：结构化行政区 + 详细地址 + 地图选点

Place 新增字段（全部可选，旧字段保留）：

```json
{
  "id": 4,
  "genealogy_id": 1,
  "historical_name": "江西吉安府庐陵县",
  "modern_name": "江西省吉安市吉安县敦厚镇某村",
  "province_code": "360000", "province_name": "江西省",
  "city_code": "360800", "city_name": "吉安市",
  "county_code": "360821", "county_name": "吉安县",
  "detail": "敦厚镇某村",
  "lat": 27.04, "lng": 114.905, "precision": "site",
  "note": null
}
```

- `historical_name` 仍是展示名/旧地名；为空时服务端自动用 `modern_name` 或行政区链 + 详细地址补齐。
- `modern_name` 为空时服务端自动用行政区链 + 详细地址补齐。
- `resolve` 与 `create` 接收完整 `PlaceProfile`；`resolve` 先按 `historical_name` 精确复用，
  否则建新地点。两者在缺少坐标且缺少行政区时仍可用旧离线地名库自动定位。
- `POST /api/genealogies/{id}/places/resolve`：body 为完整 `PlaceProfile`（字段均可选，
但至少要有名称或行政区；只有坐标无法生成展示名，会被 422 拒绝），返回 `200 Place`；同名复用。
- `POST /api/genealogies/{id}/places`：创建地点（无坐标时自动定位），`201 Place`。
- `PUT /api/places/{id}`：整条替换地点资料（含新字段），返回 Place。

### 4. 故事地图（多人/全家/所有人，含生卒葬）

旧 `/api/persons/{id}/story` 与 `/api/persons/{id}/story.geojson` 删除，换成：

`GET /api/genealogies/{id}/story.geojson?persons=all|1,2,3`

- `persons` 省略或 `all`：整部谱所有人；逗号分隔则只看这几位（必须都属于该谱）。
- 时间线 = 每位选中人物的**出生、去世、安葬**（来自 Person 字段）+ 事件列表；
  若该人已有同类型事件（birth/death/burial），对应档案字段不再重复生成一条。
- 全局按时间升序（无日期排最后；同时间按 `story_order`、人物、key 排）。
- 响应 GeoJSON FeatureCollection；只输出**有坐标**的条目到 `features`，无坐标条目计入
  `properties.moments_total` 但不进 features（地图无法画）。

```json
{
  "type": "FeatureCollection",
  "properties": {
    "genealogy_id": 1,
    "persons": [{ "id": 10, "name": "刘德明" }],
    "moments_total": 8,
    "moments_located": 6
  },
  "features": [
    {
      "type": "Feature",
      "geometry": { "type": "Point", "coordinates": [114.905, 27.04] },
      "properties": {
        "order": 0,
        "key": "profile:10:birth",
        "person_id": 10,
        "person_name": "刘德明",
        "source": "profile",
        "kind": "birth",
        "label": "出生",
        "date": "1880年",
        "place_id": 4,
        "place": "江西吉安府庐陵县",
        "modern_place": "江西省吉安市吉安县",
        "precision": "county",
        "province_code": "360000",
        "city_code": "360800",
        "county_code": "360821",
        "title": null,
        "description": null,
        "event_id": null
      }
    }
  ]
}
```

- `source`: `profile`（档案字段生成）或 `event`。
- profile 条目的 `key` 为 `profile:{person_id}:{birth|death|burial}`；event 为 `event:{event_id}`。
- `date` 是人类可读文本（`PartialDate::display()`），也可能为 null；排序已在服务端完成，前端用 `order`。
- `GET /api/persons/{id}/events` 也按时间升序返回。

### 5. 数据交换（GEDCOM / CSV / TXT）

- `GET /api/genealogies/{id}/export/{format}`：
  - `gedcom`：5.5.1（现有逻辑）；
  - `csv`：UTF-8 BOM，一行一人，列见下；
  - `txt`：给人阅读的家谱读本，仅导出，不支持导入。
  - 响应附件名 `zupu-{id}.{gedcom|csv|txt}`；GEDCOM `text/plain`、CSV `text/csv`、TXT `text/plain`。
- `POST /api/genealogies/{id}/import/{format}`，`format` 为 `gedcom` 或 `csv`；
  `?dry_run=true` 只返回报告；请求体为文件原文 `text/plain; charset=utf-8`。返回报告与现有 GEDCOM 相同：
  `{ dry_run, places, persons, links, partnerships, events, warnings }`。
- 旧 `/import/gedcom`、`/export/gedcom` 路径删除。

**CSV 列**（导出顺序；导入按表头名识别，顺序无关）：

```
编号,姓名,性别,世次,字辈,排行,字,号,出生年,出生月,出生日,出生纪年,出生地,去世年,去世月,去世日,去世纪年,去世地,安葬地,简介,父亲,母亲,配偶
```

- 性别写 `男/女/未记`，导入也接受 `male/female/unknown/M/F`。
- 父亲/母亲填姓名或 `姓名(编号)`；配偶多人用 `|` 分隔（例如 `王氏|赵氏`）。
- 导出时若同姓名的成员不唯一，关系列自动写成 `姓名(编号)`；编号即内部 id，仅用于本文件内消歧。
- 导入时关系引用先按 `编号`、再按唯一姓名解析；找不到或重名无法确定 → 记 warning 并跳过该关系；
  结构化错误（成环、两个生父、同一个人既是父又是母）整体拒绝（沿用导入校验）。
- 地理编码不在 CSV 导入时做；导入后的地名可批量 geocode 或在地点弹窗补坐标。
- CSV 不承载自定义事件（TXT 阅读本和 GEDCOM 中有）；CSV 适合表格交换与常见族谱平台导入。
- TXT 阅读本内容：谱名/堂号/始祖/谱序；按世次排序的人物（姓名、生卒、地点、字号、简介、
  父母、配偶、子女、事件），无坐标信息，不用于导入。

## 数据文件约定

### `/static/data/china-admin.json`

```json
{
  "source": "DataV GeoAtlas, GCJ-02 converted to WGS84",
  "provinces": [
    {
      "code": "110000", "name": "北京市", "center": [116.40, 39.90],
      "cities": [
        {
          "code": "110000", "name": "北京市", "center": [116.40, 39.90],
          "counties": [{ "code": "110101", "name": "东城区", "center": [116.42, 39.93] }]
        }
      ]
    }
  ]
}
```

- 固定三级树；直辖市没有地级市时，用与省同 code/name 的合成市；
  省直辖县级市/没有下级区县的地级市，用与市同 code/name 的合成县，保证每一级都可选。
- 坐标为 WGS84 `[lng, lat]`。
- 所有 children 都必须至少有一个节点；`code` 用 6 位字符串。

### `/static/data/china-counties.geojson`

- FeatureCollection；每个 feature 对应一个县级单位（含市辖区、县、县级市等）。
- `properties`: `{ "adcode": "360821", "name": "吉安县", "city_code": "360800", "province_code": "360000" }`。
- 坐标为 WGS84；`adcode` 与 `china-admin.json` 的县级 code 对齐。
- 目标体积：简化后 ≤ 8 MB（用 Douglas–Peucker，容差可调到 0.006–0.012°，
  保留足够形状；去掉无用小岛可以接受，但不要丢整个县）。

### MapLibre vendor

- `crates/server/web/vendor/maplibre-gl.js`、`maplibre-gl.css`（5.x，建议 5.24.2），以及 LICENSE。
  页面以 `/static/vendor/maplibre-gl.js`、`/static/vendor/maplibre-gl.css` 使用，全局变量 `window.maplibregl`。
- `map-config.js` 由 Lead 维护：`BASEMAPS`、`DEFAULT_BASEMAP`、`getBasemap(id)`、`rasterStyle(id)`。

## 前端模块契约

### 地图 `js/map.js`（map-dev）

`export function renderMap(container, { selectedId, onSelect })` → `{ destroy, reload }`。

- `container` 是 `#map-view`（Lead 会清空旧的手绘地图 DOM，改为空容器；地图模块自行创建工具栏、画布、时间轴）。
- 使用 `window.maplibregl`；`map-config.js` 的 `rasterStyle`；数据资产 `/static/data/china-counties.geojson`、
  `/static/data/china-admin.json`；故事数据 `api.storyGeoJson(genealogyId, persons)`。
- 需要实现：
  1. 范围：`当前人物`（selectedId）、`家庭`（selected + 父母 + 配偶 + 子女 + 兄弟姐妹）、
     `自选`（弹窗复选人员，支持搜索）、`全部`。切换范围重新请求故事数据。
  2. 投影：2D / 3D 球体切换；默认 3D 球体（可记住偏好）；用 MapLibre `setProjection({type:'globe'})` / `mercator`，
     并保证底图与所有图层在两种投影下正常。
  3. 底图：`标准街道` / `地形图` / `卫星影像` 切换；本地保存偏好；切底图时保留数据图层。
  4. 县域：China county 层全量加载；有中国境内点时显示「其余县压暗」+「涉及县高亮/描边」。
     涉及县优先取 feature `county_code`；无 code 的旧地点按坐标做点在多边形内判断，判定不了再取最近县中心（≤80km）。
     全球其它地区不压暗；没有中国点时隐藏该图层。
  5. 点/路线：多位人物用固定调色板按 `person_id` 着色；每个地点一个圆点；每个人按时间顺序连成路线。
     支持点击点弹 popup（人物/日期/类型/地点），点击人物可调用 `onSelect(person_id)`（Lead 提供不 toggle 的选中函数）。
  6. 时间轴：使用服务端已排序的 features（`order`）；播放/暂停/拖动；caption 显示 `第 n/N、人物、日期、类型、地点、精度`；
     当前点高亮、已走过路线与未走过路线区分；按 `precision` 选择合适缩放（county≈9-10，prefecture≈8，province≈6，site≈13-15），
     单点/多点自动 `fitBounds`（多点不要被单点把缩放拉太大）。
  7. 样式设置（可折叠面板，localStorage 持久化）：点颜色/大小/描边/透明度；线颜色/宽度/线型（实线/虚线/点线）/透明度/是否显示路线；
     「按人物区分颜色」可开关；重置默认。样式即时生效（setPaintProperty / setFilter）。
  8. 空状态（所选范围没有可定位时刻）、加载态、请求失败提示、清理（destroy 时 map.remove、移除监听）。
- 时间轴 DOM 与工具栏由 map.js 创建；需要自己的 `map.css`（使用 app.css tokens，可自行定义全部地图相关 class）。
- 不需要兼容旧 `#caption/#play/#scrubber` 等；Lead 会从 index.html 移除旧 timeline 标记。

### 地点选择与地点弹窗（place-dev）

`js/place.js` 保留导出 `placePicker({ selectedId, name, placeholder, allowCreate, ariaLabel })` →
`{ node, read: async () => PlaceId|null, focus }`（editor.js / relations.js 现有调用方式不变）。

- 数据：启动时 fetch `/static/data/china-admin.json`，缓存；**不要**依赖后台额外树接口。
- 交互（标准地名）：输入框/触发按钮显示已选层级 chips（省、市、区县，可点 chip 重选该级并清空下级；
  再次点空白处继续选择下一级）。点开后按当前级展示可滚动列表；每选一级自动进入下一级；
  提供当前级搜索框；支持确定/清除。直辖市合成市/合成县去重显示。
- 详细地址：独立输入框（村/街道/门牌/自然村，可选）。历史地名/别称：可选输入；留空时用标准链+详细地址。
- `已有地点`：可切到已有地点列表（store.places）搜索选择（旧历史地名仍可选择复用）。
- `自由输入/海外`：输入地名 + 详细地址（可无行政区）；提供「地图选点」按钮。
- 「地图选点」：打开一个 MapLibre 小地图（`rasterStyle`），点击地图放 pin、更新经纬度；确认后 picker 记录 lat/lng/precision=site。
  已有旧地点（无 code）也能通过此方式补坐标。小地图弹窗需可关闭、清理实例。
- 保存解析：`read()` 如已有 `selectedId` 且未改动 → 直接返回该 id；否则组装 PlaceProfile：
  `historical_name`（别名或自动名）、`modern_name`（标准链+详细地址）、`province_code/name`、`city_code/name`、
  `county_code/name`、`detail`、`lat/lng`、`precision`（有 pin 时 site；否则按最深已选层级 county/prefecture/province；无行政区且无 pin 时 unknown 且不传坐标）；
  调用 `api.resolvePlace(store.genealogyId, profile)`，写入 `store.places`，返回 id。没有 `allowCreate` 时只能选已有/不新建。
- `editor.js`：
  - 三处人物地点、事件地点、婚姻地点继续使用 `placePicker`；更新提示文案（省市区 + 详细地址）。
  - `openPlaceDialog({ place, onSaved, onError })` 重做：别名、行政区级联、详细地址、经纬度输入 +
    **inline MapLibre 小地图（点击更新 lat/lng 与 marker，precision 自动设 site）**、精度选择、今地名；
    保存调用 `api.updatePlace(place.id, profile)`（含新字段）。旧地点无 code 时：显示别名/现有坐标，
    级联可留空；只移动 pin 时保留其他字段。区域推断：
    有 codes 就回填；无 codes 且有坐标时按最近县中心推断（≤80km）以方便编辑；无法推断不强制。
  - 保留成员/事件/房表单其它功能；更新任何 place 相关文案与 `place.read()` 调用（现在返回 id）。
- `relations.js`：婚姻地点选择器继续工作；仅地点相关文案/选项可微调。
- 可新建 `css/place.css` 放级联、弹窗、小地图样式；不要改 app.css/forms.css/detail.css。
- 可复用 `window.maplibregl`、`map-config.js` 的 `rasterStyle`；不依赖 map.js。

### 登录/注册/成员/反馈/数据交换（auth-dev）

`js/auth.js`：
- 保留 `session, canEdit, isKeeper, roleLabel, probe, login, setupAccount, logout`；新增/调整：
  - `probe()` 请求 `/api/auth/me`，存 `session.user`、`session.pendingRegistrations`、`session.setupRequired`。
  - `renderAuthScreen(container, { mode, onDone, onCancel, onSwitchMode })`，`mode: 'login'|'setup'|'register'`。
    - login：原有表单 + 「申请加入」 → `onSwitchMode('register')`；游客从顶栏进入时提供「先看看」→ `onCancel()`。
    - register：用户名、显示名、口令、联系方式（可选）、身份选择（编辑/只读，默认编辑）；提交 `api.register`；
      成功后显示「申请已提交，等待管理员审核」和「返回登录」→ `onSwitchMode('login')`；失败显示错误。
    - setup 保持现有行为（初始化族长）；`onDone` 语义不变。
  - 登录/初始化成功回调 `onDone()`；其它模式不自动登录。

`js/users.js`：
- `openUsersDialog({ onChange } = {})`：族长管理。
  - 第一段「注册申请」：拉 `api.registrations()`；空则显示「暂无待审核申请」；每行 checkbox、显示名、用户名、
    申请身份、联系方式（或「未留」）、申请时间；全选；按钮「批量通过」「批量拒绝」；操作后刷新并 `onChange?.()`。
  - 「现有成员」列表：显示名、用户名、角色、联系方式；原有新增成员表单，增加可选联系方式输入（`contact`）。
  - 保留 `openPasswordDialog`。
  - 样式尽量沿用现有 `.user-row` 等，可在 `css/auth.css` 补充。

`js/feedback.js`：
- `openFeedbackDialog({ isKeeper } = {})`：
  - 非族长/游客：提交表单（内容必填 ≤2000、联系方式可选、当前页面自动放入 `page`）；成功显示感谢；429 等错误直接显示。
  - 族长：可用 tab「提交反馈 / 处理反馈」。处理列表：拉 `api.feedback()`；每条显示内容、联系方式、页面、时间、状态；
    支持 checkboxes、全选、批量改变状态（待处理/处理中/已完成/不处理）与可选批量回复（`api.batchFeedback`）；
    单条可编辑回复与状态并保存（`api.updateFeedback`）；操作后刷新列表。状态中文：待处理/处理中/已完成/不处理。
  - 管理员也应有地方切换回提交表单。

`js/data.js`：
- `openDataDialog({ onDone, onError } = {})`：数据导入/导出。
  - 导出：GEDCOM / CSV / TXT 三个下载链接（`api.exportUrl(store.genealogyId, format)`）；TXT 标注「仅供阅读」。
  - 导入：格式选择（GEDCOM / CSV）、文件选择（读为文本）、「先试运行」显示报告（人数/地点/关系/事件/警告）、
  「确认导入」写库后调用 `onDone` 刷新界面；报告保留在对话框中，用户看完自行关闭；错误显示在对话框内。大小上限提示。
  - 游客不显示数据按钮（Lead 控制）。

`css/auth.css`：登录/注册/成员/反馈/数据弹窗的补充样式；不要改 app.css。

### 后端数据交换（formats-dev）

见上方 API 第 5 节；实现文件：
- `crates/application/src/formats.rs`（或 formats/ 目录）：CSV 解析/导出、TXT 生成、纯函数单测。
- `crates/application/src/service/formats.rs`：`ZupuService::export_data(genealogy_id, format)` /
  `import_data(genealogy_id, format, source, dry_run)`；复用现有 import 校验与 Store::import。
- `crates/server/src/http/handlers/data.rs`：`export`、`import` handler。
- 需要给 `Cargo.toml`/`crates/application/Cargo.toml` 加 `csv` 依赖（若需要）。
- Lead 负责在 `lib.rs`/`service/mod.rs`/`handlers/mod.rs`/`router.rs` 登记路由；**不要改这些文件**。
  在报告中给出确切的模块路径与函数签名，Lead 接线。
- 现有 GEDCOM 逻辑在 `application/src/gedcom/*`、`application/src/import.rs`、`service/import.rs`、
  `service/export.rs`、`handlers/import.rs`、`handlers/genealogy.rs::export_gedcom`；请复用，不要复制一套 GEDCOM。
  如必须调整 `service/import.rs` / `service/export.rs` 以复用，可改；不要改 router/handlers 之外的共享文件。
- 输出/导入报告 JSON 沿用 `ImportSummary`；`ImportCounts` 含 `partnerships`。

### 地理数据（geo-data）

见「数据文件约定」。步骤建议：
1. 下载 MapLibre 5.24.2 到 `web/vendor/`。
2. 写 `scripts/build-geodata.mjs`：从 `https://geo.datav.aliyun.com/areas_v3/bound/` 递归拉取；
   `100000_full.json` → 省；`{province}_full.json` → 市/区县；`{city}_full.json` → 区县；
   无下级时用 `{adcode}.json`。处理请求失败/404、并发限制、缓存到临时目录。
3. 用标准 GCJ-02 → WGS84 转换所有坐标（中心点与多边形）。
4. 归一化三级树；写出 `china-admin.json`。
5. 简化县边界（Douglas–Peucker）并写出 `china-counties.geojson`；保留 properties。
6. 将 `crates/application/data/gazetteer.json` 的 lat/lng 同样转成 WGS84（保持结构）。
7. 自检：省/市/县数量、每级无空、code 唯一、抽样坐标（北京/银川/吉安）落在合理范围、县 feature 数≈树中县数、
   文件大小、JSON 合法。报告中给出统计与抽样。

## 后端实现清单（Lead，供协作者对齐）

- 迁移：`0007_places_admin.sql`（places 新字段）、`0008_auth_feedback.sql`（users.status/contact + feedback 表）。
- 公开读取：`http/auth.rs` 守卫允许无会话 GET；游客可 `POST /api/auth/register`、`POST /api/feedback`；
  只有管理接口与写操作需要身份。
- 反馈限流：`X-Forwarded-For` 首 IP / 连接 IP；每小时 5 条；SQLite 记录 `client_key`。
- 故事：`domain/src/story.rs` + `application/src/geojson.rs` 重写；单人生卒葬合并；多人；时间排序；
  `events_of` 排序；新路由。
- 地点：`domain/place.rs`、SQLite 列、resolve/create/update 规范化。
- 用户：`domain/auth.rs`、`AuthService`、SQLite 用户列、注册审核、`/me` 计数。
- 数据交换：接入 formats-dev 的模块与路由。
- 前端共享：`api.js`（register、registrations、approve/reject、feedback、resolvePlace、storyGeoJson、exportUrl、importFile）、
  `store.js`（placeTitle 用新字段）、`main.js`（游客模式/登录注册/反馈/Data/地图接线）、`index.html`、`app.css`、`viewer.rs`。

## 验收对照

| 用户要求 | 落点 |
|---|---|
| 1 游客访问 | 后端公开 GET；main.js 游客模式；auth.js 登录/注册弹层 |
| 2 生卒葬上地图 | 故事服务合并档案字段；map.js 点/路线 |
| 3 三级级联 + 详细地址 + 点地图校准 | place-dev + 新 Place 字段 + `openPlaceDialog` 小地图 |
| 4 点线样式定制 | map.js 样式面板 + localStorage |
| 5 缩放至市/县/村 | MapLibre 底图 zoom 19/20；精度缩放 |
| 6 3D 球状地球 | MapLibre globe 投影切换（默认 3D） |
| 7 涉及县高亮、其它县压暗 | county 层 + highlight 层 |
| 8 事件按时间排序 | 后端 Story / events_of 排序 |
| 9 全球地图 | MapLibre 全球底图，不再限定中国 |
| 10 多人/全家/所有人 | 范围控制 + 自选 + 多人物故事 API |
| 11 反馈箱（游客、限流、回复、批量） | feedback API + feedback.js |
| 12 其他格式 + TXT | GEDCOM/CSV/TXT + data.js |
| 13 注册 + 批量审核 + 联系方式 | 注册审核 API + users.js |
