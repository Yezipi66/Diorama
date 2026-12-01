# Diorama

Diorama 是一个基于 Rust 的 AI 角色扮演（AI-RP）系统，通过多个 LLM 协作驱动多角色沉浸式对话。

## 核心特性

- **多角色对话**：单角色统一为多角色特例，共享工具循环、状态管理、记忆系统
- **四 LLM 架构**：Chat（演出）、Director（编排）、State（客观世界状态）、Write/Memory（记忆提取）
- **工具系统**：7 个 Chat 工具（感知、记忆召回、状态提议等）+ 4 个 Director 工具 + 3 个 State 工具 + 3 个 Memory 工具
- **记忆系统**：自动提取、滑动窗口、语义召回（ONNX embedding）、词法召回降级
- **状态系统**：健康状态、位置移动、场景事件，手动命令（/set /heal /move）+ LLM 提议双通道
- **地图机制**：Realm/Zone/Scene/Detail 四层结构，L1-L2 审批流，L3-L4 自由
- **本地无梯**：事件触发优先，后台任务独立队列（`~/.diorama/background_jobs.db`）

## 项目结构

```
crates/
├── dio_app/       # 主应用：聊天循环、工具系统、LLM 集成
├── dio_bg_queue/  # 后台任务队列（FIFO + 指数退避重试）
├── dio_bg_worker/ # 后台任务执行器
├── dio_cli/       # CLI 入口
├── dio_core/      # 核心类型、会话管理、渲染管线
├── dio_llm/       # LLM provider 适配器、prompt 模板、记忆提取
├── dio_retrieval/ # 记忆检索（ONNX embedding + 词法召回）
└── dio_store/     # SQLite 持久化层（schema v9）
```

## 快速开始

### 构建

```bash
cargo build --release -p dio_cli --bin diorama --features llm-http
```

### 安卓安装包（arm64，调试签名）

```bash
# 出裸包 → 剥离调试符号 → 重新打包 → 校验 → 落到 dist-android/
scripts/package-android.sh

# 只改了打包逻辑时，复用已有的裸包与动态库：
scripts/package-android.sh --no-build
```

需要 JDK 17、Android SDK（`platforms;android-36`、`build-tools;36.0.0`）与 NDK
`27.3.13750724`。三者位置默认取 `~/.workbuddy/toolchains`，换用其他目录时以
`DIORAMA_ANDROID_TOOLS`（或逐项 `JAVA_HOME` / `ANDROID_HOME` / `NDK_HOME`）覆盖；
本机已知的四个坑写在 `scripts/lib/android-env.sh` 头部。

产物使用调试签名，可直接安装到手机，**不是发布包**：正式发布见下一节。

### 安卓发布包（签名）

与调试包的区别只有两处：Rust 用 release 编译、APK 用固定的发布证书签名。

```bash
scripts/package-android.sh --release
```

脚本自己出裸包、校验签名者、校验包内容，产物落在 `dist-android/`
（`Diorama-<version>-arm64-release.apk`，约 20 MB；调试包是 87 MB）。首次构建约
25 分钟，之后改前端只需几十秒。

**从调试包换到发布包，手机上必须先卸载。** 签名者从 `CN=Android Debug` 换成了
`CN=Diorama`，系统按「应用身份不一致」拒绝覆盖安装（`INSTALL_FAILED_UPDATE_INCOMPATIBLE`），
没有「确认继续」这个选项；卸载会清掉应用本地数据。

证书与口令不在仓库里，只在 `~/.diorama-signing/`（可用 `DIORAMA_SIGNING_DIR`
指到别处）。该目录下 `credentials.txt` 四个键：

| 键 | 含义 |
| --- | --- |
| `keystore` | `.jks` 的绝对路径 |
| `storePassword` | 密钥库口令 |
| `keyAlias` | 密钥别名（本仓库为 `diorama`） |
| `keyPassword` | 私钥口令 |

出包脚本把它写成 `gen/android/keystore.properties`（`.gitignore` 已排除），
`app/build.gradle.kts` 的 `signingConfigs` 从那里读。文件不存在时 release 仍能
构建，只是产出未签名的 `app-release-unsigned.apk`；`build-android.sh --release`
在缺凭据时直接失败，不给「看着像发布包」的产物。

证书当前指纹（`keytool -list -v -keystore <jks> | grep SHA256` 可复核）：

```
AE:B2:80:9B:41:C3:EA:06:A4:0C:9F:62:6F:68:63:2F:41:0A:0B:7A:17:89:C0:88:FA:B7:29:B8:62:29:E0:5B
```

**证书只能备份，不能重新生成。** 应用身份是「包名 + 证书指纹」：指纹变了，系统
会以 `INSTALL_FAILED_UPDATE_INCOMPATIBLE` 拒绝覆盖安装，用户只能卸载重装（本地
数据全部丢失）或换包名重发（两条并存，用户仍需重装）。`diorama-release.jks` 与
`credentials.txt` 需要离线备份两份、放在不同介质上——它们一旦丢失没有任何补救
途径，包括重新跑一遍本文档里的命令。

CI 用的四个仓库 secret 由同一份凭据导出，键名与 `credentials.txt` 的语义一致：

```
ANDROID_KEYSTORE_BASE64    base64 -w0 <jks>        二进制不能直接进 secret
ANDROID_STORE_PASSWORD     storePassword
ANDROID_KEY_ALIAS          keyAlias
ANDROID_KEY_PASSWORD       keyPassword
```


### 运行

```bash
# 配置 API Key
export DIORAMA_CHAT_API_KEY=sk-xxx
export DIORAMA_WRITE_API_KEY=sk-xxx
export DIORAMA_DIRECTOR_API_KEY=sk-xxx
export DIORAMA_STATE_API_KEY=sk-xxx

# 单角色
target/release/diorama chat --cards <cards_dir> --user user_00000001 \
  --character char_00000113 \
  --store /tmp/test.db --session test --window 20

# 多角色
target/release/diorama chat --cards <cards_dir> --user user_00000001 \
  --characters "char_00000113@世界:长安:酒馆:大厅,char_00000125@世界:长安:酒馆:后院" \
  --store /tmp/test.db --session test --window 20 \
  --dump-chat /tmp/dump.txt
```

## 技术栈

- **语言**：Rust（2021 edition）
- **LLM**：sensenova-6.8-flash-lite（OpenAI-compatible API）
- **持久化**：SQLite（bundled，schema v9）
- **Embedding**：ONNX Runtime（e5_multilingual_small）
- **CI**：七闸门脚本（`scripts/seven_gates.sh`）

## 文档

- `docs/` — 设计文档、系统规范
- `docs/active/` — 当前生效的 System Scope 规范
- `docs/instructions/` — 输入范围模型说明

## License

[GNU AGPL-3.0](LICENSE)
