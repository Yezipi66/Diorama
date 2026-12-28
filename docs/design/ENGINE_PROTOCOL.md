# 引擎协议（C ABI）· v0 实验版

> 状态：实验。`protocol` = 0。v0 期间允许不兼容改动，每次改动在本文末尾记一行。
> 对应代码：`crates/dio_ffi`（ABI 与事件形状）、`crates/dio_app/src/host_protocol.rs`（行协议解析，桌面端与 ABI 共用）。

## 1. 定位

Diorama 的核心（角色、世界、导演调度、听觉隔离、记忆与关系、模型通道、语音）可以不带我们的前端单独使用。
宿主（一个游戏、一个插件、一个别的前端）只做三件事：起一场对话、往里送话、读事件。

- 宿主负责：界面、数值、日程、掷骰、小游戏、结局等**规则**。
- 核心负责：谁说话、谁听得见、角色怎么演、记下什么。
- 规则算出的结果以一句话（或斜杠命令）送进来，由角色去演；核心不替宿主算数值。

桌面端/安卓端的 RP 前端继续走 Tauri，与本协议并行开发；两边读的是同一份行协议解析，所以事件语义一致。

## 2. ABI

动态库名 `diorama`（Linux `libdiorama.so`、Windows `diorama.dll`、安卓 `libdiorama.so`），头文件 `crates/dio_ffi/include/diorama.h`。

| 函数 | 作用 |
|---|---|
| `dio_version()` | 库版本，静态字符串，不释放 |
| `dio_protocol_version()` | 协议版本（本文的 v 号） |
| `dio_engine_start(request_json, &error)` | 起一场对话；失败回 NULL，错误 JSON 写进 `error` |
| `dio_engine_send(engine, command_json)` | 执行一条命令，回结果 JSON |
| `dio_engine_poll(engine, timeout_ms)` | 取下一个事件 JSON；超时回 NULL；`ended` 之后永远 NULL |
| `dio_engine_free(engine)` | 结束（正在生成就打断）并释放 |
| `dio_string_free(s)` | 释放库返回的字符串 |

规则：

- 所有字符串 UTF-8、以 NUL 结尾。库返回的字符串只能用 `dio_string_free` 释放。
- 一个线程阻塞在 `poll`，另一个线程 `send`，是预期用法。
- 任何入口都不会让 panic 穿过 C 栈：出错一律回错误 JSON。
- ABI 不承载结构体。新增能力 = 新命令或新事件字段，头文件不变。

## 3. 开局请求

```json
{
  "protocol": 0,
  "cards_dir": "/path/to/cards",
  "user": "user_00000001",
  "characters": ["char_00000001@王都:城区:酒馆"],
  "character": null,
  "store": "/path/to/memory.db",
  "session": "new",
  "window": null,
  "settings": { "DIORAMA_CHAT_ENDPOINT": "https://…", "DIORAMA_CHAT_MODEL": "…" }
}
```

| 字段 | 必填 | 说明 |
|---|---|---|
| `protocol` | 是 | 与库不一致直接拒绝 |
| `cards_dir` | 是 | 角色卡目录 |
| `user` | 是 | 玩家自己的卡，`user_` 开头 |
| `characters` | 否 | 出场角色，`id[@界:区:景[:处][:状态]]`，规则与 `diorama chat --characters` 相同 |
| `character` | 否 | 正在对话的角色，缺省取 `characters` 第一个 |
| `store` | 否 | 记忆数据库路径，缺省用引擎默认位置 |
| `session` | 否 | `"new"`（默认）或已有世界的 id |
| `window` | 否 | 进入提示的历史回合数 |
| `settings` | 否 | `DIORAMA_*` 键值，与 `env.conf` 同一套键；库**不读**进程环境变量和磁盘上的 `env.conf`，没给的键用内置默认值 |

未知字段一律拒绝（拼错的键不能被悄悄忽略）。

## 4. 命令

结果统一为 `{"ok":true,…}` 或 `{"ok":false,"error":{"code":"…","message":"…"}}`。

