# 自动车卡验收台账

更新日期：2026-11-13。范围：`request_card_generation` → 生成 → `.pending/` 暂存
→ 用户审批 → 落三件 → seed v0。

设计原文见 `docs/design/CARD-GEN-DESIGN.md`；本文件记录**当前实际状态**，
以及一处 2026-11-13 才补上的功能缺口。

## 一、链路（每段可单独验证）

1. **入口**：ChatLLM 工具 `request_card_generation`（`card_gen_tool.rs`）、
   导演工具臂（`CardGenSubmitter`）、Tauri 命令 `request_card_generation`
   （`frontend/src-tauri/src/lib.rs`）。三条都只**提交**，不做模型工作。
2. **队列**：`JobKind::CardGen`，`max_retries=None`（无限重试，后台任务永不失败）。
3. **生成**：`card_gen_handler::generate_card`，`MAX_ROUNDS=4` 有界循环，
   原生 tool_calls 优先、文本回退。
4. **出图**：`PortraitProvider`（ComfyUI，`llm-http` 门控）。**任何失败都吞成
   `raw=None`**，不阻卡、不 delay（`no image, never no card`）。
5. **暂存**：`card_pending::PendingStore` → `<cards>/.pending/<prop_id>/`。
6. **审批**：`approve_proposal` 铸 id → 写卡（refs 改真名）→ 三件落盘 →
   seed v0 → 删 `.pending`；失败尽力回滚。
7. **前端**：`CardProposalPanel`（列表/查看/同意/拒绝/同意并加入）+ 裁剪派生
   （`bakePortraitCrop` + `renderAvatarSquare`）。

## 二、2026-11-13 补的功能缺口：card 角色没有配置入口

**这是本轮之前真实存在、且用户无法自行绕过的问题。**

`build_hub` 只在 `card_endpoint` 与 `card_model` 都非空时才注册 `Role::card()`，
并且**刻意不回退到 chat**（`config.rs` 的注释写明理由：回退会让「我配了车卡
模型」变成假话）。但设置页只有四路密钥，`KeysToml` 也只有四个字段：

| 项 | 补之前 | 补之后 |
| --- | --- | --- |
| `keys.toml` 字段 | chat/write/director/state | 加 `card` |
| `AppSettings` | 无 `card_api_key` | 加 `card_api_key` + `card_key_set` |
| 端点/模型 | `card_endpoint`/`card_model` 只有 env 能设 | 进 `AppSettings`，设置页可写 |
| 超时 | 只有 env | 加 `card_timeout_secs` |
| `clear_api_key("card")` | 落到 `other =>` 报「没有这一路密钥」 | 认得 |
| 设置页 `KEY_ROLES` | 四路 | 五路（标签「车卡」） |

> 2026-12-01 补记：密钥改成按端点存（`endpoints.json`，一条端点一条密钥），
> `clear_api_key` 与 `KEY_ROLES` 都已删除，车卡的密钥改在端点卡片上填写。
> 上表两行记录的是当时的形状，不是现状。

补之前的实际症状：用户在 GUI 里把能填的都填了、点保存、看到成功，车卡仍然
一定失败，错误是 `card role not configured: set DIORAMA_CARD_ENDPOINT and
DIORAMA_CARD_MODEL`——一句指向环境变量、而界面上根本没有对应输入框的话。

### 改动点

- `frontend/src-tauri/src/lib.rs`：`KeysToml.card`、`save_keys_to` 写出、
  `AppSettings` 五字段（含 `#[serde(default)]`）、`Default`、
  `settings_from` 读入、`save_settings` 落 env.conf、`cleared_key_in`。
- `frontend/src/api/index.ts`：`AppSettingsDto` 加 `card_api_key` /
  `card_key_set` / `card_endpoint` / `card_model` / `card_timeout_secs`；
  `ApiKeyRole` 加 `"card"`。
- `frontend/src/settings/KeySection.tsx`：`KEY_ROLES` 第五路 + 联合类型放宽。
- `frontend/src/settings/SettingsDialog.tsx`：`EMPTY_DRAFTS` 与保存载荷。

**后端 `dio_app` / `dio_llm` 一行没改**：`FileKeyStore` 本来就是
`role = "key"` 的映射，`Role::card()` 早已存在，加一路不需要动解析器。
这也是这次没有新增 `Role` 枚举分支的原因——枚举是开放的（`Role::new`）。

### 为什么 `KeysToml.card` 必须带 `#[serde(default)]`

`KeysToml` 用 `toml::from_str` 解析，而 `load_keys_from` 的失败分支是
`unwrap_or_default()`。老用户的 `keys.toml` 里没有 `card` 行；若该字段缺省
不可用，整个文件解析失败 → **四路密钥一起读成「未配置」**，界面上看起来
就是「我的密钥被清空了」。这条由
`an_old_key_file_without_the_card_route_still_yields_the_other_four` 钉住。

## 三、验收状态（2026-11-13 实测）

| 项 | 结果 |
| --- | --- |
| `cargo check --workspace --tests` | exit 0 |
| `npx tsc --noEmit` | exit 0 |
| `cargo test -p diorama-ui`（整包） | **114 passed, 0 failed** |
| 其中新增三支 card 路由测试 | 全过（见下） |
| `CardProposalPanel.test.tsx` | 4/4 |
| 设置页 `KeySection` + `PromptSection` | 19/19 |
| `LorebookManager` + `CardProposalPanel` + `settings` 合并跑 | 51/51 |

新增三支（`settings_secret_tests`，全部真实执行）：

- `the_card_route_survives_a_round_trip_to_disk` — 写盘有 `card = ` 行、读回
  是掩码、`card_key_set` 为真。
- `an_old_key_file_without_the_card_route_still_yields_the_other_four` — 老
  四路文件仍读出四路，`card` 读成未配置。
- `clearing_the_card_route_removes_only_that_line` — 清 card 不动其他四路。

> 运行注记：本机 `diorama-ui` 测试二进制在默认 `CARGO_PROFILE_TEST_DEBUG`
> （带完整调试信息）下链接会超 2048 MiB 被运行时中止。加
> `CARGO_PROFILE_TEST_DEBUG=0` 后可正常链接运行。这是本机内存限制，不是
> 代码问题——但 CI 若在同一档内存上跑，需要知道这个开关。

### 未验收（明确缺口）

| 项 | 为什么 |
| --- | --- |
| 真机端到端（真 ComfyUI / mock HTTP → 浏览器裁剪 → 同意 → 落三件） | 需要整机二进制 + 真实模型调用；本机未做 |
| 浏览器走查提案面板 | 同上 |
| 阶段 3（MCP transport） | 设计里本就标为可选，未开始 |

**所以「自动车卡能否收尾」的答案是：代码与配置链路已闭合，但最后一格
（真机跑一遍）没有证据。** 在拿到那格证据之前，不应对外说「车卡已验收」。

## 四、阶段进度

- [x] 阶段 0 契约（`Importance`、`CardProposal`、`CardGenTool`、`PortraitProvider`）
- [x] 阶段 1 文本车 + `.pending/` + 审批（1a 暂存、1b handler、1c 命令与面板、1d 工具入口与导演）
- [x] 阶段 2 出图链路（2a handler 出图、2b 审批落三件、2c 前端裁剪派生）
- [x] **配置入口**（2026-11-13，本文件第二节；此前缺失）
- [ ] 真机端到端走查
- [ ] 阶段 3（可选）MCP transport
