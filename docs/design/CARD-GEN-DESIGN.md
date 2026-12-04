# 自动车卡系统（Card Gen）设计

> 来源：2026-11-10 owner 与 agent 的设计讨论。本文是实施 spec，子 agent 按阶段实现。
> 代码结构可推导，本文的**意图、边界、等级清单、阶段取舍**不可推导。

## 1. 目标与硬边界

自动车卡系统 = 用 LLM 生成**新角色卡**，用户审批后落盘。

硬边界（不可违反）：

- **只创建，不编辑**：车卡系统只产出新卡，从不修改已有卡。已有卡的编辑走原来的角色管理器 / `editCardField`。
- **只写卡，不碰状态**：车卡系统只写卡片（authoring asset）和立绘资产。`character_states` / 记忆 / cold-start 生命周期计数器一律不动。卡是 authoring-time asset（见 `crates/dio_core/src/character_card.rs` 模块文档），状态是 runtime，两者分离。
- **不在回合循环里**：车卡 LLM 不是叙事必须，绝不阻塞对话。失败则故事继续，用户可重试。
- **用户独占审批**：只有用户能 查看 / 同意 / 拒绝。没有「编辑后同意」，没有模型审批。
- **不落盘不占空间**：提案只存在 `.pending/`，拒绝即删。

## 2. 两个入口，同一个车卡 LLM

| 入口 | 输入 | 场景/名册上下文 |
|---|---|---|
| 手动（角色管理器「生成角色」按钮） | 一句设想 + 重要等级（+ 可选名字/物种） | 有会话就带上 |
| LLM 调用（chat/director 的工具 `request_card_generation`） | `intent` + `importance` | 必带 |

两个入口调用**同一个**车卡 LLM role（`Role::card()`），但**路径不同**：

```
角色     → 提请求 → 软件用户编辑草稿并点「生成」→ 已生成 → 预览/编辑 → 保存或丢弃
软件用户 →          直接「生成」              → 已生成 → 预览/编辑 → 保存或丢弃
```

角色那条多一道「批准」，因为花钱的决定不该由角色做。批准落成「点生成」这个动作，
没有单独的批准按钮（见 §4）。

## 3. 提案与暂存布局

```
<cards>/.pending/{proposal_id}/
  card.json       # 卡体 JSON；**省略** character_id 字段（不是空串，见下）
  raw.png         # ComfyUI 原图（可选；未配置 ComfyUI 时不存在）
  meta.json       # 提案元数据（含裁剪框，见 §8）
```

> **为什么省略而不是空串**：`CharacterId` 的反序列化拒绝空串（那是挡畸形 id
> 进真卡的闸），空占位符存不回来。所以 `CardProposal.card` 是
> `serde_json::Value`，卡体不带 `character_id`（`CharacterCard` 的
> `#[serde(default)]` 收缺省）；审批时 `CardProposal::to_card(id)` 铸 id、盖进
> 去、才解析成 typed `CharacterCard`。`extensions.*_ref` 不在 to_card 里改，
> 归审批搬立绘那一步一起改。

`meta.json`：

```jsonc
{
  "proposal_id": "…",
  "session_id": "…",          // 可选；手动入口且无会话时缺省
  "caller": "user" | "chat" | "director",
  "importance": "one_shot" | "minor" | "major" | "protagonist",
  "intent": "一句设想",
  "created_at": 0,            // Unix 毫秒
  "source_turn_ids": ["…"]
}
```

- **列表**：扫 `.pending/`，不进正式 `list_characters`。
- **版本水位**：`.pending/` 阶段不碰版本链；只有**保存落盘**时才 `seed_baseline` 记 v0。

## 4. 两阶段：草稿 → 已生成

**一条提案是一张已填好、未提交的表单**，不是已经生成好的卡。状态只有两态：

