# HaremCore — System Scope / Handshake Protocol 规格(A1)

> TASK-SALVAGE-A1A2 · 语言无关 · 有主张 · 实现无关 · 日期:2026-07-04
> 归属:System Scope(Meta,非虚构)· 见 RUNTIME_INPUT_SCOPE_MODEL §5 行 140-144
> 姊妹文档:INPUT_COMPOSER_CONTRACT.md(A2)· **两份共享第 8 章 Joint Invariants**
> ⚠️ 字段名一律**参考,不定死**;本文是 spec 蓝图,不是最终实现细节。

---

## 1. Executive Summary

**System Scope 是 RuntimeInput 的元层(Meta),非虚构。** 它承载"游戏与通信本身的规则"——不是故事世界的内容,而是 runtime 与 LLM 之间的契约。它是**最稳定**的一档,是 U 形头部的 **P0 锚点**,跨轮几乎不变,利于强遵从与前缀缓存复用。

**一句话定位:**
```
System Scope 回答:"我们在玩什么游戏、按什么协议通信、系统的硬边界在哪。"
它不回答:世界是什么(World)、角色是谁(Character)、用户说了什么(User)。
```

**四个子节点**(宪法已给,本文深化职责/边界/压缩性):
`handshake_protocol` / `rp_system_contract` / `response_policy` / `output_format_contract`。

**最关键的主张:强指导只归此处,且 MVP 默认克制。**
HaremCore 并非完全没有强指导,但强指导**只能**归 System Scope / Handshake,不归 Character Card / Cold Start / Memory。用户本人排斥 SillyTavern 式强 guidance,因此 MVP 默认**最小、显式、克制**。

---

## 2. 定位与三重边界(System vs World vs Character)

这是 A1 最重要的划界工作。三者极易混淆,legacy L0 就因混杂而膨胀。

| 维度 | System Scope | World Scope | Character Scope |
|---|---|---|---|
| 层性 | **元层(非虚构)** | 虚构·世界尺度 | 虚构·角色尺度 |
| 回答 | 游戏/通信的规则 | 世界观/设定/世界规则 | 角色是谁/性格/原则 |
| 稳定性 | 最稳定(P0) | 较稳定(P1) | 核心稳定(P2)/状态可变 |
| 举例 | "这是 RP 会话,单角色,输出中文,不出戏" | "这是架空中世纪王国,魔法存在" | "她叫 X,傲娇,绝不背叛盟友" |
| 归属键 | 全局会话 | world_id | character_id |

**划界铁律:**
```
System = 关于"游戏本身"的规则(元层)。
World  = 关于"故事世界"的事实与规则(虚构层)。
Character = 关于"某个角色"的身份与原则(虚构层·角色尺度)。
```

**判定启发式**(某条信息该进谁):
- 换一个世界观,它还成立吗?成立 → System(如"输出格式""不出戏")。
- 换一个角色,它还成立吗?成立且属虚构 → World。
- 只对这个角色成立 → Character。

> 反例警示:"角色绝不使用现代词汇"看似 System,实则依赖 World 设定(中世纪),应归 World 或 Character,不归 System。System 只放**与虚构内容无关**的规则。

---

## 3. 四个子节点(职责 · 边界 · 压缩性 · 优先级)

### 3.1 handshake_protocol(握手协议)
**职责**:runtime 与 LLM 的"开场握手"——声明这是什么会话、按什么协议通信、系统身份、能力与硬禁区。
**声明什么**:
- RP 模式声明(如:单角色扮演会话)。
- 系统身份(runtime 是编排者,LLM 是表演者)。
- 通信协议(输入如何组织、期望什么形态的输出)。
- 能力/禁区(硬边界:不越权改系统状态、不伪造记忆等)。
**为何 P0**:跨轮几乎不变 → 稳定锚点 → 强遵从 + 前缀缓存复用。
**压缩性**:**不可压缩 / 极低压缩**(P0 锚点,压缩会损遵从与缓存复用)。
**优先级**:P0,U 形最头部。

