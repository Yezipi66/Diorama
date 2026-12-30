/**
 * 全屏预览入口：在**普通浏览器**里渲染完整产品骨架 `<App />`。
 *
 * 和 `main.tsx` 的区别：那个只挂中栏 NarrativeStream（验收截图用），
 * 这个挂的是真正的 App —— TitleBar / ThreeColumn / LeftPanel /
 * NarrativeStream / RightPanel / SessionPicker 全都用真实组件。
 *
 * 仍然只 stub Tauri 的 IPC 边界（window.__TAURI_INTERNALS__）：
 * 数据来自 fixtures/recorded-session.json（从真实 store 的 turns 表录下来的，
 * 不是手写），组件一个都不 mock。这不是产品入口，产品入口是 src/main.tsx。
 *
 * ?scene=1（默认）= 已进入会话，展示录制的历史
 * ?scene=0         = 未开局，展示空状态
 */
import React from "react";
import ReactDOM from "react-dom/client";
import "../index.css";
import App from "../App";
import type { AppSettingsDto } from "../api";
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
const SCENE = new URLSearchParams(location.search).get("scene") ?? "1";
const RUNNING = SCENE !== "0";

// ── Tauri IPC stub ──

type Handler = (payload: unknown) => void;
const listeners = new Map<number, { event: string; handler: Handler }>();
const callbacks = new Map<number, Handler>();
let callbackSeq = 0;

const FIRST = FIXTURE.roster[0] ?? {
  character_id: "char_00000001",
  name: "苏晚",
};

/** 名册 → character_states 形状。位置留空：fixture 里没有真实位置数据，不编。 */
const ROSTER_ROWS = FIXTURE.roster.map((r) => ({
  character_id: r.character_id,
  name: r.name,
  health: "Normal",
  realm: "",
  zone: "",
  scene: "",
  detail: "",
}));

const SESSIONS = [
  {
    session_id: SESSION,
    title: "世界1",
    turn_count: FIXTURE.history.length,
    last_user_message_at: Date.now() - 60000,
    last_reply_at: Date.now() - 30000,
  },
];

/**
 * `get_settings` 的返回值 —— 设置页打开时读的就是它。
 *
 * 类型标成 `AppSettingsDto`：DTO 加一个字段而这里忘了跟，`tsc` 立刻红。
 * 设置页读的是**整包**，缺一个字段界面上就显示成 `undefined`。
 */
const SETTINGS: AppSettingsDto = {
  chat_api_key: "••••••••",
  write_api_key: "••••••••",
  director_api_key: "••••••••",
  state_api_key: "",
  card_api_key: "",
  chat_key_set: true,
  write_key_set: true,
  director_key_set: true,
  state_key_set: false,
  card_key_set: false,
  chat_endpoint: "https://api.shusheng.example/v1",
  chat_model: "deepseek-v4.1-flash-1214",
  write_endpoint: "https://api.example.invalid/v1",
  write_model: "write-model",
  director_endpoint: "https://api.example.invalid/v1",
  director_model: "director-model",
  state_endpoint: "",
  state_model: "",
  card_endpoint: "",
  card_model: "",
  chat_timeout_secs: null,
  write_timeout_secs: null,
  director_timeout_secs: null,
  state_timeout_secs: null,
  card_timeout_secs: null,
  director_max_retries: 3,
  state_max_retries: 3,
  director_retry_delay_ms: 1000,
  state_retry_delay_ms: 1000,
  chat_thinking: false,
  reply_candidates: 3,
  reply_autogen: true,
  image_replay_mode: "user",
  image_replay_rounds: 5,
  no_reply_notice: "此刻没有可回应的角色。",
  semantic_recall_threshold: 0.5,
card_tool_enabled: true,
portrait_endpoint: "",
portrait_workflow: "",
  portrait_model: "",
  portrait_timeout_secs: null,
  portrait_kind: "",
  portrait_api_key: "",
  portrait_key_set: false,
  max_tool_iterations: 3,
  max_tool_calls_per_iteration: 3,
  hard_cap: 10,
  decay_factor: 0.5,
  divergence_threshold: 0.3,
  self_write_rounds: 50,
  role_anchor_unlock_turn: 5,
  history_window: 20,
  history_records_per_turn: 10,
  reply_order: "round-robin",
  unresolved_name: "佚名者",
  world_name: "世界1",
  delete_memories_with_session: true,
};

/** 预览里点发送后的模拟台词（仅此一处是造的，其余是录制数据）。 */const SIMULATED_REPLIES = [
  "海风又从门缝挤进来。她把灯芯拨亮了一点，没抬头：「你醒了？那就先坐着，别急着问这是哪儿。」",
  "「渡口的规矩不多，只有一条——天亮之前别往北走。」她顿了顿，像是在听什么远处的声音。",
  "钟声没响。她却忽然把窗合上了：「……今晚数到第十二下就该停，谁都不许往下数。」",
];
let replyIndex = 0;

