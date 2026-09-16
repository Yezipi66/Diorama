# Diorama — Legacy 精髓规格 (ESSENCE_SPEC)
> TASK-SALVAGE-0001 交付物 · 语言无关的架构知识抽取,面向 Rust 重写
> 性质:知识抽取,**非**代码迁移 · 调性:简洁、有主张、实现无关
> 日期:2026-07-03 · 依据:已冻结的 legacy Python 实现全量通读

---

## 1. Executive Summary(执行摘要)

Legacy 项目最值钱的**不是代码,是它撞过的墙**。通读后,真正沉淀出四类可复用的领域知识:

1. **角色卡的三层可变性模型**(不可变核心 / 自适应接口 / 扩展层)——概念对,值得原样继承为设计骨架。
2. **输入编排的"完整入 composer,选择出 provider"契约 + `current_turn` 唯一不可压缩**——这是 legacy 后期最成熟的洞见,已经**半发现**了你现在要正式确立的 Priority × Compressibility 双维度模型。旧的问题**不是层数多**,而是职责边界糊、优先级没排、没考虑 LLM 注意力。
3. **外挂记忆的"存储记录 ≠ LLM 视图"分离**——v1 因为把用户原文当记忆存而失败,v2 用"归一化结构记录 + LLM 只看 keywords/summary"纠正。这个分离是记忆系统的地基。
4. **离线保证靠"进程内拦截网络原语 + 测试即证明"**——手法可复用,具体 monkeypatch 是 Python 实现细节,应丢。

**一句话主张**:继承 legacy 的**概念边界与踩坑教训**,丢弃它的**层编号、实现细节、embedding 选型、以及过重的流程文档**。Rust 重写应把这些"靠约定维持的边界"升级为"靠类型系统强制的边界"。

**一条必须记录的流程教训**:legacy 曾把语义召回失败(`career→store=0.022`)误归因为"ONNX 导出缺 pooling",事后证明 0.022 是原生模型分、与导出无关,真因是模型对"抽象↔具体"跨度弱 + 模板噪声。**教训不是"模型差",而是"选型未经独立验证就下结论、且归因链条错了没人拦"**。新版任何检索选型必须先有独立验证基线。

---

## 2. KEEP / REWRITE / DROP 矩阵

| # | Legacy 资产 | 判定 | 理由(一句话) |
|---|---|---|---|
| A1 | 角色卡三层结构(不可变核心/自适应接口/扩展层) | **KEEP** | 可变性分层是对的,直接作为 schema 骨架 |
| A2 | Layer1 具体字段(name/species/core_identity/core_personality/core_principles/role_anchors/seed_memories) | **KEEP-as-reference** | 字段清单是好起点,类型细节重定 |
| A3 | Layer2 relationship_state/posture 用"数值+语义 band"表达关系 | **KEEP-idea** | "数值+语义带"双表示很好,防止裸数字丢语义 |
| A4 | `dynamic_fields` 声明"哪些字段运行时可变、且存在卡外" | **KEEP** | 显式声明"可变字段存卡外"= 不可变/可变的干净切分 |
| A5 | PASS/WARN/FAIL 三级校验语义 | **KEEP-idea** | 分级校验思路好;Rust 里用类型+Result 表达 |
| B1 | "Complete to composer, selective to provider" 契约 | **KEEP** | legacy 最成熟的洞见,新版核心原则 |
| B2 | `current_turn` = 唯一不可压缩、verbatim、渲染为 final user message | **KEEP** | 直接印证你的 Non-Compressible 原则 |
| B3 | 固定 Layer 0–6 **编号** | **DROP** | 编号是死结构;改为语义化槽位 + 两维度属性 |
| B4 | 每层带 `compressible` 布尔标志 | **REWRITE** | 方向对,但要升级为 Priority × Compressibility 两个正交维度 |
| B5 | 由单个 composer 决定 include/omit/summarize/reorder | **KEEP-boundary** | composer 是唯一裁剪点,这个职责边界要保留 |
| C  | 注意力感知编排 | **NEW** | legacy 完全没有;见 §3.C,本任务新增强制项 |
| D1 | 记忆:存储记录 ≠ LLM 视图(LLM 只见 keywords+summary) | **KEEP** | 记忆系统地基,不可退让 |
| D2 | v1"存用户原文当记忆" | **DROP** | 已证明失败(transcript 碎片污染) |
| D3 | 记忆记录 schema(id/type/subject/keywords/summary/evidence/confidence) | **KEEP-as-reference** | 结构合理,字段可增删 |
| D4 | Extractor/Store/Retriever/Cache 四职责切分 | **KEEP** | 职责边界清晰,见 §3.D |
| D5 | embedding cache = sidecar(不污染 record schema) | **KEEP** | 优秀:读侧产物与领域记录解耦 |
| D6 | token+semantic hybrid 召回 + 三档合并 | **KEEP-idea** | 思路保留;阈值/rerank/模型全部重验 |
| D7 | 具体 embedding 模型(all-MiniLM ONNX)、阈值 0.35/0.6 | **DROP** | 选型未验证,明确 out-of-scope |
| E1 | 离线保证 = 进程内拦截 socket/urllib/hf + 测试证明 | **KEEP-principle** | 手法思想复用 |
| E2 | 具体 monkeypatch(替换 socket.socket 等) | **DROP** | Python 实现细节 |
| F1 | 几十个 TASK/REPORT/REVIEW + aider 历史 | **DROP** | 过重流程;新版三件套即可 |
| F2 | 隐式依赖(无 lockfile/venv) | **DROP** | Rust 用 Cargo.lock 天然根治 |

