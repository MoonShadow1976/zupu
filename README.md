# zupu

一个现代的家族档案系统：父母、配偶、子女都是平等的人物与关系；录人、改关系、补地点都在同一个人物面板里完成。游客无需登录就能看全谱；登录后可以参与录入、审核、收反馈和导入导出。

故事地图不再是一张手绘省界示意图，而是基于 **MapLibre GL JS** 的全球地图：中文标注（可切 English）、3D 球体、缩放到县/村、多人同图、自定义点线样式；出生、去世、安葬与事件按时间编成一条可播放的时间线。

技术栈：Rust + Axum 0.8 + SQLx 0.9 + SQLite；前端零构建，原生 ES 模块 + 本地 vendor 的 MapLibre 5.24.2。

## 现在能做到什么

- **游客浏览**：不登录就能看家族树、人物详情、故事地图；写操作、成员管理、导入仍需登录
- **自助注册**：游客可申请账号（编辑/只读，可选留联系方式），族长在「成员」里批量通过或拒绝；待审核/被拒账号不能登录
- **反馈建议箱**：游客也能提交建议（按 IP 每小时最多 5 条）；族长可回复完成情况、改状态（待处理/处理中/已完成/不处理）并批量处理
- **故事地图 2.0**：
  - 范围：当前人物 / 家庭（本人 + 父母 + 配偶 + 子女 + 兄弟姐妹）/ 自选多人 / 全部
  - 3D 球体与 2D 平面切换；全球底图带 **中文 / English 标注切换**（中文默认用 OpenFreeMap 矢量街道/明亮地图，另有卫星影像；English 还可选 Esri 街道/地形）
  - 涉及县高亮、其余县压暗；没有县码的旧地点按坐标识别所在县
  - 出生、去世、安葬地点与事件一起上地图；时间线按时间自动排序并可播放
  - 点/线样式实时调整（颜色、大小、描边、线宽、线型、透明度、按人物着色），偏好保存在浏览器
- 缩放可到村级（矢量底图超缩放；卫星最高 19 级）；点击点看详情、跳转人物
- **结构化地点**：
  - `省 → 市 → 区县` 三级级联选择，选过的层级变成可点返修的标签；带当前级搜索
  - 详细地址、历史地名/别称、已有地点选择、其他地区自由输入
  - 地图选点：在地点弹窗里点地图更新经纬度（precision 自动变「具体地点」）
  - 兼容旧历史地名；旧地点没有县码时按坐标推断所在县
- **现代家族树**：每个人（母亲、配偶）都是完整节点；双亲连线、多配偶同框、双系父母、离异/分居、过继
- **关系随手改**：详情里添加/更换父母、添加/编辑/解除配偶、添加子女；「更换父母」是原子替换
- **事件与审核**：事件可增改删；族人录入默认未审核、族长批量/逐条核可
- **房派**：建「房」、按房筛选、编辑限定本房；账号绑定房
- **数据交换**：GEDCOM 导入/导出、CSV 导入/导出（表格/Excel/常见族谱平台）、TXT 家谱阅读本（仅导出、给人看）
- **离线地名库**：内置省市区三级树（34 省 / 370 市 / 2,875 县级单位）与 475 地级市 / 2,728 县的旧地名定位
- **传统字段默认隐藏**：世次、字辈、排行、字、号收进「传统字段」开关
- **手机可用**：侧栏抽屉、详情覆盖层、地图控件自适应

## 运行

```powershell
cargo run -p zupu-server
# 浏览器打开 http://127.0.0.1:8080
```

环境变量：

| 变量 | 默认 | 说明 |
|---|---|---|
| `ZUPU_ADDR` | `127.0.0.1:8080` | 监听地址 |
| `ZUPU_DB` | `zupu.db` | SQLite 文件；可用 `sqlite:...` URL |
| `RUST_LOG` | `info` | 日志级别 |

第一次打开会要求创建**族长账号**，接着建谱（谱名/堂号）。之后游客直接进入只读界面；族长可在右上角「成员」里建账号或审批注册申请。

