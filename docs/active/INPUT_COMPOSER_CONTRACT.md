# HaremCore — Input Composer Contract 规格(A2)

> TASK-SALVAGE-A1A2 · 语言无关 · 有主张 · 实现无关 · 日期:2026-07-04
> 归属:Composer(Scope→Priority/Compressibility→U 形 provider input 的翻译器)
> 见 RUNTIME_INPUT_SCOPE_MODEL §6 行 183-201
> 姊妹文档:SYSTEM_SCOPE_SPEC.md(A1)· **两份共享第 9 章 Joint Invariants**
> ⚠️ 字段名一律**参考,不定死**;压缩算法/tokenizer/prompt 文本均 out of scope。

---

## 1. Executive Summary

**Composer 是 Scope(结构)与 Priority×Compressibility(渲染)之间的唯一翻译器。** 它不生产内容,不决定谁说话,不裁剪原始事实;它把已组装的 Scope 树,按三轴标注,**打散**重排为 U 形,在 Token 预算内压缩可压缩节点,最终渲染为 provider 输入。

**两条口径(呼应宪法):**
```
Scope = 结构(归属/尺度);  Priority × Compressibility = 渲染(注意力/传输)。
Runtime/Director decides(谁说话);  Composer renders(决定之后喂什么输入)。
```

**最硬的不变量**:`current_user_input` 独立槽位、逐字、**不可压缩**、位于尾部(JI-2)。这是**准确性要求**,不是优先级要求——它优先级只是第二档,却禁止压缩。

---

## 2. 定位:Composer 不是什么(防越界)

| Composer 不负责 | 谁负责 |
|---|---|
| 决定谁说话 | Runtime / Director(Machinery,Composer 之前) |
| 生产 memory / 抽取事实 | Memory Scope(Extractor/Store) |
| 生产 perception / 过滤可见性 | Runtime Scope(visibility/broadcast 引擎) |
| 裁剪/改写原始用户输入 | 无人——current_user_input 逐字保留 |
| 选择 tokenizer / 实现压缩算法 | 实现层(out of scope) |

**Composer 只做**:消费投影 → 三轴标注 → U 形重排 → 预算内压缩 compressible 节点 → 渲染。**它是唯一的裁剪点**(legacy "complete to composer, selective to provider" KEEP),但裁剪**只作用于 compressible 节点**,且**永不动 current_user_input**。

---

## 3. 输入契约(前置条件)

Composer 的输入 = **已组装、投影已解析的 Scope 树**。前置条件:

1. Scope 树已组装:每个节点已归属到正确 Scope 与尺度。
2. **投影已解析**:Memory→Character/Scene Memory、Broadcast/Visibility→Perception 已由各 Machinery 引擎生产完毕,Composer **消费结果**,不承担生产。
3. **Director 已决策**:active_speaker / director_directive 已由 Runtime/Director 产出(Composer 之前),作为待消费输入存在(JI-6)。
4. Token 预算已知。

> 若前置未满足(如投影未解析、director 未决策),属**契约违规**,应 fail-fast,而非让 Composer 猜测。

---

## 4. 六步工作流(契约化 · 逐步不变量与失败模式)

对宪法 §6 的 6 步逐一契约化:

### Step 1 — 组装 Scope 树
- 输入:各 Scope 节点。输出:结构化 Scope 树。
- 不变量:每节点恰属一个 Scope/尺度;System/World/Character/User 不混淆(JI-7)。
- 失败:节点无法归属 → fail-closed(不猜),记为结构错误。

### Step 2 — 解析投影(消费,不生产)
- 输入:Machinery 引擎产出。输出:投影已落位的 Content 节点(Character/Scene Memory、Perception)。
- 不变量:Composer 只消费投影结果;投影缺失时该节点为 empty slot,不伪造(JI-8)。
- 失败:投影引擎未运行 → 契约违规(见 §3)。

