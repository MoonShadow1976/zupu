# 从「传统谱牒」到「现代家族树」的改版方案

这次改版针对三件具体的事：

1. **父母与配偶是一等关系，不再是谁的附属。** 母亲、配偶各自是独立的人物节点；
   夫妻以平等的伴侣关系相连，子女从双亲的共同位置连出。
2. **录入与修改顺手。** 详情页直接「添加/更换父亲」「添加/更换母亲」「添加配偶」「添加子女」，
   既可选已有成员，也可现场新建；出生地直接输入地名，自动落库并在离线地名库允许时补坐标。
3. **现代字段优先，传统字段默认收起。** 姓名、性别、生卒、地点、简介是主表单；
   字、号、字辈、排行、世次收进「传统谱牒字段（可选）」，顶栏可用「传统字段」开关统一显示。

破坏性改动是允许的：旧的世系图把配偶写成「配 王氏」挂在丈夫节点下方，
旧的录入表单把「字」放在首屏，旧的父母关系只能新建时指定，这些都在本次一并替换。

## 数据模型

### 已有的部分

- `persons`：人物本身，依旧独立成行，`sex` 不参与任何从属关系。
- `parent_child`：父/母分别成边，保留亲生/过继/继/抚养四种性质；
  一个孩子同时有父边和母边，二者地位相同。
- `places`、`events`、`branches`、审核与权限保持不变。

### 新增：`partnerships`（配偶 / 伴侣关系）

配偶关系从「挂在丈夫节点上的文字」升级为独立实体，与人物、亲子关系平级：

```sql
CREATE TABLE partnerships (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    genealogy_id INTEGER NOT NULL REFERENCES genealogies(id) ON DELETE CASCADE,
    person_a_id  INTEGER NOT NULL REFERENCES persons(id) ON DELETE CASCADE,
    person_b_id  INTEGER NOT NULL REFERENCES persons(id) ON DELETE CASCADE,
    kind         INTEGER NOT NULL DEFAULT 0,   -- 0 婚姻 1 伴侣 2 离异 3 分居 4 未记
    start_date   TEXT,                         -- 结婚/同居开始时间（PartialDate JSON）
    end_date     TEXT,                         -- 离婚/分居时间
    place_id     INTEGER REFERENCES places(id) ON DELETE SET NULL,
    note         TEXT,
    created_at   INTEGER NOT NULL,
    CHECK (person_a_id < person_b_id),
    UNIQUE (person_a_id, person_b_id)
);
```

`person_a_id` 恒小于 `person_b_id`，两端没有「夫/妻」角色之分。
同一对成员只保留一条伴侣关系；支持一个人有多位配偶（每条关系一行）。

已上线库升级时，会从既有 `parent_child` 回填：同一个孩子的生父与生母自动成为一条
`kind = 婚姻` 的伴侣关系，因此老数据打开后马上能看到完整夫妻与双亲。

GEDCOM 的 `FAM` 与之一一对应：`HUSB`/`WIFE` 建立伴侣关系与亲子边，
`MARR` 写入 `start_date`/`place`，`DIV` 写入 `end_date` 并把类型改为离异。
同一个孩子有多位家长（生父母 + 嗣父母等）时，按关系性质分别挂到不同的 `FAM`
并用 `FAMC` + `PEDI` 标明 adopted/step/foster，不会覆盖或丢失非亲生边。
`_REL` 为「伴侣/分居/未记」等非标准状态提供往返保留，`_END` 保留非离异关系的结束日期。

## API

除特别说明外，写接口都需要「编辑」及以上角色，并继续遵守分房权限与审核规则：

- 族长录入/修改直接已核可；编辑改动会把相关人物退回待审。
- 父母/子女关系改动会把孩子退回待审；配偶关系改动会把双方都退回待审；
  编辑在已核可人物下增/改/删事件，会把宿主人物连同事件一起退回待审。

### 整谱骨架

`GET /api/genealogies/{id}/graph` 在原有字段上新增 `partnerships`：

