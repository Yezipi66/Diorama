# 多人在线：最小占位

- 基线：`fix/goose-v5-critical`，与 `.char` 交换格式同一轮
- 上游计划：`.hermes/plans/2026-09-30_character-card-page-and-multiplayer.md` 第 3 节
- 状态：**只做地基，不实现服务端**。本文档描述 B 方案的形态与待决问题

---

## 0. 一句话

这一轮只证明两件事：视角可以显式传，且默认行为与现在完全一致；以及"只能改自己"这个保证今天靠什么撑着、加了服务端之后会靠什么。**没有写任何服务端代码。**

---

## 1. 视角参数化（3a）

### 1.1 做了什么

新增 `crates/dio_app/src/perspective.rs`：

```rust
pub enum Perspective {
    Operator,                    // 掌握后台的人
    Character { who: CharacterId }, // 故事里的某个角色
}
```

四个查询方法，全部只读、不写：

| 方法 | 回答什么 | 依据 |
|---|---|---|
| `can_read(subject, field)` | 能否读某人某状态字段 | `dio_core::scope::StateReadPolicy` |
| `can_read_card(subject)` | 能否读某人整张角色卡 | 自己的才可读 |
| `can_read_memory(subject)` | 能否读某人的记忆 | 主人的，或无人 |
| `card_for(subject, card)` | 拿到卡，或 `None` | `can_read_card` + **整张拒绝** |

### 1.2 ⭐ 关键设计判断：特权属于「接口」不属于「身份」

用户 2026-09-30 定的：

> 用户能看到什么，不是因为 user 这个身份特殊，而是因为他掌握后台。

代码里的对应事实：本机用户能读别人的角色卡，**不是**因为 `get_own_card` 给他开了后门，而是因为 Tauri 命令直接读文件系统——那是 `Operator` 视角，是后端自己的视角。同一个人从角色接口进来，就只能拿到 `Character` 视角，也就是现在 `observe_target` 画的那条线。

所以代码里刻意**不叫** `Admin` / `User`，叫 `Operator`。改个名字就变成"某种权限等级"，而这个东西不是权限等级——它是"你从哪扇门进来的"。

推论：降权 = 换一个参数值。业务逻辑里不需要任何 `if is_admin`。这比在每个读路径里散落权限判断更安全：**新读路径默认受限**这件事，只有"参数在签名里"才成立；散落的判断则会漏。

### 1.3 默认行为与现在一致性怎么保证

三层保证，从弱到强：

1. **`Default` 是 `Operator`**（`perspective.rs:72`）。不是 `Character`。
   理由：漏传参数时，operator 的失败模式是"看得比应该的多"，character 的是"莫名其妙地什么都不知道"。后者是静默失败——没人会注意到一个角色忽然变无知。
2. **`Operator` 分支是"读全部"而非特例表**。`can_read` 的 operator 分支直接 `return true`，因为 `StateReadPolicy` 答的是"一个**角色**能了解另一个角色什么"，而 operator 不是角色。这正是本机用户今天能读陌生人角色卡的原因。
3. **测试 `the_default_perspective_reads_exactly_as_before`** 遍历 `StateField::ROSTER` 全部 12 个字段 × 两个主体，断言 operator 视角全部放行。`a_character_reads_others_only_where_the_policy_allows` 则**对着 `read_policy()` 本身**断言，不写死字段列表——这样 `dio_core::scope` 里某个字段改分类时，这里的期望不会变成过期文案。

**这一轮没有改任何读路径的调用点。** 参数化只提供了"可以传"，没改"现在传什么"。所以现有行为按构造不变，而不是靠测试证明不变——测试证明的是"如果有人开始传 `Character`，边界是对的"。

### 1.4 `card_for` 返回 `None` 而不是脱敏卡

一个字段被剥掉的卡**仍然是**一张卡：字段集就是 schema。所以读者能区分"这个角色没有目标"和"这个读者不被允许看目标"。只有整张 `None` 才只说后者而不暗示前者。

这是 `Option` 而不是 `CharacterCard` 的原因。

---

## 2. 写路径安全审计（3b）——本部分唯一真风险

### 2.1 为什么必须重审

今天的保证是**进程内、由函数签名维持**的：

> "只能改自己的关系"，是因为 `set_own_relationship(ctx, ...)` 根本没有 owner 参数——owner 是 `ctx.self_id`，而 `ctx` 是聊天循环自己构造的，模型够不着。

加服务端之后，同一个保证要变成**服务端检查**。届时 `ctx` 是网络请求构造的，`self_id` 会变成一个**客户端可以指定的字符串**。那时"没有 owner 参数"就不再是安全属性，只是一个恰好还没被利用的巧合。

**统一审计问题：owner 从哪来？客户端能不能指定别人的 owner？**

### 2.2 逐条结论