### Step 3 — 三轴标注(独立,禁推导)
- 输入:Scope 树节点。输出:每节点带 `(Priority, Compressibility)`。
- 不变量:三轴正交(JI-3);标注来源 = **静态默认 + 运行时覆盖**(见 §6),不得由 Scope 推 Priority、不得由 Priority 推 Compressibility。
- 失败:缺标注 → 用安全默认(高优先节点默认不压缩),并告警。

### Step 4 — 按 Priority 打散重排为 U 形
- 输入:带三轴标注的节点。输出:U 形有序序列(头/中/尾)。
- 不变量:**Scope 树被打散**——同一 Scope 的节点可散落头/中/尾(JI-4);排序依 §7 优先级表。
- 失败:优先级冲突 → 按 §7 表的稳定序 tie-break。

### Step 5 — 预算内压缩(只压 compressible)
- 输入:U 形序列 + Token 预算。输出:预算内的序列。
- 不变量:**只压缩 compressible 节点;current_user_input 永不压缩(JI-2)**;压缩只为省 Token,不改语义优先级;压缩算法本身 out of scope。
- 降级次序(预算不足时):见 §8。
- 失败:压尽所有 compressible 仍超预算 → 按 §8 降级次序丢弃**低优先中部**节点,**绝不动**头部 P0 锚点与尾部 current_user_input。

### Step 6 — 渲染 provider 输入
- 输入:最终序列。输出:provider 输入。
- 不变量:确定性——同一输入 → 同一渲染(§9);current_user_input 逐字出现在尾部独立槽位。

---

## 5. 三轴标注规则

```
① Scope           = 结构/归属(A1/宪法定义,组装期确定)
② Priority        = 注意力(渲染期标注:放头/中/尾)
③ Compressibility = 可压缩性(传输属性:能否摘要而不失准)
```

**独立标注,严禁互推**(JI-3)。经典反例(必须成立):
- current_user_input:Priority 第二档,Compressibility = **禁压**(优先级≠压缩性)。
- World Context:Priority 第一档(P1),Compressibility = **可压**(第一档也能压)。

---

## 6. Priority 标注来源

- **静态默认**:每类节点有默认 Priority(如 System=P0、World=P1、Character Core=P2、current_user_input=尾部第二档)。
- **运行时覆盖**:特定回合可显式提升/降低某节点(如某轮 World 规则临时关键)。
- 原则:默认覆盖 99% 情形;覆盖是显式、可审计的少数派,不是常态。

---

## 7. U 形优先级排序表(完整设计 · MVP 最小填充)

> Spec 完整,MVP 克制(JI-8)。下表**完整**,"MVP" 列标注实际填充 vs 预留。

| 位置 | 顺序 | 节点 | Scope | Priority | 压缩性 | MVP |
|---|---|---|---|---|---|---|
| **头部** | 1 | handshake_protocol | System | P0 | 禁压 | ✅ 实现(最小) |
| 头部 | 2 | rp_system_contract | System | P0 | 低压 | ✅ 实现(最小) |
| 头部 | 3 | response_policy(稳定部分) | System | P0/P1 | 低压 | ✅ 实现(基础) |
| 头部 | 4 | output_format_contract | System | P0/P1 | 禁压 | ✅ 实现(基础) |
| 头部 | 5 | world_canon / world_rules | World | P1 | 可压 | 🟡 Minimal World Context |
| 头部 | 6 | character_core | Character | P2 | 低压 | ✅ 实现 |
| **中部** | 7 | character_state | Character | 中 | 可压 | 🟡 minimal |
| 中部 | 8 | character_memory candidates | Character(投影自 Memory) | 中 | 可压 | ✅ 实现(候选) |
| 中部 | 9 | perception | Character(投影自 Runtime) | 中 | 可压 | ⚪ 预留空位 |
| 中部 | 10 | scene environment/memory/state | Scene | 中 | 可压 | ⚪ 预留空位 |
| 中部 | 11 | recent_context | Conversation | 较低 | 可压 | ✅ 实现 |
| 中部 | 12 | conversation_cue | Conversation | 中 | 可压 | ✅ 实现(最小) |
| 中部 | 13 | runtime_state 摘要 | Runtime | 较低 | 可摘要 | ⚪ 预留空位 |
| **尾部** | 14 | conversation_cue(尾部镜像,可选) | Conversation | 中 | 可压 | 🟡 可选 |
| 尾部 | 15 | ★ current_user_input | User | **第二档** | **禁压** | ✅ 实现(verbatim) |
| 尾部 | 16 | director_directive | Runtime(消费) | 高 | 低压 | ⚪ 预留空位 |
| 尾部 | 17 | generation_policy | (尾部生成控制) | 高 | 低压 | ✅ 实现(最小) |

