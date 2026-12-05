# 自动车卡系统（Card Gen）设计

> 来源：2026-11-10 owner 与 agent 的设计讨论。本文是实施 spec，子 agent 按阶段实现。
> 代码结构可推导，本文的**意图、边界、等级清单、阶段取舍**不可推导。

## 1. 目标与硬边界

自动车卡系统 = 用 LLM 生成**新角色卡**，用户审批后落盘。

硬边界（不可违反）：

- **只创建，不编辑**：车卡系统只产出新卡，从不修改已有卡。已有卡的编辑走原来的角色管理器 / `editCardField`。
- **只写卡，不碰状态**：车卡系统只写卡片（authoring asset）和立绘资产。`character_states` / 记忆 / cold-start 生命周期计数器一律不动。卡是 authoring-time asset（见 `crates/dio_core/src/character_card.rs` 模块文档），状态是 runtime，两者分离。
- **不在选人循环里**：车卡 LLM 不做选人、不替角色发言。提案出现时这一回合停在半空，
  这是对话等一个结论，不是把车卡模型当成叙事的一环（见 §12）。生成失败则提案原样留下，用户可重试。
- **用户独占审批**：只有用户能生成、保存、拒绝。没有模型自批，也没有模型自落盘。
- **同意只有一个形式**：G 落盘（发号、写入角色库）。生成、查看、编辑、把卡收进草稿箱
  都不改变提案是否解决；拒绝就是拒绝。

## 2. 三个入口，同一个车卡 LLM

| 入口 | 输入 | 场景/名册上下文 |
|---|---|---|
| 软件用户（角色管理器「生成角色」按钮） | 一句设想 + 重要等级（+ 可选名字/物种） | 有世界就带上 |
| Chat 角色调用 `request_card_generation` | `intent` + `importance` | 必带 |
| 导演调用 `request_card_generation` | `intent` + `importance` | 必带；答复被拒后同回合二次决策 |

三处调用**同一个**车卡 LLM role（`Role::card()`），都先落草稿，之后路径相同：

```
软件用户 / Chat 角色 / 导演 → 登记草稿 → 用户审阅 → 生成 → 预览/编辑 → 保存或拒绝
                                      └─ 拒绝（草稿）→ 意图移除
```

三处的区别只在**来源**：导演提案落盘时默认导入本世界，另两处只创建卡（§12）。
「生成」是唯一生成卡体的动作，没有单独的「同意」按钮（见 §4）。

## 3. 提案与暂存布局

