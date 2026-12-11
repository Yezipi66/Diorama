/**
 * Mock 入口：世界管理页（故事书）在浏览器里的样子，供截图验收布局。
 * 只 stub Tauri IPC；数据是手写的示例章节，不是录制的。
 */
import React from "react";
import ReactDOM from "react-dom/client";
import "../index.css";
import { WorldManager } from "../world/WorldManager";
import { Toaster } from "../components/ui/sonner";

const S = "story_00000001";
const chapters = [
  { id: "CH-1", level: 1, parent: "", title: "第一章 雨夜", summary: "旅人在雨夜敲开客栈的门，陆迟收留了TA，两人在灶边谈起北境的传闻。", turn_ids: ["T-1", "T-2", "T-3"], first_seq: 1, summary_stale: false, memory_stale: true, has_memories: true, cast: ["user_00000001", "char_00000001", "char_00000002"] },
  { id: "CH-2", level: 2, parent: "CH-1", title: "第一节 敲门", summary: "", turn_ids: ["T-1", "T-2"], first_seq: 1, summary_stale: false, memory_stale: false, has_memories: false, cast: ["user_00000001", "char_00000001"] },
  { id: "CH-3", level: 1, parent: "", title: "第二章 北上", summary: "", turn_ids: ["T-4"], first_seq: 4, summary_stale: false, memory_stale: false, has_memories: false, cast: ["user_00000001", "char_00000002"] },
];
const lines = [
  { turn_id: "T-1", seq: 1, speaker: "user_00000001", name: "旅人", body: "有人吗？外面雨太大了。" },
  { turn_id: "T-2", seq: 2, speaker: "char_00000001", name: "陆迟", body: "进来吧，灶上还有热汤。" },
  { turn_id: "T-3", seq: 3, speaker: "char_00000002", name: "苏晚", body: "北境的路断了三天，客官要往哪去？" },
];
const roster = [
  { character_id: "char_00000001", name: "陆迟", health: "Normal", realm: "", zone: "", scene: "", detail: "" },
  { character_id: "char_00000002", name: "苏晚", health: "Normal", realm: "", zone: "", scene: "", detail: "" },
];
const COMMANDS: Record<string, () => unknown> = {
  list_sessions: () => [{ session_id: S, title: "雨夜客栈", turn_count: 42 }],
  list_chapters: () => chapters,
  chapter_lines: () => lines,
  character_chapter_lines: () => lines,
  get_session_roster: () => roster,
  get_memories: () => [
    { id: "M-1", content: "陆迟在雨夜收留了旅人，给了一碗热汤。", category: "经历", created_at: "rev1", revision: 1 },
    { id: "M-2", content: "陆迟讨厌下棋。", category: "", created_at: "rev1", revision: 1 },
  ],
  chapter_memory_sources: () => [{ memory_id: "M-1", chapter_id: "CH-1", character_id: "char_00000001", mode: "unified", include_private: false }],
  get_world_background: () => "",
  get_character_avatar_square: () => "",
};
(window as unknown as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {
  transformCallback: () => 0,
  unregisterCallback: () => {},
  convertFileSrc: (p: string) => p,
  async invoke(cmd: string) {
    const fn = COMMANDS[cmd];
    return fn ? fn() : null;
  },
};
const tab = (new URLSearchParams(location.search).get("tab") ?? "book") as "book";
ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <div style={{ height: "100dvh" }}>
      <WorldManager sessionId={S} initialTab={tab} onClose={() => {}} onOpenLore={() => {}} onOpenScenes={() => {}} onOpenCharacter={() => {}} />
    </div>
    <Toaster />
  </React.StrictMode>,
);
