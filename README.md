# Diorama

> ⚠️ v0.1.0-alpha 未经测试：预发布版本，功能与数据格式仍会变动，升级前备份数据目录。

Diorama 是本地优先的 AI 角色扮演（AI-RP）运行时：Rust 引擎 + Tauri 2 / React 客户端，桌面（Windows、Linux）与安卓共用一套代码。

一场戏不交给「一个模型 + 一段长提示词」，而是拆成几条分工明确的模型通道：对话通道生成角色台词，导演通道决定由谁接话，结算通道维护客观世界状态，记录通道为每个角色写入记忆，另有通道生成角色卡与立绘。每个角色的所见、所闻与记忆，都由引擎按视角裁剪后再交给模型。

数据全部存在本机 SQLite；模型使用任意 OpenAI 兼容接口，密钥由用户在本机配置。

---

## 目录

- [核心设计](#核心设计)
- [功能一览](#功能一览)
- [架构](#架构)
- [快速开始](#快速开始)
- [配置](#配置)
- [斜杠命令](#斜杠命令)
- [测试与 CI](#测试与-ci)
- [打包与发布](#打包与发布)
- [文档](#文档)
- [License](#license)

---

## 核心设计

**按视角组装输入。** 每个角色每次发言的输入只包含该角色可感知的内容：自己的角色卡、自己的记忆、所在场景中感知范围内的人与事。他人的内心、隔墙的对话、未曾见过的人不进入该角色的上下文。私密状态（例如寄宿关系）只对当事双方可见。

**模型提出变更，引擎校验后写入。** 模型通过工具提出移动、受伤、值得记录的事件等变更，由引擎校验、结算并持久化；用户可随时用斜杠命令或界面直接修改。

**世界知识与角色内容分开存储。** 设定集（lorebook）是一个世界共享的公共知识，不按角色存储；角色的内心、经历与关系只存在角色卡、角色状态与记忆中。设定集的「人物」章只收录世人眼中的公众形象。

**全部提示词可编辑。** 每条通道的提示词都是模板，内置版本随代码发布，用户可在设置「高级」页逐条覆盖，下一次调用即生效。

---

## 功能一览

### 对话与演出
- 单角色对话与多角色同场共用同一套回合循环、状态与记忆。
- 每次发言可生成多个候选回复，选定或改写后写入；支持 `/retry` `/continue` `/edit`。
- 长按消息：复制、编辑、多选。手动编辑保留版本（‹n/m› 切换）；重新生成原地替换，不产生分支。
- 「帮我回复」：按当前局面生成若干条可选的玩家发言。
- 耗时较长的模型调用均可取消，等待期间显示占位卡、计时与打字机效果；回合末结算出的世界变化以状态行提示。
- 图片输入（多模态模型），可配置在后续若干用户回合中重放。

### 导演
- 每个用户回合决定由谁接话、是否引入新角色。两种后端：普通对话模型，或专用的「决策模型」接口（点名判定、按倍数筛选候选人）。
- 点名、称呼与公开身份都参与判定；只闻其声、未见其人时不新建角色。
- 可关闭，也可开启省话模式。

### 选角与角色卡
- 剧情中出现新角色时，选角层结合世界总纲、玩家所在场景与整本设定集生成角色卡，经「预填 → 确认」后入场。
- 角色卡分为三层：不随剧情变化的 core（种族、公开身份、核心身份 / 性格 / 原则、角色锚点、长期目标、称呼等）、带过期策略的开场情境，以及可调整的接口层；运行时状态（健康、位置、情绪、关系）单独存储。
- 立绘通道：OpenAI 兼容图像接口、ComfyUI、SD WebUI；头像与立绘分别取景裁切。
- `.char` 格式导入 / 导出（桌面与安卓）。
- 外部角色卡导入：酒馆 / RisuAI / 角色卡 V1 V2 V3 的 JSON、PNG / APNG 与 charx 包。宏替换后机械预填成待确认提案，配角单独成卡，源卡的世界书随卡保存；确认后才入库。

### 世界、地图与状态
- 地图分四层：界（Realm）/ 域（Zone）/ 场（Scene）/ 细节（Detail）。上两层的改动进入审批队列，下两层自由生成。
- 健康（正常 / 受伤 / 昏迷 / 死亡 / 沉睡）、位置与场景事件由结算通道在回合末统一结算；也可用 `/set` `/heal` `/move` 手动修改。
- 世界向导：由一句构思生成世界计划与标准结构的设定集（世界总纲、地区与地理、势力与组织为必备章，人物、种族与生物、物品与术语为可选章），追问轮数可配置。
- 追随与寄宿：角色可追随玩家移动；也可寄宿在玩家身上（类似「药老」），共享玩家视角、读取玩家心声（`#…#`），可自行现身或隐去。

### 记忆
- 记录通道在对话过程中自动提取记忆，并判定与已有记忆的关系：新增、更新或替换。
- 召回以本地语义检索（ONNX，e5 multilingual small）为主，词法召回作为后备，无需联网。
- 角色可在对话中写入自己的记忆；用户可在角色状态页查看、添加、删除记忆。
- 世界管理：故事书按章 / 节 / 小节组织对话；选定角色后，可将一章写入记忆，方式为分视角写入，或写成一条附带来源的整体记忆。

### 客户端
- Tauri 2 + React 19 + Tailwind 4；手机竖屏、平板与横屏各有对应布局。
- 六条通道（对话、记录、导演、结算、角色卡、立绘）逐条配置端点、模型、密钥与采样参数；只有对话通道必需，其余五条按需启用。

---

## 架构

```
┌──────────────── frontend/ (Tauri 2 + React) ────────────────┐
│  narrative/  character/  world/  settings/  sessions/ ...   │
│  src-tauri/   薄壳：命令转发到 dio_app                       │
└──────────────────────────────┬──────────────────────────────┘
                               │
┌──────────────────────────── crates/ ────────────────────────┐
│ dio_app        回合循环、工具、六条通道、导演 / 选角、结算、 │
│                记忆提取与合并、世界向导、斜杠命令            │
│ dio_core       核心类型：角色卡、作用域与视角投影、session、 │
│                渲染管线、记忆领域模型                        │
│ dio_llm        OpenAI 兼容 HTTP 后端、提示词模板、记忆提取   │
│ dio_lorebook   设定集与角色的世界观（不按角色存）            │
│ dio_retrieval  记忆检索：ONNX 语义 + 词法后备               │
│ dio_store      SQLite 持久化（schema v45，只升不降）         │
│ dio_bg_queue   后台任务队列（FIFO + 指数退避）              │
│ dio_bg_worker  后台任务执行                                 │
│ dio_cli        命令行入口                                   │
└─────────────────────────────────────────────────────────────┘
```

### 一个回合

1. 玩家发言（或斜杠命令）进入当前世界。
2. 导演决定由谁接话；需要新角色时交由选角层处理。
3. 为每个发言者单独组装输入：角色卡 + 状态 + 召回的记忆 + 感知范围内的场景与对话 + 相关设定。
4. 对话通道生成台词，期间可调用工具：`perceive_nearby`、`observe_target`、`recall_memories`、`recall_world_lorebook`、`get_own_state`、`propose_state_change`、`write_own_memory` 等。
5. 回合结束时，结算通道写入状态变化；记录通道在后台提取记忆。

### 六条通道

| 通道 | 职责 |
| --- | --- |
| 对话 Chat | 角色台词与行动 |
| 记录 Write | 记忆提取、去重与合并 |
| 导演 Director | 决定由谁接话、何时引入新角色 |
| 结算 State | 回合末客观状态结算 |
| 角色卡 Card | 角色卡生成与补全 |
| 立绘 Portrait | 角色图像（可留空，不影响文字） |

**只有对话通道必需**：改端点、模型与密钥三处即可开始对话。其余五条按需启用，未配置时的表现：

| 未配置的通道 | 缺省表现 |
| --- | --- |
| 记录 Write | 不提取记忆；已入库的记忆照常召回 |
| 导演 Director | 退回轮转与衰减规则选人 |
| 结算 State | 不自动结算状态；`/set` `/heal` `/move` 手动修改照常可用 |
| 角色卡 Card | 角色卡生成与补全不可用，已有角色照常对话 |
| 立绘 Portrait | 无立绘，不影响文字 |

五条可选通道也能指向同一个服务商与模型：在设置里逐条覆盖端点、模型与密钥即可。

---

## 快速开始

### 环境

- Rust stable（`rust-toolchain.toml` 已固定，含 rustfmt / clippy）
- Node.js 与 npm
- Linux 桌面需 WebKit2GTK / GTK 开发包（见 `.github/workflows/release.yml` 中的依赖列表）

### 桌面开发

```bash
./dev.sh            # 启动 Tauri 开发环境（仓库自带脚本）
```

Linux 下中文输入法（fcitx5 + WebKit2GTK）的配置说明见 `dev.sh` 头部注释；`scripts/check-linux-ime.sh` 用于只读诊断。

启动后在设置「连接」页填写对话通道的端点、模型与密钥，即可开始对话；记录、导演、结算、角色卡与立绘五条按需启用。

### 命令行

```bash
cargo build --release -p dio_cli --bin diorama --features llm-http

# 单角色
target/release/diorama chat --cards <cards_dir> --user user_00000001 \
  --character char_00000113 \
  --store /tmp/test.db --session test --window 20

# 多角色（角色ID@界:域:场:细节）
target/release/diorama chat --cards <cards_dir> --user user_00000001 \
  --characters "char_00000113@世界:长安:酒馆:大厅,char_00000125@世界:长安:酒馆:后院" \
  --store /tmp/test.db --session test --window 20 \
  --dump-chat /tmp/dump.txt
```

---

## 配置

客户端设置是主要配置入口；命令行与自动化测试也可使用环境变量。常用变量：

| 变量 | 说明 |
| --- | --- |
| `DIORAMA_HOME` | 数据目录，默认 `~/.diorama` |
| `DIORAMA_{CHAT,WRITE,DIRECTOR,STATE,CARD,PORTRAIT}_ENDPOINT` | 各通道端点 |
| `DIORAMA_{CHAT,WRITE,DIRECTOR,STATE,CARD,PORTRAIT}_MODEL` | 各通道模型 |
| `DIORAMA_{CHAT,WRITE,DIRECTOR,STATE}_API_KEY` | 各通道密钥 |
| `DIORAMA_DIRECTOR_API_KIND` | `chat`（默认）或 `decision` |
| `DIORAMA_DIRECTOR_ENABLED` / `DIORAMA_STATE_ENABLED` | 导演 / 结算开关（未设置时开启） |
| `DIORAMA_HISTORY_WINDOW` | 对话历史窗口（发言记录条数） |
| `DIORAMA_REPLY_CANDIDATES` | 每次发言的候选回复数 |
| `DIORAMA_PROMPT_DIR` | 提示词覆盖目录 |
| `DIORAMA_E5_SMALL_MODEL_DIR` / `DIORAMA_ONNXRUNTIME_DYLIB` | 本地语义检索模型与 ONNX Runtime |

完整列表见 `crates/dio_app/src/config.rs` 与 `endpoints.rs`。

---

## 斜杠命令

| 命令 | 作用 |
| --- | --- |
| `/status` | 查看当前世界全部角色的位置与健康状态 |
| `/move <角色ID> <界:域:场:细节>` | 手动移动角色 |
| `/heal <角色ID> <状态>` · `/set <角色ID> <状态>` | 修改健康状态（`/set` 可附带对话） |
| `/map` · `/pending` · `/approve <id>` · `/reject <id>` | 地图变更的查看、编辑与审批 |
| `/retry` · `/continue` · `/edit <内容>` | 重新生成、续写、改写最近一次角色发言 |
| `/as <角色ID> <台词>` | 替角色写一句台词（不经模型） |
| `/lore <角色ID> [@文件 \| 文本]` | 角色下次发言前重读设定，或注入指定内容 |
| `/follow` · `/unfollow` | 追随 / 取消追随玩家 |
| `/reside` · `/unreside` · `/manifest` · `/hide` | 寄宿、结束寄宿、现身、隐去 |
| `/allow <角色ID> <离开\|现身> <开\|关>` | 设置角色是否可自行离开 / 现身 |

---

## 测试与 CI

```bash
cargo test --workspace           # Rust 全部 crate
cd frontend && npx tsc --noEmit && npm test   # 类型检查 + vitest
```

- `dio_app` 测试负载较高，建议使用 `-j2` / `--test-threads 2`。
- 涉及状态结算的集成测试固定 `--state-quiet-rounds 0`。
- CI（`.github/workflows/ci.yml`）包含四个作业：workspace 测试、前端 tsc + vitest、打包闸门自检、src-tauri 测试，汇总结果回写到 issue。

---

## 打包与发布

### 自动发布

推送 `v*` 标签触发 `.github/workflows/release.yml`，构建 Windows 压缩包、Linux tar.gz 与安卓 APK，并生成 Release 草稿。

### 安卓本地打包（arm64）

```bash
scripts/package-android.sh             # 调试签名，可直接安装到手机
scripts/package-android.sh --release   # release 编译 + 发布证书签名
```

工具链、发布证书与 CI secret 见 [`docs/android-release.md`](docs/android-release.md)。

---

## 文档

- `docs/design/`：设计文档
- `docs/FRONTEND-COPY-STANDARD.md`：界面文案规范
- `docs/research/`：调研与评估
- `docs/CLUSTER-DESIGN.md`：场景聚类与听觉范围设计
- `docs/android-release.md`：安卓打包与签名

## License

[GNU AGPL-3.0](LICENSE)
