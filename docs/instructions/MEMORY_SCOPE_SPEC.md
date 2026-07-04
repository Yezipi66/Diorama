# HaremCore — Memory Scope 规格(修订版 v3)
> TASK-SALVAGE-0004 · REVISED · ESSENCE_SPEC §3.D 的正式细化 · 语言无关、有主张、实现无关
> 日期:2026-07-03 · 归属:Memory Scope(Machinery)· 见 RUNTIME_INPUT_SCOPE_MODEL §2.2/§3
> v2 修订依据:GPT 评审 NEEDS REVISION(10 点反馈)——核心新增**双路径写入模型**与 **slash forced memory** 正式定位。
> v3 增补:**MVP 术语澄清 + character_id 按角色隔离**(§7.3)——memory=Character Memory;Scene_memory 单独命名;召回绑定 active_character_id;严禁全局共享记忆池。
>
> ⚠️ 两条诚实声明:
> 1. **legacy 记忆系统整体是半成品**;本文抢救的是**契约与教训**,不是可复用成品。
> 2. **本文是 salvage/spec 材料,不是最终实现细节**;字段名一律**参考,不定死**。

---

## 1. Executive Summary

Memory Scope 是 **Machinery Scope(引擎)**:它不直接渲染成大块文本,而是一个子系统,**产出投影**到 Content Scope——Character Memory(角色尺度)、Scene Memory(场景尺度)、以及未来的 World/Relationship 记忆。

**新版最核心的设计升级**:记忆写入分**两条路径**,遵循两条不同的主权原则:

| 路径 | 触发 | 主权原则 |
|---|---|---|
| **A. Lazy Auto Memory** | 普通对话 | **LLM proposes, system decides.**(懒、严、少写) |
| **B. User-Forced Slash Memory** | `/mem` `/remember` 等 slash 命令 | **User commands, system structures and records.**(用户主权,默认写入) |

> HaremCore 是 **AI-RP runtime,不是客观事实数据库**。用户应有权通过显式命令**修正、补设定、回溯关系、注入世界事实**。slash memory 代表**用户主权**,不是 LLM proposal。

**legacy 真实状态一句话**:写侧(extractor→pipeline→store)搭了骨架和防污染护栏,但只跑通最窄一条路(user 命名空间、fact-only、单主体、**仅 Lazy 路径**);读侧选型**从未验证**;关系/角色全局/场景记忆、多主体归因、**slash 强制写入**全部 DISABLED / RESERVED / 未实现。

**三样最值钱的抢救物**(全部保留并强化):
1. 铁律 `LLM proposes, system decides, system owns`(现明确为**仅 Lazy 路径**的原则)。
2. **存储记录 ≠ LLM 视图**(v1 存原文失败的教训)。
3. **subject_ref 归因教训**:语法主语 ≠ 事实主体;归因错误比检索错误更致命。

---

## 2. Legacy 成熟度地图(诚实评估)

| 组件 | legacy 状态 | 成熟度 | 抢救判定 |
|---|---|---|---|
| Extractor(抽取提议) | prompt 模板 + noop 惰性 + durable/transient 分类 | 🟡 半成品(质量未验证) | KEEP-概念 |
| Write Pipeline(策略决策) | LLM提议→解析→策略门→决策;近似原文/不安全措辞拒绝;双护栏 | 🟢 相对成熟(仅 Lazy 路径) | KEEP-契约 |
| Store(持久化) | JSON存储,幂等去重,version,in-place update | 🟢 相对成熟(仅 fact-only) | KEEP-契约 |
| Retriever(召回) | token + semantic 三档合并 | 🟡 结构在,**选型未验证** | KEEP-思路,DROP-选型 |
| Embedding + Cache | ONNX backend + sidecar cache | 🔴 **选型失败**(0.022);cache 设计好 | DROP-模型,KEEP-cache |
| memory_contract(常量真相源) | 主体宏/类型/目录共享常量 | 🟢 好实践 | KEEP-思想 |
| Namespace | 仅 user;character-global/relationship 未实现 | 🔴 草案(No storage scoping) | REWRITE(§7) |
| Relationship Memory | schema 有类型但策略层强制拒绝 | 🔴 DISABLED in MVP | REWRITE-future |
| subject_ref / stated_by | schema 保留 hook,无 consumer 读取 | 🔴 RESERVED,未实现 | REWRITE→law(§8) |
| Scene Memory | 完全没有 | ⚪ 不存在 | NEW |
| **Slash forced memory** | forced 接口保留但**CLI 未接线,视为 deferred 包袱** | 🔴 **legacy 当包袱丢弃(判断错误)** | **REWRITE→正式能力(§4-6)** |
| Provenance / revision | 仅 evidence.excerpt + confidence + version | 🟡 不足 | REWRITE-补强(§9) |

