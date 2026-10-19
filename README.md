# Diorama

> 一个对话，一个世界。角色们各自看见、各自记得、各自行动。

Diorama 是一个本地运行的多角色 AI 角色扮演（AI-RP）桌面应用，Rust 内核 + Tauri 2 + React。

它和多数 RP 工具的区别在于：**没有一个全知的叙述者替所有角色说话**。每个角色只能通过自己的感知工具了解在场的人和发生的事，自己读取和更新自己的状态，自己决定是否开口、对谁开口。世界的客观事实由一个独立的 State LLM 裁决，而不是由任何一个角色说了算。

> ⚠️ 开发阶段（pre-alpha）。数据格式、存档和界面都会无预告变化，不保证旧数据可读。

---

## 它能做到什么

- **信息不泄露**：不在场、昏迷、被瞒着的角色，拿不到他不该知道的东西。秘密就是秘密。
- **该沉默的人不会说话**：昏迷、睡着、死亡、离场的角色自动退出发言轮转；用户用 `@` 点名时可以明确覆盖。
- **角色之间会互动**：发言调度不是“用户一句、AI 一句”，角色会互相回应、插话、争执。
- **内心想法与台词分开**：括号里的内容是角色的内心想法或未被察觉的观察，只进入该角色自己的记忆，其他角色看不到。
- **每个世界独立**：一个对话就是一个世界，有自己的地图、角色状态和记忆；角色卡在所有世界间共享，状态只属于当前世界。
- **历史可以改**（开发中）：编辑、删除、重生成某一回合时，旧版本保留，依赖它的后台任务自动作废重排；如果那句话是某条记忆的依据，会提示你决定要不要改记忆。

## 架构一览

```
          用户输入
             │
     ┌───────▼────────┐
     │  Director LLM  │  决定谁接话（受健康状态 / 在场约束）
     └───────┬────────┘
             │
     ┌───────▼────────┐    感知 / 记忆召回 / 状态提议 等工具
     │   Chat LLM     │◄──────────────────────────────┐
     │（每个角色独立） │                               │
     └───────┬────────┘                               │
             │ 台词 + 内心想法（按可见范围隔离）       │
     ┌───────▼────────┐    ┌──────────────────┐       │
     │   State LLM    │    │ Write/Memory LLM │       │
     │ 客观世界状态裁决 │    │  记忆提取与整理   │───────┘
     └────────────────┘    └──────────────────┘
          （后台队列异步执行，不阻塞对话）
```

| 模块 | 职责 |
|---|---|
| Chat | 角色演出。只看得到自己感知到的东西 |
| Director | 发言编排：下一个说话的是谁 |
| State | 健康、位置、场景事件等客观状态的裁决 |
| Write / Memory | 从对话中提取、整理角色记忆 |

地图分四层：Realm / Zone / Scene / Detail。上两层的改动需要审批，下两层自由生成。

## 仓库结构

```
crates/
├── dio_core/       核心类型、会话、渲染管线
├── dio_store/      SQLite 持久化（bundled，无需系统 sqlite）
├── dio_retrieval/  记忆检索：ONNX embedding 语义召回 + 词法召回降级
├── dio_llm/        LLM provider 适配、prompt 模板、记忆提取
├── dio_lorebook/   世界设定（lorebook）与角色对世界的认知（role-world）
├── dio_app/        编排层：聊天循环、工具系统
├── dio_bg_queue/   后台任务队列（FIFO + 指数退避）
├── dio_bg_worker/  后台任务执行器
└── dio_cli/        命令行入口（调试用）
frontend/           Tauri 2 + React 19 + Tailwind 4 + shadcn/ui
docs/               设计文档、研究、评审记录
scripts/            辅助脚本
```

## 快速开始

### 依赖

- Rust stable（见 `rust-toolchain.toml`）
- Node.js 20+
- Tauri 2 的系统依赖：见 [Tauri 前置条件](https://tauri.app/start/prerequisites/)
  （Linux 需要 `libwebkit2gtk-4.1-dev` 等）

### 运行桌面应用

```bash
cd frontend
npm install
npm run tauri dev
```

首次启动后在设置页填入各 LLM 的 API Key。任何 OpenAI 兼容的接口都可以用。
API Key 保存在本机，文件权限 `0600`，界面上只显示掩码。

### 打包

```bash
cd frontend
npm run tauri build
```

推送 `v*` 标签时，GitHub Actions 会构建 Linux / Windows / macOS（Intel 与 Apple Silicon）安装包。

### 命令行（调试用）

```bash
cargo build --release -p dio_cli --bin diorama --features llm-http

export DIORAMA_CHAT_API_KEY=sk-xxx
export DIORAMA_DIRECTOR_API_KEY=sk-xxx
export DIORAMA_STATE_API_KEY=sk-xxx
export DIORAMA_WRITE_API_KEY=sk-xxx

target/release/diorama chat --cards <cards_dir> --user user_00000001 \
  --characters "char_00000113@世界:长安:酒馆:大厅,char_00000125@世界:长安:酒馆:后院" \
  --store /tmp/test.db --session test --window 20
```

### 测试

```bash
cargo test --workspace          # 默认离线：LLM 使用确定性桩，不需要网络
cd frontend && npm test
```

## 开发约定

- `master`：大步、少提交，每次合并解决一个真实问题并经过验证。
- `dev`：日常开发，小步提交。`master` 落后于 `dev` 是正常状态。
- 开发阶段不做数据迁移和兼容层，格式变了旧数据直接作废。

## 致谢与对比

Diorama 受 [Talemate](https://github.com/vegu-ai/talemate) 等项目启发。不同之处在于：Talemate 更接近“GM 推进剧情”，Diorama 则让每个角色拥有自己的感知边界和自我状态，由真实状态决定谁能开口。

## License

[GNU AGPL-3.0](LICENSE)
