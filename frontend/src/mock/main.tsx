/**
 * Mock 入口：在浏览器里用**真实组件**渲染出有对话的状态，供截图。
 *
 * 不 mock 任何组件 —— 渲染的是 src/narrative/ 里真正的 NarrativeStream。
 * 只 stub 掉 Tauri 的 IPC 边界（window.__TAURI_INTERNALS__）。
 *
 * 数据来自 fixtures/recorded-session.json —— 从真实 store（数据根目录下的 memory.db）
 * 的 turns 表录下来的，不是手写的。录制脚本见 scripts/record-fixture.py。
 * 会话里引用的角色卡有些已经不在磁盘上（那是历史会话），所以那些行的
 * character_name 回退成 id —— 这是数据的事实，没有美化。
 *
 * 这不是产品入口，只用于验收截图。产品入口是 src/main.tsx。
 */
import React from "react";
import ReactDOM from "react-dom/client";
import "../index.css";
import { NarrativeStream } from "../narrative/NarrativeStream";
import { StartChatDialog } from "../narrative/StartChatDialog";
import { SessionView } from "../sessions/SessionView";
import { Toaster } from "../components/ui/sonner";
import recorded from "./fixtures/recorded-session.json";

interface Fixture {
  session: string;
  history: {
    text: string;
    character_name: string | null;
    turn_id: string;
    speaker_id: string | null;
    scene: string;
  }[];
  groups: {
    group_id: string;
    user_turn_id: string | null;
    turn_ids: string[];
    scene_at_start: string;
    reply_count: number;
    round_index: number;
  }[];
  roster: { character_id: string; name: string }[];
}

const FIXTURE = recorded as Fixture;
const SESSION = FIXTURE.session;

// 名册：思考点显示名字用。来自 fixture（真实角色卡）。
const ROSTER: Record<string, string> = {};
for (const e of FIXTURE.roster) ROSTER[e.character_id] = e.name;

// 位置：fixture 里没有真实位置数据（character_states 表为空），
// 所以不编 —— 传空对象，位置不显示。这比假装有位置诚实。
const POSITIONS: Record<string, string> = {};
const AVATARS: Record<string, string> = {};

// ── Tauri IPC stub ──

type Handler = (payload: unknown) => void;
const listeners = new Map<number, { event: string; handler: Handler }>();
let callbackSeq = 0;
const callbacks = new Map<number, Handler>();

const COMMANDS: Record<string, () => unknown> = {
  get_chat_status: () => ({
    running: true,
    session_id: SESSION,
    roster: FIXTURE.roster,
  }),
  list_sessions: () => [
    { session_id: SESSION, turn_count: FIXTURE.history.length },
  ],
  get_session_history: () => FIXTURE.history,
  get_session_history_page: () => ({ messages: FIXTURE.history, has_more: false, first_seq: null }),
  group_turns: () => FIXTURE.groups,
  get_visibility_map: () => [],
  get_world_state: () => ({ scene: "", chapter: "", characters: [] }),
  get_scene_tree: () => ({ nodes: [], current_path: "" }),
  get_character_avatar: () => null,
  save_character_portrait: () => ({ raw_ref: null, profile_image_ref: null, avatar_ref: null }),
  list_character_portrait_versions: () => [],
  delete_character_portrait_version: () => {},
  get_startup_info: () => ({
    cards_dir: "/home/user/.local/share/diorama/cards",
    store: "/home/user/.local/share/diorama/memory.db",
    user_cards: [{ character_id: "user_00000002", name: "旅人", species: "人类", active: true }],
    characters: [
      { character_id: "char_00000003", name: "鬼差", species: "亡魂", active: true },
      { character_id: "char_00000004", name: "吟游诗人", species: "亡魂", active: true },
    ],
  }),
  start_chat: () => "Chat started",
};

(window as unknown as { __TAURI_EVENT_PLUGIN_INTERNALS__: unknown }).__TAURI_EVENT_PLUGIN_INTERNALS__ = {
  unregisterListener(_event: string, id: number) {
    listeners.delete(id);
  },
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
  // @tauri-apps/api v2 的 unlisten 清理走 __TAURI_EVENT_PLUGIN_INTERNALS__，
  // mock 里事件表自己管理，空实现即可。
  unregisterListener(_event: string, id: number) {
    listeners.delete(id);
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

function Mock({ running, sessionId }: { running: boolean; sessionId: string | null }) {
  return (
    <div className="h-screen flex flex-col bg-background text-foreground">
      {/* 顶栏与真机一致 —— 截图要能看出开局入口存在。 */}
      <header className="flex items-center justify-between border-b px-6 py-2.5">
        <div className="flex items-baseline gap-2">
          <span className="font-serif text-sm font-semibold">Diorama</span>
          {running && sessionId ? (
            <span className="text-caption text-muted-foreground">{sessionId}</span>
          ) : (
            <span className="text-caption text-muted-foreground">未开局</span>
          )}
        </div>
        <StartChatDialog onStarted={() => {}} defaultOpen={SCENE === "5"} />
      </header>
      {SCENE === "7" ? (
        // 只读预览（真机 2026-12-30：窗口对齐修复的验收页）。
        <SessionView
          session={{
            session_id: SESSION,
            title: "世界1",
            turn_count: FIXTURE.history.length,
            last_user_message_at: Date.now() - 60000,
            last_reply_at: Date.now() - 30000,
          }}
        />
      ) : (
        <NarrativeStream
          sessionId={sessionId}
          running={running}
          roster={ROSTER}
          avatars={AVATARS}
          positions={POSITIONS}
        />
      )}
      <Toaster />
    </div>
  );
}

function mount(running: boolean, sessionId: string | null) {
  ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
    <React.StrictMode>
      <Mock running={running} sessionId={sessionId} />
    </React.StrictMode>,
  );
}

// ── 场景脚本：由 URL 的 ?scene= 决定 ──
// 1 = 历史加载后（真实录制的会话）
// 2 = 发送后、角色回复前（只有一个人的思考点）
// 3 = 没有对话在跑（输入框禁用）
// 4 = 世界注记
// 5 = 打开开局对话框（未开局状态）
// 6 = 运行时状态行（chat-note：`…世界正在变化...`）
// 7 = 只读预览（SessionView：历史 + 分组走同一份 fixture）

const SCENE = new URLSearchParams(location.search).get("scene") ?? "1";
const scene = SCENE;

mount(scene !== "3", scene === "3" ? null : SESSION);

setTimeout(() => {
  if (scene === "2") {
    // 只有名册里的第一个角色在思考 —— 用真实名册的 id，不是写死的。
    const first = FIXTURE.roster[0];
    if (first) emit("speaker-change", { character_id: first.character_id, thought: null });
  } else if (scene === "4") {
    // 两次 world-state：第一次建快照，第二次产生 health 注记。
    emit("world-state", {
      scene: "",
      chapter: "",
      characters: [{ name: "苏晚", location: "冥界 · 渡口", health: "正常" }],
    });
    setTimeout(
      () =>
        emit("world-state", {
          scene: "",
          chapter: "",
          characters: [{ name: "苏晚", location: "冥界 · 渡口", health: "受伤" }],
        }),
      60,
    );
  } else if (scene === "6") {
    // 后端在状态结算提交后打印的那一行（见 `crates/dio_app/src/chat.rs`）。
    // 文本与后端一字不差：它是协议行，不是可以随手改的界面文案。
    emit("chat-note", { text: "…世界正在变化..." });
  }
}, 200);