> 图例:🟢相对成熟 · 🟡半成品 · 🔴草案/禁用 · ⚪不存在
>
> **重要纠正**:legacy 把 forced write 当 deferred 包袱丢弃——这个判断**只适用于旧实现,不适用于新版**。新版 slash forced memory 是**一等能力**,见 §4。

---

## 3. 核心原则(KEEP · 语言无关)

### 3.1 双主权铁律(本次升级为两条)
```
Lazy Auto Memory :  LLM proposes.  System decides.  System owns state.
User-Forced Slash:  User commands. System structures and records.
```
- Lazy:LLM 只输出**提议**,系统**策略层**是唯一决策者,拿不准就 noop。
- Slash:用户**显式授权**写入,系统不做"值不值得记/是否真发生过"的价值判断,但仍负责结构化、归属、版本、溯源、安全。

### 3.2 存储记录 ≠ LLM 视图(不可退让)
- **存储侧**:归一化结构记录(含 provenance/revision,见 §9)。
- **LLM 侧**:只见 `keywords + summary`,**永不见用户原文**;原文进 `source_excerpt` 留证审计,不进 LLM 视图。

### 3.3 惰性偏置——**仅约束 Lazy 路径**
- Lazy:拿不准就 noop;问候/提问/舞台动作 → noop;弱置信 → noop;瞬时事实 → 永不存储。`Memory write is expensive. When uncertain, do not write.`
- **Slash 路径不受惰性偏置约束**:默认写入(见 §5)。

### 3.4 写读分离 / 故障隔离
- 写侧(Extractor/Pipeline/Store)与读侧(Retriever/Cache)分离。
- 读侧故障(cache 损坏 / embedding 不可用)**不得影响写侧 durability**;应优雅降级(退回 token 召回)。

---

## 4. Slash Forced Memory — 正式定义(NEW · 新版一等能力)

**定位**:`/mem ...` / `/remember ...` 后接自然语言,是 **User-Forced Memory Write Command**——用户显式授权系统写入记忆。

**示例:**
```
/mem 你忘了吗?我们已经是41年的夫妻了
/remember 我们其实从小就认识
```

**它不是什么:**
- 不是普通聊天内容(不进 Lazy 抽取的普通判定)。
- 不是 LLM proposal(是用户命令)。
- 不应因"系统不确定是否真发生过"而被拒绝——**用户可写入设定性、回溯性、关系性、世界观性事实**。

**主权原则:`User commands, system structures and records.`**

---

## 5. 双路径对照(A. Lazy vs B. Slash)

| 维度 | A. Lazy Auto Memory | B. User-Forced Slash Memory |
|---|---|---|
| 触发 | 普通对话,默认较难触发 | slash 命令显式触发 |
| 主权 | LLM 提议 → 系统决定 | 用户命令 → 系统结构化记录 |
| 触发门(trigger gate) | 需通过(是否自然触发) | **绕过** |
| 价值门(value gate) | 需通过(是否够有价值) | **绕过** |
| 历史校验(是否真发生过) | 隐含影响 | **绕过**(允许 retcon/设定) |
| 置信门(confidence) | 弱则 noop | **绕过**(confidence=user_asserted) |
| 默认结果 | **默认 noop** | **默认写入** |
| subject_ref | 拿不准 → fail closed noop | 用户明确声明 → 尊重用户设定 |

**核心口诀:**
```
普通路径:懒、严、少写。
slash 路径:用户主权、默认写入、系统结构化。
```

---

## 6. Slash 绕过"价值判断",但**不得**绕过基础系统处理

> "强制写入" ≠ 完全无校验直写库。slash 绕过的是**普通懒记忆的价值/触发门**,但必须保留**基础系统处理**:

slash **绕过**:自然触发判断、价值判断、"系统是否认为该记"、"历史是否已发生"、普通提取置信度。

slash **必须保留**(6 项基础处理):
1. **结构化解析**:自然语言 → memory record / revision。
2. **subject_ref / scope 归属**:判定是 user fact / relationship / character / scene / world memory。
3. **provenance / source 记录**:必须标记为 slash 强制写入(见 §9)。
4. **version / revision**:覆盖/修正/补充旧记忆时形成 **revision**,而非无痕覆盖。
5. **conflict handling**:与旧记忆冲突时记录为 override / retcon / conflict resolution,不能简单吞掉。
6. **安全 + 格式校验**:不得成为无边界写库入口;拒绝空内容/损坏结构/无法落库内容。