---

## 3. Architecture Principles(架构原则)

### Part A — 角色卡 Schema

**核心原则:按"可变性"分层,而非按"内容类型"分层。**

- **不可变核心(Immutable Core)**:身份本质,一旦定卡永不运行时改。含 `name`(唯一必填)、species、core_identity(一行身份)、core_personality、core_principles(不可违背的行为底线)、role_anchors、description、seed_memories(冷启动种子,**明确不是运行时记忆**)。
- **自适应接口(Adaptive Interface)**:定义"初始默认值 + 接口",**不是运行时状态本身**。关系用**数值+语义带**双表示(`{value:75, band:"cautious_warmth"}`),避免裸数字丢失语义。`roleplay_guidance` 是给 LLM 的自然语言行为指导。
- **扩展层(Extension)**:插件/视觉资产/兼容性/自定义容器,为未来系统(TTS/SD/规则)预留。

**三条硬边界(KEEP):**
1. **角色卡绝不承载运行时数据**(chat/event/chapter/长期记忆)。运行时状态存卡外。这是 legacy FAIL 级校验的核心。
2. **"哪些字段可变"必须显式声明**(`dynamic_fields`),且这些字段的**值存在卡外**。→ 不可变/可变的物理分离。
3. **seed_memories ≠ 记忆系统**。种子只做冷启动,不进外挂记忆管线。

**DROP**:字段的 Python 类型断言、`get_layer_N_schema()` 这类实现函数。

---

### Part B — 输入编排原则(最高优先级)

**Legacy 已确立、必须 KEEP 的原则:**

1. **完整入 composer,选择出 provider**:内部数据结构携带**全部**候选信息(字段完整、不预先丢弃);裁剪/摘要/重排**只发生在 composer 内部**。上游不得越权压缩。
2. **Current User Input 独立成槽 + verbatim**:它是**唯一不可压缩**输入,必须原文保留、渲染为最终 user message,**不得被 Recent Context Summary 替代**、不得在进 composer 前被改写/摘要/重组。
3. **External Memory(检索记忆)与 Recent Context(近期对话)是两个独立槽,不得混用**。前者是归一化知识,后者是对话流。
4. **composer 是唯一裁剪点**:include / omit / summarize / compress / reorder / 选择性渲染,全部且仅在此发生。

**Legacy 的失败诊断(GPT 定性,采纳):**
> 旧 Input Stack 的病**不是层数多**,而是:①职责边界不清晰;②优先级不明确;③未考虑 LLM 注意力机制。
> → 新版**允许保留甚至扩展层级数量**,但必须重构**层级职责**与**排序原则**,并废弃"Layer 0–6"这种纯序号结构。

