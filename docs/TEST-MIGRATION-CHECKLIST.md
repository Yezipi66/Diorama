# 待迁移测试清单

**日期**：2026-10-16
**状态**：待执行
**来源**：外援评审（pasted_content_2026-10-16_16-21-05）

---

## 保留不动（3 个）

| 文件 | 理由 |
|---|---|
| `src/hooks/useTauriEvent.test.ts` | 事件监听逻辑，写对了 |
| `src/hooks/useTauriEvent.chatEvents.test.ts` | chat 事件订阅逻辑 |
| `src/hooks/useEventDrivenRefresh.test.ts` | 事件驱动替代轮询，方向对 |

---

## 必须迁移（12 + 14 + 11 + 5 = 42 条断言）

### CharacterCardPage.test.tsx（12 条）

> 这是全前端最有价值的一组测试，包含取消对话框不调用、失败显示错误、成功回调。

1. renders the character card page
2. shows export button
3. shows import button
4. calls save_file_dialog and export_character_char when export button is clicked
5. shows export result message after successful export
6. calls open_file_dialog and import_character_char when import button is clicked
7. shows import result message after successful import
8. calls onImportSuccess callback after successful import
9. does not call export_character_char when save_file_dialog returns null
10. does not call import_character_char when open_file_dialog returns null
11. shows error message when export fails
12. shows error message when import fails

### CharacterStatusEditor.test.tsx（14 条）

1. renders position and health fields
2. pre-fills position fields from initialLocation
3. shows error when position fields are incomplete
4. calls update_character_position with correct args
5. shows success message after position save
6. shows error when update_character_position fails (StateLlm race)
7. calls update_character_health with correct args
8. shows error when update_character_health fails (StateLlm race)
9. pre-fills health from initialHealth
10. calls onUpdated callback after successful position save
11. calls onUpdated callback after successful health save
12. disables buttons while saving
13. renders with default health when no initialHealth provided
14. handles initialLocation with detail segment

### SessionSwitcher.test.tsx（11 条）

1. renders loading state when loading prop is true
2. renders nothing when loading is false and only one session exists
3. renders nothing when no sessions exist
4. shows session list with turn count and last active
5. marks empty session with 空
6. shows 空会话 label for zero-turn sessions
7. calls onSwitchSession when a different session is clicked
8. does not call onSwitchSession when current session is clicked
9. highlights current session in dropdown
10. shows 选择会话 when no current session matches
11. toggles dropdown on click

### LeftRail.test.tsx（只迁下列行为，共 5 条）

1. survives no world state without crashing
2. underlines only the active speaker
3. shows typing dots for the speaking character
4. loads an avatar per character and puts it in the strip
5. falls back to the surname when the avatar is missing
6. opens the character manager from the roster header
7. marks injured characters and leaves healthy ones unmarked

**不迁移**（断言的是假树，新测试用 get_scene_tree mock 数据）：
- renders scene tree levels from the breadcrumb
- marks the current scene, not the intermediate levels
- hangs character avatars on the leaf they stand in
- distinguishes the speaker by size, not by colour（旧设计约束，已作废）

---

## 降级到开发者 Sheet 切片再迁（先记清单，不阻塞）

| 文件 | 断言行为 |
|---|---|
| `RightSidebar.test.tsx` | 心跳/队列显示 |
| `JobQueuePanel.test.tsx` | 后台任务状态 |
| `MemoryBrowser.test.tsx` | 记忆浏览 |
| `ToolCallPanel.test.tsx` | 工具调用原始 JSON |

---

## 删除（不迁移）

| 文件 | 理由 |
|---|---|
| `src/index.css.test.ts` | 保护 FORM-1 令牌的测试，令牌已删 |

---

## 新测试必须覆盖（重写时新写）

- 场景树用 `get_scene_tree` mock 数据，断言兄弟节点和 `current_path`
- 角色色不用于区分角色（demo 裁决 #7）
- 视角切换（`useNarrativePerspective`）
- 可见性隔离（`useVisibilityMap`）
- 健康状态在名单和输入状态上真实反映
- 正在输入只显示真正被调度发言的那个角色
- 世界注记只做前后两次 world-state 事件的 health/location 差异
- 工具调用口头禅（用户自定义，按角色按工具）
- 所有 invoke 失败都有用户可见反馈