地址栏支持 `?g=` 指定谱、`?p=` 选中成员、`?view=map` 打开故事地图、`?edit=new` / `?edit=3` 打开录入/编辑表单。

![故事地图：多人 + 3D 球体 + 县域高亮](docs/story-map.png)

## 下载可执行文件与自动构建

每次 push 到 `main` 会自动构建最新提交的六个平台包，发布到 [GitHub Releases](https://github.com/MoonShadow1976/zupu/releases)；正式版从 `v*` tag 发布。

| 系统 | 架构 | 压缩包 |
|---|---|---|
| Windows | x64 | `zupu-<版本>-windows-x64.zip`（解压后 `zupu.exe`） |
| Windows | x86（32 位） | `zupu-<版本>-windows-x86.zip` |
| Linux | x64 | `zupu-<版本>-linux-x64.tar.gz`（解压后 `./zupu`） |
| Linux | x86（32 位） | `zupu-<版本>-linux-x86.tar.gz` |
| macOS | Intel x64 | `zupu-<版本>-macos-x64.tar.gz` |
| macOS | Apple Silicon arm64 | `zupu-<版本>-macos-arm64.tar.gz` |

- 解压后直接运行；默认监听 `127.0.0.1:8080`，SQLite 数据库 `zupu.db` 建在启动目录（可用 `ZUPU_DB` 指定）。网页、MapLibre、县界数据都已内嵌进可执行文件，但仍需联网加载底图瓦片和字体。
- **Windows**：用 MSVC 工具链构建；通常系统已有 VC++ 运行库，若提示缺少 `VCRUNTIME140.dll`，安装 Microsoft Visual C++ Redistributable。32 位包给老系统/老机器用。
- **Linux**：在 Ubuntu 24.04 上构建，要求 glibc ≥ 2.39；更老的发行版请用源码构建。
- **macOS**：二进制没有 Apple 开发者签名，首次可能被 Gatekeeper 拦：右键 → 打开，或执行 `xattr -dr com.apple.quarantine zupu`。
- **没有 32 位 macOS 包**：Rust 不再提供 `i686-apple-darwin` 的预编译标准库，macOS 10.15 起也不能运行 32 位程序；macOS 提供 Intel x64 与 Apple Silicon arm64，Windows/Linux 各提供 x64 与 x86。
- 每个 Release 附带 `SHA256SUMS.txt`；压缩包内含 `README.md` 和 `LICENSE`。Actions 里也能下载构建产物（保留 30 天）。

### 触发方式：main 自动滚动、v* tag 正式版、手动兼容两者

只有一条 workflow：`.github/workflows/build-release.yml`；流程是 prepare（`cargo fmt --check`、`node --check`、`cargo test --workspace`）→ 6 个平台构建 → release（用 `GITHUB_TOKEN` 发布，release job 申请 `contents: write`）。

| 触发 | 行为 | 并发 |
|---|---|---|
| push 到 `main` | 测试 + 构建这次 push 的最新提交，发布滚动预发布 **latest**（同名 Release 的资产整体替换，标题带分支和短提交号） | 同一分支的新 push 会取消旧 run（`cancel-in-progress`）：一次 push 多个 commit 只触发一次；连续 push 多批只完成最后一批 |
| push `v*` tag | 测试 + 构建该 tag，发布正式 Release（自动生成 notes；同 tag 重跑只覆盖资产，笔记保留） | 不取消，按 tag 分组 |
| 手动 `workflow_dispatch` | 见下 | 不取消 |

手动触发（GitHub → Actions → **Build & Release** → Run workflow）：

- `tag` **留空**：构建你当前选择分支的最新提交；`publish=true` 时更新 `latest` 预发布，`publish=false` 时只构建并保留 Actions 产物。
- `tag` **填已有 tag**（如 `v0.1.0`）：按该 tag 的提交构建；`publish=true` 时发布/更新该 tag 的正式 Release（效果和 tag push 一样），`publish=false` 只构建。tag 必须先 push 到 GitHub；填错或输入不存在的 tag 会在 checkout 失败。
- 手动页面只能选分支；要指定 tag 就填 `tag` 输入框（`Use workflow from` 选的分支只在 `tag` 留空时生效）。通过 API 用 `ref` 指定 tag 也可以。
- `latest` 是预发布（prerelease），不会抢正式版的 "Latest" 标记；要安装稳定版请用 `v*` tag 的 Release。

发布正式版 / 日常更新：

```bash
git push origin main        # 自动构建最新提交，更新 latest 预发布
git tag v0.1.0
git push origin v0.1.0      # 触发正式 Release（v* tag）
```

说明：`latest` 的 tag 由 release job 创建/替换；workflow 只匹配 `v*` tag，所以不会循环触发。分支 push 的取消只影响同分支旧 run；tag push 和手动触发不会被取消（标签/手动发布一旦开始就让它跑完）。

## 地图选型：为什么用 MapLibre + OpenFreeMap，不直接用天地图 API

**结论：用 MapLibre GL JS 5.24.2 + OpenFreeMap 矢量底图（中文标注默认）+ Esri 卫星影像，坐标统一 WGS84；不把天地图作为默认底图。**

原因：

1. **中文标注可切换**：Esri 的公开栅格街道/地形图只有英文地名，无法改标注语言。OpenFreeMap 的矢量瓦片（OpenMapTiles 结构）带 `name:zh-Hans`、`name:zh`、`name:en` 等字段；我们把样式里的地名表达式重写为按语言取字段，默认中文，并且不用申请 Key。中文覆盖取决于 OSM 的 `name:zh` 标签：中国和全球主要地名都有，少数小地名/国外村镇可能没有中文名，会退回英文或当地文字。
2. **3D 球体和全球范围**：MapLibre v5 内置 `globe` 投影，同一地图可切 2D/3D；矢量底图覆盖全球。天地图以中国为主，三维地球与样式自定义不是它的强项，还需要申请 Key。
3. **自定义样式**：点/线/面是 GeoJSON 图层，颜色、大小、线型、透明度都可在前端即时修改，符合"参考 ArcGIS 自定义样式"的诉求。
4. **坐标一致**：DataV 行政区划是 GCJ-02，我们把它们一次性转成 WGS84；旧 `gazetteer.json` 也转了。天地图用 CGCS2000（近似 WGS84），并不省掉转换这一步。

### 语言与底图

故事地图工具栏的「语言」切换会同时切换底图集合和标注语言；「底图」下拉框里的选项随语言变化：

| 语言 | 底图 | 标注来源 |
|---|---|---|
| 中文（默认） | 街道地图 · 明亮地图 | OpenFreeMap 矢量瓦片，优先 `name:zh-Hans → name:zh → name:zh-Hant → name:en → name:latin → 本地名` |
| 中文 | 卫星影像 | Esri World Imagery，不叠英文参考标注 |
| English | Street · Bright | 同一套矢量瓦片，优先 `name:en → name:latin → name:nonlatin → name` |
| English | Esri Street · Esri Topo · Satellite | 原 Esri 栅格底图（Satellite 含英文参考地名） |

- 切换语言时保留底图类型（街道↔街道、卫星↔卫星；Esri 街道/地形无中文版，切到中文会回中文街道地图）。
- 地图选点的小地图跟随主地图的语言偏好（`localStorage` 键 `zupu:map-language`，默认中文）；底图偏好键 `zupu:map-basemap`。
- 中文模式下，县域压暗/边线层插在矢量底图的地名 symbol 层之下，避免压暗层把中文地名盖得看不清；路线、点、当前人物仍在最上层。
- 样式生成：`node scripts/build-basemap-styles.mjs` 抓取 OpenFreeMap Liberty/Bright 官方样式，把 20 个地名 symbol 图层的 `text-field` 换成上述语言回退表达式，补上 attribution，生成随二进制内嵌的 `crates/server/web/js/basemap-styles.js`。运行时不请求官方样式，只拉瓦片、字体和雪碧图（均来自 `tiles.openfreemap.org`）。改语言回退顺序请改脚本并重新生成。
- 需要天地图时：在 `crates/server/web/js/map-config.js` 的 `BASEMAPS` 追加一条 `{ id, lang: 'zh', label, kind: 'raster', palette: 'light', tiles: [带 tk 的 WMTS 模板], maxzoom, attribution }`，并在 `equivalentBasemap` 里按需加映射；页面的底图选择、县域层、选点小地图会沿用。天地图只在中国范围好用，全球范围仍建议保留矢量底图。

**底图来自在线服务**：地图页需要联网（MapLibre 本体、样式模块和行政区划数据是本地资源）。离线时家族树、详情、录入、导入导出仍可用，地图会显示瓦片加载失败；这是选公开瓦片的代价。矢量底图数据 © OpenFreeMap / OpenMapTiles / OpenStreetMap contributors，Natural Earth 底色；卫星影像 © Esri, Maxar, Earthstar Geographics；Esri 街道/地形 © Esri, HERE, Garmin, © OpenStreetMap contributors。地图右下角保留 attribution。GitHub Actions 的构建不依赖在线底图，只编译与打包。

### 行政区划数据

- 来源：DataV GeoAtlas（`geo.datav.aliyun.com`），由 `scripts/build-geodata.mjs` 递归抓取，**GCJ-02 → WGS84**。
- `crates/server/web/data/china-admin.json`（~617 KiB）：34 省 / 370 市 / 2,875 县三级树，固定三级；直辖市、省直辖县级市、无下级市用同 code/name 的合成层保证每级可选。
- `crates/server/web/data/china-counties.geojson`（~6.8 MiB）：2,875 个县级边界，Douglas–Peucker 0.004° 简化，属性 `adcode/name/city_code/province_code`；县与树 code 100% 对齐。
- 重新生成：用 Node 24 运行 `node scripts/build-geodata.mjs`（可加 `--refresh` 忽略缓存重抓）。脚本带结构、坐标、面积、文件体积自检；原始响应缓存到系统临时目录，不进仓库。
- 已知边界：台湾没有更细的 DataV 下级数据，整岛作为县级；34 个省直辖/无下级市（济源、仙桃、东莞、中山、儋州、嘉峪关、兵团各市等）的县级用市自身边界；DataV 的 `center` 是行政中心，不一定几何中心（银川即如此）。这些是数据源现实，不是丢失。

### 坐标与旧数据

- 新数据全部 WGS84。旧版地点坐标多是 GCJ-02；升级后旧地点可能偏移约 300–800 米（县/市级看不明显，村级明显）。
- 我们不自动改写旧坐标（无法判断哪些是用户手工校准过的）。打开地点弹窗点一下地图即可校准；改完 precision 会变「具体地点」。
- 旧地点没有 `county_code` 时，地图用点在多边形内（失败再取最近县中心）判断涉及县；地图高亮和级联回填都能工作。

## 故事地图

入口：顶栏「故事地图」。默认 3D 球体（记住上次选择），可切 2D。

- **范围**：当前人物 / 家庭 / 自选（搜索勾选多人）/ 全部。切换范围会重新请求 `/api/genealogies/{id}/story.geojson?persons=...`。
- **县域**：全量县界加载后，所有县轻微压暗；涉及县高亮描边。没有中国点时隐藏该层；样式面板可关「县域」。
- **路线**：同一人物按时间连接地点；跨人物不会连线。时间轴播放时已走过/未走过路线区分；当前点高亮。
- **时间轴**：服务端排好序的 `features`（`order` 0..N-1）依次 flyTo；caption 显示「第 n/N、人物、日期、类型、地点、精度」。没有日期的时刻排最后；无坐标时刻计入总时刻数但不上图。
- **样式**：折叠面板里可调点颜色/大小/描边/透明度、线颜色/宽度/线型（实线/虚线/点线）/透明度、是否显示路线/县域、是否按人物着色；localStorage 键 `zupu:map-style`。底图/语言/投影偏好也记住（`zupu:map-basemap` / `zupu:map-language` / `zupu:map-projection`）。
- **空态/报错**：没有可定位时刻说明「补地点后出现」；故事接口失败有重试按钮；MapLibre/WebGL 不可用有可读提示。
- **样式扩展**（ArcGIS 式自定义）：所有图层都是 GeoJSON source + 数据驱动 paint；需要再加「按事件类型着色」「分级符号」等，在 map.js 加 paint 表达式或图例即可，后端不用动。

### 故事数据

`GET /api/genealogies/{id}/story.geojson?persons=all|1,2,3`。旧 `/api/persons/{id}/story`、`/story.geojson` 已删除。

- 每人合并：**出生、去世、安葬**（来自 Person 字段）+ **事件**；若某人已有 birth/death/burial 类型事件，则档案字段不再重复生成。
- 全局排序：日期升序，无日期最后；同年按 `story_order`、人物 id、key 稳定排序。`GET /api/persons/{id}/events` 同样按时间升序。
- 只输出有坐标的条目到 `features`；`properties.moments_total` 是全部时刻数。
- `properties`：`order, key, person_id, person_name, source(profile|event), kind, label, date, place_id, place, modern_place, precision, province_code, city_code, county_code, title, description, event_id`。`key` 为 `profile:{person_id}:{birth|death|burial}` 或 `event:{id}`。
- 成员必须属于该谱：跨谱 → 422，不存在 → 404。

## 地点

- **级联**：触发框显示已选省/市/区县 chips；点 chip 重选该级并清空下级；每选一级自动进入下一级；当前级可搜索；可清空。
- **详细地址**：独立输入（村/街道/门牌等），填进 `detail`。
- **历史地名/别称**：`historical_name`，留空时自动用标准链+详细地址；旧谱地名不会被强制改现代名。
- **已有地点**：可搜索已录入地点复用（含旧地名）。
- **其他地区/海外**：自由输入地名 + 详细地址（无行政区），可地图选点补经纬度。
- **地图选点**：地点表单里可打开小地图；`openPlaceDialog`（点详情里的地点）内嵌 MapLibre 小地图，点击即更新 marker、经纬度输入和 precision=site。小地图在弹窗关闭时销毁。
- **解析**：`POST /api/genealogies/{id}/places/resolve` 接收完整 PlaceProfile（字段可缺，服务端补齐展示名/今地名和自动定位），按 `historical_name` 同名复用；无坐标且无行政区时仍可旧离线库定位。`POST .../places` 创建，`PUT /api/places/{id}` 整条更新。
- 新 Place 字段：`province_code/province_name, city_code/city_name, county_code/county_name, detail`；旧字段 `historical_name, modern_name, lat, lng, precision, note` 保留。

## 注册、成员与反馈

- **游客**：`GET` 读取接口全部公开；`/api/auth/me` 返回 `user: null`；`POST /api/auth/register`、`POST /api/feedback` 是仅有的公开写入口。管理接口（成员、注册审核、反馈列表、审计）仍要求族长。
- **注册**：`POST /api/auth/register`（用户名、显示名、口令、可选联系方式、申请角色 `editor|viewer`，默认 editor；不能申请 keeper）。创建 `status=pending` 账号，不自动登录；待审核登录返回 403 `pending`，被拒返回 403 `rejected`。用户名唯一覆盖待审核/被拒账号。
- **审核**：`GET /api/auth/registrations`、`POST /api/auth/registrations/approve`、`POST .../reject`（批量 ids）。通过按各自申请角色激活；只有 pending 能流转；session 只认 active。族长 `/me` 会带 `pending_registrations`，顶栏「成员 · 待审 N」提醒。
- **联系方式**：可选，≤128 字，不强行校验格式；只随 User 返回给管理员（和本人 `/me`）。`POST /api/auth/users` 也可填。
- **反馈**：`POST /api/feedback` 游客可提（内容 1–2000 字，联系方式/page 可选）；同一客户端每小时最多 5 条，超出 429 `rate_limited`。客户端标识取 `X-Forwarded-For` 首 IP，取不到用 TCP 连接地址。**可信边界**：直接暴露公网时客户端可伪造代理头绕过限流，所以限流是防刷，不是安全边界；垃圾内容仍靠族长处理（反馈目前只有四态/回复，没有删除接口）。
- **处理**：`GET /api/feedback`（族长，创建时间倒序）；`PUT /api/feedback/{id}` 改状态/回复；`POST /api/feedback/batch` 批量改状态、可选统一回复。状态：open 待处理 / in_progress 处理中 / done 已完成 / declined 不处理。`reply` 省略=保留，空串=清空，其余=覆盖。
- **界面**：游客/成员点「反馈」提交；族长点「反馈箱」可切「提交反馈 / 处理反馈」，处理页支持筛选、全选、单条回复保存、批量状态与批量回复。

## 数据导入导出

| 格式 | 导出 | 导入 | 说明 |
|---|---|---|---|
| GEDCOM | ✅ | ✅ | 5.5.1；完整保留事件、关系性质、伴侣类型、坐标、纪年原文；导入兼容 7.0 常见结构 |
| CSV | ✅ | ✅ | 一行一人；UTF-8 BOM，列固定（见表）；适合 Excel/表格交换；不承载自定义事件、关系性质、伴侣类型、坐标/行政区 |
| TXT | ✅ | ❌ | 家谱阅读本：谱头 + 按世次/出生年排序的人物、父母配偶子女、事件；只给人看 |

- 导出：`GET /api/genealogies/{id}/export/{gedcom|csv|txt}`（附件 `zupu-{id}.{ext}`）。
- 导入：`POST /api/genealogies/{id}/import/{gedcom|csv}?dry_run=true|false`，请求体是文件原文 UTF-8（非 JSON/multipart，上限 32MB）。试运行返回报告但不落库。GEDCOM/CSV 共用 `ImportSummary`：`{dry_run, places, persons, links, partnerships, events, warnings}`。
- 旧的两个专用路由合并为 `/api/genealogies/{id}/import/{format}` 与 `/export/{format}`；`gedcom` 的地址形状不变，CSV/TXT 走同一个入口；GEDCOM 附件名从 `.ged` 改为 `.gedcom`（响应正文仍是 GEDCOM 文本）。
- **CSV 列**（顺序）：`编号,姓名,性别,世次,字辈,排行,字,号,出生年,出生月,出生日,出生纪年,出生地,去世年,去世月,去世日,去世纪年,去世地,安葬地,简介,父亲,母亲,配偶`。
  - 性别 `男/女/未记`（导入也认 `male/female/unknown/M/F`）；配偶多人用 `|`。
  - 关系写姓名或 `姓名(编号)`；导出时若同名不唯一自动写 `姓名(编号)`。导入先按本文件编号、再按唯一姓名解析；找不到/歧义 → warning 跳过该关系；结构错误（成环、两个生父、同人兼父母、配偶直系血亲）整批拒绝。
- CSV 不自动地理编码；导出地点展示名，导入建为无坐标地点，之后可在地点弹窗补坐标或跑批量定位。
- **TXT**：不用于导入；`import/txt` 返回 400 并提示仅支持导出。

接口示例：

```powershell
# 游客提交反馈
curl.exe -s -X POST "http://127.0.0.1:8080/api/feedback" -H "content-type: application/json" -d '{"content":"希望支持导出发黄的家谱 PDF"}'

# 导出 CSV / TXT（需要登录会话 cookie；网页里点「数据」即可）
curl.exe -s -o zupu.csv "http://127.0.0.1:8080/api/genealogies/1/export/csv"

# 导入 CSV：先试运行
curl.exe -s -X POST "http://127.0.0.1:8080/api/genealogies/1/import/csv?dry_run=true" `
  -H "content-type: text/plain; charset=utf-8" --data-binary "@zupu.csv"
```

## API 速览

公开读取（游客）：`/api/genealogies`、`/api/genealogies/{id}`、`/graph`、`/branches`、`/persons`、`/places`、`/persons/{id}`、`/persons/{id}/events`、`/persons/{id}/parents|children|spouses`、`/persons/{id}/ancestors|descendants`、`/api/genealogies/{id}/story.geojson`、导出接口、`/api/auth/me`。

身份与成员（族长 / 本人）：

| 方法 | 路径 | 说明 |
|---|---|---|
| POST | `/api/auth/setup` | 首次创建族长（仅库空时） |
| POST | `/api/auth/login` / `logout` | 登录/退出；pending/rejected 返回 403 |
| POST | `/api/auth/register` | 公开；提交注册申请 |
| GET | `/api/auth/me` | 当前用户、初始化状态、待审核数（仅族长） |
| GET | `/api/auth/registrations` | 待审核注册列表 |
| POST | `/api/auth/registrations/approve` / `reject` | `{ids:[...]}` 批量审核 |
| GET/POST | `/api/auth/users` | 现有（active）成员 / 创建成员；`contact` 可选 |
| POST | `/api/auth/password` | 改口令并踢掉其它会话 |
| GET | `/api/auth/audit` | 最近写操作审计 |
| POST | `/api/auth/users/{id}/branch` | 账号绑定房 |

地点 / 故事：

| 方法 | 路径 | 说明 |
|---|---|---|
| GET/POST | `/api/genealogies/{id}/places` | 列表 / 新建 |
| POST | `/api/genealogies/{id}/places/resolve` | 完整 PlaceProfile 同名复用或新建 |
| PUT | `/api/places/{id}` | 整条更新 |
| POST | `/api/genealogies/{id}/geocode` | 给缺坐标地点批量离线定位（`?dry_run=true`） |
| GET | `/api/genealogies/{id}/story.geojson?persons=all\|1,2,3` | 多人故事地图，已排序 |

反馈：

| 方法 | 路径 | 说明 |
|---|---|---|
| POST | `/api/feedback` | 公开；提交反馈（限流） |
| GET | `/api/feedback` | 族长列表 |
| PUT | `/api/feedback/{id}` | 族长修改状态/回复 |
| POST | `/api/feedback/batch` | 族长批量处理 |

其余写接口（人物/亲子/伴侣/事件/房/谱）沿用原路径，按 `docs/redesign.md`；写操作需 editor/keeper，跨站 `Origin` 被拒，成功写操作记审计。完整契约见 [docs/redesign-v2.md](docs/redesign-v2.md) 与既有 [docs/redesign.md](docs/redesign.md)。

## 数据模型与迁移

- 迁移 `0007_place_admin.sql`：places 增加 `province_code/name, city_code/name, county_code/name, detail` 与县码索引；旧数据列留空。
- 迁移 `0008_auth_feedback.sql`：users 增加 `status`（默认 active）与 `contact`，新增 feedback 表（含 `client_key` 限流列，不对外返回）。
- 旧 0006 的伴侣回填等保持不变；迁移按 `PRAGMA user_version` 顺序只执行一次。**升级前请备份 `zupu.db`**。
- 旧数据：历史地名、旧坐标保留；地点弹窗可重新选标准行政区并点地图校准；旧故事接口、手绘 `china.json` 底图已移除。
- 隐私：反馈限流只存 IP 字符串用于计数，不返回给前端；审计只记 method/path/status，不记请求体；联系方式只返回给管理员/本人。

## 目录结构

```text
crates/
  domain/       领域模型与不变量（人物、关系、事件、故事、反馈、账号）
  application/  用例与端口：故事/地点/注册/反馈/导入导出、GEDCOM、CSV/TXT 纯函数
  server/       Axum 路由、SQLite 存储、迁移、内嵌前端（web/）
    web/js/     main/api/store/tree/detail/editor/place/map/map-config/auth/users/feedback/data
    web/css/    app/tree/detail/forms/place/auth/map
    web/vendor/ maplibre-gl.js/.css（5.24.2）
    web/data/   china-admin.json、china-counties.geojson
scripts/build-geodata.mjs
docs/          设计、截图
```

依赖只能从外向内：domain ← application ← server；前端零构建，`cargo build` 即完整产物（所有静态文件 `include_str!` 进二进制，包括 MapLibre vendor 与县界数据）。

## 测试

```powershell
cargo fmt --all -- --check
cargo test --workspace
# 所有前端 JS：
Get-ChildItem crates/server/web/js/*.js | ForEach-Object { node --check $_.FullName }
```

- 端到端 API 测试（`crates/server/tests/api.rs`）覆盖：公开读/游客写限制、注册与批量审核、反馈限流与回复/批量、结构化地点、多人故事与生卒葬合并、GEDCOM 往返、CSV 导出导入/同名消歧/TXT、原有关系/审核/权限/分房等 50+ 用例。
- 当前共 158 项：application 76、domain 22、server 单测 3、API 57；其中含并发首次初始化只能建一个族长、并发反馈不能绕过每小时上限、CSV 公式注入防护/括号姓名往返等回归用例。
- 纯函数单测覆盖：领域排序、GeoJSON、CSV/TXT、GEDCOM、离线地名定位、迁移回填。
- 本项目开发时还用真实无头 Edge 做过交互回归（游客只读、级联地点与地图选点、地图/球体/范围/样式、**中文↔English 标注切换、矢量/卫星/Esri 底图互切、县域层不遮中文地名**、注册审核、反馈、导入导出）；截图见下。
- GitHub Actions 的 `prepare` job 在每次构建前跑同样的 `cargo fmt --check`、`node --check` 和 `cargo test --workspace --locked`；任一失败不会发布。

## 已知限制 / 取舍

- **底图需要联网**：OpenFreeMap 是免费公共服务，不保证 SLA；Esri 瓦片同样不保证。若部署在受限网络或需要稳定 SLA，可在 `map-config.js` 换成自建瓦片/天地图（需 Key），或自部署 OpenFreeMap。
- **中文标注覆盖取决于 OSM**：城市、国家、主要地名已有 `name:zh`；少数国外小地名/POI 没有中文标签，会退回英文或当地文字。地图不提供机器翻译，也不保证每个地名都是中文。
- **地图高缩放**：矢量瓦片最大 z14，之后靠超缩放放大到街区级；Esri 街道/地形/卫星最高 19 级，卫星影像在部分区域可能没有 19 级细节。
- **DataV 行政区划的粒度**：台湾 / 省直辖县级市 / 东莞中山等没有更细县界，使用合成层；`center` 是行政中心。
- **旧坐标**是 GCJ-02，可能偏移；不自动改，地点弹窗可校准。
- **CSV 有损**：不承载自定义事件、关系性质、伴侣类型、坐标/行政区、约年标记；需要完整往返请用 GEDCOM。TXT 不能导入。
- **反馈限流**基于 IP；代理头可被伪造（仅防刷）；注册目前没有验证码/邮箱验证，靠管理员审核。登录与注册没有独立的频率限制（Argon2 本身较慢，但仍建议放在可信网络/反代限流之后）。
- **可执行文件发布**：正式版需要推 `v*` tag；main 自动构建是滚动 `latest` 预发布（不抢正式版 Latest 标记）。macOS 未签名、Linux 要求 glibc ≥ 2.39（见上）；没有 32 位 macOS 包。
- **账号管理仍偏简**：目前没有找回口令、删除账号、改他人角色/禁用账号的 UI；忘记口令需要另建账号。
- **旧数据不自动转标准行政区**：旧地点需在弹窗里重选或只靠坐标识别。

## 截图

![故事地图：全部成员 + 3D 球体 + 跨太平洋取景（中文标注）](docs/story-map.png)

![自选 3 人同图：中文标注、路线按人物着色、涉及 5 县高亮](docs/map-people.png)

![语言切换：同一视角中文标注](docs/map-zh.png)

![语言切换：English 标注（同视角）](docs/map-en.png)

![当前人物与县域高亮（3D 球体）](docs/map-current.png)

![地点级联选择](docs/place-cascade.png)

![地点弹窗内嵌中文矢量地图选点：点击后自动更新经纬度和精度](docs/place-pin.png)

![反馈建议箱（族长处理）](docs/feedback.png)

![申请加入](docs/register.png)

![家族树](docs/tree.png)

![人物编辑：三处地点都改用省市区级联 + 详细地址](docs/editor.png)

![成员与审核](docs/users.png)

![导入导出](docs/data.png)

![登录](docs/login.png)

![手机视图](docs/mobile.png)
