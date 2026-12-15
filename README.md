# Diorama

Diorama 是一个本地优先的 AI 角色扮演（AI-RP）运行时：Rust 引擎 + Tauri 2 / React 客户端，桌面（Windows、Linux）与安卓共用一套代码。

它不把角色扮演当作「一个模型 + 一段长提示词」，而是把一场戏拆成几条分工明确的模型通道：演员只管说话，导演决定谁开口，结算员维护客观世界，记录员替每个角色写记忆，另有通道负责生成角色卡和立绘。角色只能知道自己该知道的东西——看得见什么、听得见什么、记得什么，都由引擎按视角裁剪后再交给模型。

> 状态：个人项目，持续开发中（v0.1.0）。数据全部存在本机 SQLite，模型走任意 OpenAI 兼容接口，密钥由用户自己配置。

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

**单角色是多角色的特例。** 一对一聊天与群戏走同一条工具循环、同一套状态与记忆，没有两份实现。

**视角先于提示词。** 每个角色每一轮拿到的输入都是为「它」组装的：自己的卡、自己的记忆、自己所在场景里感知得到的人和事。别人的内心、隔墙的对话、没见过的人，不会出现在它的上下文里。私密状态（例如寄宿关系）按「仅当事双方可见」的策略投影。

**模型提议，引擎落账。** 模型通过工具提出「我想移动」「她受伤了」「这件事值得记住」，由引擎校验、结算并持久化；用户随时可以用斜杠命令或界面直接改写。

**世界与角色分开存。** 设定集（lorebook）是一个世界共享的公共知识，不按角色存；角色的内心、经历、关系只在角色卡、状态与记忆里。设定集的「人物」章只收世人眼中的公众形象。

**所有提示词可改。** 每条通道的提示词都是模板，内置版本随代码发布，用户可在设置「高级」页逐条覆盖，下一次调用即生效。

---

## 功能一览

### 对话与演出
- 单角色 / 多角色同场。
- 每轮可生成多个候选回复，挑选或改写后再落定；`/retry` `/continue` `/edit`。
- 长按消息：复制、编辑、多选。手动改写会保留版本（‹n/m› 切换），重新生成则原地替换，不分叉。
- 「帮我回复」：根据当前局面给出几条可选的玩家发言。
- 长调用全部可取消，等待时有占位卡、计时与打字机效果；后台结算的世界变化以状态行提示。
- 图片输入（多模态模型），可配置在后续几轮重放。

### 导演
- 每轮决定谁接话、要不要引入新角色。两种后端：普通对话模型，或专门的「决策模型」接口（点名判定、按倍数挑选候选人）。
- 点名、称呼、公开身份都参与判定；只闻其声、未见其人时不贸然新建角色。
- 可关闭，或开启省话模式。

### 选角与角色卡
- 剧情里出现新角色时，选角层结合世界总纲、玩家所在场景与整本设定集生成角色卡，经「预填 → 确认」后入场。
- 角色卡分为不随剧情漂移的 core（种族、公开身份、核心身份 / 性格 / 原则、角色锚点、长期目标、称呼……）、带过期策略的开场情境，以及可调整的接口层；运行时状态（健康、位置、情绪、关系）单独存放。
- 立绘通道：OpenAI 兼容图像接口、ComfyUI、SD WebUI；头像与立绘可分别取景裁切。
- `.char` 格式导入 / 导出（桌面与安卓）。

### 世界、地图与状态
- 地图分四层：界（Realm）/ 域（Zone）/ 场（Scene）/ 细节（Detail）。高两层的改动进审批队列，低两层自由生成。
- 健康（正常 / 受伤 / 昏迷 / 死亡 / 沉睡）、位置、场景事件由结算通道在回合末统一结算；也可用 `/set` `/heal` `/move` 手动改。
- 世界向导：从一句话构思出世界计划与标准结构的设定集（世界总纲、地区与地理、势力与组织为必备章，人物、种族与生物、物品与术语可选），支持可配置轮数的追问。
- 追随与寄宿：角色可以追随玩家移动；也可以寄宿在玩家身上（类似「药老」），共享玩家视角、能听见玩家的心声（`#…#`），可自行现身或隐去。

### 记忆
- 记录通道在对话中自动提取记忆，并判断与旧记忆是新增、更新还是替换。
- 召回：语义检索（本地 ONNX，e5 multilingual small）为主，词法召回兜底，无需联网。
- 角色可在对话中主动写入自己的记忆；用户可在角色状态页查看、添加、删除。
- 世界管理：故事书按章 / 节 / 小节组织对话，可为选定角色把一章写成记忆——分视角写入，或写成一条附带来源的整体记忆。