### 3.2 rp_system_contract(RP 系统契约)
**职责**:RP 系统级不可违背的规则,区别于 World 规则与 Character 原则。
**举例**:出戏边界、元指令处理规则、system/user/character 角色不混淆、runtime 拥有状态真相权(呼应 MEMORY_SCOPE "system owns memory state")。
**边界**:只放**系统级**契约;世界规则 → World;角色原则 → Character。
**压缩性**:低压缩(稳定契约)。
**优先级**:P0,紧随 handshake。

### 3.3 response_policy(回复策略)
**职责**:回复的系统级策略——**注意与尾部 generation_policy 划界**(见 §4)。
**归此处(System·稳定)**:视角约定(第几人称)、是否允许出戏、语言(如输出中文)、系统级风格底线。
**归尾部 generation_policy(Composer 尾部·每轮可变)**:本轮长度上限、temperature 类生成控制、本轮特定生成指令。
**压缩性**:低压缩。
**优先级**:P0/P1 头部(稳定部分);每轮可变部分下放到尾部 generation_policy。

### 3.4 output_format_contract(输出格式契约)
**职责**:输出的**结构**契约——是否结构化、是否分段、是否带元信息、纯文本还是带标记。
**边界**:
- 与 `director_directive` 的关系:format 定"长什么样",director 定"这轮谁说/说什么方向"——正交。
- 与 `generation_policy` 的关系:format 定结构,policy 定生成参数。
**压缩性**:不可压缩(格式契约被压坏会导致解析失败)。
**优先级**:P0/P1;若结构契约需紧贴生成,可在尾部**重述**(不搬移,可镜像强调)。

---

## 4. Response Policy vs Generation Policy 边界(必须划清)

这是 A1↔A2 的接缝,单列强调:

```
System.response_policy  = 稳定的、跨轮的、系统级的回复约定(头部 P0/P1)。
  例:第三人称、输出中文、不出戏、系统风格底线。

generation_policy       = 每轮可变的、紧贴生成的控制(A2 尾部)。
  例:本轮长度上限、生成参数、本轮特定指令。
```

**原则**:凡"跨轮稳定"归 System.response_policy(头部);凡"每轮可变/紧贴生成"归尾部 generation_policy。二者可有**语义重述**(如格式在头尾各强调一次),但**归属不同、优先级标注不同**。

---

## 5. 强指导的唯一归属地(核心主张)

**铁律(呼应宪法 + MEMORY_SCOPE_SPEC §13):**
```
若系统需要强指导,只能放 System Scope / Handshake Protocol。
不放 Character Card。不放 Cold Start。不放 Memory。
```

**MVP 克制原则(用户排斥 ST 式强 guidance):**

MVP System Scope **应包含**:
- runtime / RP 模式握手;
- Scope 边界原则(不混淆 System/World/Character/User);
- 不把 memory 当 current input;
- 不把 cold_start 当长期记忆;
- 基础 response / output contract。

MVP System Scope **不应包含**:
- 大段 ST 式 character guidance;
- 强模板化 roleplay 指令;
- extensive example dialogue;
- always/never 风格的角色表演规则。

> 强指导模块**可以预留**(接口留位),但默认**最小、显式、克制**。启用与否是显式决策,不是默认铺满。

---

## 6. Legacy 抢救(targeted · KEEP / REWRITE / DROP)

> 本轮**不逐行深挖** input_stack.py;只做定向抢救(按对齐口径)。

| legacy 元素 | 判定 | 说明 |
|---|---|---|
| "系统契约与 current input 分离" | **KEEP** | 系统层不得与当前用户输入混淆——升级为 Joint Invariant(§8) |
| "system/user/character 角色不混淆" | **KEEP** | 纳入 rp_system_contract |
| Layer 编号(L0=system 等) | **DROP** | 改用 Scope,不用层编号 |
| System 层混杂 response/format/世界规则 | **DROP** | Scope 混杂是 legacy 病根;本文按子节点+三重边界拆开 |
| legacy 代码结构/实现细节 | **DROP** | 新架构以 Scope Model 为主,legacy 只提供教训 |

**原则**:新架构以 Scope Model 为主导,legacy 只提供证据与教训,不再反向主导新设计。

