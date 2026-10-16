/**
 * Mock 入口：在浏览器里用**真实组件**渲染出有对话的状态，供截图。
 *
 * 不 mock 任何组件 —— 渲染的是 src/narrative/ 里真正的 NarrativeStream。
 * 只 stub 掉 Tauri 的 IPC 边界（window.__TAURI_INTERNALS__），喂进后端
 * 真实形状的数据（snake_case ChatOutput / SpeakerChangeEvent / world-state）。
 *
 * 这不是产品入口，只用于验收截图。产品入口是 src/main.tsx。
 */
import React from "react";
import ReactDOM from "react-dom/client";
import "../index.css";
import { NarrativeStream } from "../narrative/NarrativeStream";
import { Toaster } from "../components/ui/sonner";

// ── 后端真实形状的假数据 ──

const SESSION = "s_demo";

/** get_session_history 返回的 ChatOutput[]（snake_case，无 id/role/timestamp）。 */
const HISTORY = [
  { text: "这雨停得急，诸位可有人受伤了？", character_name: null, turn_id: "t_1", speaker_id: null },
  {
    text: "（按着左臂退开半步）无妨。皮外伤罢了，不碍事。",
    character_name: "剑修",
    turn_id: "t_2",
    speaker_id: "char_001",
  },
  {
    text: "檐角也塌了一角，我方才去看过。",
    character_name: "狐妖",
    turn_id: "t_3",
    speaker_id: "char_003",
  },
  { text: "云锦，你怎么看？", character_name: null, turn_id: "t_4", speaker_id: null },
  {
    text: "（把药箱搁在桌上）他的伤我来处理。你们先说说后院那道裂口。",
    character_name: "云锦",
    turn_id: "t_5",
    speaker_id: "char_002",
  },
];

/** group_turns 的分组（snake_case）。 */
const GROUPS = [
  {
    group_id: "g_1",
    user_turn_id: "t_1",
    turn_ids: ["t_2", "t_3"],
    scene_at_start: "酒馆 › 大厅",
    reply_count: 2,
    round_index: 1,
  },
  {
    group_id: "g_2",
    user_turn_id: "t_4",
    turn_ids: ["t_5"],
    scene_at_start: "酒馆 › 大厅",
    reply_count: 1,
    round_index: 2,
  },
];

/** world-state 事件：第一次建立快照，第二次才有注记。 */
const WORLD_1 = {
  scene: "酒馆 › 大厅",
  chapter: "",
  characters: [
    { name: "剑修", location: "酒馆 · 大厅 · 角落", health: "正常" },
    { name: "云锦", location: "酒馆 · 大厅", health: "正常" },
  ],
};
const WORLD_2 = {
  scene: "酒馆 › 大厅",
  chapter: "",
  characters: [
    { name: "剑修", location: "酒馆 · 大厅 · 角落", health: "左臂受伤" },
    { name: "云锦", location: "酒馆 · 大厅", health: "正常" },
  ],
};

const AVATARS: Record<string, string> = {};
const POSITIONS: Record<string, string> = {
  char_001: "酒馆 · 大厅 · 角落",
  char_002: "酒馆 · 大厅",
  char_003: "酒馆 · 后院",
};

// ── Tauri IPC stub ──

type Handler = (payload: unknown) => void;
const listeners = new Map<number, { event: string; handler: Handler }>();
let callbackSeq = 0;
const callbacks = new Map<number, Handler>();

const COMMANDS: Record<string, () => unknown> = {
  get_chat_status: () => ({ running: true, session_id: SESSION }),
  list_sessions: () => [{ session_id: SESSION, turn_count: 5, last_active: null }],
  get_session_history: () => HISTORY,
  group_turns: () => GROUPS,
  get_visibility_map: () => [],
  get_world_state: () => WORLD_2,
  get_scene_tree: () => ({ nodes: [], current_path: "" }),
  get_character_avatar: () => null,
};

(window as unknown as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {
  transformCallback(cb: Handler) {
    callbackSeq += 1;
    const id = callbackSeq;
    callbacks.set(id, cb);
    return id;
  },
  unregisterCallback(id: number) {
    callbacks.delete(id);
  },
  convertFileSrc: (p: string) => p,
  async invoke(cmd: string, args: Record<string, unknown>) {
    if (cmd === "plugin:event|listen") {
      const handlerId = args.handler as number;
      const handler = callbacks.get(handlerId);
      const event = args.event as string;
      if (handler) listeners.set(handlerId, { event, handler });
      return handlerId;
    }
    if (cmd === "plugin:event|unlisten") {
      listeners.delete(args.eventId as number);
      return null;
    }
    const fn = COMMANDS[cmd];
    if (fn) return fn();
    // 未知命令：返回 null，不炸。
    return null;
  },
};

/** 触发一个 Tauri 事件，模拟后端推送。 */
function emit(event: string, payload: unknown) {
  for (const { event: name, handler } of listeners.values()) {
    if (name === event) handler({ event, id: 0, payload });
  }
}

// ── 渲染 ──

function Mock() {
  return (
    <div className="h-screen flex flex-col bg-background text-foreground">
      <NarrativeStream sessionId={SESSION} running avatars={AVATARS} positions={POSITIONS} />
      <Toaster />
    </div>
  );
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <Mock />
  </React.StrictMode>,
);

// ── 场景脚本：由 URL 的 ?scene= 决定 ──
// 1 = 历史加载后（三种样式齐全）
// 2 = 发送后、角色回复前（只有一个人的思考点）
// 3 = 没有对话在跑（输入框禁用）
// 4 = 世界注记

const scene = new URLSearchParams(location.search).get("scene") ?? "1";

setTimeout(() => {
  if (scene === "2") {
    // 只有剑修在思考。
    emit("speaker-change", { character_id: "char_001", thought: null });
  } else if (scene === "3") {
    // 没有对话在跑：重新挂载并让 get_chat_status 返回 false。
    COMMANDS.get_chat_status = () => ({ running: false, session_id: null });
    ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
      <React.StrictMode>
        <div className="h-screen flex flex-col bg-background text-foreground">
          <NarrativeStream sessionId={null} running={false} />
          <Toaster />
        </div>
      </React.StrictMode>,
    );
  } else if (scene === "4") {
    // 两次 world-state：第一次建快照，第二次产生 health 注记。
    emit("world-state", WORLD_1);
    setTimeout(() => emit("world-state", WORLD_2), 60);
  }
}, 200);
