# 多角色架构重构 — 四阶段完整侦查

> 分支: feat/multi-char-loop-refactor
> 日期: 2026-09-27

---

## 当前代码状态

| 文件 | 行数 | 职责 | 问题 |
|------|------|------|------|
| `chat.rs` | 2354 | CLI + 路由 + 单/多角色循环 + 渲染 + 记忆 + 提取 | 🔴 God File |
| `multi_char.rs` | 397 | 导演规则 | ✅ 合理 |
| `director_llm.rs` | 358 | 导演 LLM trait | ✅ 合理 |
| `extract.rs` | ~35K | 记忆提取 | ✅ 不动 |

---

## Phase 1: 循环重构 + Director 修复 + 文件拆分

### 目标
- 多角色能连续互动（不再每次用户输入只选第一个角色）
- 单角色不调导演 LLM（零开销）
- chat.rs 不再是 God File

### 目标文件结构

| 文件 | 行数 | 职责 | 来源 |
|------|------|------|------|
| `chat.rs` | ~250 | CLI 解析 + 入口路由 + 辅助函数 | 原 chat.rs 精简 |
| `session.rs` | ~80 | mint_session / resolve_session | 原 chat.rs:580-650 |
| `single_char.rs` | ~150 | 单角色循环（无导演开销） | 原 chat.rs:827-1499 |
| `multi_char_loop.rs` | ~200 | 多角色循环骨架 | 原 chat.rs:1514-2098 |
| `multi_char_render.rs` | ~100 | 视角过滤、history 构建、memory retrieval | 原 chat.rs 渲染部分 |
| `multi_char_extraction.rs` | ~100 | WriteCycle 双触发 | 新文件 |

### 核心改动

#### 1.1 Director 修复（multi_char.rs）

**问题**：`record_user_input()` 重置 `consecutive_responses = 0`，round-robin 永远选 [0]。

**修复**：新增 `round_robin_index` 字段，跨轮次递增。

```rust
pub struct MultiCharDirector {
    characters: Vec<CharacterId>,
    positions: HashMap<CharacterId, CharacterPosition>,
    consecutive_responses: u32,      // 内层循环递增，用户输入时清零
    round_robin_index: usize,        // 跨轮次递增，不清零
    decay: DecayFunction,
    hard_cap: u32,
    step_threshold: u32,
}

pub fn decide_responder(&mut self, mentions, known, rng) -> Option<CharacterId> {
    if let Some(mention) = mentions.first() { ... return Some(id); }
    if self.consecutive_responses >= self.hard_cap { return None; }
    if self.consecutive_responses > 0 {
        let probability = self.decay.evaluate_with_threshold(...);
        if rng.gen::<f64>() > probability { return None; }
    }
    let idx = self.round_robin_index % self.characters.len();
    self.round_robin_index += 1;
    self.consecutive_responses += 1;
    self.characters.get(idx).cloned()
}

pub fn record_user_input(&mut self) {
    self.consecutive_responses = 0;  // 只清零 consecutive
}
```

#### 1.2 内层导演循环（multi_char_loop.rs）

```rust
loop {
    let user_input = read_user_input()?;
    user_turn_count += 1;
    director.record_user_input();
    
    loop {
        let target = match director_llm {
            Some(llm) => llm.decide(&candidates, &recent_turns, said).ok(),
            None => director.decide_responder(&[], &known, &mut rng),
        };
        let target = match target {
            Some(ch) => ch,
            None => break,  // 衰减触发
        };
        director.record_speaker(&target);
        interaction_count += 1;
        current_participants.insert(target.clone());
        
        let reply = chat_character(target, model, &kernel, &repo, &library, &args, &history)?;
        record_turn(target, reply);
    }
    
    if user_turn_count % 5 == 0 || interaction_count >= 20 {
        spawn_write_threads(&current_participants);
        current_participants.clear();
        interaction_count = 0;
    }
}
```

#### 1.3 单角色优化（single_char.rs）

```rust
pub fn run_single(args, settings, source, out) -> Result<usize, AppError> {
    loop {
        let user_input = read_user_input()?;
        let reply = chat_character(character, model, &kernel, &repo, &library, &args, &history)?;
        record_turn(character, reply);
        write_llm_extract_if_due(character);
    }
}
```

