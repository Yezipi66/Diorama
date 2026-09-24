# Phase 1 重构计划 — 多角色循环

## 目标

实现核心架构：
```
用户输入 → 导演 LLM → chat_llm → 导演 → chat_llm → (loop) → 衰减触发 → 用户
```

单角色模式：
```
用户输入 → chat_llm → 用户（不调导演 LLM）
```

## 当前文件结构

| 文件 | 行数 | 职责 |
|------|------|------|
| `chat.rs` | 2354 | 入口 + CLI + 单/多角色循环（God File） |
| `multi_char.rs` | 397 | 导演规则（保留） |
| `director_llm.rs` | 358 | 导演 LLM trait（保留） |
| `extract.rs` | ~35K | 记忆提取（不动） |

## 目标文件结构

| 文件 | 职责 | 来源 |
|------|------|------|
| `chat.rs` (~300 行) | 入口 + CLI 解析 + 路由 | 原 chat.rs 精简 |
| `session.rs` (~80 行) | mint_session / resolve_session | 原 chat.rs:580-650 |
| `single_char.rs` (~200 行) | 单角色循环（无导演开销） | 原 chat.rs:827-1499 |
| `multi_char_loop.rs` (~400 行) | 多角色循环（导演驱动） | 原 chat.rs:1514-2098 + 内层循环 |
| `multi_char_extraction.rs` (~100 行) | write_llm 多角色并行提取 | 新文件 |

## 核心改动

### 1. 内层导演循环（multi_char_loop.rs）

```rust
// 用户输入一次
loop {
    user_input = read_line()
    
    // 导演驱动内层循环
    loop {
        let target = director.decide(user_input, history);
        match target {
            Some(character) => {
                let reply = chat_llm.reply(character, history);
                history.push(reply);
                record_turn(character, reply);
            }
            None => break,  // 衰减触发，回到外层等用户输入
        }
    }
    
    // 写记忆节奏检查
    write_cycle.check_flush();
}
```

### 2. Director 修复

**问题**：`record_user_input()` 重置 `consecutive_responses = 0`，round-robin 永远选 [0]。

**修复**：新增 `round_robin_index` 字段，跨轮次递增，仅在外层循环（用户输入）时不清零。

```rust
struct MultiCharDirector {
    characters: Vec<CharacterId>,
    consecutive_responses: u32,  // 内层循环递增
    round_robin_index: usize,    // 跨轮次递增，用于纯 round-robin 模式
    // ...
}

fn decide_responder(&mut self, mentions, known, rng) -> Option<CharacterId> {
    // 1. @-mention 优先
    // 2. Hard cap 检查
    // 3. 衰减检查
    // 4. round-robin: 用 round_robin_index 而非 consecutive_responses
    let idx = self.round_robin_index % self.characters.len();
    self.round_robin_index += 1;
    self.consecutive_responses += 1;
    self.characters.get(idx).cloned()
}

fn record_user_input(&mut self) {
    // 不清零 round_robin_index
    self.consecutive_responses = 0;
}
```

### 3. write_llm 双触发

```rust
struct WriteCycle {
    participants: HashSet<CharacterId>,  // 本轮参与者
    interaction_count: usize,            // 本轮互动次数
    last_flush_user_turn: usize,         // 上次 flush 时的 user_turn_count
}

impl WriteCycle {
    fn check_flush(&mut self, user_turn_count: usize) -> bool {
        if user_turn_count - self.last_flush_user_turn >= 5
            || self.interaction_count >= 20
        {
            self.flush();
            true
        } else {
            false
        }
    }
    
    fn flush(&mut self) {
        for character in &self.participants {
            // 后台线程提取记忆
            spawn_extract_thread(character);
        }
        self.participants.clear();
        self.interaction_count = 0;
    }
}
```

### 4. 导演 LLM 调用时机

| 场景 | 行为 |
|------|------|
| `characters.len() == 1` | 不调 LLM，直接返回唯一角色 |
| `characters.len() > 1` + 有 LLM | 调 LLM，失败回退 round-robin |
| `characters.len() > 1` + 无 LLM | 纯 round-robin + 衰减 |

## 实施步骤

| 步骤 | 改动 | 验证 |
|------|------|------|
| 1.1 | chat.rs 拆出 session.rs | cargo test |
| 1.2 | chat.rs 拆出 single_char.rs | cargo test |
| 1.3 | multi_char.rs 修复 Director 计数器 | cargo test |
| 1.4 | chat.rs 拆出 multi_char_loop.rs | cargo test |
| 1.5 | 实现内层导演循环 | cargo test |
| 1.6 | 实现 WriteCycle 双触发 | cargo test |
| 1.7 | 删除 chat.rs 中的旧循环代码 | cargo test |
| 1.8 | Goose 端到端验证 | 真实 API |

## 验收标准

- [ ] 单角色模式不调导演 LLM（零开销）
- [ ] 多角色模式支持内层导演循环（多角色连续互动）
- [ ] round-robin 不再永远选第一个
- [ ] write_llm 每 5 轮或每 20 次互动触发
- [ ] write_llm 为所有参与者提取（不只发言角色）
- [ ] 原有测试全部通过
