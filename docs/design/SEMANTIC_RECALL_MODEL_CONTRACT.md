# 语义召回模型：实验性功能的契约

状态：设计定稿，实施中。Owner 裁决（2026-11-26）：用 `bge-small-zh-v1.5`，
模型不随软件发行，用户直连下载，延迟权重 0.7 / 准确 0.3。
安卓端暂无方案（见「平台分支」）。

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
| Android | — | — | **unsupported**，UI 显示说明，不显示下载按钮 |

安卓没有方案的原因（记录在案，避免反复重查）：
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

## 文案约束

- 标注实验性，说明「失败会自动回到原有方式」。
- 不说「你」，不用语气词，不写「无法」以外的否定祈使。
- 安卓端说明原因，不给禁用按钮假装可点。