| # | 路径 | owner 来源 | 客户端能指定别人的 owner？ | 结论 |
|---|---|---|---|---|
| 1 | 关系写入 `set_own_relationship` | `ctx.self_id` | **否** | ✅ 已安全 |
| 2 | 情绪写入 `set_own_emotional_state` | `ctx.self_id` | **否** | ✅ 已安全 |
| 3 | evolved 字段 `set_own_evolved`（personality / principles / long_term_goals） | `ctx.self_id` | **否** | ✅ 已安全 |
| 4 | 状态写入 `set_own_state` | `ctx.self_id` | **否** | ✅ 已安全 |
| 5 | 卡片编辑 `apply_manual_edit` | `character: &CharacterId` **形参** | **是** | ⚠️ **需改（加服务端时）** |
| 6 | 记忆写入 `write_own_memory` | `ctx.self_id` | **否** | ✅ 已安全 |

#### 1–4、6：已安全，且安全在**两个**地方

六条里有五条 owner 都来自 `ctx.self_id`，而这五处的安全性是**双层**的：

**第一层（signature）**：owner 不是形参。模型能传的 `target_id` 只被用作**自检**——`set_own_emotional_state:1307`、`set_own_evolved:1364`、`write_own_memory:1531` 都检查 `target.trim() != ctx.self_id.as_str()` 就拒绝。这个参数存在的意义是"一个把每个字段都填满的模型能被明确告知它在这里没法瞄准别人"，而不是授权机制。

**第二层（marker）**：⭐ 更强的一层。写路径不直接落库——工具**返回的是一个 marker 字符串**，`chat.rs` 在回复落盘后才拦截并应用。而且 marker 里**根本没有 owner 字段**：

- `parse_self_memory_marker(text, self_id)` → owner 是**函数的第二个参数**，body 无 owner 键
- `parse_self_state_marker` / `parse_self_emotional_marker` / `parse_self_relationship_marker` / `parse_self_evolved_marker` 同样由 `self_id` 重新绑定（`chat.rs:2573/2610/2642/2678/2702`）

也就是说：**即使模型能伪造出任意文本的 marker，它也造不出一个别人的 owner**，因为 owner 是解析方从上下文重新绑定的，marker 自带的任何 owner 都会被丢弃。`chat.rs:2240` 的 `CharacterMemoryScope::new(resolved.session, target_character)` 同理。

结论：这五条路径的保证**不是"约定没人这么写"，而是"写不出来"**。加服务端时，`self_id` 必须由服务端从会话凭证推导，绝不从请求体读——一旦这五条的 `self_id` 变成请求字段，第二层立刻失效。

#### 5：⚠️ `apply_manual_edit` 是唯一需要改的

`crates/dio_app/src/card_apply.rs:800`：

```rust
pub fn apply_manual_edit<S: CardRevisionStore + ?Sized>(
    store: &S,
    character: &CharacterId,   // ← 调用方指定改谁
    field: &str, value: &str, recorded_at: i64,
) -> Result<ManualEdit, HistoryError>
```

**owner 是形参。** 今天的调用方是 Tauri 命令 `edit_card_field`，`character_id` 来自前端 IPC。

为什么今天没事：前端是**本机受信代码**——整个应用跑在用户自己的机器上，用户改自己的角色卡是他自己的权限。这里没有"攻击者"。

为什么加了服务端就不行：同一个 `character_id` 参数从 IPC 字段变成 HTTP 路径参数，**任何玩家都能改任何人的角色卡**。而且这条路径的破坏性比 1–4 都大——角色卡是"他是谁"，不是"他此刻怎么样"；能改别人角色卡等于能改别人的身份。

**改法（加服务端时，现在不做）**：

```rust
// 服务端从会话凭证推导，不从请求体读
let session_actor = auth.actor();               // 凭证 → 身份
let character = resolve_editable(session_actor, requested_id)?;  // 规则在这一处
apply_manual_edit(store, &character, field, value, recorded_at)
```

规则本身建议：**只有角色作者能改**（`card.author == session_actor`），不沿用"本机即全能"——因为多人世界里"掌握后台"不再是任何玩家的属性。角色卡 schema 目前**没有 author 字段**（见 §4.1）。

`rollback`（`card_apply.rs:850`）形状相同、同一个洞，一并处理。

#### 2.3 顺带记下的两条（不在清单里，但同一类问题）

- **`recall_memories`（`chat_tools.rs:1094`）**：`CharacterMemoryScope::new(session, ctx.self_id)`。安全，但**读的是自己**——玩家降权后想读自己的记忆没问题，读别人的永远不行。这条是设计意图，不是缺陷，记录在此是因为它和 §2.2 第 6 条互为读写两面。
- **`mark_for_memory`（`chat_tools.rs:1132`）**：`save_marked_memory(ctx.session, ctx.self_id, ...)`，owner 来自 `ctx.self_id`。✅ 已安全，与第 6 条同构。

---

## 3. B 方案形态（3c，不实现）

### 3.1 部署拓扑

```text
  玩家 A 的进程                玩家 B 的进程
  dio_app + Tauri             dio_app + Tauri
        │                            │
        │  ┌──────────────┐         │
        └─▶│  多人服务端    │◀────────┘
           │  (新 crate)  │
           │              │
           │  ┌──────────┐│
           │  │ SQLite    ││  ← 单一权威 store
           │  │ 角色卡目录 ││  ← 单一 cards_dir
           │  └──────────┘│
           └──────────────┘
```

