# 多角色循环重构 — 侦查报告

> 分支: feat/multi-char-loop-refactor
> 日期: 2026-09-27

---

## 1. 现状分析

### 1.1 God File 问题

| 文件 | 行数 | 问题 |
|------|------|------|
| `chat.rs` | 2354 | 承载了单角色循环、多角色循环、会话管理、extraction 接线等全部职责 |
| `extract.rs` | 35K | 记忆提取（可独立，暂时不动） |
| `multi_char.rs` | 14K | 导演规则驱动（较小，但循环逻辑散落在 chat.rs） |
| `director_llm.rs` | 11K | 导演 LLM trait + 实现（已较独立） |

### 1.2 chat.rs 的职责拆解

| 区域 | 行范围 | 职责 | 是否应移出 |
|------|--------|------|:----------:|
| 常量/导入 | 1-160 | CLI 参数解析、全局常量 | ❌ |
| `backend_note` | 321-329 | 辅助函数 | ❌ |
| `mint_session` | 580-611 | 会话创建 | ✅ → session.rs |
| `resolve_session` | 612-650 | 会话解析 | ✅ → session.rs |
| `means_yes`/`confirm_leaving` | 650-712 | 用户交互 | ❌ |
| `turn_inputs` | 714-736 | 构造 TurnInputs | ❌ |
| `run_chat` | 750-768 | 入口路由 | ❌ |
| `run_chat_source` | 771-826 | 路由 + Hub 构建 | ❌ |
| `run_chat_single` | 827-887 | 单角色循环 | ✅ → single_char.rs |
| `run_chat_with` | 888-911 | 单角色包装 | ✅ → single_char.rs |
| `run_chat_lines` | 912-946 | 单角色包装 | ✅ → single_char.rs |
| `run_chat_extracting` | 947-1499 | 单角色 + 异步提取 | ✅ → single_char.rs |
| `io_failed` | 1501-1513 | 辅助函数 | ❌ |
| `run_chat_multi_char` | 1514-2098 | **多角色循环（800+ 行）** | ✅ → multi_char_loop.rs |
| `tests` | 2099-2354 | 单元测试 | ❌ |

---

## 2. 核心问题诊断

### 2.1 循环结构不匹配

**当前 `run_chat_multi_char` 的实际结构**（伪代码）：

```
loop {
    user_input = read_line()
    
    // 导演决策（但 record_user_input 重置了 consecutive = 0）
    director.record_user_input()
    target = director.decide_responder()  // 永远返回 characters[0]
    
    // 单次回复
    reply = chat_llm.reply(target, history)
    record_turn(target, reply)
    
    // write_llm 仅给发言角色提取
    write_llm.extract_if_due(target)
}
```

**问题**：
1. `record_user_input()` 每次重置 `consecutive_responses = 0`，导致 round-robin 永远选第一个
2. 没有内层循环，不支持多角色连续互动
3. write_llm 只给发言角色提取，不是所有参与者

### 2.2 与目标的差距

```
目标:
用户输入 →
  ├─ 导演循环（多角色连续互动）
  │  ├─ director_llm → chat_llm(A) → record
  │  ├─ director_llm → chat_llm(B) → record
  │  └─ director_llm → None → break
  ├─ write_llm.flush_all(participants)
  └─ 等待下次用户输入

当前:
用户输入 → 单角色回复 → write_llm(单角色) → 用户输入 → ...
```

---

## 3. 重构计划

### 3.1 文件拆分

```
dio_app/src/
├── chat.rs              # 入口 + CLI + 路由（精简后 ~300 行）
├── single_char.rs       # 单角色循环（run_chat_single + run_chat_extracting）
├── multi_char_loop.rs   # 多角色循环核心（导演驱动内层循环）
├── multi_char_extraction.rs  # write_llm 多角色并行提取
├── session.rs           # 会话管理（mint_session, resolve_session）
├── multi_char.rs        # 导演规则（保留，14K 合理）
├── director_llm.rs      # 导演 LLM trait（保留，11K 合理）
└── extract.rs           # 记忆提取（独立，不动）
```

### 3.2 循环重构

**新 `multi_char_loop.rs` 结构**：

