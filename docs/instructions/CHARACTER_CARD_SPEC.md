# HaremCore — Character Card 规格(Cold Start 正式纳入)
> TASK-SALVAGE-0003 交付物 · ESSENCE_SPEC §3.A 的正式细化 · 语言无关、有主张、实现无关
> 日期:2026-07-03 · 归属:Character Scope(见 RUNTIME_INPUT_SCOPE_MODEL §5)
>
> ⚠️ **字段级结构仅为参考示例(illustrative, NON-BINDING)**。本文档固化的是
> **四段主结构 + 各段的语义边界与生命周期**;具体字段名/层级留待 schema 设计阶段定,不在此定死。

---

## 1. 一句话结论

角色卡从"三层"修正为 **四段主结构**:

```
Character Card = Core + Cold Start + Adaptive Interface + Extensions
```

其中 **Cold Start 不是新的运行时层**,而是角色卡资产内一个**独立的"初始化材料"段**。这不是坏膨胀,而是把过去容易混进 `core` 或 `seed_memories` 的东西**正式隔离**出来,让 Composer 可按需读取、不污染长期角色资产。

---

## 2. 为什么要把 Cold Start 独立出来(定性论证)

Cold Start 和四类东西都**不一样**,所以它谁都不属于,必须自成一段:

| 它不是… | 因为… |
|---|---|
| **不是 Immutable Core** | Core 是永恒身份(她是谁/种族/核心性格/不可违背原则/角色锚点),长期稳定;Cold Start 是"初次见面怎么自然开局、关系起点、首轮避免突兀的铺垫"——**不是永恒身份** |
| **不是 External Memory** | 外挂记忆是**运行时从历史对话抽取**的事实/关系连续性;Cold Start 是**作者/车卡阶段预设**的初始化素材,**不进 Memory Store,不是 character_memory** |
| **不是 Recent Context** | Recent Context 是近期对话摘要;Cold Start 是**对话还没发生时**的启动辅助 |
| **不是 Character State** | Character State 是运行时当前状态(情绪/位置/关系值/目标);Cold Start 是"**初始叙事缓冲垫**",让前几轮不突兀 |

**定位一句话:Cold Start = 作者提供的关系/场景初始化材料。** 它是**资产(authoring-time asset)**,不是**运行时产物(runtime artifact)**。

---

## 3. 四段主结构(固化的是"段"与"语义边界",非字段)

### 3.1 Core — 不可变核心
- **语义**:角色的永恒身份。定卡后运行时**不改**。
- **承载**:身份本质类信息(如:名字、种族、核心身份、核心性格、不可违背的原则、角色锚点)。
- **边界**:绝不含运行时可变数据;绝不含初始化辅助材料(那是 Cold Start 的事)。

### 3.2 Cold Start — 初始化材料(本次新增,重点)
- **语义**:作者预设的、用于"自然开局"的关系/场景初始化辅助。
- **承载**(概念类别,非字段):是否启用、关系前提、初见情境、初始场景提示、对用户的最低限度初始认知假设、开场行为指导、**失效策略(expiry/退场条件)**。
- **必须具备的一等语义:`expiry_policy`(或等价的退场机制)**。→ 见 §5,这是防止它退化成"伪记忆"的关键。
- **边界(写死)**:见 §6。

### 3.3 Adaptive Interface — 自适应接口
- **语义**:声明"哪些字段运行时可变"+ 提供**初始默认值/接口**,**本身不是运行时状态**。
- **承载**(概念类别):可变字段声明(dynamic_fields)、关系状态默认值、情绪状态默认值、**状态归属声明(state_ownership:这些可变字段的值存在卡外)**。
- **边界**:只声明接口与默认值;真正的运行时值物理上**存在卡外**(呼应 Character Scope 的 character_state)。

### 3.4 Extensions — 扩展层
- **语义**:为未来系统预留的插件/引用容器。
- **承载**(概念类别):规则钩子(rule_hooks)、角色立绘引用(profile_image_ref)、TTS 音色引用(tts_profile_ref)、自定义模块(custom_modules)。
- **边界**:只放**引用/声明**,不放重资产本体;不实现逻辑,MVP 预留。

---

## 4. 参考字段树(ILLUSTRATIVE · NON-BINDING · 不定死)

> 以下是 Jerry 与 GPT 讨论得出的**示例形态**,**仅供参考,不作为最终 schema**。
> 字段名、层级、增删均可在 schema 设计阶段调整。收录它是为了传达**意图与颗粒度**,不是为了锁定结构。

```text
Character Card                       [示例 · 非最终]
├── core
│   ├── name
│   ├── species
│   ├── core_identity
│   ├── core_personality
│   ├── core_principles
│   └── role_anchors
│
├── cold_start
│   ├── enabled
│   ├── relationship_premise
│   ├── first_meeting_context
│   ├── initial_scene_hint
│   ├── initial_user_assumption
│   ├── opening_behavior_guidance
│   └── expiry_policy            ← 必须有(概念上),字段形式可变
│
├── adaptive_interface
│   ├── dynamic_fields
│   ├── default_relationship_state
│   ├── default_emotional_state
│   └── state_ownership
│
└── extensions
    ├── rule_hooks
    ├── profile_image_ref
    ├── tts_profile_ref
    └── custom_modules
```