| 阶段 | `.pending/` 里有 | 界面 | 出口 |
|---|---|---|---|
| 草稿（待批准） | `meta.json`（意图 / 重要性 / 提示） | 「生成角色」对话框，四行由意图预填（见 §13 的 C 站） | 审阅 / 拒绝 |
| 已生成（待确认） | 上面 + `card.json` / `raw.png` | 提案面板展开态，同一套字段行（见 §13 的 F 站） | 保存 / 丢弃 |

- **没有「同意」按钮。** 进入编辑等于不拒绝；编辑界面里的「生成」才是同意，也是整条链上**唯一花钱且不可逆**的动作。
- **逃生口**：点「生成」之前随时退出，都回到草稿，状态与进去之前一样；点「生成」之后退出，卡停在已生成态，不回草稿 —— 回去会让用户再点一次生成、再花一次钱。
- **保存才发号**：`.pending/` 里没有 `character_id`（见 §3），`mint_id` 只在保存那一步。
- **两条路径在「已生成」合流**：角色路径多一道「编辑草稿并生成」，软件用户路径直接生成；从预览 / 编辑往后，界面与出口完全相同。
- **一套组件、两个状态，不是两套页面**：字段表、校验、立绘、裁剪共用；差异只有三处 —— 数据来源、页脚动作（生成 / 保存·丢弃）、来源提示（谁提的、从哪个世界提的）。
- **保存的去向是一个选项，不是两个按钮**：只进角色库，或同时加入当前世界（后者会重启对话，见下）。

## 4.1 保存与拒绝

- **保存**：前端把派生的 portrait/avatar data URL + 裁剪框交来 → `mint_id(dir, IdNamespace::Cast)` → 写 `<cards>/{id}.json`（`character_id` 与 `extensions.*_ref` 改成真名）→ 三件资产落 `<cards>/{id}_raw.png` / `_portrait.png` / `_avatar.png` → `seed_baseline` 记 v0 → 删 `.pending/`。
- **丢弃**：删 `.pending/`。界面上要写清不可恢复：钱已经花过，这张卡不会再见。
- **同时加入世界**（可选）：保存 + `add_character_to_session`。该命令会**重启当前对话**（`ChatSession::start`），是重动作。


## 5. 车卡 LLM 调用

系统把「重要等级 + 字段清单（必填/选填）+ 一句设想」交给车卡 LLM，并给它：

- 两个只读工具：`scene_snapshot`、`character_roster`（见 §6）
- 一个输出工具：`write_new_character_card`

车卡 LLM 先读场景/名册，再发 `write_new_character_card`。输出 schema 对齐 `CARD_FIELD_PATHS`（`crates/dio_core/src/card_field.rs`）+ `portrait_prompt`。输出过一遍 `set_card_field_value` 校验（必填项必须非空；可选项为空则跳过），再落 `.pending/`。

结构化输出复用已有的 tool-calling（`ToolDefinition` + `parameters_schema`，`crates/dio_app/src/chat_tools.rs`），**不要**新造 JSON-schema 解码。

## 6. 重要等级 + 字段清单

等级是固定枚举（`request_card_generation` / 手动入口的参数）：

| 等级 | 含义 |
|---|---|
| `one_shot` | 出场一次，可能不再出现 |
| `minor` | 次要，偶尔出现 |
| `major` | 重要，反复出现 |
| `protagonist` | 主角，核心 |

字段清单（代码里一张表，告诉车卡 LLM 必填/选填）：

| 字段 | one_shot | minor | major | protagonist |
|---|---|---|---|---|
| `core.name` / `core.species` / `core.core_identity` | 必填 | 必填 | 必填 | 必填 |
| `core.gender` | 选填 | 选填 | 必填 | 必填 |
| `core.core_personality` | 1–2 条 | 3–5 条 | 必填 | 必填 |
| `core.role_anchors` | — | 1–2 条 | 必填 | 必填 |
| `core.core_principles` | — | — | 必填 | 必填 |
| `core.long_term_goals` | — | — | 选填 | 必填 |
| `cold_start.*` | — | — | 选填 | 必填 |
| `adaptive.*` | — | — | — | 选填 |
| `portrait_prompt` | — | — | 选填 | 必填 |

