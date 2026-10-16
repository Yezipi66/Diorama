# Diorama 项目理解文档

## 项目概述

Diorama 是一个 Rust AI-RP（AI Role-Playing）桌面应用，基于 Tauri 2 构建。核心功能是多角色 AI 对话、记忆管理、状态演化和长期叙事。

- **架构**：Rust 后端 + React/TypeScript 前端
- **存储**：SQLite（WAL 模式）
- **LLM**：OpenAI-compatible HTTP API
- **平台**：Linux/macOS/Windows 桌面

## Crate 结构

```
crates/
├── dio_app/           # 应用层：聊天循环、导演系统、工具调用、多角色管理
├── dio_core/          # 核心域：会话、角色卡、记忆、位置、窗口、渲染
├── dio_llm/           # LLM 层：Write LLM（记忆提取/判断/总结）、Chat LLM
├── dio_store/         # 存储层：SQLite 持久化、向量负载、迁移
├── dio_retrieval/     # 检索层：词法+语义混合检索、权威门、降级诊断
├── dio_bg_queue/      # 后台任务队列：FIFO、指数退避重试、崩溃恢复
├── dio_bg_worker/     # 后台工作器：WriteLlm/StateLlm/RoleWorld 任务处理
├── dio_lorebook/      # 世界设定：版本链、回退、召回、角色立场
└── dio_cli/           # CLI 入口：对话循环、角色管理、状态查询
```

## 核心数据流

```
用户输入 → ChatArea → HTTP API → dio_app/chat.rs
                                    ↓
                        dio_core/session_kernel.rs
                                    ↓
                        dio_app/director.rs（导演决策）
                                    ↓
                        dio_app/multi_char.rs（多角色调度）
                                    ↓
                        dio_llm/chat.rs（Chat LLM 回复）
                                    ↓
                        dio_llm/write.rs（Write LLM 提取记忆）
                                    ↓
                        dio_bg_queue（后台任务）
                                    ↓
                        dio_retrieval（记忆检索）
                                    ↓
                        dio_store（持久化）
```

## 关键模块

### 1. 导演系统（Director）
- **作用**：决定哪个角色回应用户输入
- **实现**：
  - `DirectorState`：轮询 + 互动频率限制
  - `MultiCharDirector`：多角色 + 衰减函数 + 硬上限
  - `DirectorLlm`：可选的 LLM 导演（HTTP API）
- **输入**：候选角色列表 + 最近对话 + 用户输入
- **输出**：CharacterId

### 2. 记忆系统（Memory）
- **作用**：从对话中提取、存储、检索角色记忆
- **流程**：
  1. `WriteModel::judge`：判断是否值得记录（19 个封闭类目）
  2. `WriteModel::extract`：提取记忆内容
  3. `MemoryRepository`：存储到 SQLite
  4. `RetrievalService`：词法+语义混合检索
- **特点**：权威门（authority gate）确保记忆一致性

### 3. 多角色对话（Multi-Character）
- **作用**：支持多个角色在同一场景对话
- **调度**：
  - 轮询（round-robin）
  - 衰减函数（geometric/power-law/sigmoid/linear/step）
  - 硬上限（hard_cap，默认 8 轮）
  - @mention 直接指定角色

### 4. 后台任务（Background Jobs）
- **作用**：异步处理 Write LLM、State LLM、Role World 任务
- **队列**：FIFO，指数退避重试（±25% jitter）
- **崩溃恢复**：启动时恢复 pending/running 任务

### 5. 世界设定（Lorebook）
- **作用**：管理世界规则和角色对世界的理解
- **版本链**：仅追加，支持回退
- **召回**：一次性召回（arm_replay）

## 前端结构

```
frontend/src/
├── App.tsx                 # 主应用（聊天、角色列表、设置）
├── main.tsx                # 入口
├── character/              # 角色相关组件
│   ├── CharacterCardPage.tsx
│   ├── CharacterCardForm.tsx
│   ├── PortraitPanel.tsx
│   ├── SkinPanel.tsx
│   ├── WorldPage.tsx
│   └── ...
└── components/             # 通用组件
    ├── LLMStatusPanel.tsx  # LLM 状态面板
    ├── LongTermAuditPanel.tsx
    ├── MapApprovalPanel.tsx
    └── ...
```

## 技术栈

| 层级 | 技术 |
|---|---|
| 后端 | Rust（Tokio, Axum, SQLx, Serde） |
| 前端 | React 18 + TypeScript + Vite + Tailwind CSS |
| 桌面 | Tauri 2 |
| 存储 | SQLite（WAL）+ 向量负载 |
| LLM | OpenAI-compatible HTTP API |

## 当前状态

- **分支**：`feat/director-lightweight-model`
- **测试**：710 个单元测试全部通过
- **前端覆盖度**：约 40%（核心功能可用，但可视化和干预能力不足）
- **已知差距**：
  - 工具调用无可视化
  - 记忆系统无 UI
  - 后台任务无面板
  - 检索归因无展示
  - 无会话切换器
  - 无角色状态修改 UI

## 参考项目

本计划的 UI 设计参考了 [Hermes Agent](https://hermes-agent.nousresearch.com/docs/)（Nous Research），它在以下方面值得借鉴：

- 插件化 UI 架构（pane 可拖拽、运行时加载）
- 完整的 UI 组件库
- React Query 数据层
- 主题变量系统
- TUI + Desktop + Web 多表面
