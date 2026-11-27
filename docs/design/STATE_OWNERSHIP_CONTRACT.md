# 状态归属契约：谁改谁的状态

状态分三层写入，权限各不相同。Owner 裁决（2026-11-27）：

| 路径 | 谁能改 | 是否审核 | 落地时机 |
|---|---|---|---|
| 角色改自己 | 角色 | 免审核 | 回复落盘后即时生效 |
| 角色改他人 | 角色只提议 | 主人审核 | 允许 / 编辑后允许才落地 |
| StateLLM 结算 | 客观事实层 | 无（模型裁决） | 静默满 5 轮才触发一次 |

## 一、角色改自己：免审核

`set_own_state` / `set_own_position` / `set_own_emotional_state` / `set_own_personality`
等工具返回内部 marker，由 chat loop 拦截并直接写 kernel + store + history。
唯一的例外是自改位置到地图上还不存在的地点：那要写 `pending_map_changes`
等主人确认节点，属于「地图节点审批」，不是状态审核。

## 二、角色改他人：提议 + 主人审核

新工具 `propose_character_state` 只产出 marker，**不写任何状态**：

- 参数：`target_id`、`field`（health / position）、`before`、`after`、`reason`；
- 提议自带改前 / 改后值，不能指向自己，目标必须在当前名册；
- 健康值用小写枚举（normal / injured / ...），位置用 `界/域/场[/处]`；
- 一轮内同一 `(target, field)` 只登记第一个提议。

回复落盘后 marker 写进 `pending_state_changes`（v41），等主人四选一：

- **允许**：直接用 `after` 值写客观状态层，`state_history` 留痕，静默计数清零；
- **编辑后允许**：先改 `after` 值再走同一落地路径；
- **拒绝**：删 pending，状态不动；
- **交由 StateLLM**：把提议作为 `StateProposal` 写进 job payload
  （`bg_jobs` 已有 `proposal` 消费分支），由 god's-eye 对照对话证据重新判定。

`before` 是给主人看的依据，不是落地时必须匹配的锁：主人有权改主意。

## 三、StateLLM：静默兜底，不再每轮跑

StateLLM 从「每轮结算」改为「连续 5 轮无任何状态变更才触发一次」。
按世界（session）记静默轮数（`state_llm_quiet_rounds`，v40）：

- 每个用户回合结束，若没有任何状态变更事件，静默轮数 +1；
- 任何状态变更（角色自改 / 主人改 / StateLLM 改 / 提议批准落地 /
  交由 StateLLM 后落地）都清零；
- 静默满 5 触发 StateLLM，**触发即清零** —— 即使判定 `none` 也算已变更，
  避免什么都没判出来却每轮重复触发。

「角色状态变更」是显式事件，不数 `state_history`：情绪、关系、内在字段
改状态却不写那张表，而「开场位置」种子行在表里却不是变更。

测试可用 `--state-quiet-rounds 0` 让结算每轮触发；生产默认 5，
该参数不是设置页旋钮（避免造一个没有产品理由的控件）。

## 四、不变量

- chat 仍能改自己，不能改别人；「改别人」只产出提议，工具层不落地；
- 客观事实层只有一个裁决者：角色提议不绕过主人，主人批准后不再问 StateLLM；
- round barrier 顺序保证不因触发频率改变：结算按严格顺序落在后续 drain 中。
