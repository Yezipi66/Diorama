# 章节系统设计方案（chapter / section）

**日期**：2026-10-15
**状态**：待用户确认后实施
**分支**：`feat/frontend-ux-improvement`

---

## 一、用户裁决（原话记录）

> 「篇章必须由用户选择，我的建议是用户开始时默认第0章第1节，用户可以插入分节（那以上的就是第一节的内容了），从第二节开始。同理再插入就是第二节的结束，第三节的开始，不过插入的时候，其实是一个批量选择对话，要让用户反选那些不需要的对话。还有一个分章符，效果同分节符，往上就是第0章的内容了，但是插入了分章符，别忘了分节要回到第一节。」

> 「肯定用反选，用户选不需要的，一条条选那不是累死人了，记得加上全选的框，就是那套经典逻辑嘛，全选/部分选中/全不选 的三种状态，这三种状态只有全选点击那个框才会变成全不选，其他两种默认变成全选的状态」

> 「从E开始，C就不被计入章节中，也就在AI脑子里彻底失去了C这条消息，本地还留着」

> 「章节是玩家精选的对话，可以作为小说/舞台剧发布的那种」

> 「C会进入啊，为什么不会进入，是以后不进入，你要搞清楚这个概念，你是先有了C，再能把C列入章节」

> 「C在写出来的时候如果已经进入了记忆，那么非常遗憾，用户只能手动删除了」

---

## 二、语义定稿

### 章节是什么

**章节 = 用户策展的对话选集**，可作为小说/舞台剧发布的正式内容。

不是 LLM 的上下文窗口边界，而是**上下文白名单**：只有被选进章节的 turn 才进入 AI 的视野。

### 时序（关键，别搞反）

```
1. C 先发生        → 进 transcript，AI 看到，该提取的记忆正常提取
2. 用户策展        → 插入分节符，反选掉 C
3. C 不进入章节    → 从这一刻起，AI 上下文不再有 C
```

**C 存在过**，只是后来被判定「不算正史」。章节是对已有对话的筛选，不是预先声明。

### 遗忘的准确含义

| 对象 | 结果 |
|---|---|
| C 的**原文** | 从策展点起不再进入 AI 上下文 |
| C 的**记忆**（策展前已提取） | **保留**。用户要删只能去记忆面板手动删 |
| 本地 transcript | 一个字不删，第二章还能读、还能改 |

推论：章节筛选只影响「AI 还能读到什么原文」，不影响「AI 记住了什么」。

### 结构

```
第 0 章
  ├─ 第 1 节        ← 默认起点
  └─ 第 2 节        ← 插入分节符，节内反选
第 1 章              ← 插入分章符，节重置为 1
  └─ 第 1 节
```

- 默认：第 0 章第 1 节
- 插入分节符：当前位置往上成为上一节，新节开始；批量反选
- 插入分章符：同上，但**节计数重置为第 1 节**
- 分节符 = 只切节；分章符 = 切章 + 节归 1

### 反选 UI（经典三态）

- 列出候选 turn（默认全选）
- **全选框三态**：全选 / 部分选中 / 全不选
  - 点框时：**只有「全选」态才切成「全不选」**，其他两态都变「全选」
- 反选语义：用户勾掉**不需要**的，剩下的进新章节
- 被反选的 turn：留在本地，不进任何章节

---

## 三、后端设计

### 3.1 表结构（SCHEMA_V25）

**不复用 `story_acts`** —— 它是「act」，语义是叙事判断，且注释明确写了「act boundary is a narrative decision rather than an evaluation result」。用户插入的章节是策展行为，两者不同维度。

```sql
-- 章：一章一个边界
CREATE TABLE IF NOT EXISTS chapters (
    session         TEXT    NOT NULL,
    chapter_index   INTEGER NOT NULL,      -- 0 起
    title           TEXT    NOT NULL DEFAULT '',
    started_at_turn TEXT    NOT NULL DEFAULT '',  -- turn id，不是 seq
    created_at_ms   INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (session, chapter_index)
) STRICT;

-- 节：节挂在章下
CREATE TABLE IF NOT EXISTS sections (
    session         TEXT    NOT NULL,
    chapter_index   INTEGER NOT NULL,
    section_index   INTEGER NOT NULL,      -- 章内 1 起（用户看到的是"第1节"）
    title           TEXT    NOT NULL DEFAULT '',
    started_at_turn TEXT    NOT NULL DEFAULT '',
    created_at_ms   INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (session, chapter_index, section_index),
    FOREIGN KEY (session, chapter_index) REFERENCES chapters(session, chapter_index)
) STRICT;

-- 策展排除：被反选掉的 turn（不入任何章节）
CREATE TABLE IF NOT EXISTS curation_exclusions (
    session   TEXT    NOT NULL,
    turn_id   TEXT    NOT NULL,
    excluded_at_ms INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (session, turn_id)
) STRICT;
```

**为什么锚点用 turn id 不用 seq**：borrow `story_acts` 的现成理由 —— turn id 才能扛住 `/retry` 和 `/edit`，seq 在重生成后会指向「没人说过的文本」。

**为什么排除单独一张表而不是在 turns 上加标记**：turns 表是 transcript 的事实记录，不该被策展污染。排除是策展层的判断，独立存。

### 3.2 范围计算