**固化 vs 参考的分界:**
| 层级 | 是否固化 |
|---|---|
| 四段主结构(core / cold_start / adaptive_interface / extensions) | ✅ **固化(概念)** |
| 各段的语义边界与职责 | ✅ **固化** |
| cold_start 必须有 expiry 语义 | ✅ **固化(概念,非字段名)** |
| 上面树里的**具体字段名与子层级** | ❌ **仅参考,不定死** |

---

## 5. Cold Start 的生命周期(核心:它必须能退场)

Cold Start 的危险在于——**若不退场,就退化成"伪记忆",长期污染角色**。所以生命周期必须写清:

**触发(Cold Start Trigger)——满足即处于冷启动:**
```
- 新角色第一次加载
- 没有历史关系记忆(no historical relationship memory)
- 没有近期上下文(no recent context)
- 没有用户-角色互动史
- runtime relationship_state 处于 initial / unknown
```

**退场(Expiry)——一旦进入正常关系连续阶段:**
```
cold_start 不再渲染
之后由 character_state + character_memory + recent_context 维持体验
```

**`expiry_policy` 的意义**:显式声明"何时/如何退场"(如:N 轮后、一旦产生首条关系记忆、一旦 relationship_state 脱离 initial)。没有它,Cold Start 会变成永久前缀,污染长期角色资产。

---

## 6. Cold Start 边界(写死 · 给实现的硬约束)

```
cold_start 可以作为角色卡内的独立 section 预留。

但它不是:
- External Memory
- Recent Context
- Runtime State
- Character Memory

它是作者提供的关系/场景初始化材料。

是否读取由 Runtime / Composer 根据 cold start 状态决定。
cold_start 必须可被 omit,不应长期进入 LLM 输入。
```

---

## 7. Runtime / Composer 如何使用 Cold Start

呼应 Scope Model 的核心思想——**字段可以存在,但是否渲染给 LLM 由 runtime/composer 判断**:

```
角色卡保存 cold_start 材料
Runtime 判断当前是否处于 cold start(依 §5 触发条件)
Composer 决定 include / omit / summarize / place
```

概念伪码:
```
if runtime.is_cold_start(character):
    include(character_card.cold_start)     # 作为初始叙事缓冲垫
else:
    omit(character_card.cold_start)         # 已进入关系连续阶段,不再渲染
```

**与三轴的关系(挂到 Scope Model 之上):**
- **Scope**:cold_start 归属 **Character Scope**,是角色卡资产的一段(authoring-time)。
- **Priority**:被 include 时,属"开场铺垫",宜置于**中部上下文**(它是支撑材料,不抢 current_user_input 的尾部注意力)。
- **Compressibility**:**可压缩/可摘要**(它是辅助铺垫,非准确性关键)——与 current_user_input 的不可压缩形成对比。
- **投影视角**:cold_start 本身**不是投影产物**(不像 character_memory / perception 由引擎生成),它是**静态作者资产**;它的动态性只体现在"是否被 Composer 选中渲染"。

---

## 8. KEEP / REWRITE / DROP 增量(相对 ESSENCE_SPEC §3.A)

| 项 | 判定 | 说明 |
|---|---|---|
| legacy `seed_memories`(混在角色卡、标注"非运行时记忆") | **REWRITE→Cold Start** | 意图对但没独立;正式提升为 cold_start 段并加 expiry 语义 |
| 三层结构(core/adaptive/extensions) | **KEEP** | 不变,现明确为四段主结构的其中三段 |
| Cold Start 段 | **NEW** | 本次正式纳入 |
| Cold Start 的 expiry/退场机制 | **NEW(必须)** | legacy 没有;缺它则退化伪记忆 |
| 上面 §4 的具体字段树 | **REFERENCE-ONLY** | 不定死,schema 阶段再定 |

---

## 9. 对 MVP 的影响

- MVP 角色卡**结构上必须四段**(即使 cold_start / extensions 在 MVP 里很薄或占位)。
- MVP 应实现:**Core + Cold Start(含 expiry 触发/退场最小逻辑)+ Adaptive Interface 最小接口**。
- MVP 的 Composer 必须实现 **cold_start 的 include/omit 判定**(依 §5 触发条件),这是验证"字段存在但渲染由 runtime 决定"这一核心机制的最小样例。
- Extensions 在 MVP 预留占位(profile_image_ref / tts_profile_ref 等对应未来 SD/TTS)。

---

## 10. 定位声明

| 文档 | 关系 |
|---|---|
| RUNTIME_INPUT_SCOPE_MODEL | 本文细化其 **Character Scope → character_core**,并明确 cold_start 是角色卡资产段(非运行时投影) |
| ESSENCE_SPEC §3.A | 本文是其正式细化:三层 → 四段,新增 Cold Start 与 expiry |
| 本文 §4 字段树 | **参考,非最终**;schema 设计阶段可自由调整 |

---

*— Character Card Spec 完 · 四段主结构固化,字段树仅供参考,Cold Start 必须能退场 —*

## Owner注：
- Character Card 必须按 character_id 隔离,防止角色间污染。