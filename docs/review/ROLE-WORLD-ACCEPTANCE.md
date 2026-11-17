# 角色立场（role-world）验收台账

更新日期：2026-11-13。范围：`role_world` 接替原「世界设定槽」的完整链路——
生成、持久化、每轮注入、工具读回、前端展示。

本文件是 `docs/review/LOREBOOK-ACCEPTANCE.md` 的**下游**：那份记录世界规则
（lorebook，世界的 canon），这份记录**角色对规则的私人理解**（role-world）。
两者是不同的东西，混淆会同时破坏两边：规则是客观共识，理解是可以错的观点。

旧口径（2026-11-10 设计意图里的 `write_world_setting` 工具 + `CharacterBinding`
上的 `world_setting` / `world_setting_round` 两字段）**已被取代**，不是待实现的
TODO。见下文「被取代的设计」。

## 一、接替关系（这是本文件存在的原因）

设计意图原文要求：第 5 轮角色**必须调用 `write_world_setting`** 把世界理解写进
状态槽，没调用则重试；之后不再注入，角色可经 `recall_world_lorebook` 读回。

落到代码时，写入侧被**搬到后台 lane**，而不是留在 ChatLLM 的工具面上：

| 原设计（2026-11-10） | 现行实现（2026-11-13） |
| --- | --- |
| ChatLLM 工具 `write_world_setting` | 后台 `JobKind::RoleWorld`（`role_world_tool.rs`） |
| `CharacterBinding.world_setting: Option<..>` | 独立表 `role_worlds`，键 `(session, character)` |
| `CharacterBinding.world_setting_round: u32` | `divergence_counters`，`field='role_world'` |
| 强制写 + 缺调用重试 | 轮次计数器 `FIRST_INTERVAL = 5`，**提交确认后才清零** |
| `recall_world_lorebook` 读槽 | 同名工具，读 `role_worlds`（读的是**立场**，不是 lorebook） |

这个决定的理由写在 `crates/dio_app/tests/self_written_memory.rs:570` 与
`role_world_tool.rs` 模块头：**写入需要一次 LLM 往返**，把它放进角色正在说话的
回合里会让用户多等一轮；提交（`submit`）是同步的、便宜的，生成是异步的。
所以工具面只保留**读**（`recall_world_lorebook`），写归后台。

> 结论：`write_world_setting` 这个工具名在整个仓库**没有任何实现**，只在一处
> 测试注释里作为历史被提及。搜索它得到的唯一命中不是代码，是说明。

## 二、链路（每段都可单独验证）

1. **计数**：`role_world_counter.rs:52` `FIRST_INTERVAL = 5`、
   `RECUR_INTERVAL = 50`。只对**发过言的角色**计轮（缺席的回合不算他活过）。
2. **提交**：`chat.rs` 回合末尾，计数到期 → `role_world_tool::assemble_prompt`
   当场装配提示词 → `submit_role_world_depending_on` 入队
   （`JobKind::RoleWorld`，载荷里带**冻结的** prompt）。
3. **清零**：只在 `queue.submit` 返回 `Ok` 后 `clear_after_submit`。
   失败**不清零**，下一轮再试——这是与 `divergence.rs` 相反的刻意选择
   （丢一次分歧评估只是少看一眼；丢一次立场是角色失去了位置）。
4. **生成**：`role_world_prompt::apply_role_world` 收答案 → 空答案算
   `Declined`（成功，不重试）→ 校验 id → `write_role_world` 落库。
5. **注入**：`role_world_inject::current_reading` 每轮现读（不靠滑动窗口），
   经 `CharacterScope.role_world`（槽位 75）渲染。
6. **读回**：`chat_tools::recall_world_lorebook`（:1645），无参数、自持。
7. **主动重想**：`chat_tools::reconsider_the_world`（:170），
   工具名 `reconsider_the_world`（`role_world_tool.rs:33`）。