```rust
/// 某 turn 属于哪个 (chapter, section)，或不属于任何章节。
/// 靠「最近一个 started_at_turn <= 该 turn」的边界推算。
fn locate(session, turn_id) -> Option<(u32, u32)>;

/// 当前 (chapter, section) 内的全部 turn id，按时间序。
/// = 当前节起点 .. 下一个边界（或末尾），减去 curation_exclusions。
fn current_scope_turns(session) -> Vec<String>;
```

### 3.3 过滤点（关键）

**`windowed_history` 的输入要先按章节筛。** 现在它只按 `max_turns` 取最近 N 条，没有章节概念。

改法：在 `chat.rs` 取 window 之前，先算 `current_scope_turns`，只从这些 turn 里取窗口。

两道过滤串联：
```
1. 章节筛（新）：不在章节里的 turn 整条不出现
2. 空间筛（已有 filter_witness_view）：章节内的，再按位置剥离看不到的部分
```

**LLM 永远不知道「有章节这回事」** —— 它只看到筛完的结果。

### 3.4 记忆提取

Write LLM 的提取输入同样按章节筛：**章节外的 turn 不产生新记忆**。

现状：`extraction_watermarks` 表 per (session, character) 记录提取到哪一轮。要加的是「只提章节内的 turn」。

注意时序：**策展前已提取的记忆不动**（用户已确认）。

### 3.5 Tauri 命令

```
get_story_chapters()      -> Vec<ChapterDto>  (含 sections)
insert_section(anchor_turn_id, kept_turn_ids)  -> 新节
insert_chapter(anchor_turn_id, kept_turn_ids)  -> 新章 + 节归 1
get_curation_candidates() -> Vec<TurnDto>  当前节起点的候选对话（给反选面板）
```

`kept_turn_ids` 是**反选后剩下的**（用户勾掉的不在里面），未列出的写入 `curation_exclusions`。

---

## 四、前端设计

### 4.1 入口

- 顶栏「篇章」区（现在是占位「未命名篇章」）→ 点击展开
- 或 TurnGroup 的 group-head 上加插入点

### 4.2 插入面板

```
┌──────────────────────────────────────┐
│ 在此处插入分节符                      │
│                                       │
│ ☑ 全选（2/5）                         │  ← 三态框
│ ─────────────────────────────────     │
│ ☑ 用户：这雨停得急…                    │
│ ☑ 剑修：无妨。皮外伤…                  │
│ ☐ 狐妖：后院檐角也塌了一角…            │  ← 反选掉的
│ ☑ 云锦：他的伤我来。                   │
│ ☐ 剑修：劳驾，拿些干净布条来。          │
│ ─────────────────────────────────     │
│ 选中的 3 条将进入第 2 节               │
│                                       │
│            [ 插入 ] [ 取消 ]           │
└──────────────────────────────────────┘
```

- 默认全选
- 三态框：全选 → 全不选（点框时）；部分选中 → 全选；全不选 → 全选
- 反选掉的进 `curation_exclusions`

### 4.3 显示

- TurnGroup 的 group-head 显示 `第 N 章 · 第 M 节`（替换现在的「未命名篇章」占位），可点击改名
- 被排除的 turn：**名牌加删除线**（短文本，删除线清晰）；**正文降到 0.4 透明度 + 左侧一道细灰条**，不加删除线
  - 理由：一整段衬线正文加删除线可读性明显变差，而用户明确「本地还留着」= 还要读它。作废的语义在名牌上已传达清楚
- 视角降透明（0.28）和章节排除（0.4 + 删除线）是**两个不同维度**，别混：
  - 视角：这个角色看不到
  - 章节：这条没被选进正史

### 4.4 章节改名

- 默认标题 `第n章` / `第n节`
- 点击 group-head 或顶栏篇章区就地编辑
- 空标题回落到默认（不存空串，参照 v4 约定：absence 编码为空串，读取时转回 None）

---

## 五、分期实施

| 期 | 内容 | 提交数 |
|---|---|---|
| C1 | SCHEMA_V25 三张表 + repo 方法（locate / current_scope_turns / exclusions） | 1-2 |
| C2 | `windowed_history` 接入章节筛 + 记忆提取按章节筛 | 2 |
| C3 | Tauri 命令（get_story_chapters / insert_section / insert_chapter / get_curation_candidates） | 1-2 |
| C4 | 前端插入面板（三态反选） | 1-2 |
| C5 | TurnGroup group-head 显示章节 + 排除项灰显 | 1 |

---

## 六、已定（2026-10-15 二轮确认）

1. **插入点**：任意位置（用户选 B）。在任意消息后点「分节」：
   - 插入点**及之前**归当前节（封口），之后开新节
   - 反选面板列出**插入点及之前的全部对话**（刚封口的这一节）
   - 例：A B C D E，在 D 后分节 → 候选 `A B C D`，反选掉 C → 节1 = `A B D`，节2 从 E 起
2. **候选范围**：当前节全部对话（不是「最近 N 条」）
3. **章节可改名**：默认 `第n章` / `第n节`，两者都可编辑
4. **被排除 turn 的渲染**：删除线（不用下双划线）。正文可读性折中见 §4.3

---

## 七、不做的

- 不做时间系统（`world_clock` 已有表但语义未定）
- 不复用 `story_acts`（语义不同）
- 不做自动分章建议（用户明确要手动策展）
- 不追溯删除已提取的记忆（用户已裁决：手动删）