```rust
pub fn run_multi_char_loop(
    args: &ChatArgs,
    settings: &Settings,
    source: &mut impl LineSource,
    out: &mut impl Write,
    model: &impl ChatModel,
    base_url: &str,
    writer: Option<impl WriteModel>,
    characters: Vec<(CharacterId, CharacterCard, CharacterPosition, HealthStatus)>,
) -> Result<usize, AppError> {
    // 1. 初始化（bind characters, build director, build director_llm）
    let ctx = MultiCharContext::new(...)?;
    
    // 2. 主循环
    loop {
        // 2.1 读取用户输入
        let user_input = read_user_input()?;
        
        // 2.2 导演驱动内层循环
        let participants = director_loop(&ctx, &user_input)?;
        
        // 2.3 write_llm 按节奏为所有参与者提取
        maybe_flush_write_llm(&ctx, &participants)?;
    }
}

fn director_loop(
    ctx: &MultiCharContext,
    user_input: &str,
) -> Result<HashSet<CharacterId>, AppError> {
    let mut participants = HashSet::new();
    let mut interaction_count = 0;
    
    loop {
        // 导演决策
        let target = match ctx.director.decide(user_input, interaction_count)? {
            Some(ch) => ch,
            None => break,  // 衰减触发
        };
        
        // 角色回复
        let reply = ctx.chat_llm.reply(target, ctx.history)?;
        ctx.record_turn(target, &reply);
        
        // 追踪参与者
        participants.insert(target.clone());
        interaction_count += 1;
    }
    
    Ok(participants)
}
```

### 3.3 导演决策修复

**问题**：`record_user_input()` 重置 `consecutive_responses = 0`，导致 round-robin 永远选第一个。

**修复方向**：

| 方案 | 描述 | 改动 |
|------|------|------|
| **A. 拆分计数器** | 保留 `user_turn_count`（用户轮次）+ `round_robin_index`（轮次索引，跨轮次递增） | 小 |
| **B. 移除重置** | `record_user_input()` 不再重置，仅标记"用户已发言" | 最小 |
| **C. 改为纯导演驱动** | 移除 round-robin 索引，完全依赖导演 LLM 决策 | 大 |

**推荐方案 A**：最小改动，保留原有设计意图。

```rust
// MultiCharDirector 新增字段
round_robin_index: usize,  // 跨轮次递增，不被 reset

// record_user_input 不再重置 consecutive_responses
// consecutive_responses 只在内层循环 record_speaker 时递增
// 当 director 返回 None（衰减触发）时重置
```

### 3.4 write_llm 双触发

```rust
struct WriteCycle {
    participants: HashSet<CharacterId>,  // 本轮参与者
    interaction_count: usize,            // 本轮互动次数
    last_flush_turn: usize,              // 上次 flush 时的 user_turn_count
}

impl WriteCycle {
    fn should_flush(&self, user_turn_count: usize) -> bool {
        user_turn_count - self.last_flush_turn >= 5  // 每 5 轮
            || self.interaction_count >= 20           // 或每 20 次互动
    }
    
    fn flush(&mut self, writer: &WriteModel, repo: &Repo, kernel: &Kernel) {
        for character in &self.participants {
            writer.extract(character, repo, kernel);
        }
        self.participants.clear();
        self.interaction_count = 0;
        self.last_flush_turn = user_turn_count;
    }
}
```

---

## 4. 实施步骤

### Phase 1: 文件拆分（不改变行为）

| 步骤 | 改动 | 验证 |
|------|------|------|
| 1.1 | 创建 `session.rs`，移出 `mint_session`、`resolve_session` | cargo test |
| 1.2 | 创建 `single_char.rs`，移出 `run_chat_single`、`run_chat_extracting` | cargo test |
| 1.3 | 创建 `multi_char_loop.rs`，移出 `run_chat_multi_char` | cargo test |
| 1.4 | `chat.rs` 精简为入口 + CLI + 路由 | cargo test |

### Phase 2: 循环重构

| 步骤 | 改动 | 验证 |
|------|------|------|
| 2.1 | 拆分 `MultiCharDirector` 计数器（新增 `round_robin_index`） | cargo test |
| 2.2 | 实现内层 `director_loop` | cargo test |
| 2.3 | 实现 `WriteCycle` 双触发逻辑 | cargo test |
| 2.4 | 集成测试（真实 LLM） | Goose |

### Phase 3: 清理

| 步骤 | 改动 | 验证 |
|------|------|------|
| 3.1 | 删除旧的 `record_user_input` 重置逻辑 | cargo test |
| 3.2 | 移除 `--director-model` 残留引用 | cargo test |
| 3.3 | 更新文档 | — |

---

## 5. 风险评估

| 风险 | 影响 | 缓解 |
|------|------|------|
| 重构破坏现有单角色功能 | 高 | 先拆分再重构，每步 cargo test |
| 内层循环引入无限循环 | 中 | 硬熔断 + 衰减 + 最大互动次数 |
| write_llm 并行提取性能 | 低 | 复用现有 bg_extraction 线程模型 |
| 导演 LLM 调用频率增加 | 中 | 内层循环每次决策都调用 LLM，需要 rate limit |

---

## 6. 待确认

| 问题 | 选项 |
|------|------|
| write_llm 并行提取方式？ | A. 每个角色独立线程（简单） B. 共享线程池（高效） |
| 导演 LLM 调用频率限制？ | A. 每次决策都调用 B. 每 N 轮调用一次，中间用 round-robin |
| 内层循环最大互动次数？ | A. 硬编码 20 B. 可配置参数 |
| 是否保留 `--director-model` CLI 参数？ | 已删除，完全走配置 |