**一句话**:**用户拥有写入主权;系统负责结构化、归属、版本、溯源与安全边界。**

---

## 7. Source Type 分类(NEW)+ 命名空间按尺度重组

### 7.1 来源类型(source_type,至少区分以下)
| source_type | 含义 | 典型 write_mode / confidence |
|---|---|---|
| `observed_from_dialogue` | 系统从对话**观察**到 | auto / observed |
| `extracted_from_dialogue` | 系统从对话**抽取**并归一化 | auto / extracted-confidence |
| `user_forced` | 用户 slash 显式写入的事实/设定 | forced / user_asserted |
| `user_retcon` | 用户 slash 回溯/修正设定(可能覆盖旧记忆) | forced / user_asserted |
| `system_imported` | 系统导入(如角色卡 seed、外部导入) | imported |

> 关键区分:slash 写入的内容**不是系统"观察到"的客观事实**,而是**用户显式声明/设定**的事实。source_type 必须如实反映这一点。

### 7.2 命名空间 → 按 Scope Model 尺度重组
| 记忆类别 | legacy 状态 | 新版归属 |
|---|---|---|
| 用户事实(user facts) | ✅ 唯一实现 | Character Memory(角色对用户的认知) |
| 角色全局记忆(character-global) | 🔴 Future, dropped | Character Scope(角色自身经历,跨场景携带) |
| 关系记忆(relationship) | 🔴 DISABLED | Character Scope(关系连续性)——未来启用;**slash 可强制写入** |
| 场景记忆(scene memory) | ⚪ 不存在 | Scene Scope(NEW),锚定不携带 |
| 世界事实(world memory) | ⚪ 不存在 | World Scope(NEW),**slash 可注入** |
| 多主体归因(external:uncle 等) | 🔴 RESERVED | Extractor subject_ref 一等公民(§8) |

**原则**:存储机器统一在 Memory Scope;记忆内容按主体尺度投影到 Character / Scene / World。呼应"引擎住 Machinery,投影落 Content"。

### 7.3 MVP 术语澄清 + 按角色隔离(NEW · 防污染核心约束)

**MVP 术语约定:**
- **`memory` = Character Memory**(MVP 默认语义)。当本文与后续 TASK 未加限定词直说 "memory" 时,一律指**角色记忆**。
- **`Scene_memory` / `Scene Memory`** = 场景记忆,**必须单独命名**,作为未来 **Scene Scope** 的独立能力**预留但不实现**;**不得混入普通 memory 概念**。

**角色身份键(character_id):**
- 每名角色必须拥有**稳定唯一 ID**,作为**角色资产(Card)、角色状态(State)、角色记忆(Memory)三者之间的核心关联键**。
- 概念(字段名参考,不定死):`character_id` / `card_id` / `memory_namespace`(或 `character_memory_namespace`)。
- 与 CHARACTER_CARD_SPEC 对齐:角色卡侧已补充每卡独立 ID,本文的 `character_id` 即引用同一身份键。

**七条隔离原则(硬约束):**
```
1. Character Card   按 character_id 隔离。
2. Character Memory 按 character_id 隔离。
3. 不同角色之间的 memory 默认不得互相读取(无全局共享)。
4. 记忆召回必须显式绑定 active_character_id(见 §12 Retriever 契约)。
5. MVP 阶段不得出现"全局共享角色记忆池"。
6. Scene Memory 若未来实现,使用独立 scene_id / scene_memory namespace,
   不得混入 character memory。
7. Relationship Memory 若未来实现,须明确绑定到 character_id 还是
   relationship edge(如 (user_id, character_id)),不得模糊归入全局 memory。
```

> **这是防止 memory contamination 的核心约束。** 角色卡分角色,角色记忆也必须分角色;召回时若不绑定 `active_character_id`,即视为契约违规。

---

## 8. subject_ref 归因(硬约束 · 区分两路径)

**这是 legacy 最深的坑,也是 career→store 灾难的真正上游。**

- 现象:用户说 "my **uncle** runs a store"。summary 语法主语是 `{{user}}`,但事实**关于叔叔**。
- legacy 缺陷:把"语法主语"当"归属主体" → "uncle's store" 错误归因成 **user 属性** → 问 career 召回成 "my job"。
- legacy 事后正确认识(**只写在文档,未实现**):subject_ref 是 extractor **一等分类**,不从 summary 宏解析;拿不准 → noop(fail closed);绝不默认归 user。