```
<cards>/.pending/{proposal_id}/
  meta.json       # 提案元数据（含裁剪框，见 §8）；草稿态只有这一件
  card.json       # 卡体 JSON；**省略** character_id 字段（不是空串，见下）；生成后出现
  raw.png         # ComfyUI 原图（可选；未配置 ComfyUI 时不存在）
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

**一条提案是一张已填好、未提交的表单**。两态都是**待决**，区别只有「有没有卡体」：
状态机见 `crates/dio_app/src/card_gen.rs` 的 `ProposalAction`（Generate / Reject / Save）。

| 阶段 | `.pending/` 里有 | 界面 | 出口 |
|---|---|---|---|
| 草稿（待决，无卡） | `meta.json`（意图 / 重要性 / 提示） | 「生成角色」对话框，四行由意图预填（见 §13 的 C 站） | 审阅 / 生成 / 拒绝 |
| 已生成（待决，有卡） | 上面 + `card.json` / `raw.png` | 提案面板展开态，同一套字段行（见 §13 的 F 站） | 保存 / 拒绝 |

- **没有显式的「同意」按钮。** 「生成」只让卡体出现，不回答提案；G 落盘才是同意且完成。
- **中间动作不改变提案状态**：生成、查看、编辑、把已生成的卡移进草稿箱，都留在待决。
  对话从提案出现起一直暂停，直到保存或拒绝。
- **退出表单不生成卡**：点「生成」之前退出，草稿原样留下；点「生成」之后退出，卡停在
  已生成态，不回草稿 —— 回去会让用户再花一次钱生成同一张卡。
- **保存才发号**：`.pending/` 里没有 `character_id`（见 §3），`mint_id` 只在保存那一步。
- **三处入口在「已生成」合流**：从预览 / 编辑往后，界面与出口完全相同；差别只有来源。
- **一套组件、两个状态，不是两套页面**：字段表、校验、立绘、裁剪共用；差异只有三处 ——
  数据来源、页脚动作（生成 / 保存·拒绝）、来源提示（谁提的、从哪个世界提的）。
- **导入由来源决定，不是保存时的选项**：导演提案落盘时导入本世界，其余来源只创建卡，
  导入是之后的显式动作（§12）。

## 4.1 保存与拒绝

- **保存（G，唯一同意）**：前端把派生的 portrait/avatar data URL + 裁剪框交来 →
  `mint_id(dir, IdNamespace::Cast)` → 写 `<cards>/{id}.json`（`character_id` 与
  `extensions.*_ref` 改成真名）→ 三件资产落 `<cards>/{id}_raw.png` / `_portrait.png` /
  `_avatar.png` → `seed_baseline` 记 v0 → 删 `.pending/`。
- **拒绝（两态同一个回答）**：草稿删掉 `meta.json`；已生成的卡**不销毁**，整个提案目录
  从 `.pending/{id}` 移到 `<cards>/.drafts/{id}`，等以后复用。删除卡体不是一个提案动作，
  它不回答提案的问题。
- **落盘之后没有拒绝**：卡进了 `<cards>/`，`.pending/` 已经不在了。要反悔就得删卡，
  那是另一台状态机，目前没有这个命令。
- **导入本世界**：导演提案保存时走 `add_character_to_session`。该命令会**重启当前对话**
  （`ChatSession::start`），是重动作。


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
- 保存时前端把派生的 portrait/avatar data URL + 裁剪框交给后端，后端三件一起写，`extensions.portrait_crop` / `avatar_crop` 记框。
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
- 阶段 1：mock LLM → 提案落 `.pending/` → 保存落盘 + v0 / 拒绝（草稿移除、已生成卡进 `.drafts/`）；前端手动入口 + 提案面板走通。
- 阶段 2：mock ComfyUI → raw → 前端裁剪 → 三件落盘；保存后有 `<cards>/{id}.json` + 三件资产 + v0。
- 不碰 `character_states` / 记忆 / cold-start 计数器（有测试或代码审查证明）。

## 11. 明确不做

- 不编辑已有卡（只创建）。
- 不写状态 / 记忆 / cold-start 计数器。
- 不把车卡 LLM 放进选人循环（提案出现时本回合暂停，见 §12）。
- 不做 MCP server（只预留 `CardGenTool` trait）。
- 不做旁白点名（设计边界，单独一轮）。
- 不抄 SillyTavern 卡 V2 结构（我们已有自己的 `v2` schema）。

## 12. 整条链（2026-12-05 owner 两次画图后的定稿）

```
A 软件用户调用 ──────────────────> D
B Chat 模型调用 ┐
Z 导演调用      ┴──> C ──提案出现：本回合停在半空──> D ─> E ─> F ─> G ─> H
                                                                    │ 是（来源=导演）
                                                                    ├──> I 默认把角色一起导入当前对话
                                                                    └ 否 ─> J 完成创建，导入当前对话是后续手动动作