给车卡 LLM 的引导必须明确写：**角色之间重要程度差别极大，`one_shot` 只填必填项，不要硬凑性格/目标/开场设定**——出场一次的角色填一堆 principles 是浪费 token 且没有意义。

## 7. ComfyUI 接入（真接入，不是 stub）

`PortraitProvider` trait + `ComfyUiProvider` 真实 HTTP 客户端：

- `POST {endpoint}/prompt` 交工作流 → 拿 `prompt_id`
- 轮询 `GET /history/{prompt_id}` 直到完成
- `GET /view?filename=…&subfolder=…&type=…` 取图字节
- 工作流模板可配置：内置最小 txt2img + 用户自定义 JSON；占位符注入 `prompt` / `negative_prompt` / `seed` / 宽高 / init image（SillyTavern 就是这个形状）
- 本地没 ComfyUI：用 mock HTTP 测协议，端到端等真有 ComfyUI 再跑

`portrait_prompt` 是提案字段（不是卡字段），图生成是独立步骤，失败不影响卡文本。

## 8. 裁剪

- 默认 **portrait = 全画幅**，**avatar = 居中 1:1**（现有裁剪器已支持任意尺寸；默认框见 `frontend/src/character/portrait.ts` 的 `DEFAULT_AVATAR_CROP`）。
- 提案带 raw + 裁剪框（`meta.json`）；查看时前端套用裁剪框（`CropEditor` 预置，可改）。
- 同意时前端把派生的 portrait/avatar data URL + 裁剪框交给后端，后端三件一起写，`extensions.portrait_crop` / `avatar_crop` 记框。
- **后端不做裁剪**：裁剪数学在前端 canvas（`portrait.ts` / `CropEditor.tsx`），沿用即可，别在 Rust 侧重写一份。

## 9. 阶段计划

- **阶段 0（契约，无 LLM）**：`Importance` 枚举 + 字段清单；`CardProposal` 类型；`CardGenTool` trait（scene/roster 只读实现）；`PortraitProvider` trait + `ComfyUiProvider` 客户端；`Role::card()` + 配置。
- **阶段 1（文本车 + 暂存 + 审批）**：生成 handler（tool call + 校验）；`.pending/` 读写；Tauri 命令（`request_card_generation` / `list_card_proposals` / `approve_card_proposal` / `reject_card_proposal` / `approve_and_join`）；前端提案面板 + 手动入口 + draft 表单复用。
- **阶段 2（出图 + 裁剪 + 三件落盘）**：把 `PortraitProvider` 接进生成链路；裁剪派生；落盘三件。
- **阶段 3（可选，MCP transport）**：把 `CardGenTool` 暴露成 MCP server。

阶段 1 与阶段 2 可并行（接口清晰）；阶段 0 是所有阶段的地基，必须先完成。

## 10. 验收标准

每阶段验收：

- 编译通过（`cargo build -p <crate>`），窄过滤测试通过。
- 阶段 0：tier 清单单测；ComfyUI provider mock HTTP 测试（submit/poll/fetch）；scene/roster 只读实现单测。
- 阶段 1：mock LLM → 提案落 `.pending/` → 同意落盘 + v0 / 拒绝删除；前端手动入口 + 提案面板走通。
- 阶段 2：mock ComfyUI → raw → 前端裁剪 → 三件落盘；同意后有 `<cards>/{id}.json` + 三件资产 + v0。
- 不碰 `character_states` / 记忆 / cold-start 计数器（有测试或代码审查证明）。

## 11. 明确不做