8. **展示**：`frontend/src-tauri/src/lib.rs:5245` `get_role_world`（session 取自
   运行中 config，**不接受前端传入**）→ `CharacterManager.tsx` 状态 tab
   「角色立场」三态（已形成 / 尚未形成 / 读取失败）。

## 三、验收状态（2026-11-13 实测）

命令与结果均为本次真实执行，不是引用旧记录。

| 测试目标 | 结果 | 覆盖 |
| --- | --- | --- |
| `--test role_world_injection` | 5 passed, 1 ignored | 每轮恰好一次、重启后仍在、无立场不虚构 |
| `--test role_world_end_to_end` | 9 passed | 第 5 轮出读数、第 54/55 轮复算、计数跨重启 |
| `--test role_world_tool` | 5 passed | 冻结提示词、空提示词拒收、失败不丢计数 |
| `--test role_world_handler` | 4 passed | 落库归属、空答案拒收、二次生成版本递增 |
| `--test role_world_job` | 4 passed | 载荷往返、外来载荷拒收 |
| `--test recall_world_lorebook` | 4 passed | 工具在面上、读自己、读不到别人的 |
| `--test role_world_counter_persistence` | 5 passed | 计数落盘、与世界不撞键 |
| `--test lorebook_injection` | 15 passed | 前 5 轮注入、第 6 轮停止（上游对照） |
| `cargo test -p dio_core` | 全绿（279 + 各集成） | 核心类型未被破坏 |
| `cargo check --workspace --tests` | exit 0 | 工作区可编译 |

**未验收**：真实 Tauri → SQLite → 下一角色回合的端到端（需整机二进制与真模型）。
上面是「测试级 + 静态级」证据，不等于真机走通。

**关于 dev server**（2026-11-13 更正）：旧记录说 inotify 耗尽导致 vite 起不来。
实测 `vite` ready 222ms、HTTP 200；真正的坎是它默认只绑 `[::1]`，用
`--host 127.0.0.1` 即可。本机剩下的障碍是 `diorama-ui` 测试二进制链接时
超出 2048 MiB 内存上限，不是启动器的问题。

## 四、本轮修掉的两处过期

1. `crates/dio_core/src/session/tests.rs` 的 `CharacterBinding` 构造器带
   `world_setting` / `world_setting_round` 两字段——`binding.rs` 里从未存在过，
   整个 workspace 因此**编译不过**。已删除；这是被取代设计的残留，不是待补的坑。
2. `role_world_injection.rs::a_character_with_no_reading_carries_none` 断言
   「世界在第 2 轮完全消失」。该断言写于 `a414345`（2026-09-30，注入仅首轮），
   `5924bc1`（2026-11-10）改成前 5 轮后未同步，于是它断言了代码**故意不再有**的
   行为。已改为断言世界**仍在**第 2 轮（并由 `lorebook_injection` 从另一侧钉住
   第 6 轮消失）。用 `zz_probe_world_segment` 实测确认边界：单一会话连说六句，
   第 1–5 轮世界在 `seg 4`（world scope），**第 6 轮整份提示里都没有它**
   （world scope 与 history 皆无）。

顺带修正 `chat.rs` 里「20 rounds to the first」的注释——常量早已是 5。

## 五、与设计意图的差异（需 owner 确认）

- **「第 5 轮必须调用、否则重试」**：现行实现不是「模型必须调用工具」，而是
  「第 5 轮计数器到期 → 后台必定生成」。「必须调用」的强制性**在效果上等价**
  （立场一定会在第 5 轮产出），但**归因不同**：不是模型选择，是调度器。
  如果 owner 要的是「模型显式表态」这一语义，需要另加。
- **模型不可撤回**：`RoleWorldSource::Manual` 已定义但当前**无写入路径**
  （owner 手工改立场的入口未建）。前端是只读的。
- 前端三态是静态/单测级，未做浏览器走查。