**新版核心升级:Priority(优先级)与 Compressibility(可压缩性)是两个正交维度。**

> "重要"和"不可压缩"是两套独立的东西。一个槽位的注意力优先级,与它能否被压缩,互不决定。

| 槽位 | Priority(注意力) | Compressibility(可压缩性) |
|---|---|---|
| handshake_protocol | **P0** | **禁止压缩(Forbidden)** |
| rp_system_contract | **P0** | 允许压缩(Low) |
| response_policy | **P1** | 允许压缩(Low) |
| output_format_contract | **P1** | **禁止压缩(Forbidden)** |
| World Context / World Canon | **P1** | 允许压缩 |
| Character Core Identity | **P2** | 允许压缩(核心身份宜克制压缩) |
| **Current User Input** | **第二档(P3 级)** | **禁止压缩(Non-Compressible)** |
| Recent Context | 较低 | 允许(摘要化) |
| Memory Candidates | 较低 | 允许(压缩/裁剪) |
| Runtime State | 较低 | 允许(摘要化) |

**关键论断(必须写进实现约束):**
- **Current User Input 不是最高优先级**。最高优先级是稳定锚点 P0/P1/P2。
- 但 Current User Input **不可压缩**——这是**准确性要求,不是优先级要求**。压缩的本质目的是省 Token,**不得改变语义**;用户原话一旦被摘要就可能丢失意图/事实,故禁止。
- 压缩算法本身**不在本任务范围**,此处只确立"谁可压、谁不可压"的契约。

---

### Part C — 注意力感知编排(Attention-Aware Composition)【强制新增】

**前提事实:LLM 的注意力不是均匀分布的。** 长上下文中,**开头**和**结尾**的信息被利用得最充分,**中间**最容易被"淹没"(lost-in-the-middle)。因此编排顺序本身就是一种优先级信号,不能只按 Layer 序号排。

**采用 U 形编排模型(首尾锚定):**

```
输入位置:   [ 头部 ]······[ 中部 ]······[ 尾部 ]
注意力权重:   高          低           高
```

- **头部 = 稳定锚点(最高优先级,整段对话稳定不变)**
  - **P0 System Contract / Handshake Protocol**(RP 系统契约、通信握手协议)
  - **P1 World Context / World Canon**(世界观/世界设定)
  - **P2 Active Character Core Identity**(当前角色核心身份)
  - 理由:这三者是整个会话的"宪法",必须被稳定、强力地遵守,放头部锚定最合适;它们跨轮次不变,适合作为稳定前缀(未来还利于 KV-cache 复用)。
- **中部 = 上下文候选(较低优先级、可压缩)**
  - World 细节、Recent Context Summary、Memory Candidates、Runtime State 摘要。
  - 理由:这些是"支撑材料",丢一点细节不致命,放中部;且它们体量大、可压缩,正好吸收注意力洼地。
- **尾部 = 当前意图与生成控制(高注意力、紧贴生成点)**
  - **Current User Input(verbatim,不可压缩)**
  - **Director / Generation Policy**(未来:导演指令、发言约束、生成策略)
  - 理由:离生成 token 最近,模型对尾部最敏感;当前用户意图和"该怎么生成"必须被最强执行。

**推荐的 RuntimeInput 优先级排序草案(具体槽位序列):**

```
[头部 · 稳定锚点 · 高注意力]
  1. P0  system_contract / handshake_protocol
  2. P1  world_context / world_canon
  3. P2  active_character_core_identity

[中部 · 支撑上下文 · 可压缩 · 低注意力]
  4.     rule_context            (TRPG 规则,预留)
  5.     world_context_detail    (世界细节,可压缩)
  6.     external_memory_candidates (检索记忆,可压缩/可裁剪)
  7.     recent_context          (近期对话轮次,逐字;可压缩)
  8.     runtime_state / visibility_context (状态/可见性摘要,预留,可压缩)

[尾部 · 当前意图与生成控制 · 高注意力]
  9.     conversation_state_cue  (轻量,承接上文→当前)
 10. ★  current_user_input      (verbatim,禁止压缩)
 11.     director_directive      (导演指令,预留)
 12.     generation_policy       (生成策略/输出约束)
```