- 不编辑已有卡（只创建）。
- 不写状态 / 记忆 / cold-start 计数器。
- 不把车卡 LLM 放进回合循环。
- 不做 MCP server（只预留 `CardGenTool` trait）。
- 不做旁白点名（设计边界，单独一轮）。
- 不抄 SillyTavern 卡 V2 结构（我们已有自己的 `v2` schema）。

## 12. 整条链（2026-12-05 owner 两次画图后的定稿）

```
A 用户调用 ────────────────────────> D
B Chat 模型调用 ┐
Z 导演调用      ┴──> C ──用户批准后暂停对话──> D ─> E ─> F ─> G ─> H
                                                                    │ 是（来源=导演）
                                                                    ├──> I 默认把角色一起导入当前对话
                                                                    └ 否 ─> J 完成创建，导入当前对话是后续手动动作
```

### 12.1 暂停挂在**批准**那条边上，不在提案上

第一版我把暂停放在了「导演说这一场缺人」那一刻，这是错的。按图：**提请求时对话照常
走**，提案只是旁边登记一件事；只有用户按下批准，对话才停 —— 停的是「生成 + 落盘 +
导入」这一段，等它落定再恢复。两个结果，都是好的：

- 导演的一个念头不会让整场戏停摆。角色提请求同理（§1 的「不阻塞对话」仍然成立）。
- 车卡模型仍然不在回合循环里：它跑在批准之后，那时代替用户盯着的是「暂停」本身。

所以 §1 与本节不冲突：暂停等的是**这一次生成**，不是等人的心情。

### 12.2 这条定稿推翻了什么

- **`DirectorLlm` 不需要新返回值**。第一版打算让它返回 `Speak(id)` / `NeedCast{...}`，
  现在不用了：导演照常从在场的人里点一位，`request_card_generation` 只是它顺手登记的
  一件事，不是终点。少一个跨 trait 的改动。
- **§12 原来的「本回合不产生发言」作废**。没有「暂停的那一回合」这回事 —— 提案来的时候
  回合早走完了，暂停是从批准那一刻开始的一段空窗。
- **保存时的「同时加入当前世界」勾选框是错的**。按 H：导不导入由**提案来源**决定
  （`CardProposal::caller` 已经有这个值，判据现成）。来源是导演 → 默认导入，且这是链路
  的一部分，不给取消（取消等于「新角色没人说话」）；其他来源 → 只创建卡，导入是之后
  用户自己做的动作（J）。

### 12.3 落地形状

| # | 位置 | 要做的事 |
|---|---|---|
| 1 | 批准入口 | 用户按下批准 → **暂停对话**（不接受新的输入，也不产生新的发言）→ 生成 → 落盘。 |
| 2 | 落盘之后 | `caller == director` → 导入当前世界（这一步会重启引擎，见 12.4）；其余来源停在这里，等用户手动导入。 |
| 3 | 恢复 | 引擎重启后新角色已在名册里，让它的发言成为恢复后的第一条 —— 用 `/cast <新角色 id>`（复用 `/continue` 的「不新增用户行」路径，外加 `forced_speaker` 排选人链第一顺位）。 |

### 12.4 导入 = 重启引擎，这条要写明白

`add_character_to_session` 会 `ChatSession::start` + `install_chat`，把槽里原来那一局
停掉再开一局同一份库。所以「导入当前对话」在实现上就是一次重启：

- 回合**不会丢**（都是库里的行，新的一局读同一份库）。
- 但引擎里那些进程内的东西（正在跑的后台任务、缓存）会随着旧的一局结束 —— 这正是
  「暂停」在实现里的样子：批准的这段时间，旧的引擎已经不接输入了。
- 所以恢复不是「继续跑」，是「新的一局 + 一条 `/cast`」。

### 12.5 现在到哪一步了

- **已落（2026-12-05）**：导演提请求不再入队生成，走和角色同一道门 `card_gen_tool::stage`
  ——只登记草稿。这是第三处「批准前就花钱」的入口，现在三处都停在草稿。