/** 读命令的返回值。未知命令统一返回 []（数组支持 map/find/索引，最不炸）。 */
const DEFAULTS: Record<string, () => unknown> = {
  get_chat_status: () => ({
    running: RUNNING,
    session_id: RUNNING ? SESSION : null,
    roster: RUNNING ? FIXTURE.roster : [],
  }),
  list_sessions: () => SESSIONS,
  get_session_roster: () => ROSTER_ROWS,
  get_session_history: () => FIXTURE.history,
  get_session_history_page: () => ({ messages: FIXTURE.history, has_more: false, first_seq: null }),
  group_turns: () => FIXTURE.groups,
  get_visibility_map: () => [],
  get_world_state: () => ({ scene: "", chapter: "", characters: [] }),
  get_scene_tree: () => ({ nodes: [], current_path: "" }),
  get_character_avatar: () => null,
  get_character_avatar_square: () => null,
  get_character_portrait_raw: () => null,
  get_character_card: () => null,
  get_character_runtime_state: () => null,
  get_portrait_hue: () => null,
  get_startup_info: () => ({
    cards_dir: "/home/user/.local/share/diorama/cards",
    store: "/home/user/.local/share/diorama/memory.db",
    config_dir: "/home/user/.config/diorama",
    user_cards: FIXTURE.roster
      .filter((r) => r.character_id.startsWith("user_"))
      .map((r) => ({ character_id: r.character_id, name: r.name, species: "", active: true })),
    characters: FIXTURE.roster
      .filter((r) => r.character_id.startsWith("char_"))
      .map((r) => ({ character_id: r.character_id, name: r.name, species: "", active: true })),
  }),
  get_action_inbox: () => ({ items: [], total_open: 0 }),
  list_pending_changes: () => [],
  get_llm_lanes: () => [],
  get_lane_detail: () => ({ events: [] }),
  get_heartbeat: () => ({}),
  get_divergence_counts: () => [],
  get_recent_outcomes: () => [],
  get_tool_calls: () => [],
  get_speaker_stats: () => [],
  get_story_ruler: () => null,
  get_memories: () => [],
  get_retrieval_attribution: () => [],
  get_cold_start_status: () => ({ active: false }),
  get_settings: () => SETTINGS,
  list_endpoints: () => [
    {
      id: "ep1",
      name: "书生端砚",
      base_url: "https://api.shusheng.example/v1",
      api_key: "",
      key_set: true,
      kind: "openai",
      models: ["deepseek-v4.1-flash-1214", "deepseek-v4.1-mini"],
    },
    {
      id: "ep2",
      name: "云上推理",
      base_url: "https://api.cloud.example/v1",
      api_key: "",
      key_set: true,
      kind: "openai",
      models: ["glm-5-air", "qwen4-72b"],
    },
  ],
  try_lane: () => ({ summary: "连接正常，模型可正常调用。", millis: 820 }),
  get_semantic_model_status: () => ({
    supported: true,
    platform: "linux",
    model: { installed: false, path: "", files: [], bytes: 0 },
    runtime: { installed: false, variant: "cpu", path: "", bytes: 0 },
  }),
  get_semantic_download_state: () => ({ variant: "cpu", downloaded: 64000000, total: 128000000 }),
  // 返回完整的 WorldView 形状，不是空数组：调用方按对象读 chapters / history，
  // 给数组会让 `[].chapters.map` 抛 TypeError，界面只能显示英文异常。
  get_world_lorebook: () => ({ present: false, chapters: [], enabled: {}, history: [] }),
  get_role_world: () => null,
  list_characters: () => [],
  list_prompt_templates: () => [],
  list_slash_commands: () => [],
  list_card_proposals: () => [],
  list_char_packages: () => [],
  list_character_portrait_versions: () => [],
  get_card_history: () => [],
  get_card_proposal_raw: () => null,
  get_session_card_instance: () => null,
  save_character_portrait: () => ({
    raw_ref: null,
    profile_image_ref: null,
    avatar_ref: null,
  }),
  // 写命令返回空串，避免调用方对 null 调 .trim()。
  send_message: () => "",
  start_chat: () => "Chat started",
  stop_chat: () => "",
  save_settings: () => "",
  save_world_lorebook: () => "",
  set_world_lorebook: () => "",
  set_world_entry_enabled: () => "",
  delete_session: () => "",
  approve_map_change: () => "",
  reject_map_change: () => "",
  edit_map_change: () => "",
  approve_and_join: () => "",
  resolve_action: () => "",
};

/** 触发一个 Tauri 事件，模拟后端推送。 */
function emit(event: string, payload: unknown) {
  for (const { event: name, handler } of listeners.values()) {
    if (name === event) handler({ event, id: 0, payload });
  }
}

/** 发送后的模拟回话：思考点 → 台词 → 解除忙。纯前端，不碰后端。 */
function simulateReply() {
  window.setTimeout(() => {
    emit("chat-busy", { busy: true });
    emit("speaker-change", { character_id: FIRST.character_id, thought: null });
  }, 250);
  window.setTimeout(() => {
    emit("chat-output", {
      text: SIMULATED_REPLIES[replyIndex % SIMULATED_REPLIES.length],
      character_name: FIRST.name,
      turn_id: null,
      speaker_id: FIRST.character_id,
      scene: "",
    });
    replyIndex += 1;
    emit("chat-busy", { busy: false });
  }, 1100);
}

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
      if (handler) listeners.set(handlerId, { event: args.event as string, handler });
      return handlerId;
    }
    if (cmd === "plugin:event|unlisten") {
      listeners.delete(args.eventId as number);
      return null;
    }
    if (cmd === "send_message") {
      simulateReply();
      return "";
    }
    if (cmd === "save_settings") {
      // 预览里保存要能看见结果：把交上来的整包覆盖进 fixture，
      // 设置页随后那句 reload 读到的就是刚存下的值。
      Object.assign(SETTINGS, args.settings as Partial<AppSettingsDto>);
      return "";
    }
    const fn = DEFAULTS[cmd];
    if (fn) return fn();
    return [];
  },
};

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);

// ?demo=1：加载后自动走一遍「后端推送台词」的事件链，方便无头验证与演示。
// 只是触发事件，不写入任何 store；界面上会多出一条角色台词。
if (new URLSearchParams(location.search).get("demo") === "1") {
  window.setTimeout(() => simulateReply(), 600);
}