> 图例:✅ MVP 实现 · 🟡 MVP 最小 · ⚪ MVP 预留空位(placeholder,不假装实现)。
>
> **理由**:头部高注意力放稳定锚点(强遵从 + 前缀缓存复用);中部低注意力放可压缩上下文;尾部高注意力紧贴生成(current_user_input 逐字 + 生成控制)。U 形两端强、中间弱,匹配 LLM 注意力分布。
>
> **强调**:表中"头/中/尾"是**按 Priority 打散后的结果**,不是 Scope 顺序。Scope 树是归属,U 形是渲染(JI-4)。

---

## 8. Token 预算与降级次序

**压缩边界**:压缩发生在 Composer 内部,只作用于 compressible 节点,只为省 Token,不改语义优先级。**压缩算法本身 out of scope**——本文只定"哪些可压/哪些禁压/预算不足时的降级次序"。

**禁压清单(硬)**:`current_user_input`(JI-2)、`handshake_protocol`、`output_format_contract`。

**降级次序(预算不足,从先到后)**:
```
1. 压缩中部可压缩节点(recent_context → character_memory → character_state → world 细节)。
2. 仍不足 → 丢弃最低优先的中部节点(runtime_state 摘要 → perception → scene → ...)。
3. 仍不足 → 压缩头部可压节点(world_canon → rp_system_contract 的可压部分)。
4. 【绝不触碰】头部 P0 锚点(handshake/output_format)与尾部 current_user_input。
```

> 原则:宁可丢中部上下文,不可损头部锚点与尾部当前意图。

---

## 9. 确定性与可测试性

**不变量**:同一输入(Scope 树 + 投影 + director 决策 + 预算)→ 同一渲染。这使 golden/replay 可行。

**可 golden 化的中间产物**:
- Step 3 后:三轴标注节点表(节点 → Scope/Priority/Compressibility)。
- Step 4 后:U 形排序结果(有序节点列表)。
- Step 6 后:最终 provider 输入(current_user_input 逐字可校验)。

> 建议 MVP 至少对"U 形排序结果"和"最终渲染"各留一个 golden 测试(沿用 B0 golden 方法)。

---

## 10. Director 与 Composer 分层(单列强调 · JI-6)

```
1. Runtime / Director 决定 active speaker(这轮谁说话)。
2. Director 产出 director_directive / active_speaker decision。
3. Composer 消费该结果。
4. Composer 组织 System/World/Character/Memory/Conversation/User 等输入。
5. 渲染 provider input。
```

- Director 与 Input Stack/Composer 是**两个层次**,无直接耦合机制。
- Director 属 Runtime Scope / Machinery,发生在 Composer **之前**。
- **Composer 不决定谁说话;Director 不组织完整 LLM 输入。**
- MVP:director_directive 为**预留空位**(单角色无需选 speaker),但排序表已留位(§7 行 16)。

---

## 11. Legacy 抢救(targeted · KEEP / DROP)