- **已落（2026-12-05）**：C 站复用「生成角色」对话框，F 站复用字段行（§13）。
- **未落**：12.3 的三件事（批准时暂停、按来源决定导入、恢复后第一条由新角色说）。
- **未落**：提案带位置（导演说的就是「谁在哪」，空位置等于「不知道他站在哪」）。

### 12.6 拒绝

拒绝 = 什么都不发生：不暂停、不生成、不导入，对话已经在走，不用回到任何状态。
## 13. 两次经过表单：各用哪一个（2026-12-05 按 owner 的图对齐）

owner 的图把这条链画成两次经过界面，比本文原来的写法清楚：

```
A 用户调用 ────────────────────────> D
B 导演/Chat 模型调用 -> C --用户批准--> D -> E -> F -> G

C 生成提案：预填了用户手动填写的字段，所以用户审核复用同一个界面
D AI 自动车卡（唯一花钱）
E 生成角色草稿（已生成、未落盘）
F 读取草稿进内存，复用新建角色的界面
G 落盘，分配角色 ID
```

对应到代码，**两个不同的界面各管一站**，谁也不重复画第二遍：

| 站 | 界面 | 字段 | 动作 |
|---|---|---|---|
| C | 「生成角色」对话框（`CharacterManager`，`genForm.proposalId` 非空时标题是「审阅角色卡提案」） | 意图 / 重要等级 / 名字提示 / 物种提示 | 「生成」= `fillCardDraft`，改动一并存回草稿 |
| F | 提案面板的展开态（`CardProposalPanel`，`CARD_FIELDS` + `CardFieldRow`） | 整张卡（`CARD_FIELD_PATHS`） | 「保存」= `approveCardProposal`，改动走 `edits` |

面板的草稿行只有「审阅」「生成」「拒绝」；点「审阅」把提案交给宿主的对话框，四行由
**那一个**实现填写。之前面板自己也画了一份草稿四行，两份实现必然分叉（占位的说法、
等级的选项、必填的判定），分叉的结果就是「面板里能改，生成时不算数」。

### 13.1 一个曾经写错的判断（留档）

本文曾称「`approve_proposal` 把盘上的 `card.json` 原样搬走，所以内存里的编辑会丢」。
**这是错的**：`approve_proposal` 一直收 `edits: &[(字段路径, 新值)]`，逐条走
`set_card_field_value`（与角色管理页同一个校验器）；Tauri 命令与前端 API 也都转交。
缺的从来不是通道，而是**界面**——草稿的四行有两份实现，成品那一份也没接到同一套字段行。

### 13.2 为什么保存不走 `createCharacter`

`createCharacter` 只接收 8 个 core 字段，而车卡产出的是整张卡（`CARD_FIELD_PATHS` 全量
+ 立绘提示）。用它会**静默丢掉** core 之外的所有字段。共用的是**字段行、校验器与写入
路径**，不是那个只认 8 个字段的命令。

### 13.3 两种卡：角色卡与用户卡

「生成对象」有两个去向（`IdNamespace::Cast` / `IdNamespace::User`），同一个表单。差别只有
下面四条，且都已落在代码里：

| | 角色卡 | 用户卡 |
|---|---|---|
| 号段 | `char_…` | `user_…`（同一个计数器，两套命名空间，互斥） |
| 进名册 / 轮转 / 导演候选 | 进 | **不进**（结构性：轮转池来自命令行角色表） |
| `character_states` 行 | 有（健康 + 位置，由绑定写入） | **也有**（#72：开局种子行 + `/move` 可动） |
| 回合结算产物（情绪 / 关系 / 内在 / 角色立场 / 开场设定） | 有 | **没有**（结算候选表不收用户） |

第四行就是「角色状态」栏对用户卡只画健康与位置的理由。前三条不是界面可以改变的，是身份。