```

G 是**同意且完成**：卡落盘、发号、提案离开 `.pending/`。生成（D/E）、查看、编辑、
把卡移进草稿箱都不回答提案，对话一直停着。

### 12.1 暂停从**提案出现**那一刻开始

2026-12-05 最后一次对齐：暂停的起点是提案，不是「同意」。理由是拒绝那条路 ——
「拒绝 → 导演重新找角色回答」只有在**这一回合还没走完**时才讲得通（有人在决定
这一回合由谁答）。所以：

- 导演把「该谁说话」换成「这一场缺人」，这一回合就**停在半空**（还没产生任何发言）。
- 生成 → 保存落盘 → 导入 → 新角色答这一回合。
- 拒绝 → 导演在同一回合里被**第二次**叫起来，从在场的人里选一个答这一回合。

§1「车卡模型不进选人循环」不受影响：它不做选人，只生成卡体。

**只有这两种情况推进这一回合**（owner 定）：保存（同意）→ 新角色落地作答；拒绝 →
导演重新选人。对话在两者之前始终暂停。

### 12.1.1 拒绝只有一种回答，善后按有无卡体分

「拒绝」是提案的唯一否定回答。两态的善后不同，但**提案得到的回答相同**：

- **草稿态**（只有 `meta.json`）：提案目录删除，设想不保留。
- **已生成态**：整个提案目录从 `.pending/{id}` 移到 `<cards>/.drafts/{id}`。卡体、原图、
  元数据都在，等以后复用；删除卡体不是提案动作。

落盘之后没有拒绝：卡进了 `<cards>/`，`.pending/` 已经不在了。要反悔就得删卡，那是
另一台状态机，目前**没有这个命令** —— 按「进了库就是永久的」执行。

生成、查看、编辑与移进草稿箱都不改变提案是否解决；它们只是让「这张卡现在在哪个目录」。

### 12.1.2 导演被拒之后的第二次决策

owner 定的三条：

1. **提示词与平时不同**：要告诉它「你刚才想加入的人被否了」，并且这一回合它必须从
   **在场的人**里选一个回答。
2. **本回合剥夺创建角色的权利**：工具不再出现在候选里，下一回合才恢复。
3. 所以「一个用户回合只能提一次」是硬约束（已落：`CardGenSubmitter::available`，
   提过即置 `false`，被拒重新选人时也拿不回来）——否则「这一场缺人」会成为绕过选人的后门。

不是导演提的（角色提的、软件用户自按的）拒绝时不走这条：导演没被否过，这一回合
照常选人，没有额外提示。

### 12.2 这条定稿推翻了什么

- **`DirectorLlm` 仍然不需要新返回值**。导演照常返回一个 `CharacterId`；它想加人的时候
  是**通过工具**表达，然后这一回合由调用方停在半空。少一个跨 trait 的改动。
- **保存时的「同时加入当前世界」勾选框是错的**。按 H：导不导入由**提案来源**决定
  （`CardProposal::caller` 已经有这个值，判据现成）。来源是导演 → 默认导入，且这是链路
  的一部分，不给取消（取消等于「新角色没人说话」）；其他来源 → 只创建卡，导入是之后
  用户自己做的动作（J）。

### 12.3 落地形状

| # | 位置 | 要做的事 |
|---|---|---|
| 1 | 提案出现 | 这一回合停在半空（不产生任何发言），引擎不接受新输入 —— 暂停从这里开始，等一个结论。 |
| 2 | 生成与预览 | 用户审阅草稿 → 生成 → 查看 / 编辑卡体；提案仍在待决，对话仍停着。 |
| 3 | 保存（同意） | 用户保存 → 发号落盘 → 提案离开 `.pending/`，暂停仍然在。 |
| 4 | 导入 | `caller == director` → 导入当前世界（这一步会重启引擎，见 12.4）；其余来源停在这里，等用户手动导入。 |
| 5 | 恢复（接受那条） | 宿主在落盘（与导演来源的导入重启）之后发 `@card-resolve <id> <caller> save <新角色 id>`；引擎复用那条未回答的用户行继续这一回合，导演来源时 `forced_speaker` 把新角色排到选人链第一顺位。 |
| 6 | 恢复（拒绝那条） | 删除草稿或把已生成卡移进 `.drafts/`，再发 `@card-resolve <id> <caller> reject`；导演提案则同回合**第二次**决策：提示词点名「提案被拒」，并且不广告创建工具。 |

### 12.4 导入 = 重启引擎，这条要写明白

`add_character_to_session` 会 `ChatSession::start` + `install_chat`，把槽里原来那一局
停掉再开一局同一份库。所以「导入当前对话」在实现上就是一次重启：

- 回合**不会丢**（都是库里的行，新的一局读同一份库）。
- 但引擎里那些进程内的东西（正在跑的后台任务、缓存）会随着旧的一局结束 —— 这正是
  「暂停」在实现里的样子：提案待决的这段时间，旧的引擎已经不接输入了。
- 所以恢复不是「继续跑」，是「新的一局 + 一条 `@card-resolve`」。

### 12.5 现在到哪一步了

- **已落（2026-12-05）**：导演提请求不再入队生成，走和角色同一道门 `card_gen_tool::stage`
  ——只登记草稿。三处入口在生成之前都只落草稿。
- **已落（2026-12-05）**：C 站复用「生成角色」对话框，F 站复用字段行（§13）。
- **已落（2026-12-05）**：提案状态机 `Generate` / `Reject` / `Save`；保存前先问状态机；
  拒绝已生成提案时卡移进 `.drafts/`（§4.1）。
- **已落（2026-12-05）**：暂停与恢复的整条链 —— `card_gate` 按世界认领占住回合的提案；
  引擎在提案出现时写 `@card-proposal` 并停在半空，暂停期间拒绝新输入；宿主在保存 /
  拒绝之后发 `@card-resolve`，引擎复用那条未回答的用户行继续这一回合，不写新用户行。
- **已落（2026-12-05）**：导演提案被拒后同回合二次决策，提示词点名「提案被拒」，
  创建工具不再广告（`DirectorLlm::decide_after_rejection`）；导演提案保存后由新角色
  答这一回合（`forced_speaker`）。按来源决定导入仍由前端按 `caller` 选命令。
- **未落**：提案带位置（导演说的就是「谁在哪」，空位置等于「不知道他站在哪」）。

### 12.6 拒绝

拒绝 = 这一回合重新选人（见 12.1.1 与 12.1.2）：不保存、不导入。导演提的那条
还要换一套提示词、并收回本回合的创建权。已生成的卡留在 `.drafts/`，不销毁。

## 13. 两次经过表单：各用哪一个（2026-12-05 按 owner 的图对齐）

owner 的图把这条链画成两次经过界面，比本文原来的写法清楚：

```
A 软件用户调用 ──────────────────────> D
B 导演/Chat 模型调用 ┐
Z 导演调用           ┴──> C --提案出现：对话暂停--> D -> E -> F -> G

