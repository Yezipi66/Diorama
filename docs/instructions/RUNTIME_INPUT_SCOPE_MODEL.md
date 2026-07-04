# HaremCore — RuntimeInput Scope Model(宪法级)
> TASK-SALVAGE-0002 交付物 · 定义 RuntimeInput 的**基础结构** · 语言无关、有主张、实现无关
> 日期:2026-07-03 · 地位:**高于** ESSENCE_SPEC §3.C(后者降级为本模型之上的"渲染策略")

---

## 0. 本文档要立的一条根本原则

> **Scope 是 RuntimeInput 的"基础结构";Priority 与 Compressibility 是它之上的"渲染策略"。**
> 结构先于渲染。先回答"这条信息是什么尺度、归谁所有(Scope)",再回答"渲染时放哪、能不能压(Priority × Compressibility)"。

Legacy 的病根不是层数,而是:**一个 Layer 混杂了多个 Scope**。典型 L3 同时承担 Scene Environment / Scene Memory / Runtime State / Visibility / Perception / Broadcast —— 六个不同维度挤在一层,于是无限膨胀、边界糊掉。

修法不是减层,而是**换坐标系**:顶层按 **Scope** 组织,层/子结构落在 Scope 之下。这样单个 Scope 内部可以继续细分(甚至比 legacy 层数更多),但每个 Scope 只对一个维度负责,永不越界膨胀。

---

## 1. 三条正交轴(核心心智模型)

RuntimeInput 里的**每一个信息节点**,同时具备三个**互相独立**的属性:

| 轴 | 回答的问题 | 性质 | 谁决定 |
|---|---|---|---|
| **① Scope(结构)** | 这是什么尺度的信息?归谁所有? | 语义本体,稳定 | 领域建模 |
| **② Priority(注意力)** | 渲染时该被多强地关注?放头/中/尾? | 渲染策略 | Composer(渲染期) |
| **③ Compressibility(可压缩性)** | 能否被摘要/压缩而不失准? | 传输属性 | 内容性质(准确性要求) |

**关键论断:三轴互不推导。**
- Scope 不决定 Priority:User Scope 的 current input 优先级只是第二档,但 System Scope 是 P0。
- Scope 不决定 Compressibility:World Scope 可压缩,User Scope 的 current input 不可压缩。
- Priority 不决定 Compressibility:current input 优先级第二档却禁止压缩。

> ESSENCE_SPEC 确立了轴②③(Priority × Compressibility)。本文档补上**最基础的轴①(Scope)**,并声明:②③必须建立在①之上,不可反过来。

---

## 2. Scope 全景:Content Scope vs Machinery Scope

我把八个 Scope 分成**两类**——这是本模型最重要的结构主张:

### 2.1 Content Scope(世界内容 · 描述"虚构世界里有什么")
按**尺度(scale)**从大到小排列:

| Scope | 尺度 | 拥有的内容 | 特征 |
|---|---|---|---|
| **System Scope** | 元层(非虚构) | 握手协议、RP系统契约、回复策略、内容边界、输出格式契约 | "游戏本身的规则",最稳定,不属于虚构世界 |
| **World Scope** | 世界尺度 | 世界观 canon、lore、阵营、世界规则(物理/魔法)、时代 | 跨场景、跨角色、游玩期基本不变 |
| **Scene Scope** | 场景尺度 | Environment、Scene Memory、Scene State | 绑定"地点/情境",换场景即整体替换 |
| **Character Scope** | 角色尺度(按在场角色实例化) | Character Core、Character State、Character Memory、Perception | 跟随角色移动;可见性因角色而异 |
| **Conversation Scope** | 回合尺度 | 近期对话、回合历史、会话衔接线索 | 持续流动 |
| **User Scope** | 人类玩家 | **Current User Input(verbatim)**、用户身份/persona | 唯一的人类锚点 |

### 2.2 Machinery Scope(引擎 · 描述"运行时如何运作")
不是虚构内容,而是**作用于其它 Scope 的机器**:

| Scope | 职责 | 产物投影到 |
|---|---|---|
| **Memory Scope** | 记忆子系统:Extractor / Store / Retriever / Cache(记录的真相与生命周期) | → Character Memory(角色尺度)、Scene Memory(场景尺度) |
| **Runtime Scope** | 编排引擎:Visibility、Broadcast、Director、全局 Runtime State | → Perception(角色尺度)、Scene 可见性、Director 决定发言者 |

---

## 3. 统一命题:引擎住 Machinery,投影落 Content

> **子系统/引擎住在 Machinery Scope;它计算出的"投影产物"住在对应尺度的 Content Scope。**

这是贯穿全模型的一条线,同时解决 Perception 归属、Scene/Character Memory 拆分、Broadcast/Director/Visibility 挂载:

```
Memory 子系统 (Memory Scope, 机器)
      │ 投影
      ├──→ Character Memory   落在 Character Scope(角色尺度:关系连续性、个人经历)
      └──→ Scene Memory       落在 Scene Scope(场景尺度:此地发生过什么)

Broadcast + Visibility 引擎 (Runtime Scope, 机器)
      │ 投影
      ├──→ Perception         落在 Character Scope(此角色被过滤后的世界切片)
      └──→ Scene 可见性         作用于 Scene Scope 的呈现

Director 引擎 (Runtime Scope, 机器)
      │ 决策
      └──→ 决定 active speaker  作用于 Conversation/回合(发言权)
```

**为什么这样分是对的:**
- **感知主体永远是角色**(A 能看到、B 看不到)→ Perception 是"投影到某个角色身上的结果",属 **Character Scope**;而计算"谁能感知什么"的**规则/机器**(Visibility/Broadcast)属 **Runtime Scope**。规则与结果必须分开。
- **记忆同理**:记忆的**存储/检索机器**是一个子系统(Memory Scope);但记忆的**内容**按主体尺度落地——角色的记忆跟着角色走(Character),场景的记忆钉在场景里(Scene)。

---

## 4. 逐条回答 6 个必答问题

### Q1 — System / World / Scene / Character / Runtime 的边界
- **System**:元层,非虚构。"游戏与通信本身的规则"。最稳定,是 P0 锚点,但**不属于故事世界**。
- **World**:虚构世界的**持久 canon**。世界尺度、跨场景跨角色、游玩期基本不变。回答"这个世界永远为真的是什么"。
- **Scene**:当前**局部情境**。场景尺度、绑定地点。换场景即整体 swap。回答"此时此地的处境"。
- **Character**:**按在场角色实例化**的角色尺度容器。回答"这个角色是谁、现在怎样、能感知到什么"。跟随角色移动。
- **Runtime**:**编排引擎**,非虚构内容。作用于上述 Content Scope,而不是被它们描述。
- 判据一句话:**System=游戏规则 · World=世界真相 · Scene=此地此刻 · Character=某个角色 · Runtime=让这一切运转的机器。**

### Q2 — Scene Memory 与 Character Memory 的差异
| | Character Memory | Scene Memory |
|---|---|---|
| 主体 | 一个角色 | 一个地点/场景 |
| 生命周期 | 跟随角色,跨场景持续 | 钉在场景,角色离开不带走 |
| 用途 | 关系连续性、个人经历("Lilith 记得用户开店") | 场景连续性("这间酒馆昨晚打过架") |
| 可见性 | 属于该角色,别的角色未必知道 | 在场者(经 Visibility)皆可感知 |
| 便携性 | **可携带**(移动) | **锚定**(不移动) |

两者都由 **Memory 子系统**产出,但**尺度不同 → 落在不同 Content Scope**。它们**不是同一样东西**,必须正式拆开。

### Q3 — Perception 应归属哪里
**归 Character Scope。** 感知主体永远是角色;Perception = "投影到某个具体角色身上、被 Visibility 过滤后的世界切片"。
而**计算 Perception 的机器**(Visibility/Broadcast)归 **Runtime Scope**。→ 规则在 Runtime,结果在 Character。