```json
{
  "genealogy": { "...": "..." },
  "persons": [],
  "links": [],
  "partnerships": [
    {
      "id": 1,
      "genealogy_id": 1,
      "person_a": 2,
      "person_b": 3,
      "kind": "married",
      "start_date": { "year": 1935 },
      "place": 4
    }
  ]
}
```

### 父母

#### 添加父亲 / 母亲

`POST /api/persons/{child_id}/parents`

```json
{
  "parent_id": 7,
  "role": "father",
  "kind": "biological"
}
```

也可以现场新建父母（`parent_id` 与 `new_parent` 二选一）：

```json
{
  "new_parent": { "name": "刘宗仁", "sex": "male", "birth": { "year": 1925 } },
  "role": "mother",
  "kind": "biological"
}
```

`role` 为 `father` / `mother`；`kind` 可省略，默认 `biological`。
返回 `201`：

```json
{
  "parent": { "...Person": "..." },
  "link": { "parent": 7, "child": 2, "role": "father", "kind": "biological" },
  "created_person": null
}
```

新建成员时 `created_person` 为新成员；已有成员时为 `null`。

#### 更换父亲 / 母亲

`PUT /api/persons/{child_id}/parents/{role}`

请求体与上面相同（`role` 在路径里）。它会原子地替换该角色下的全部父母边，
所以「把父亲从 A 改成 B」不需要先解除再重连，也不会留下半截关系。

```json
{
  "parent_id": 8,
  "kind": "biological"
}
```

返回 `200`，结构同「添加」。

#### 解除

`DELETE /api/persons/{child_id}/parents/{parent_id}?role=father`，保持 `204`。

### 子女

`POST /api/persons/{parent_id}/children`

```json
{
  "child_id": 12,
  "co_parent_id": 3,
  "role": "father",
  "kind": "biological"
}
```

- `child_id` 与 `new_child` 二选一；`new_child` 传完整的 `PersonProfile`。
- `co_parent_id` 可选：同时把另一位家长也连上，常用场景是夫妻共同添加子女。
  为空时只连当前人物这一条父母边。
- `role` 是当前人物在这段亲子关系中的角色；省略时按性别推断（男=父、女=母、
  未记时若另一位家长为男则当前为母，否则为父）。
- 另一位家长的角色自动取相反角色。
- 返回 `201`：

```json
{
  "child": { "...Person": "..." },
  "links": [
    { "parent": 2, "child": 12, "role": "father", "kind": "biological" },
    { "parent": 3, "child": 12, "role": "mother", "kind": "biological" }
  ],
  "created_person": null
}
```

### 配偶

#### 查询

`GET /api/persons/{id}/spouses` → `Partnership[]`

#### 添加

`POST /api/persons/{id}/spouses`

```json
{
  "spouse_id": 9,
  "kind": "married",
  "start_date": { "year": 1935, "month": 3 },
  "place": 4,
  "note": null
}
```

- `spouse_id` 与 `new_spouse` 二选一；`new_spouse` 传 `PersonProfile`。
- `kind` 可省略，默认 `married`。取值：
  `married` 婚姻、`partnered` 伴侣、`divorced` 离异、`separated` 分居、`unknown` 未记。
- `start_date` / `end_date` / `place` / `note` 都可省略。
- 返回 `201`：

```json
{
  "spouse": { "...Person": "..." },
  "partnership": { "...Partnership": "..." },
  "created_person": null
}
```

#### 修改

`PUT /api/partnerships/{id}`，整条替换关系资料：

```json
{
  "kind": "divorced",
  "start_date": { "year": 1935 },
  "end_date": { "year": 1948 },
  "place": 4,
  "note": "民国三十七年离异"
}
```

返回更新后的 `Partnership`。

#### 解除

`DELETE /api/partnerships/{id}` → `204`。只删伴侣关系，不删人物与子女。

### 地点

#### 自动定位

`POST /api/genealogies/{id}/places` 在没给经纬度时，会尝试用内置离线地名库定位
（地级市 → 县区 → 省级），命中后自动写入坐标与精度。导入 GEDCOM 时不自动定位，
保留「导入地名只有名字」的既有行为，仍可用 `POST /api/genealogies/{id}/geocode` 批量补。

#### 输入即建地点

`POST /api/genealogies/{id}/places/resolve`