| legacy 元素 | 判定 | 说明 |
|---|---|---|
| "complete to composer, selective to provider" | **KEEP** | Composer 是唯一裁剪点;完整入 Composer,精选给 provider |
| current_turn / current_user_input non-compressible | **KEEP** | 升级为 JI-2 硬不变量 |
| memory 与 recent context 分离 | **KEEP** | memory 不当 current input(JI-7) |
| "composer 是唯一裁剪点" | **KEEP** | 裁剪只在此处,只作用 compressible |
| Layer 编号 | **DROP** | 改 Scope,不用层号 |
| Scope 混杂(一层多 Scope) | **DROP** | legacy 病根;本文按 Scope + 三轴拆开 |
| legacy 代码结构/实现细节 | **DROP** | 新架构以 Scope Model 为主导 |

> 原则:新架构以 Scope Model 为主,legacy 只提供证据与教训,不反向主导。

---

## 12. Future Rust Constraints(约束,不实现)

- Composer 建模为**纯函数式管线**:输入 Scope 树 + 预算 → 输出 provider 输入,无隐藏副作用(利于确定性/golden)。
- 每节点携带 `(Scope, Priority, Compressibility)` 三个**独立**标注位;类型层禁止一轴推导另一轴。
- `current_user_input` 建模为**独立、不可压缩槽位**(如专有类型/newtype),压缩函数在类型层无法作用于它(编译期强制 JI-2)。
- 压缩函数抽象为 trait/接口;MVP 可 noop 或最简截断占位;**真正压缩算法 out of scope**。
- 排序为确定性稳定排序(可 golden)。
- director_directive / perception / scene 等为 `Option`/empty slot,缺失即空位,不伪造(JI-8)。

---

## 13. Joint Invariants(A1 ∩ A2 · 两份文档共享 · 逐字一致)

> 本章与 SYSTEM_SCOPE_SPEC §8 **完全相同**。任一份修改必须同步另一份。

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

## 14. MVP 基线(Composer 落地)

**MVP 实际填充**:
- 头部:System(handshake/contract/response/format) + Minimal World Context + Character Core。
- 中部:Character State(minimal) + Character Memory candidates + Recent Context + conversation_cue。
- 尾部:current_user_input(verbatim) + generation_policy(minimal)。

**MVP 预留但不实现**(placeholder/empty slot,不假装):Scene Scope 复杂内容、World model、Runtime Visibility/Broadcast、full Director engine、Scene_memory、World memory、复杂 rule system、多角色调度。

**MVP 管线**:实现"Scope 树 → 三轴标注 → U 形渲染"的最小闭环;压缩函数可 noop/最简;确定性 + 至少 2 个 golden 测试。

**验收要点**:
1. 六步工作流契约化,各步不变量/失败模式明确(§4)。
2. 完整 U 形优先级表(§7),MVP 填充 vs 预留标注清晰。
3. current_user_input 不可压缩不变量结构化(§8/§12,JI-2)。
4. Director 分层口径(§10,JI-6)。
5. 确定性/golden 化路径(§9)。
6. Joint Invariants 与 A1 逐字一致(§13)。

---

## 15. 定位声明

| 文档 | 关系 |
|---|---|
| RUNTIME_INPUT_SCOPE_MODEL | 本文细化其 §6 Composer 工作流 + U 形渲染;三轴分离落地 |
| SYSTEM_SCOPE_SPEC(A1) | 姊妹文档;Composer 消费 System Scope 作为头部 P0;共享 §13 Joint Invariants |
| MEMORY_SCOPE_SPEC_v3 | Composer 消费 Memory 投影(Character/Scene Memory),不生产;memory≠current input |
| CHARACTER_CARD_SPEC | Character Core→头部 P2,Character State→中部;cold_start≠长期记忆 |

---

*— Input Composer Contract (A2) 完 · Composer 是翻译器不是决策者;Runtime decides, Composer renders;current_user_input 逐字不可压 —*