---

## 7. Future Rust Constraints(约束,不实现)

- System Scope 建模为**独立类型**,与 World/Character/User 类型**不可互相赋值**(类型层防混淆)。
- 四子节点各自成型;`handshake_protocol` 与 `output_format_contract` 标注为**不可压缩**(见 A2 三轴)。
- 强指导字段设为**可选(Option)+ 默认空/最小**,启用需显式。
- System Scope 每个节点携带 `(Priority, Compressibility)` 标注位,供 Composer 消费(三轴独立,不推导)。
- 压缩算法、prompt 文本、tokenizer 选择均 **out of scope**。

---

## 8. Joint Invariants(A1 ∩ A2 · 两份文档共享 · 逐字一致)

> 本章在 SYSTEM_SCOPE_SPEC 与 INPUT_COMPOSER_CONTRACT 中**完全相同**。任何一份修改必须同步另一份。

```
JI-1  System Scope 是 P0、非虚构(Meta)、跨轮稳定,位于 U 形头部。
JI-2  current_user_input 优先级第二档,但【不可压缩】,独立槽位、逐字保留,位于尾部。
JI-3  三轴正交:Scope(结构/归属)、Priority(注意力)、Compressibility(可压缩性),
      严禁任一轴推导另一轴。
JI-4  Scope = 结构;Priority × Compressibility = 渲染。Composer 是二者间的翻译器,
      会按 Priority 把 Scope 树【打散】重排为 U 形。
JI-5  强指导只归 System Scope / Handshake;不归 Character Card / Cold Start / Memory;
      MVP 默认最小、显式、克制。
JI-6  Director 与 Composer 是不同层次:Runtime/Director decides(谁说话),
      Composer renders(决定之后喂什么输入)。Director 属 Runtime Scope/Machinery,
      发生在 Composer 之前;Composer 只消费其结果(director_directive/active_speaker)。
JI-7  System / World / Character / User 四者边界清晰,不得互相混淆;
      memory 不得当 current input;cold_start 不得当长期记忆。
JI-8  Spec 可以完整,MVP 必须克制:接口可预留,世界模型以后再做,先把单角色跑顺。
      未实现节点以 placeholder / empty slot 存在,不得假装实现。
```

---

## 9. MVP 基线(System Scope 落地)

**MVP 实际填充(最小)**:
- `handshake_protocol`:最小 RP 模式握手(单角色会话声明 + 系统身份 + 基础通信协议)。
- `rp_system_contract`:最小系统契约(不出戏边界、角色不混淆、runtime 拥有状态真相权)。
- `response_policy`:基础回复约定(语言/视角/不出戏)。
- `output_format_contract`:基础输出结构(MVP 可为纯文本 + 最小结构)。

**MVP 预留但不实现**:强指导模块、复杂 output schema、多角色系统契约。以 placeholder 存在,不假装实现。

**验收要点**:
1. System vs World vs Character 边界清晰(§2)。
2. 强指导归属 + 克制原则明确(§5)。
3. response_policy vs generation_policy 划清(§4)。
4. 四子节点职责/压缩性/优先级各就位(§3)。
5. Joint Invariants 与 A2 逐字一致(§8)。
6. 与三宪法文档零冲突。

---

## 10. 定位声明

| 文档 | 关系 |
|---|---|
| RUNTIME_INPUT_SCOPE_MODEL | 本文细化其 System Scope(§5 行 140-144);System 是 P0 头部锚点 |
| INPUT_COMPOSER_CONTRACT(A2) | 姊妹文档;Composer 消费 System Scope 作为 U 形头部;共享 §8 Joint Invariants |
| MEMORY_SCOPE_SPEC_v3 | 强指导归 System 不归 Memory;runtime owns state 与 rp_system_contract 呼应 |
| CHARACTER_CARD_SPEC | 强指导不归 Character Card / Cold Start;三重边界与之对齐 |

---

*— System Scope Spec (A1) 完 · System 是关于"游戏本身"的元层规则,P0 稳定锚点;强指导只归此处,MVP 克制 —*