C 生成提案：预填了用户手动填写的字段，所以用户审核复用同一个界面
D AI 自动车卡（生成卡体的动作；不回答提案）
E 生成角色草稿（已生成、未落盘，提案仍在待决）
F 读取草稿进内存，复用新建角色的界面
G 落盘，分配角色 ID —— 到这里才是同意且完成
```

对应到代码，**两个不同的界面各管一站**，谁也不重复画第二遍：

| 站 | 界面 | 字段 | 动作 |
|---|---|---|---|
| C | 「生成角色」对话框（`CharacterManager`，`genForm.proposalId` 非空时标题是「审阅角色卡提案」） | 意图 / 重要等级 / 名字提示 / 物种提示 | 「生成」= `fillCardDraft`，改动一并存回草稿 |
| F | 提案面板的展开态（`CardProposalPanel`，`CARD_FIELDS` + `CardFieldRow`） | 整张卡（`CARD_FIELD_PATHS`） | 「保存」= `approveCardProposal`，改动走 `edits`；「拒绝」按有无卡体移除或移进 `.drafts/` |

面板的草稿行只有「审阅」「生成」「拒绝」；点「审阅」把提案交给宿主的对话框，四行由
**那一个**实现填写。之前面板自己也画了一份草稿四行，两份实现必然分叉（占位的说法、
等级的选项、必填的判定），分叉的结果就是「面板里能改，生成时不算数」。

C 与 F 都不是「同意」：C 让卡体出现，F 提供查看与编辑。提案从出现到 G 一直待决，
对话一直暂停；只有 G 的保存与拒绝给出回答。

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