### 客户端
- Tauri 2 + React 19 + Tailwind 4。手机竖屏、平板与横屏都有专门布局。
- 六条通道（对话、记录、导演、结算、角色卡、立绘）分别配置端点、模型、密钥与采样参数。
- 界面文案遵循统一的文案规范（`docs/FRONTEND-COPY-STANDARD.md`），由 copyguard 测试守住。

---

## 架构

```
┌──────────────── frontend/ (Tauri 2 + React) ────────────────┐
│  narrative/  character/  world/  settings/  sessions/ ...   │
│  src-tauri/ —— 薄壳：命令转发到 dio_app                     │
└──────────────────────────────┬──────────────────────────────┘
                               │
┌──────────────────────────── crates/ ────────────────────────┐
│ dio_app        回合循环、工具、六条通道、导演 / 选角、结算、 │
│                记忆提取与合并、世界向导、斜杠命令            │
│ dio_core       核心类型：角色卡、作用域与视角投影、会话、    │
│                渲染管线、记忆领域模型                        │
│ dio_llm        OpenAI 兼容 HTTP 后端、提示词模板、记忆提取   │
│ dio_lorebook   设定集与角色的世界观（不按角色存）            │
│ dio_retrieval  记忆检索：ONNX 语义 + 词法兜底               │
│ dio_store      SQLite 持久化（schema v45，只升不降）         │
│ dio_bg_queue   后台任务队列（FIFO + 指数退避）              │
│ dio_bg_worker  后台任务执行                                 │
│ dio_cli        命令行入口                                   │
└─────────────────────────────────────────────────────────────┘
```

### 一个回合

1. 玩家发言（或斜杠命令）进入会话。
2. 导演决定谁接话；需要新角色时交给选角层。
3. 为每个发言者组装**它自己的**输入：角色卡 + 状态 + 召回的记忆 + 感知范围内的场景与对话 + 相关设定。
4. 对话通道生成台词，期间可调用工具：`perceive_nearby`、`observe_target`、`recall_memories`、`recall_world_lorebook`、`get_own_state`、`propose_state_change`、`write_own_memory` 等。
5. 回合结束，结算通道落定状态变化；记录通道在后台提取记忆。

### 六条通道

| 通道 | 职责 |
| --- | --- |
| 对话 Chat | 角色台词与行动 |
| 记录 Write | 记忆提取、去重与合并 |
| 导演 Director | 谁接话、何时引入新角色 |
| 结算 State | 回合末客观状态结算 |
| 角色卡 Card | 角色卡生成与补全 |
| 立绘 Portrait | 角色图像（可留空，不影响文字） |

每条通道可指向不同的服务商与模型，未单独配置时可共用。

---

## 快速开始

### 环境

- Rust stable（`rust-toolchain.toml` 已固定，含 rustfmt / clippy）
- Node.js 与 npm
- Linux 桌面需 WebKit2GTK / GTK 开发包（见 `.github/workflows/release.yml` 中的依赖列表）

### 桌面开发

```bash
./dev.sh            # 启动 Tauri 开发环境
```

Linux 下中文输入法（fcitx5 + WebKit2GTK）的注意事项写在 `dev.sh` 头部，可用 `scripts/check-linux-ime.sh` 只读诊断。

启动后在设置里为各通道填入端点、模型与密钥即可开始。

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

客户端里的设置是主要入口；命令行与自动化测试也可以用环境变量。常用的几项：

| 变量 | 说明 |
| --- | --- |
| `DIORAMA_HOME` | 数据目录，默认 `~/.diorama` |
| `DIORAMA_{CHAT,WRITE,DIRECTOR,STATE,CARD,PORTRAIT}_ENDPOINT` | 各通道端点 |
| `DIORAMA_{CHAT,WRITE,DIRECTOR,STATE,CARD,PORTRAIT}_MODEL` | 各通道模型 |
| `DIORAMA_{CHAT,WRITE,DIRECTOR,STATE}_API_KEY` | 各通道密钥 |
| `DIORAMA_DIRECTOR_API_KIND` | `chat`（默认）或 `decision` |
| `DIORAMA_DIRECTOR_ENABLED` / `DIORAMA_STATE_ENABLED` | 关闭导演 / 结算（缺省为开） |
| `DIORAMA_HISTORY_WINDOW` | 对话历史窗口 |
| `DIORAMA_REPLY_CANDIDATES` | 每轮候选回复数 |
| `DIORAMA_PROMPT_DIR` | 提示词覆盖目录 |
| `DIORAMA_E5_SMALL_MODEL_DIR` / `DIORAMA_ONNXRUNTIME_DYLIB` | 本地语义检索模型与 ONNX Runtime |