**新版硬约束(KEEP-as-law):**
```
1. 事实主体(subject_ref)必须由 Extractor 显式分类,不得从语法主语推断。
2. 语法主语(summary 里的 {{user}}/{{char}} 宏) ≠ 事实归属主体。
3. stated_by(谁说的) ≠ subject_ref(关于谁),两个独立维度。
4. [Lazy 路径] 无法确定主体 → noop(fail closed),严禁默认归因给 user。
5. [Slash 路径] 用户明确声明主体/关系/世界事实 → 尊重用户显式设定,
   并记录 source_type=user_forced|user_retcon, write_mode=forced,
   confidence=user_asserted。
```

**两路径的分野:**
```
普通路径不确定 → noop(fail closed)。
slash 路径明确声明 → 结构化写入(尊重用户主权)。
```

> **归因错了,再强的 embedding 也只会精准地召回错误记忆。** 归因正确性优先于检索强度。

---

## 9. Provenance / Revision(REWRITE-补强 · 基本溯源必须成为正式设计)

新版不需要企业级审计,但每条 memory record / revision **至少要能回答**:
- 这条记忆从哪来?哪一轮写入的?用户原话是什么?
- 是普通抽取,还是 slash 强制写入?
- 更新了哪些信息点?是否覆盖/修正了旧记忆?
- 当前是第几个版本?是谁/什么机制创建的?

**必须承载的概念(字段名参考,不定死):**
| 概念 | 作用 |
|---|---|
| `record_id` | 记忆记录唯一标识 |
| `current_version` / `revision_id` | 版本与修订链 |
| `source_turn_id` / `source_message_id` | 溯源到具体轮次/消息 |
| `user_original_text` / `source_excerpt` | 用户原话(留证,**不进 LLM 视图**) |
| `extracted_information_points` | 本次更新了哪些信息点 |
| `write_mode` | auto / forced |
| `source_type` | §7.1 五类 |
| `write_reason` | 写入原因 |
| `created_at` / `created_by` | 时间与创建机制 |
| `conflict_or_revision_reason` | override / retcon / conflict 的原因 |

> 重点不是字段名,而是 **provenance / revision / source linkage 必须成为正式设计的一部分**,尤其区分 auto 与 forced、记录 revision 链而非无痕覆盖。

---

## 10. Lazy Memory 升级为完整策略系统(REWRITE)

legacy 的 Lazy Bias 只停在 extractor prompt 层面的偏置;新版应定义为**完整策略系统**,至少四层:

### 10.1 Trigger Policy(触发)
- 普通对话何时生成 memory proposal?何时直接 noop?
- **slash command 如何强制触发**(绕过普通 trigger)?

### 10.2 Proposal Policy(提议)
- Extractor LLM 如何生成候选?是否允许多 proposal?
- 如何标记 durable / transient?如何处理 subject_ref?

### 10.3 Validation Policy(校验)
- **普通路径**需判断:novelty(新颖性)、value(价值)、duplicate(去重)、conflict(冲突)、subject_ref(归属)、safety(安全)、provenance(溯源)。
- **slash 路径**需说明:绕过哪些普通门槛(value/trigger/history/confidence)、保留哪些基础校验(§6 的 6 项)。

### 10.4 Write / Update Policy(写入)
说明何时:`create` / `update` / `revision` / `override` / `retcon` / `conflict`。

**核心原则:**
```
普通路径:懒、严、少写。
slash 路径:用户主权、默认写入、系统结构化。
```

---

## 11. Semantic Retrieval(保持诚实 · 不假装完成)

legacy semantic retrieval **尚未真正完成**(0.022 失败,选型未验证)。**新版不假装它已实现或已验证。**

- **不继承**:embedding 模型、阈值、rerank、legacy 召回结果。
- **只继承**:external memory 思想、retriever 职责边界、sidecar cache、token+semantic hybrid 的**方向**。
- **MVP 建议**:保留 `retriever trait/interface` + `token baseline` + `semantic backend placeholder/mock`;**semantic retrieval validation 单独立项**。
- **强制前置**:任何 embedding/召回方案落地前,必须过**独立验证基线**,且覆盖**归因正确性**(验证 "uncle's store" 不污染 "user's career"),不只看相似度分数。

---

## 12. 五职责契约(KEEP · 补全 Pipeline)