关键：**store 和 cards_dir 变成服务端的**。玩家的进程里没有权威副本——这是与现在最大的结构差异。

### 3.2 鉴权

会话票据 → `(player_id, CharacterId)` 映射。玩家**扮演**一个角色；`Perspective::Character { who }` 里的 `who` 从票据推导，不从请求读。

这就是 §2.2 里"必须从凭证推导"的具体形式。

### 3.3 冲突解决

**待决**，本轮不选。三条路：

| 方案 | 做法 | 代价 |
|---|---|---|
| A. 乐观并发 | 每次写带 `base_version`（= `content_hash`），不匹配即拒 | 需要客户端重试；两个玩家同时改就是有一方失败 |
| B. 按字段合并 | 两处改不同字段则都成功，同字段后者胜 | 需要知道"谁改的"才能判先后；语义模糊 |
| C. 串行化 | 服务端按角色排队，每角色一个写序列 | 简单、正确，但一个角色的写互相阻塞 |

**倾向 A**，因为 `apply_manual_edit` 已经把 `base_card_version` 从 head 读出来而不是从调用方拿（`card_apply.rs:800` 的注释专门解释为什么），版本链本来就是为这个设计的。C 是最省事的兜底。

**注意**：A 和 C 都不解决"两个玩家同时给同一角色写情绪"——情绪是**状态**不是卡，走的是 `chat.rs` 的 marker 路径，不经过版本链。这条路径的冲突解决是独立问题，见 §4.2。

### 3.4 通信方式

**待决**。WebSocket（长连接、能推）或 HTTP（简单、够用）。取决于是否需要"角色 A 看到角色 B 刚说了什么"的实时推送——这是产品问题不是技术问题。

---

## 4. 待决问题

### 4.1 角色卡没有作者字段 ⚠️ 阻塞 §2.2 第 5 条

`CharacterCard`（`dio_core/src/character_card.rs:57`）有 `schema_version` / `character_id` / `core` / `cold_start` / `adaptive_interface` / `extensions`，**没有 author**。

所以"只有作者能改这张卡"这条规则**今天无法表达**。三个选择：

1. 加 `core.author`（或 `extensions.author`）——最直接，但要 schema 迁移
2. 用 `extensions` 放（已有钩子，`character_card.rs:239` 注释已声明留给重资产）——不迁移，但语义上 `extensions` 是"引用/声明"不是"身份"
3. 沿用"服务端配置表"存作者关系，不进卡——零 schema 改动，代价是作者关系不能随 `.char` 分享

**这是加服务端前的第一个决策点。**

### 4.2 状态的冲突解决

角色卡有版本链，状态没有。`set_own_emotional_state` / `set_own_relationship` 写的是 store 里的当前值，两个玩家同时写就是后写覆盖。

问题：**情绪和关系是角色的，还是玩家对自己扮演的那个角色的？** 前者意味着角色是共享实体（一个角色多个玩家控制），后者意味着每个玩家有自己的角色实例。**这决定了整个数据模型**，而且不是技术选择。

### 4.3 记忆的归属

`CharacterMemoryScope::new(session, character)` —— 记忆按 `(session, character)` 隔离。

多人时：同一 session 下所有玩家共享角色的记忆吗？还是记忆也按玩家隔离（`user_...` 空间）？

现在 `user_…` 和 `char_…` **共用一个计数器**（`cards.rs:578` `IdNamespace`），所以技术上两个空间都存在。但产品上是哪种，没定。

### 4.4 `.char` 与多人

`.char` 导出的包**不含 `character_id`**（见同轮 `.char` 实现）。多人世界里这意味着**导入一个 `.char` 得到的是一个新角色**，而不是"加入这个房间"。

这是对的——但需要在 UI 上说清楚，否则用户会以为导入后就能在房间里用了。

### 4.5 观察边界的地图信息

`observe_target` 的降级是"同场景精确 → 同区域只给 zone → 之外不可见"（`chat_tools.rs:889` 的 `observe`）。多人时"距离"是物理的还是网络延迟的？**倾向物理**（保持角色行为一致），但值得记一笔。

---

## 5. 这一轮明确没做的事

- 没写服务端代码
- 没改任何读路径的调用点（视角只是"可以传"）
- 没改写路径的任何签名（审计是文档，不是重构）
- 没动 `chat_tools.rs` 的 14 个工具 spec
- 没动 `tool_call.rs`
- 没碰 `frontend/src/`

---

## 6. 验证

```
cargo test -p dio_app --lib perspective     # 9 passed
```

覆盖：默认视角对 12 个状态字段 × 2 个主体全部放行（一致性）；角色视角的放行集合**对着 `read_policy()` 断言**而非写死列表；cold start 对谁都不通过；他人角色卡整张 `None`；记忆只有主人可读；降权是换参数而非换身份；拒绝理由双语。