完整列表以 `crates/dio_app/src/config.rs` 与 `endpoints.rs` 为准。

---

## 斜杠命令

| 命令 | 作用 |
| --- | --- |
| `/status` | 查看当前会话所有角色的位置与健康 |
| `/move <角色ID> <界:域:场:细节>` | 手动移动角色 |
| `/heal <角色ID> <状态>` · `/set <角色ID> <状态>` | 修改健康状态（`/set` 可附带对话） |
| `/map` · `/pending` · `/approve <id>` · `/reject <id>` | 地图变更的查看、编辑与审批 |
| `/retry` · `/continue` · `/edit <内容>` | 重发、续写、改写最近一轮 |
| `/as <角色ID> <台词>` | 替角色写一句台词（不经模型） |
| `/lore <角色ID> [@文件 \| 文本]` | 让角色下一轮重读设定或注入内容 |
| `/follow` · `/unfollow` | 追随 / 取消追随玩家 |
| `/reside` · `/unreside` · `/manifest` · `/hide` | 寄宿、结束寄宿、现身、隐去 |
| `/allow <角色ID> <离开\|现身> <开\|关>` | 角色可否自行离开 / 现身 |

---

## 测试与 CI

```bash
cargo test --workspace           # Rust 全部 crate
cd frontend && npx tsc --noEmit && npm test   # 类型检查 + vitest（含 copyguard 文案检查）
```

- `dio_app` 的测试较重，建议 `-j2` / `--test-threads 2`。
- 涉及状态结算的集成测试固定 `--state-quiet-rounds 0`。
- CI（`.github/workflows/ci.yml`）分四个作业：workspace 测试、前端 tsc + vitest、打包闸门自检、src-tauri 测试，并把汇总写回 issue。

---

## 打包与发布

### 自动发布

推送 `v*` 标签触发 `.github/workflows/release.yml`，产出 Windows 压缩包、Linux tar.gz 与安卓 APK。

### 安卓本地打包（arm64）

```bash
scripts/package-android.sh             # 调试签名，可直接装到手机
scripts/package-android.sh --no-build  # 只改了打包逻辑时复用已有产物
scripts/package-android.sh --release   # release 编译 + 发布证书签名
```

需要 JDK 17、Android SDK（`platforms;android-36`、`build-tools;36.0.0`）与 NDK `27.3.13750724`。默认取 `~/.workbuddy/toolchains`，可用 `DIORAMA_ANDROID_TOOLS`（或逐项 `JAVA_HOME` / `ANDROID_HOME` / `NDK_HOME`）覆盖；已知坑写在 `scripts/lib/android-env.sh` 头部。产物在 `dist-android/`，发布包约 20 MB，调试包约 87 MB。

**从调试包换到发布包，手机上必须先卸载**：签名者不同，系统会以 `INSTALL_FAILED_UPDATE_INCOMPATIBLE` 拒绝覆盖安装，卸载会清掉本地数据。

#### 发布证书

证书与口令不在仓库里，只在 `~/.diorama-signing/`（可用 `DIORAMA_SIGNING_DIR` 改位置）。`credentials.txt` 四个键：

| 键 | 含义 |
| --- | --- |
| `keystore` | `.jks` 的绝对路径 |
| `storePassword` | 密钥库口令 |
| `keyAlias` | 密钥别名（本仓库为 `diorama`） |
| `keyPassword` | 私钥口令 |

打包脚本据此生成 `gen/android/keystore.properties`（已被 `.gitignore` 排除）。缺凭据时 `--release` 直接失败，不产出「看着像发布包」的未签名包。

当前证书指纹（`keytool -list -v -keystore <jks> | grep SHA256` 可复核）：

```
AE:B2:80:9B:41:C3:EA:06:A4:0C:9F:62:6F:68:63:2F:41:0A:0B:7A:17:89:C0:88:FA:B7:29:B8:62:29:E0:5B
```

**证书只能备份，不能重新生成。** 应用身份是「包名 + 证书指纹」，证书丢失后用户只能卸载重装。`diorama-release.jks` 与 `credentials.txt` 需离线备份两份、放在不同介质上。

CI 使用的四个仓库 secret：

```
ANDROID_KEYSTORE_BASE64    base64 -w0 <jks>
ANDROID_STORE_PASSWORD     storePassword
ANDROID_KEY_ALIAS          keyAlias
ANDROID_KEY_PASSWORD       keyPassword
```

---

## 文档

- `docs/design/` —— 设计文档
- `docs/FRONTEND-COPY-STANDARD.md` —— 界面文案规范
- `docs/research/` —— 调研与评估
- `.hermes/plans/` —— 功能计划

## License

[GNU AGPL-3.0](LICENSE)