```json
{ "name": "江西吉安府庐陵县" }
```

若本谱已有同名地点直接返回（`200`），否则创建并按上面的规则自动定位。
录入表单的出生地、去世地、安葬地、事件地点与婚姻地点都走这个接口，
用户只需要输入地名，不再需要先到某个管理页面建地点。

### 其它接口

- 已有的 `POST /api/persons/{child}/parents` 行为保持不变（但返回值升级为上面的结构）。
- 审核、分房、GEDCOM、故事地图接口的路径不变。
- GEDCOM 导入摘要新增 `partnerships` 计数；`events` 计数只统计独立事件。

## 前端

### 家族树

- 每个人都是完整节点，母亲、配偶不再以「配 王氏」的形式附在别人卡片上。
- 夫妻并排，以横向连线相连；子女从双亲的中点（或单亲的底边）连出。
- 支持一位成员多段伴侣关系；同一对夫妻的子女共挂在同一组双亲下。
- 按代际分层；同代内按父母位置、出生年排序，尽量减少连线交叉。
- 房筛选会同时带上本房成员的配偶，避免夫妻被拆开。
- 节点展示姓名、生卒年，不再默认展示「第 X 世」；打开顶栏「传统字段」后才显示。
- 保留拖拽平移、滚轮缩放、复位、键盘选中、待审虚线与房色。

### 人物详情

头部：姓名、生卒年/性别摘要、编辑与「记一件事」入口、删除（仅族长）。

下面依次是：

1. **家庭关系**
   - 父母：父亲、母亲各占一行；缺哪一位就显示「＋ 添加父亲/母亲」；
     已有则可「更换」「解除」。
   - 配偶：每段关系一张卡，显示配偶姓名、关系类型、结婚/离异时间与地点；
     可「编辑」「解除」，或「＋ 添加配偶」。
   - 子女：列出现有子女，可点进其详情；提供「＋ 添加子女」与解除关系入口。
2. **生卒与地点**：出生、去世、安葬；地点可点开修正坐标。
3. **简介 / 事略**。
4. **事件**：时间线列表，支持新增、编辑、删除；未审核事件带标记。
5. 传统字段（世次、字辈、排行、字、号）只在顶栏「传统字段」打开时出现。

### 添加/更换亲属对话框

- 一个对话框内切换「选择已有成员」与「新建成员」。
- 已有成员支持按姓名搜索与筛选，列表展示姓名、性别、生卒年。
- 新建成员只需要姓名、性别、可选出生年即可先建立关系，详细资料之后可补。
- 父母对话框含关系性质（亲生/过继/继/抚养，默认亲生）；
  配偶对话框含关系类型、开始/结束日期、地点、备注；
  子女对话框含「另一位家长」选择（来自当前人物的配偶）与当前人物角色。

### 人物编辑表单

- 首屏只放现代常用字段：姓名、性别、出生日期、去世日期、出生地、去世地、安葬地、简介。
- 字、号、字辈、排行、世次统一收进折叠的「传统谱牒字段（可选）」。
- 所有地点字段都是可输入的下拉框：可直接输入新地名，也可从已有地点中选；
  保存时自动解析成地点记录。
- 日期保留年/月/日与「约」，可选填农历/年号原文；只填年份即可保存。
- 新建人物时可顺便选择已有的父亲、母亲与配偶，但不强制；现场新建父母/配偶/子女
  在保存后进入详情页完成。

### 传统字段开关

- 顶栏增加「传统字段」开关，默认关闭，状态保存在 `localStorage`。
- 关闭时：
  - 详情不显示世次、字辈、排行、字、号；
  - 搜索只匹配姓名；
  - 列表与树节点不显示世次；
  - 编辑表单里的传统字段折叠收起，但原有数据仍会原样保留。
- 打开后恢复显示与搜索。

### 视觉

从「宣纸 + 宋体 + 印章红」的仿古界面，改为更中性的现代档案工具：
暖白背景、白色卡片、深绿主色、清晰的无衬线中文字体、圆角与轻阴影。
保留少量家谱气质（房色、墨色文字、待审标记），但不让装饰压过信息。
