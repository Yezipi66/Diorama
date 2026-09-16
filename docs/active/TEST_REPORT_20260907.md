# Diorama 实测报告 · 2026-09-07

> 测试者：Goose (AI Agent) · 环境：Sensenova API · 模型：sensenova-6.8-flash-lite
> 对话轮次：20 · 记忆条数：10 (2 forced + 8 auto-extracted) · Session: story_00000001

---

## 一、测试环境

| 项目 | 配置 |
|---|---|
| LLM Provider | Sensenova (`https://token.sensenova.cn/v1`) |
| Chat 模型 | `sensenova-6.8-flash-lite`（`deepseek-v4-flash` 限流后切换） |
| Write 模型 | `sensenova-6.8-flash-lite` |
| Build | `cargo build --release --features dio_cli/llm-http` |
| 角色 | 凌（灯塔守望者，含 cold_start AfterTurns:5） |
| 用户 | 旅人（遇难者，含 cold_start） |
| Store | `/tmp/diorama_test.db`（SQLite，schema v6） |

---

## 二、对话流程（20 轮）

场景：深秋傍晚，北方海域孤岛灯塔。旅人船在暴风雨中散架，漂流到礁石，被灯塔的光引到门口。

1. 旅人敲门，浑身湿透 → 凌递毛巾，简短收留
2. 旅人说明船散了 → 凌评估"船散了，人还活着，算不错"
3. 旅人提及沿内陆河走了三个月 → 凌透露岛上只有自己，十五年无人来
4. 旅人问孤独 → 凌只说"灯不能灭"（core_principles 被模型遵守）
5. 旅人问名字 → 凌报了名字，给了毯子
6. 旅人问日常 → 凌说"浪来一回，灯亮一回"
7. 次日清晨下礁石看船 → 凌评估木料，提议做筏子，指出南岸三天路程

**角色卡表现**：凌的 `core_personality`（沉默寡言、只在必要时开口、不寒暄）被模型忠实执行。`cold_start` 的开场行为指导（先观察、给毛巾热水、说话简短）在前几轮被正确注入。`core_principles`（灯不能灭）作为行为底线被严格遵守。

---

## 三、记忆系统测试结果

### 3.1 `/mem` 强制记忆写入（Slash 路径）

| 命令 | 结果 |
|---|---|
| `remember --body "{{user:user_00000002}}沿内陆河走了三个月才到海边..." --character char_00000001 --speaker user_00000002` | ✓ stored, M-1, authority=SlashCommand |
| `remember --body "{{char:char_00000001}}独自守灯塔十五年..." --character char_00000001 --speaker user_00000002` | ✓ stored, M-2, authority=SlashCommand |

验证点：
- 用户主权路径正常工作，默认写入
- `source_type` 为 `user_forced`
- 幂等 key 自动派生

### 3.2 自动记忆提取（Lazy 路径）

首次提取失败（`transport error`），watermark 欠账系统保留了未提取轮次。第二次 chat 时自动重试，成功提取 8 条记忆（读到 16 轮）：

| 提议 | 记忆内容 | 分类 | 溯源 |
|---|---|---|---|
| P-1→M-3 | `{{char:char_00000001}}独自守着一座灯塔，已十五年无人登岛。` | 身份、居所 | T-8, char |
| P-2→M-4 | `{{char:char_00000001}}的名字是凌。` | 身份 | T-12, char |
| P-3→M-5 | `{{char:char_00000001}}坚持灯塔的灯不能灭，这是不可动摇的原则。` | 目标、日常 | T-10, char |
| P-4→M-6 | `{{char:char_00000001}}以数浪的方式度过时间，浪来一回灯亮一回。` | 日常 | T-14, char |
| P-5→M-7 | `{{user:user_00000002}}沿内陆河走了三个月到达海边，原计划沿海岸线南下去暖和的地方过冬。` | 经历、目标 | T-7, user |
| P-6→M-8 | `{{user:user_00000002}}的船在暴风雨中散架，人漂流到礁石上。` | 经历 | T-3+T-5, user |
| P-7→M-9 | `{{user:user_00000002}}拒绝透露自己的名字。` | 身份 | T-11, user |
| P-8→M-10 | `{{char:char_00000001}}计划次日早上带{{user:user_00000002}}下礁石查看船况。` | 目标 | T-16, char |