**Rationale 汇总:**
- 稳定的"宪法层"(1-3)放头 → 强遵从 + 前缀稳定。
- 大而软的"上下文层"(4-8)放中 → 吸收注意力洼地,且都是可压缩项,压缩省 Token 不伤准确性。
- 硬而近的"意图+控制层"(9-12)放尾 → 紧贴生成,current_user_input 作为唯一不可压缩项被最强执行。
- 广播/导演/世界观/规则均以**占位槽位**形式预留(4/8/11),MVP 不实现,但排序已为其留位,未来接入不需重排。

**槽位 7 的两级策略(2026-08-30 勘误):**
- 该槽位装的是**对话轮次的列表**(`Vec<ConversationTurn>`),**逐字**,不是一段摘要文本。
  它此前被写作 `recent_context_summary`,把"摘要"焊进了槽位身份里,与实现不符。
- 第一级 = **verbatim sliding window**:保最近 N 轮原话,更早的直接丢弃。已实现
  (`dio_core::window`)。丢弃是无声的——被切掉的轮次不在 prompt 里留任何痕迹。
- 第二级 = **rolling summary**:窗口之外的历史滚动摘要成一段文本。尚未实现。
  它需要一个压缩模型,且会把多轮揉成一段,故与第一级互补而非替代。
- 两级都发生在 composer 内,符合 §"composer 是唯一裁剪点"。store 只按窗口推导出的
  上界执行 LIMIT,不做策略。

---

### Part D — 外挂记忆架构

**第一原则(不可退让):存储记录 ≠ LLM 视图。**

- Legacy v1 因为把**用户原文**当记忆存而失败(LLM 看到的是 transcript 碎片,不是知识)。
- v2 纠正:**存储侧**是归一化结构记录;**LLM 侧**只看 `keywords + summary`,**永远看不到用户原文**。原文最多作为 `evidence.excerpt` 留证,不进入 LLM 视图。

**四职责切分(KEEP,语言无关契约):**

| 组件 | 输入 → 输出 | 拥有(owns) | 契约要点 |
|---|---|---|---|
| **Extractor** | 对话轮次 → 记忆候选(结构化) | 抽取逻辑 | 产出归一化候选,不做持久化;可多候选 |
| **Store** | 记忆候选 → 持久化 + id | 记录的真相与生命周期 | 幂等去重(归一化后判重)、分配 id、命名空间隔离 |
| **Retriever** | query → 排序后的候选集 | 召回与排序策略 | 同一 `k` 契约;token+semantic 合并去重;返回给 composer |
| **Cache(sidecar)** | 记录 id+内容哈希 → 向量 | 读侧派生产物 | **不写入 record schema**;写/更新时失效;损坏则优雅降级到无缓存 |

**关键边界:**
- **记忆记录 schema 是领域真相,embedding 是读侧派生物**。cache 作为 sidecar 存在,**绝不污染 record**。这样换 embedding 方案不动记录、不做迁移。
- **Retriever 返回候选,不做最终决定**。是否采纳、如何呈现,由 composer 决定(呼应 Part B:composer 是唯一裁剪点)。
- **写路径与读路径分离**:Extractor/Store 属写侧,Retriever/Cache 属读侧;读侧故障不得影响写侧durability。

**明确 out-of-scope**:embedding 模型、相似度阈值、rerank 算法——全部重验,不继承 legacy 数值。

**REWRITE 提示(留给 Rust)**:Retriever/EmbeddingBackend 应是**接口/trait**,embedding provider 走 adapter,便于离线 mock 与后续替换。

---

### Part E — 离线测试方法论

**可复用原则(KEEP):**

1. **离线是可测试的断言,不是口头承诺**:用测试**主动证明**"加载与查询全程零网络"。
2. **在最低层拦截网络原语**:测试期把底层网络入口(socket 层)替换为"一旦被调用即失败",从根上保证任何隐式网络访问都会让测试红掉——比在高层 mock HTTP 客户端更可靠。
3. **覆盖所有可能的出网路径**:不只拦 HTTP 客户端,还要拦底层 socket、以及模型库的自动下载入口(如 hub 下载),防止任一后门。
4. **拦截必须可靠还原**:测试结束务必恢复被替换的原语(用等价于 try/finally 的机制),避免污染其它测试。
5. **确定性优先**:需要向量时用预置/伪造后端,避免真实模型带来的不确定性,让测试可重复。