### Q4 — Runtime State 是否应成为独立一级 Scope
**Runtime Scope 应是一级 Scope(是的),但要收紧它的边界:**
- Runtime Scope **只装真正全局的会话级编排状态**:回合计数、当前 active speaker、session flags、引擎(Director/Broadcast/Visibility)。
- **不要把 per-entity 状态倒进 Runtime**:场景的状态 → Scene State(Scene Scope);角色的状态 → Character State(Character Scope)。
- 一句话:**"某个东西的状态"跟着那个东西的 Scope;只有"整个运行时的状态"才进 Runtime Scope。** 这正是避免 legacy L3 膨胀的关键纪律。

### Q5 — Broadcast / Director / Visibility 的最终挂载位置
**三者都是引擎,挂在 Runtime Scope(Machinery)。** 但注意它们的形态**不都是"输入槽"**:
- **Visibility / Broadcast**:更像**投影期的过滤器/变换**——它们决定"什么能进入 Character.Perception 与 Scene 呈现",本身不一定是一大块渲染文本。
- **Director**:更像**编排前的决策 + 一个尾部指令槽**——先决定"谁该说话"(前置决策,呼应 ESSENCE_SPEC 的"规则初筛候选→LLM 少数候选中选→runtime 校验"),再把裁决作为 director_directive 放在尾部高注意力区。
- **结论**:它们的**归属(ownership)在 Runtime**,但它们的**作用方式**是"作用于其它 Scope 的投影/过滤/决策",不是各自占一个大文本层。这也是为什么它们过去塞进 L3 会爆——它们根本不是同一种东西。

### Q6 — Scope 与 Priority 的关系
- **Scope = 结构(authoring/ownership),按"意义"归组;Priority = 渲染(attention),按"注意力"重组。**
- 二者正交:同一个 Scope 内的不同节点可以有**不同 Priority**(如 Character Scope 里 Character Core = 高优先级放头部,Character State = 中优先级放中部)。
- 因此**渲染时不会把一个 Scope 的节点保持在一起**——Composer 会把它们按 Priority **打散**到 U 形的头/中/尾。
- 一句话:**Scope 为"作者/归属"而组织,Priority 为"注意力"而重组,Composer 是两者之间的翻译器。**

---

## 5. RuntimeInput Scope 树(规范结构)

```
RuntimeInput
├── [Meta]              System Scope
│                         ├── handshake_protocol
│                         ├── rp_system_contract
│                         ├── response_policy
│                         └── output_format_contract
│
├── [Content·World]     World Scope
│                         ├── world_canon / lore
│                         └── world_rules
│
├── [Content·Scene]     Scene Scope
│                         ├── environment
│                         ├── scene_memory        ← 投影自 Memory 子系统(场景尺度)
│                         └── scene_state
│
├── [Content·Character] Character Scope  (按在场角色实例化 · 可多个)
│                         ├── character_core       (不可变身份, 源自角色卡不可变核心)
│                         ├── character_state      (可变: 情绪/关系值/当前目标)
│                         ├── character_memory     ← 投影自 Memory 子系统(角色尺度)
│                         └── perception           ← 投影自 Runtime/Broadcast(此角色的过滤视图)
│
├── [Content·Turn]      Conversation Scope
│                         ├── recent_context
│                         └── conversation_cue
│
├── [Content·Human]     User Scope
│                         ├── ★ current_user_input   (verbatim · 不可压缩)
│                         └── user_persona
│
├── [Machinery]         Memory Scope   (子系统: Extractor/Store/Retriever/Cache)
│                         └──(不直接渲染;其产物投影进 Scene/Character)
│
└── [Machinery]         Runtime Scope  (编排引擎)
                          ├── visibility   (引擎/过滤器 → 投影 Perception)
                          ├── broadcast    (引擎/事件传播 → 投影 Scene/Character)
                          ├── director     (前置决策 + 尾部 director_directive)
                          └── runtime_state (仅全局会话级: 回合/active_speaker/flags)
```

> 说明:Machinery Scope(Memory/Runtime)**主要不是渲染文本层**,而是"生产投影 + 施加过滤/决策"的机器。渲染进 LLM 的,主要是 Content Scope 的节点 + Director 的尾部指令。

---

## 6. Scope 与渲染的衔接(Priority/Compressibility 如何叠在 Scope 之上)

Composer 的工作流(概念性,非实现):