| `type` | 字段 | 说明 |
|---|---|---|
| `say` | `text`（单行） | 玩家说一句话或一条斜杠命令（`/move`、`/as` 等，与桌面端相同）。多行请拆成多次 |
| `cancel` | — | 打断当前回合；整场对话结束，随后到 `ended`（`reason: cancelled`）。结果带 `joined` 表示是否已在预算内收尾 |
| `end_input` | — | 不再有输入：答完手上这一回合后正常收尾 |

错误码：`bad_command`、`unknown_command`、`bad_handle`、`closed`（对话已结束）、`busy`（上一回合还没读走输入）、`panic`、`start_failed`。

## 5. 事件

每个事件都有 `type`。宿主必须忽略不认识的 `type` 和字段。

| `type` | 字段 | 含义 |
|---|---|---|
| `session` | `session_id` | 本场世界的 id（新建时由引擎分配） |
| `busy` | `busy` | 这一回合开始回答 / 回到等输入 |
| `speaker` | `speaker_id`, `reason` | 导演选定下一位说话人；`reason` 可为 null |
| `phase` | `speaker_id`, `gender`, `kind`, `detail` | 回答进度：`start` `recall` `tool` `compose` `retry` `error` |
| `stream` | `speaker_id`, `speaker_name`, `text` | 流式增量文本 |
| `stream_reset` | — | 丢弃尚未收齐的半句（重说或中止） |
| `reply` | `text`, `speaker_id`, `speaker_name`, `turn_id`, `scene` | 一条回复收齐；`speaker_id` 对不上时为 null，宁缺不错 |
| `note` | `text` | 运行时提示，不是任何角色说的话 |
| `lane` | `lane`, `state`, `detail` | 后台模型通道状态：`idle` `working` `ok` `retrying` `parked` |
| `card_proposal` | `proposal_id`, `caller` | 回合停在一张角色卡提案上，等宿主处理 |
| `tool_calls` | `turn_id` | 该回合带工具调用，详情以后由查询命令读取 |
| `background_job` | `job` | 后台任务到终态 |
| `ended` | `reason`（`finished`/`cancelled`/`aborted`），`recorded_turns` 或 `message` | 终止事件，之后没有任何事件 |

一个典型回合：`busy(true)` → `speaker` → `phase…` → `stream…` → `reply` → `busy(false)`。

终端界面才用的两种排版块（模型状态行、`=== 角色状态 ===` 表）不是契约，不会成为事件。

## 6. 不可绕过的宿主规则

这些由核心保证，宿主无法通过协议关闭：

- 听觉隔离：角色只知道它听得见的话（见 `CharacterPosition::hearing_path`、第四级默认隔音）。
- 状态归属：角色的心情、关系、记忆只经核心的写入路径修改（见 `STATE_OWNERSHIP_CONTRACT.md`）。
- 有导演时，导演决定每一位下一个说话人，或交还玩家。

## 7. v0 还没有的（规划）

- 查询命令：角色状态、关系、记忆、地点树、历史回合。
- 宿主数据区：每个世界、每个角色一块带命名空间的数据，随存档走（角色卡 `extensions.rule_hooks` 已预留）。
- 宿主上下文：`say` 附带一段只给本回合的局面说明（「她现在 15 岁，刚学完剑术」），不落入台词记录。
- 多玩家：多个 `user_` 角色同场，事件按每个玩家的听觉过滤（权限隔离）。运行时目前有几处默认只有一位玩家：场景分组取第一个 user、导演只会交还给单一玩家、记录里发言人写成「玩家」。
- WebSocket 传输：同一套 JSON，给网页和调试工具。
- 诊断输出：引擎的警告与重试提示目前直接写进进程 stderr（桌面端同样如此），以后改成 `log` 事件，嵌入方不必接管 stderr。
- 卡牌与世界管理命令（导入、新建、删除，删除类保留二次确认语义）。

## 8. 待定

- **许可证**：仓库是 AGPL-3.0-only。链接本库的程序会受 AGPL 约束，社区插件要能闭源或用别的许可证，需要给 ABI 加例外条款或另行授权。发布前要定。

## 变更记录

- 2026-12-27 v0：七个函数、三条命令、十三种事件。