| 组件 | 输入 → 输出 | 拥有 | 契约要点 |
|---|---|---|---|
| **Extractor** | 对话轮次 + 现有记忆 → 提议(可多个) | 抽取与归一化 | 只提议不持久;默认 noop;durable/transient;subject 归因 |
| **Write Pipeline** | 提议(或 slash 命令) → 决策 | **策略与护栏 + 双路径分流** | Lazy:value/trigger 门;Slash:绕价值门但保 §6 基础处理;系统决定 |
| **Store** | 已接受决策 → 持久化 + provenance | 记录真相与生命周期 | 幂等去重、id、version/revision 链、命名空间隔离、溯源落库 |
| **Retriever** | query **+ active_character_id** → 排序候选集 | 召回与排序 | **召回必须显式绑定 `active_character_id`,只在该角色命名空间内检索(§7.3)**;同 k 契约;token+semantic 合并去重;返候选给 Composer(不裁剪) |
| **Cache(sidecar)** | 记录 id+内容哈希 → 向量 | 读侧派生物 | 不写入 record schema;写/更新时失效;损坏则降级 |

**投影职责**:Store 记录按尺度投影 → Character Memory / Scene Memory / World Memory。

---

## 13. 强指导模块定位(补充 · 边界澄清)

- HaremCore 并非完全没有强指导模块;**若需强指导,应放在 System Scope / Handshake Protocol**,不放在 Character Card / Cold Start / Memory。
- 用户本人相对**排斥 SillyTavern 式强 guidance**,默认设计应克制。
- **Memory 系统不承载强指导**:它只负责**记录、更新、召回、投影**事实/设定/关系连续性。

---

## 14. 对 MVP 的影响

- 记忆做**最小闭环**:五职责各一最小实现,主做 **Character Memory(user 事实)**。MVP 语境下 "memory" 即 **Character Memory**;`Scene_memory` 单独命名,预留不实现(§7.3)。
- **按 character_id 隔离**:Character Card / State / Memory 共用同一 `character_id` 关联键;**记忆召回必须绑定 `active_character_id`**;MVP 严禁"全局共享角色记忆池"(§7.3 七条)。
- **两条写入路径都要有最小实现**:Lazy(默认 noop 的普通路径)+ **Slash `/mem`(默认写入 + §6 基础处理)**。slash 是新版一等能力,MVP 不缺席。
- **必须带 subject_ref fail-closed 归因逻辑**(§8)——防重演 career→store,不能省。
- **provenance 最小集**必须落库:至少 `record_id / version / source_turn_id / source_excerpt / write_mode / source_type / created_at`。
- Scene/World/关系/角色全局记忆、多命名空间:预留 Scope 位置,**不实现**。
- Semantic retrieval:trait + token baseline + mock placeholder;**不假装完成**,validation 单独立项。

---

## 15. 修订版结论(对齐 GPT 反馈第 10 点)

1. Memory Scope 是 **Machinery Scope**。
2. legacy memory 是**半成品**,当前只抢救**契约与教训**。
3. 记忆写入有**两条路径**:**Lazy Auto Memory** 与 **User-Forced Slash Memory**。
4. Lazy Auto:**LLM proposes, system decides**。
5. Slash:**User commands, system structures and records**。
6. slash 可绕过普通 value/trigger 门,但**不得**绕过结构、归属、溯源、版本、安全、格式校验。
7. memory record / revision 必须具备**基本 provenance**。
8. **subject_ref 是硬约束**;归因错误比检索错误更致命。
9. **semantic retrieval 尚未完成,MVP 不假装完成**。
10. 本文仍是 **salvage/spec 材料**,不是最终实现细节;字段名参考不定死。

---

## 16. 定位声明

| 文档 | 关系 |
|---|---|
| RUNTIME_INPUT_SCOPE_MODEL | 本文细化其 Memory Scope(Machinery),落实投影到 Character/Scene/World Memory |
| ESSENCE_SPEC §3.D | 本文正式细化:四职责→五职责,新增双路径/slash/provenance/subject_ref 教训 |
| CHARACTER_CARD_SPEC | Character Memory 是运行时产物,与 cold_start(静态作者资产)区分;共用同一 `character_id` 关联键(卡侧已补独立 ID) |
| System Scope(待抢救) | 强指导归此处,不归 Memory |

---

*— Memory Scope Spec v3 完 · 双路径:懒记忆求严,用户主权求真;归因错误比检索错误更致命;记忆按 character_id 隔离,绝不互相污染 —*
