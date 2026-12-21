# 语义召回模型：实验性功能的契约

状态：设计定稿，实施中。Owner 裁决（2026-11-26）：用 `bge-small-zh-v1.5`，
模型不随软件发行，用户直连下载，延迟权重 0.7 / 准确 0.3。
2026-12-21：安卓端接入，模型与运行时同桌面一样由用户在设置页选装，安装包不带（见「平台分支」）。

## 归属

设置页新增顶级页「实验性功能」，其下挂子项「语义召回模型」。
这不是常规设置：默认关闭，未安装时不影响任何行为，失败时自动降级。

## 为什么是实验性

- 语义召回替代的是既有词法召回，不是叠加开关。
- 模型与 ONNX Runtime 由用户自己下载并放在本机，软件不捆绑、不预装。
- 后端加载失败、推理失败都静默降级回词法，只在日志留痕，
  不把错误写进对话流，也不让会话失败。

## 存储位置

三样可重建的派生物，全部落在 **cache 根**（不是 data 根）：

```
<cache_root>/models/bge-small-zh-v1.5/
    model.onnx
    tokenizer.json
    config.json
    ...（完整 sentence-transformer 导出）
<cache_root>/models/onnxruntime/
    <平台对应的动态库>
```

理由：模型删了能重下，不属于「世界数据」。cache 根在便携包里就是
`<exe>/data`，所以「整个目录拷走」的语义仍然成立。

## 平台分支（必须显式，不许给点了没反应的按钮）

| 平台 | 模型下载 | ONNX Runtime | 状态 |
|---|---|---|---|
| Linux x86_64 | HF resolve 直连 | 官方 release，CPU / GPU 两版 | supported |
| Windows x86_64 | 同上 | 同上（GPU 走 DirectML 版） | supported |
| Android | 同上 | Maven Central 的 `onnxruntime-android-1.21.0.aar`（MIT），解出本机 ABI 的 `jni/<abi>/libonnxruntime.so` 放进 cache 根 `models/onnxruntime/`；国内源用阿里云 Maven 镜像 | supported，选装，安装包不带 |

不把运行时打进 APK 的原因：分发即要随包附 ONNX Runtime 的许可与第三方声明，
并承担 AGPL 对应源码的说明义务；改为用户自行下载后，Diorama 不分发任何第三方二进制。
已知风险：运行时 .so 从应用私有目录 dlopen，需真机确认；若将来上架 Google Play，
其政策禁止从 Play 以外下载可执行代码，届时要改用 Play Feature Delivery。

模型文件来源：BAAI 原仓库没有 ONNX 导出（`model.onnx` 404），改用
`Xenova/bge-small-zh-v1.5` 的 `onnx/model.onnx`（同一份权重），钉在提交
`75c43b06…`。下载源可选 huggingface.co 或国内镜像 hf-mirror.com。

安卓原先没有方案的原因（已按下列方式解决：模型与运行时都在 App 内选装）：
1. 发行：APK 是手工产物，CI 无 android job / SDK / NDK / 签名。
2. 运行时：当前 `ort` 用 `load-dynamic` 加载桌面 `.so`；
   Android 需要 arm64-v8a 的 onnxruntime-android AAR / `.so`，另一条构建路径。
3. 分发：移动端的文件权限与存储位置与桌面 `models/` 语义不同。

## 命令契约

### `get_semantic_model_status() -> SemanticModelStatus`

只读，绝不下载。

```ts
interface SemanticModelStatus {
  platform: "desktop" | "android";
  supported: boolean;              // android = false
  model: {
    installed: boolean;
    path: string | null;           // 仅 installed 时给
    files: string[];               // 缺失的文件名，installed=[] 时为空
    bytes: number;                 // 已落盘字节数
  };
  runtime: {
    installed: boolean;
    variant: "cpu" | "gpu" | null;
    path: string | null;
    bytes: number;
  };
  active: boolean;                 // 环境变量当前是否让后端真的启用了语义召回
}
```

`active` 必须如实反映运行状态：后端两个入口
（`shared_bge_from_env` / `shared_from_env`）都靠环境变量取路径。
**即使文件已下载，只要环境变量没接线，`active` 就是 false。**
这一条防止「界面显示已安装，实际仍走词法」的假状态。

### `download_semantic_model(variant: "cpu" | "gpu") -> void`

- 直连下载，不自动执行。前端先展示体积与来源，用户点确认后才调。
- 写临时文件 + 校验 + `fs::rename` 原子落盘；中断不留半截文件。
- 进度通过 Tauri event 回报（字节数与总数）。
- 失败给出可展示的中文原因，不把 URL / 路径 / 后端原文摊给用户。

### `delete_semantic_model() -> void`

删除 model 与 runtime 目录。删完 `active` 自然变 false，行为回到词法。

## 环境变量接线（实施时必须一起做）

后端要能自己把下载好的路径告诉 `dio_retrieval`，而不是要求用户手设环境变量：

- 启动时若 `<cache_root>/models/bge-small-zh-v1.5/` 存在且文件齐，
  则设置 `DIORAMA_BGE_SMALL_ZH_MODEL_DIR`；
- 若 runtime 目录存在对应动态库，则设置 `DIORAMA_ONNXRUNTIME_DYLIB`；
- 两者都齐，`chat.rs` 的 bge 入口才会成功，语义召回真正生效。

这条是「安装完就能用」的关键。缺了它，下载按钮就是假旋钮。

## 召回方式与门槛

语义召回采用 RAG 1.0 的直接做法，没有第二套打分逻辑：

1. 查询与记忆分别编码为向量并做 **L2 归一化**；
2. 查询文本加 **bge 官方指令前缀** `为这个句子生成表示以用于检索相关文章:`；
3. 用 **余弦相似度**比较，达到门槛的记忆按相似度排序，**最多 5 条**进入对话；
4. 语义分支失败时降级回词法召回，不写进对话流。

门槛的取舍原则是 **precision 优先：回归错了不如不回归**。默认值 0.5 来自
`crates/dio_retrieval/tests/rp_threshold_probe.rs` 的实测：中式玄幻、西方中世纪、
日漫、女频、视觉小说五类场景，15 条改写正例全部命中，60 条同题材难负例零误召回；
正例原始余弦落在 `[0.543, 0.840]`，负例最高 0.453。0.5 是两者之间最宽的零误召回点。

门槛是可调设置项 `DIORAMA_SEMANTIC_RECALL_THRESHOLD`，默认 0.5，设置页
「实验性功能 → 语义召回模型 → 召回门槛」可修改：

- **只对 bge 生效**。e5 的分数经平方后落在另一个区间，套用 bge 门槛会让
  几乎所有记忆都通过，等于关掉精度优先；e5 沿用其独立门槛 0.75。
- 覆盖只改 `ScorePolicy.threshold`，**不改变打分方式**。bge 始终用原始余弦，
  e5 始终平方。打分方式是模型契约的一部分，不能随用户旋钮漂移。
- 缺键、空串、不可解析或非有限数一律回落默认值 0.5；落成 0 等于全部召回。

## 文案约束

- 标注实验性，说明「失败会自动回到原有方式」。
- 界面要写清召回方式：归一化、余弦、指令前缀、最多 5 条，以及门槛的实测依据。
- 不说「你」，不用语气词，不写「无法」以外的否定祈使。
- 安卓端说明原因，不给禁用按钮假装可点。
