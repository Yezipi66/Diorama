# 图片输入设计

> 状态：设计定稿，实现进行中（2026-12-04）
> 相关：`docs/CLUSTER-DESIGN.md`（簇与可见性）、`docs/design/STATE_OWNERSHIP_CONTRACT.md`

## 1. 目标与非目标

**目标**：玩家在对话里贴图，图片随那条发言进入模型请求，由对话模型直接读图。不引入单独的识图 / OCR 模型 —— OCR 是多模态模型的副产品。

**非目标**：

- 不做专用 OCR 通道。
- 不做「只给某个角色看这张图」。私聊图需要每个角色一份上下文，与「簇 + 场景」的可见性模型冲突。
- 不限制张数。能传几张由对方 endpoint 与模型能力决定，软件不拦；网关报错原样返回。

## 2. 数据形态

图片是**一条发言的附件**，不是独立实体：

- `turns` 表只增加附件表（`turn_id`、文件路径、sha256、宽高、media_type），`body` 仍是文本；
- 图片文件落在世界目录下的附件目录，删除世界时随世界清理；
- 附件没有自己的 `scene_id` / `cluster_id` —— 它继承所属发言的那一份。**这是可见性只有一个判定源的前提**。

## 3. 传输

`ChatMessage` 增加 `images: Vec<ImagePart>`，`content` 保持 `String`：

```rust
pub struct ImagePart {
    pub media_type: String,   // image/png
    pub data_base64: String,  // 不含 data: 前缀
}
```

编码由调用方完成（它负责读文件），`dio_llm` 不引入 base64 依赖。

线上格式（OpenAI 兼容，`backend/http_chat.rs::payload`）：

```json
{"role": "user", "content": [
  {"type": "text", "text": "…"},
  {"type": "image_url", "image_url": {"url": "data:image/png;base64,…"}}
]}
```

无图时仍是字符串 `content`，与现状逐字一致 —— 现有网关、现有测试不受影响。

**网关差异**：Anthropic 用 `{type:"image", source:{type:"base64", media_type, data}}`，Gemini 用 `inline_data`。本设计只实现 OpenAI 兼容形态；其它形态在适配层另开分支，不做「一套格式兼容所有」的猜测。

## 4. 窗口与重发

**窗口先裁**：图片跟着它的发言走，发言不在本次组装结果里，图自然不在。

**重发闸**（叠加在窗口之上，用于控制预算）：设置两项，默认用户轮 5。

| 设置 | 取值 | 默认 |
|---|---|---|
| `DIORAMA_IMAGE_REPLAY_MODE` | `user` / `character` | `user` |
| `DIORAMA_IMAGE_REPLAY_ROUNDS` | 整数，`0` = 只发当前轮 | `5` |

判据（按模式二选一）：

- **用户轮**：`当前用户回合 − turn.user_round < N`。
- **角色轮**：该角色倒数第 N 条发言的 `seq` 作为水位线，`turn.seq >= floor`（不足 N 条取 0）。

**两种模式都实现、都露出设置、不做自动切换、不写推荐语**。选择权归用户：角色轮模式下长期沉默的角色范围会变宽（「他最近 N 次开口之间发生的事」），这是该模式的定义；要收紧就切用户轮。

**不能用 `actor_round` 相减做角色轮判据**：它记的是该行**说话人**的计数，玩家发言那一行存的是玩家的条数，两者相减没有意义。

被重发闸排除的图片，其发言文本里写死「附件未随本轮重发」，让模型知道这里缺东西，而不是对着「（见下图）」凭空补。

## 5. 可见性

**唯一判定源是发言本身**，不另建一套：

- 模型侧：窗口取数用 `judge_turns(character, turns, trail)`（`crates/dio_core/src/memory/visibility.rs`）。图与文过同一道闸。
- 界面侧：`visibility_map` 决定当前视角可见的记录；缩略图随整条消息一起隐藏，不允许「文字藏起来、图还在」。
- 摘要侧：图不进摘要。滚动摘要只记「此处附了一张图」，不描述内容 —— 描述就是编。

## 6. 失败路径

| 情况 | 处置 |
|---|---|
| 图片文件缺失 | 不静默跳过：该条按「附件不可用」写出并告知，模型知道缺东西 |
| 网关不支持 image part（400） | 报错原样返回，不悄悄降级成纯文本，也不丢图 |
| base64 过大 | 不预截断；由网关报错。若要压，在客户端预处理阶段做（长边 1568、转 JPEG），不在请求层偷偷缩 |

## 7. 待定

- 历史里的图片在界面上如何回放（缩略图 / 占位 / 点击查看原图）。
- 删除单条发言时附件的清理时机。
- 除 OpenAI 兼容之外的协议（Anthropic / Gemini）是否要做，取决于用户实际使用的网关。