#### 1.4 渲染拆分（multi_char_render.rs）

```rust
pub fn build_history_with_filter(
    history: WindowedHistory,
    kernel: &SessionKernel,
    observer: &CharacterId,
) -> WindowedHistory {
    WindowedHistory {
        turns: history.turns.iter().map(|turn| match &turn.speaker {
            TurnSpeaker::User => turn.clone(),
            TurnSpeaker::Character { id } => {
                let sp = kernel.character_positions().get(id).cloned();
                let op = kernel.position(observer).ok();
                match (sp, op) {
                    (Some(sp), Some(op)) => ConversationTurn {
                        speaker: turn.speaker.clone(),
                        text: filter_witness_view(&turn.text, &sp, &op),
                    },
                    _ => turn.clone(),
                }
            }
        }).collect(),
        ..history
    }
}
```

### 验证标准

- [ ] 单角色模式不调导演 LLM
- [ ] 多角色模式支持内层导演循环
- [ ] round-robin 不再永远选第一个
- [ ] 原有测试全部通过

---

## Phase 2: Write LLM 双触发

### 目标
- Write LLM 每 5 轮 或 每 20 次互动触发
- 为**所有参与者**提取记忆（不只发言角色）

### 新增文件

`multi_char_extraction.rs`：

```rust
pub struct WriteCycle {
    participants: HashSet<CharacterId>,
    interaction_count: usize,
    last_flush_user_turn: usize,
}

impl WriteCycle {
    pub fn check_flush(&mut self, user_turn_count: usize) -> bool {
        if user_turn_count - self.last_flush_user_turn >= 5
            || self.interaction_count >= 20
        {
            self.flush();
            true
        } else {
            false
        }
    }
    
    pub fn flush(&mut self) {
        for character in &self.participants {
            spawn_extract_thread(character);
        }
        self.participants.clear();
        self.interaction_count = 0;
    }
}
```

### 验证标准

- [ ] 每 5 轮触发一次
- [ ] 每 20 次互动触发一次
- [ ] 所有参与者都被提取

---

## Phase 3: 导演 LLM 必须启用

### 目标
- 纯规则驱动已证明失败（Silly Tavern 反例）
- 导演 LLM 做语义级编排

### 改动

- `director_llm.rs` 扩展 prompt：包含角色性格、关系深度、健康状态
- `multi_char_loop.rs` 每次决策都调 LLM（失败回退 round-robin）
- 配置化：`[director]` section in keys.toml

### 验证标准

- [ ] 导演 LLM 能根据对话内容选择合适角色
- [ ] LLM 失败时自动回退 round-robin
- [ ] 配置化启用/禁用

---

## Phase 4: 状态变更系统

### 目标
- 角色卡可变（modify 精确替换）
- 世界自动演化（健康、位置、关系）
- MCP 触发状态变更

### 新增文件

`state_llm.rs`：

```rust
pub struct StateLlm {
    llm: Box<dyn DirectorLlm>,
}

impl StateLlm {
    pub fn check_state_changes(&self, recent_turns: &[Turn]) -> Vec<WorldChange> {
        // 分析最近对话，决定状态变更
    }
}

pub enum WorldChange {
    HealthChange { character: CharacterId, health: HealthStatus },
    PositionMove { character: CharacterId, position: CharacterPosition },
    CardPatch { character: CharacterId, patch: CharacterCardPatch },
    RelationChange { from: CharacterId, to: CharacterId, delta: i32 },
}
```

### 触发方式

| 触发 | 实现 |
|------|------|
| 互动次数（3-5次） | State LLM 检查 |
| 轮数（3轮，兜底） | State LLM 检查 |
| MCP 事件 | Chat LLM 通过 MCP 主动触发 |

### 验证标准

- [ ] 角色卡可变（modify 精确替换）
- [ ] 状态变更准实时（下一轮生效）
- [ ] MCP 事件触发状态变更

---

## 实施顺序

```
Phase 1: 循环重构 + Director 修复 + 文件拆分
    ↓
Phase 2: Write LLM 双触发
    ↓
Phase 3: 导演 LLM 必须启用
    ↓
Phase 4: 状态变更系统（State LLM + MCP）
```

每 Phase 独立验证，独立提交。