```
1. 组装 Scope 树              — 结构层:确定每个节点归属哪个 Scope、哪个尺度
2. 解析投影                   — Memory→Character/Scene Memory;Broadcast/Visibility→Perception
3. 为每个节点标注 (Priority, Compressibility)   — 渲染层:两轴独立标注
4. 按 Priority 打散重排为 U 形  — 头=P0/P1/P2 稳定锚点;中=可压缩上下文;尾=current input+director
5. 在 Token 预算内压缩 compressible 节点  — current_user_input 永不压缩
6. 渲染为 provider 输入
```

**U 形渲染(继承并归位 ESSENCE_SPEC §3.C,现明确为"渲染策略"):**
- **头部(高注意力·稳定锚)**:System Scope → World Scope → Character Core。跨轮稳定,利于强遵从与前缀复用。
- **中部(低注意力·可压缩)**:World 细节、Scene(env/memory/state)、Character State/Memory、Conversation recent、Runtime 摘要。
- **尾部(高注意力·紧贴生成)**:conversation_cue → **current_user_input(verbatim)** → director_directive → generation_policy。

**再次强调**:上面的"头/中/尾"是**按 Priority 打散后的结果**,不是 Scope 的顺序。Scope 树是归属,U 形是渲染。

---

## 7. Future Rust Constraints(在 ESSENCE_SPEC §4 之上补充)

1. **Scope 是顶层类型骨架**:RuntimeInput 用类型表达 Scope 树;层/子结构是 Scope 内部的嵌套,不得跨 Scope 平铺。
2. **三轴分离在类型层落地**:节点的 Scope(位置)、Priority、Compressibility 是三个独立标注,严禁一个推导另一个。
3. **Machinery 与 Content 分型**:Memory/Runtime 引擎是"生产者/过滤器"类型,Content Scope 节点是"被渲染"类型;引擎产物通过**投影**写入 Content,不得让 Content 直接依赖引擎内部。
4. **投影是显式步骤**:Character Memory / Scene Memory / Perception 都是"投影产物"类型,由引擎生成,不由角色/场景自己去拉。
5. **Runtime State 收紧**:只有全局会话状态进 Runtime;per-entity 状态归各自 Scope,用类型阻止误放。
6. **预留即占位 Scope 节点**:visibility/broadcast/director/scene_memory/perception 以占位节点/空 trait 存在,MVP 不实现逻辑,但 Scope 树已为其留位,未来接入不重构。

---

## 8. 对 MVP 基线的影响(在 ESSENCE_SPEC §5 之上修正)

- MVP 的 RuntimeInput **顶层必须是 Scope 结构**(System/World/Scene/Character/Conversation/User/Memory/Runtime),即使多数 Scope 在 MVP 里只有最小节点或空占位。
- MVP 实际填充:**System / Character(core+state)/ Conversation / User / Memory(character memory 最小闭环)**。
- MVP 占位不实现:**Scene(env/scene_memory/scene_state)/ World 细节 / Runtime(visibility/broadcast/director)/ Perception**。
- Composer 先实现"Scope 树 → 三轴标注 → U 形渲染"的最小管线;压缩算法仍 out-of-scope(只保证 current_user_input 不可压)。

---

## 9. 与 ESSENCE_SPEC 的关系(定位声明)

| 文档 | 地位 |
|---|---|
| **RUNTIME_INPUT_SCOPE_MODEL(本文)** | **基础结构**:定义 Scope 本体、三轴、投影命题 |
| ESSENCE_SPEC §3.B/§3.C | **降级为渲染策略**:Priority × Compressibility、U 形排序——现建立在本 Scope Model 之上 |
| ESSENCE_SPEC §3.A/§3.D/§3.E | 不变:角色卡三层、记忆职责四分、离线测试原则,均可直接嵌入对应 Scope(角色卡→Character Core;记忆四职责→Memory Scope) |

> 一句话:**ESSENCE_SPEC 抢救了"内容与原则";本文档给出了"承载它们的骨架"。Priority 不取代 Scope,Priority 站在 Scope 之上。**

---

*— RuntimeInput Scope Model 完 · 结构先于渲染,尺度先于优先级 —*