关键发现：
- ✓ 提取模型正确区分持久事实 vs 瞬时动作（给毛巾/倒热水未提取）
- ✓ placeholder 使用完全正确（无裸名/代词）
- ✓ provenance 链完整（source_excerpt / source_turn / cites / categories）
- ✓ watermark 欠账重试不丢数据
- ✓ 存储记录 ≠ LLM 视图（recall 展开.placeholder，存储保留原始）

### 3.3 `recall` 词法召回

| 查询 | 匹配 | 结果 |
|---|---|---|
| "旅人是从哪里来的？走了多久？" | 1 | 旅人沿内陆河走了三个月才到海边… |
| "灯塔守了多少年？岛上有没有其他人？" | 1 | 凌独自守灯塔十五年… |
| "旅人旅行船暴风雨" (story session) | 1 | 旅人的船在暴风雨中散架… |
| "灯塔守灯浪" (story session) | 2 | 凌独自守灯塔… + 灯不能灭… |
| "毛巾毯子热水" | 0 | (正确——无对应持久记忆) |

### 3.4 `judge` 写入门

```
verdict: RECORD
categories: 财物 经历
backend: http, provider: openai-compatible / sensenova-6.8-flash-lite
versions: prompt v2 vocab v1
```

---

## 四、数据库最终状态

| 表 | 行数 | 说明 |
|---|---|---|
| memories | 10 | M-1~M-10, 全部 Active |
| proposals | 8 | P-1~P-8, 全部 Accepted |
| revisions | 10 | R-1~R-10 |
| turns | 20 | 20 轮对话 |
| changes | 10 | 变更日志 |
| extraction_watermarks | 1 | (story_00000001, char_00000001, 16) |
| force_keys | 2 | /mem 幂等键 |
| batches | 1 | B-1 |
| semantic_mappings | 0 | 语义映射未使用 |

---

## 五、发现与建议

### ✅ 正常工作的核心功能

1. **U 形编排 + Scope 树**：角色 core 在头部、memory candidates 在中部、current_user_input 在尾部
2. **Cold Start**：前 5 轮正确注入开场材料，之后自动退场（AfterTurns:5）
3. **记忆双路径**：Lazy（自动提取）+ Slash（/mem 默认写入）都正常
4. **subject_ref 隔离**：character_id + session_id 组合键隔离记忆，无跨角色污染
5. **watermark 欠账**：提取失败不丢数据，自动重试
6. **存储 ≠ LLM 视图**：placeholder 在存储侧保留，在 recall 时展开
7. **transcript + window**：20 轮对话完整记录，sliding window 正确提供 recent_context

### ⚠️ 观察到的问题

1. **429 限流无退避**：deepseek-v4-flash 在第三条消息就 429，无指数退避或自动降级
2. **提取传输失败**：首次提取因 transport error 失败——write model 超时可能太短
3. **提取后 watermark 停在 16**：实际已有 20 轮，后续轮次的提取欠账仍在（设计正确，但触发不够频繁）
4. **词法召回精度限制**：bigram 对同义词/抽象概念无能为力（语义召回 B6c2-α 尚未验证）

### 💡 建议后续完善方向

1. **Hub 层加退避重试**：429/503 时指数退避，或自动切换 fallback model
2. **提取超时调大或异步化**：chat 循环中的提取不应阻塞对话
3. **rolling summary 实现优先级提升**：20 轮 verbatim window 对长对话不够
4. **Token 预算管理**：Composer Step 5 压缩当前 noop，超过上下文窗口无保护
5. **语义召回验证**：B6c2-α ONNX spike 需独立验证基线，覆盖"抽象↔具体"召回场景

---

## 六、测试角色卡

角色卡存放于 `/tmp/diorama_test_cards/`，含完整四段结构（core / cold_start / adaptive_interface / extensions）。