**DROP**:具体到 `socket.socket = blocked_socket`、`urllib.request.urlopen` 替换这类 Python 专有 monkeypatch 写法。

**Rust 映射提示**:通过 trait 注入网络/embedding 依赖,测试用"会 panic/返回 Err 的假实现"注入;或用 feature/构建时约束确保离线路径无网络 crate 被链接。

---

## 4. Future Rust Constraints(面向 Rust 的约束)

> 只给约束与方向,不做实现、不定目录、不选具体 crate。

1. **用类型系统强制 legacy 靠约定维持的边界**:
   - 角色卡"不可变核心 vs 可变字段"→ 用不同类型/所有权表达,可变字段的值物理上不在卡类型内。
   - `current_turn` 不可压缩 → 用类型保证它没有"被压缩/被摘要"的构造路径(而非运行时 `assert`)。
2. **Priority 与 Compressibility 是每个槽位的两个独立标注**,应在类型层面并存(如各自独立的 enum/字段),严禁用一个维度推断另一个。
3. **composer 是唯一裁剪点**:压缩/摘要/重排能力只暴露给 composer;其它模块拿到的输入结构应是"信息完整、不可自行裁剪"的。
4. **记忆:record 与 embedding-cache 分型**:record 是持久化领域类型;cache 是可丢弃的 sidecar 派生类型;二者不得互相嵌入。
5. **provider 与 embedding 走 trait/adapter**:LLM 与向量后端均为可替换接口,便于离线 mock 与跨设备一致。
6. **依赖锁定**:`Cargo.lock` 入库,`rust-toolchain.toml` 钉版本 —— 从根上杜绝 legacy 的"隐式依赖、换机就炸"。
7. **预留而不实现**:visibility/director/world/rule/profile-image 以占位槽位/空 trait 形式存在,编排顺序已为其留位,MVP 不落逻辑。

---

## 5. Recommended MVP Baseline(建议的 MVP 基线)

**MVP 目标**:一个严格、可测试、可回放的 **Rust-first CLI 单角色 RP runtime**。

**MVP 必做(源自本 spec 的 KEEP 项):**
1. **角色卡**:三层可变性 schema(A1/A2/A4),含"不可变核心 vs 卡外可变字段"物理分离与 PASS/WARN/FAIL 校验思想。
2. **RuntimeInput + Composer**:语义化槽位(废编号),每槽带 Priority × Compressibility 两维标注;composer 为唯一裁剪点;`current_user_input` 独立槽、verbatim、不可压缩。
3. **注意力感知编排**:实现 §3.C 的 U 形排序草案(头锚点/中上下文/尾意图),含 director/world/rule 占位槽。
4. **外挂记忆最小闭环**:Extractor→Store→Retriever→Cache 四职责;存储记录 vs LLM 视图分离;sidecar cache。**检索选型先用可 mock 的接口 + 一个待验证基线**,不锁定模型。
5. **Recent Context Summary 最小闭环**:与 External Memory 严格分槽。
6. **LLM provider adapter**:trait 抽象,先走 HTTP/API。
7. **对话 loop(CLI)** + **fixture 测试** + **golden/回放测试** + **离线保证测试**(§3.E 原则)。

**MVP 不做(预留占位即可)**:完整广播、完整导演、完整世界观、TRPG 规则、TTS、SD、一键车卡、任何前端。

**MVP 只预留接口**:visibility_context / director_directive / world_context / rule_context / profile_image。

**给检索选型的强制前置**(源自 §1 教训):任何 embedding/召回方案落地前,必须先有**独立验证基线**证明其在"抽象↔具体"召回上可用(如 career→occupation→store 一类),严禁重演 legacy"未验证即下结论 + 归因错误无人拦"的流程事故。

---

*— ESSENCE_SPEC 完 · 传递的是领域知识与踩坑教训,不是遗留代码 —*
