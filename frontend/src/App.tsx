import { useState, useRef, useCallback, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import "./index.css";

// --- Types ---

interface Message {
  id: string;
  role: "user" | "character" | "system";
  text: string;
  characterName?: string;
  timestamp: number;
}

interface ChatOutput {
  text: string;
  character_name: string | null;
}

interface Character {
  id: string;
  name: string;
  active: boolean;
  health?: string;
  location?: string;
}

interface LLMStatus {
  name: string;
  status: "idle" | "working" | "error" | "degraded" | "inactive";
  queueDepth: number;
  lastCall?: string;
  errorCount: number;
}

interface WorldLocation {
  realm: string;
  zone: string;
  scene: string;
  detail: string;
}

interface WorldCharacter {
  name: string;
  location: string;
  health: string;
}

interface WorldState {
  scene: string;
  chapter: string;
  characters: WorldCharacter[];
}

// ⭐ debt-2 phase 10: the audit surface's types. These mirror the Tauri
// commands field for field; none of them is computed in the frontend, because a
// number the UI derives is a second opinion about the runtime's own state.
interface DivergenceCount {
  character: string;
  field: string;
  count: number;
}

interface LongTermTrigger {
  character: string;
  field: string;
  observations: number;
  threshold: number;
  status: string;
  created_at: number;
}

interface CardFieldChange {
  field: string;
  before: string | null;
  after: string | null;
}

interface CardVersionView {
  version: number;
  parent: number | null;
  content_hash: string;
  reason: string;
  source_turn_ids: string[];
  recorded_at: number;
  changes: CardFieldChange[];
  is_head: boolean;
}

interface PendingMapChange {
  id: number;
  layer: number;
  action: string;
  parent_id: string;
  name: string;
  reason: string;
  proposed_at: string;
}

interface AppSettings {
  chat_api_key: string;
  write_api_key: string;
  director_api_key: string;
  state_api_key: string;
  chat_endpoint: string;
  chat_model: string;
  write_endpoint: string;
  write_model: string;
  director_endpoint: string;
  director_model: string;
  state_endpoint: string;
  state_model: string;
  chat_timeout_secs: number | null;
  write_timeout_secs: number | null;
  director_timeout_secs: number | null;
  state_timeout_secs: number | null;
  director_max_retries: number;
  state_max_retries: number;
  director_retry_delay_ms: number;
  state_retry_delay_ms: number;
  chat_thinking: boolean;
  max_tool_iterations: number;
  max_tool_calls_per_iteration: number;
  hard_cap: number;
  decay_factor: number;
  // ⭐ debt-2 phase 10: consecutive divergent observations before a
  // character's long-term evaluation is due. Minimum 1 — the runtime refuses
  // zero, so the UI does not offer it.
  divergence_threshold: number;
}

const defaultSettings: AppSettings = {
  chat_api_key: "",
  write_api_key: "",
  director_api_key: "",
  state_api_key: "",
  chat_endpoint: "",
  chat_model: "",
  write_endpoint: "",
  write_model: "",
  director_endpoint: "",
  director_model: "",
  state_endpoint: "",
  state_model: "",
  chat_timeout_secs: 120,
  write_timeout_secs: null,
  director_timeout_secs: null,
  state_timeout_secs: null,
  director_max_retries: 3,
  state_max_retries: 3,
  director_retry_delay_ms: 500,
  state_retry_delay_ms: 500,
  chat_thinking: false,
  max_tool_iterations: 3,
  max_tool_calls_per_iteration: 4,
  hard_cap: 8,
  decay_factor: 0.7,
  divergence_threshold: 10,
};

// --- Resizable Sidebar Hooks ---

function useResizableSidebar(initialWidth: number, minWidth: number, maxWidth: number) {
  const [width, setWidth] = useState(initialWidth);
  const [collapsed, setCollapsed] = useState(false);
  const isDragging = useRef(false);

  const onMouseDown = useCallback(() => {
    isDragging.current = true;
    const onMouseMove = (e: MouseEvent) => {
      if (!isDragging.current) return;
      const newWidth = Math.max(minWidth, Math.min(maxWidth, e.clientX));
      setWidth(newWidth);
    };
    const onMouseUp = () => {
      isDragging.current = false;
      document.removeEventListener("mousemove", onMouseMove);
      document.removeEventListener("mouseup", onMouseUp);
    };
    document.addEventListener("mousemove", onMouseMove);
    document.addEventListener("mouseup", onMouseUp);
  }, [minWidth, maxWidth]);

  return { width, collapsed, setCollapsed, onMouseDown };
}

function useRightResizableSidebar(initialWidth: number, minWidth: number, maxWidth: number) {
  const [width, setWidth] = useState(initialWidth);
  const [collapsed, setCollapsed] = useState(false);
  const isDragging = useRef(false);
  const containerRef = useRef<HTMLDivElement>(null);

  const onMouseDown = useCallback(() => {
    isDragging.current = true;
    const onMouseMove = (e: MouseEvent) => {
      if (!isDragging.current) return;
      const rect = containerRef.current?.getBoundingClientRect();
      if (!rect) return;
      const newWidth = Math.max(minWidth, Math.min(maxWidth, rect.right - e.clientX));
      setWidth(newWidth);
    };
    const onMouseUp = () => {
      isDragging.current = false;
      document.removeEventListener("mousemove", onMouseMove);
      document.removeEventListener("mouseup", onMouseUp);
    };
    document.addEventListener("mousemove", onMouseMove);
    document.addEventListener("mouseup", onMouseUp);
  }, [minWidth, maxWidth]);

  return { width, collapsed, setCollapsed, onMouseDown, containerRef };
}

// --- Collapsible Section ---

function CollapsibleSection({ title, children, defaultOpen = true, className = "" }: {
  title: string;
  children: React.ReactNode;
  defaultOpen?: boolean;
  className?: string;
}) {
  const [open, setOpen] = useState(defaultOpen);
  return (
    <div className={`border-b border-[var(--border)] ${className}`}>
      <button
        onClick={() => setOpen(!open)}
        className="w-full px-3 py-2 text-xs font-semibold text-[var(--fg-muted)] uppercase tracking-wider flex items-center justify-between hover:bg-[var(--bg-hover)] transition-colors"
      >
        <span>{title}</span>
        <span className="text-[10px]">{open ? "▼" : "▶"}</span>
      </button>
      {open && <div className="px-3 pb-3">{children}</div>}
    </div>
  );
}

// --- Components ---

function TopBar({ sessionName, onNewStory, onOpenSettings, onStop, chatStarted }: {
  sessionName?: string;
  onNewStory: () => void;
  onOpenSettings: () => void;
  onStop: () => void;
  chatStarted: boolean;
}) {
  return (
    <header className="flex items-center justify-between px-4 py-2 border-b border-[var(--border)] bg-[var(--bg-card)]">
      <div className="flex items-center gap-3">
        <span className="text-lg font-bold text-[var(--accent)]">Diorama</span>
        {sessionName && (
          <>
            <span className="text-[var(--fg-muted)]">|</span>
            <span className="font-medium">{sessionName}</span>
          </>
        )}
      </div>
      <div className="flex gap-2">
        {chatStarted && (
          <button
            onClick={onStop}
            className="px-3 py-1 rounded bg-[var(--error)]/20 hover:bg-[var(--error)]/30 text-[var(--error)] text-sm transition-colors"
          >
            ■ 停止
          </button>
        )}
        <button
          onClick={onNewStory}
          className="px-3 py-1 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-sm transition-colors"
        >
          + 新建故事
        </button>
        <button
          onClick={onOpenSettings}
          className="px-3 py-1 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-sm transition-colors"
        >
          设置
        </button>
      </div>
    </header>
  );
}

interface CharacterCardData {
  schema_version: string;
  character_id: string;
  core: {
    name: string;
    species: string;
    core_identity: string;
    core_personality: string[];
    core_principles: string[];
    role_anchors: string[];
    long_term_goals?: string[];
  };
  cold_start: any;
  adaptive_interface: any;
  extensions: any;
}

/** ⭐ What one manual card edit produced, as the backend reports it. */
interface CardEditResult {
  version: number;
  content_hash: string;
  before: string;
  after: string;
  warnings: { field: string; message: string }[];
}

/**
 * ⭐ One editable card field: where it lives, how to read it out of a card and
 * how to turn what the user typed back into a value the backend accepts.
 */
interface EditableCardField {
  label: string;
  path: string;
  read: (card: CharacterCardData) => string;
  write: (typed: string) => string;
}

/**
 * ⭐ The card fields a person may edit.
 *
 * An explicit list rather than a switch on the path at three call sites, because
 * the read (a string array) and the write (one `"; "`-joined string) are the only
 * two places that know a list is a list — and the backend round-trips through
 * exactly that separator. Getting it wrong in one direction silently corrupts
 * the field: writing `"a, b"` and reading it back as one element named "a, b".
 *
 * Relationship fields are deliberately absent. The backend refuses them for
 * every source, and offering an input that can only fail would teach the user
 * that this screen is unreliable.
 */
const EDITABLE_CARD_FIELDS: EditableCardField[] = [
  {
    label: "姓名",
    path: "core.name",
    read: (c) => c.core.name,
    write: (v) => v,
  },
  {
    label: "物种",
    path: "core.species",
    read: (c) => c.core.species,
    write: (v) => v,
  },
  {
    label: "核心身份",
    path: "core.core_identity",
    read: (c) => c.core.core_identity,
    write: (v) => v,
  },
  {
    label: "性格特征",
    path: "core.core_personality",
    read: (c) => c.core.core_personality.join("; "),
    write: (v) => v,
  },
  {
    label: "核心原则",
    path: "core.core_principles",
    read: (c) => c.core.core_principles.join("; "),
    write: (v) => v,
  },
  {
    label: "角色定位",
    path: "core.role_anchors",
    read: (c) => c.core.role_anchors.join("; "),
    write: (v) => v,
  },
];

function CharacterList({ characters, onHover, cardsDir }: {
  characters: Character[];
  onHover: (char: Character | null) => void;
  cardsDir: string;
}) {
  const { width, collapsed, setCollapsed, onMouseDown } = useResizableSidebar(192, 140, 320);
  const [addCharId, setAddCharId] = useState("");
  const [showAddDialog, setShowAddDialog] = useState(false);
  const [addError, setAddError] = useState<string | null>(null);

  const handleAddCharacter = async () => {
    if (!addCharId.trim()) return;
    try {
      await invoke("add_character_to_session", {
        cardsDir: cardsDir,
        characterId: addCharId.trim(),
      });
      setShowAddDialog(false);
      setAddCharId("");
      setAddError(null);
    } catch (e: any) {
      setAddError(e?.toString() || "添加角色失败");
    }
  };

  if (collapsed) {
    return (
      <div className="w-10 border-r border-[var(--border)] bg-[var(--bg-card)] flex flex-col items-center py-2">
        <button
          onClick={() => setCollapsed(false)}
          className="text-[var(--fg-muted)] hover:text-[var(--fg)] text-lg transition-colors"
          title="展开"
        >
          ▶
        </button>
        {characters.map((c) => (
          <div
            key={c.id}
            className="w-6 h-6 rounded-full bg-[var(--bg-hover)] flex items-center justify-center text-[10px] mt-2 cursor-pointer hover:bg-[var(--border)]"
            title={c.name}
          >
            {c.name[0]}
          </div>
        ))}
      </div>
    );
  }

  return (
    <div className="flex">
      <aside className="border-r border-[var(--border)] bg-[var(--bg-card)] flex flex-col" style={{ width }}>
        <div className="px-3 py-2 text-xs font-semibold text-[var(--fg-muted)] uppercase tracking-wider border-b border-[var(--border)] flex items-center justify-between">
          <span>出场人物</span>
          <div className="flex items-center gap-2">
            <button
              onClick={() => setShowAddDialog(true)}
              className="text-[10px] text-[var(--accent)] hover:underline transition-colors"
              title="添加角色到当前会话"
            >
              + 添加
            </button>
            <button
              onClick={() => setCollapsed(true)}
              className="text-[10px] text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors"
              title="折叠"
            >
              ◀
            </button>
          </div>
        </div>
        <div className="flex-1 overflow-y-auto">
          {characters.length === 0 ? (
            <div className="px-3 py-4 text-xs text-[var(--fg-muted)] text-center">
              暂无角色<br />点击「新建故事」开始
            </div>
          ) : (
            characters.map((c) => (
              <div
                key={c.id}
                className={`flex items-center gap-2 px-3 py-2 cursor-pointer hover:bg-[var(--bg-hover)] transition-colors ${
                  c.active ? "bg-[var(--bg-hover)]" : ""
                }`}
                onMouseEnter={() => onHover(c)}
                onMouseLeave={() => onHover(null)}
              >
                <span
                  className={`w-2 h-2 rounded-full ${
                    c.active ? "bg-[var(--success)]" : "bg-[var(--idle)]"
                  }`}
                />
                <span>{c.name}</span>
                <span className="ml-auto text-[10px] text-[var(--fg-muted)]">
                  {c.location}
                </span>
              </div>
            ))
          )}
        </div>
      </aside>
      <div
        className="w-1 cursor-col-resize bg-[var(--border)] hover:bg-[var(--accent)] transition-colors"
        onMouseDown={onMouseDown}
      />

      {showAddDialog && (
        <div className="fixed inset-0 bg-black/50 flex items-center justify-center z-50">
          <div className="bg-[var(--bg-card)] border border-[var(--border)] rounded-lg p-6 w-96">
            <h3 className="text-lg font-bold text-[var(--accent)] mb-4">添加角色到会话</h3>
            <div className="space-y-3">
              <div>
                <label className="block text-sm text-[var(--fg-muted)] mb-1">角色 ID</label>
                <input
                  value={addCharId}
                  onChange={(e) => setAddCharId(e.target.value)}
                  placeholder="char_00000125"
                  className="w-full bg-[var(--bg)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                />
              </div>
              {addError && (
                <div className="text-sm text-[var(--error)]">{addError}</div>
              )}
            </div>
            <div className="mt-4 flex gap-3 justify-end">
              <button
                onClick={() => {
                  setShowAddDialog(false);
                  setAddError(null);
                }}
                className="px-4 py-2 bg-[var(--bg-hover)] hover:bg-[var(--border)] rounded transition-colors"
              >
                取消
              </button>
              <button
                onClick={handleAddCharacter}
                className="px-4 py-2 bg-[var(--accent)] text-[var(--bg)] rounded font-medium hover:bg-[var(--accent-dim)] transition-colors"
              >
                添加并重启会话
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

// --- Character references
//
// ⭐ A name in a line of text is a reference to a character, and the character
// has an id that a name cannot supply: two characters may share a name, and a
// name changes. So the link is `name → id`, and the id is what the href
// carries.
//
// The target is a hash route that no page serves yet. That is deliberate rather
// than a stub left behind: a character card page is its own piece of work, and
// this is the seam it will plug into. Building a placeholder page now would put
// a screen in front of the user that says nothing.
//
// Matching is on the roster the UI already holds, so a name nobody on stage
// mentions stays plain text. Over-eager linking would make prose full of links
// to people who are not there.

/** Longest-first, so 陆迟小 wins over a bare 陆迟 when both are on stage. */
function characterNamePattern(characters: Character[]): RegExp | null {
  const names = [...new Set(characters.map((c) => c.name.trim()))]
    .filter((n) => n.length > 0)
    // Escaped because a name is author-supplied text and may hold regex
    // metacharacters; `new RegExp` on an unescaped name is an injection.
    .sort((a, b) => b.length - a.length)
    .map((n) => n.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  if (names.length === 0) return null;
  return new RegExp(names.join("|"), "g");
}

function withCharacterLinks(text: string, characters: Character[]): React.ReactNode {
  const pattern = characterNamePattern(characters);
  if (!pattern) return text;
  const byName = new Map(characters.map((c) => [c.name.trim(), c]));

  const out: React.ReactNode[] = [];
  let cursor = 0;
  // A fresh regex per call: `lastIndex` survives on the object, and a shared
  // one would make the second message on screen start mid-string.
  const scanner = new RegExp(pattern.source, "g");
  for (let m = scanner.exec(text); m; m = scanner.exec(text)) {
    const at = m.index;
    if (at > cursor) out.push(text.slice(cursor, at));
    const who = byName.get(m[0]);
    out.push(
      <a
        key={`${at}-${m[0]}`}
        href={`#/character/${who?.id ?? ""}`}
        className="underline decoration-dotted underline-offset-2 hover:text-[var(--accent)]"
        title={who?.id}
      >
        {m[0]}
      </a>,
    );
    cursor = at + m[0].length;
  }
  if (cursor < text.length) out.push(text.slice(cursor));
  return out.length > 0 ? out : text;
}

function MessageBubble({ message, characters }: { message: Message; characters: Character[] }) {
  if (message.role === "system") {
    return (
      <div className="py-1 text-center">
        <span className="text-xs text-[var(--fg-muted)] italic">{message.text}</span>
      </div>
    );
  }

  const isUser = message.role === "user";

  return (
    <div className={`flex ${isUser ? "justify-end" : "justify-start"} py-1`}>
      <div
        className={`max-w-[80%] rounded-lg px-3 py-2 ${
          isUser
            ? "bg-[var(--bg-hover)] text-right"
            : "bg-[var(--bg-card)]"
        }`}
      >
        {!isUser && message.characterName && (
          <div className="message-role text-[var(--accent)]">{message.characterName}</div>
        )}
        <div className="message-text">{withCharacterLinks(message.text, characters)}</div>
      </div>
    </div>
  );
}

function ChatArea({ messages, input, onInputChange, onSend, characters }: {
  messages: Message[];
  input: string;
  onInputChange: (v: string) => void;
  onSend: () => void;
  characters: Character[];
}) {
  return (
    <div className="flex-1 flex flex-col overflow-hidden">
      <div className="flex-1 overflow-y-auto px-4 py-2">
        {messages.map((m) => (
          <MessageBubble key={m.id} message={m} characters={characters} />
        ))}
      </div>
      <div className="border-t border-[var(--border)] p-3">
        <div className="flex gap-2">
          <input
            value={input}
            onChange={(e) => onInputChange(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && onSend()}
            placeholder="输入消息… (输入 / 查看命令)"
            className="flex-1 bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)] transition-colors"
          />
          <button
            onClick={onSend}
            className="px-4 py-2 bg-[var(--accent)] text-[var(--bg)] rounded font-medium hover:bg-[var(--accent-dim)] transition-colors"
          >
            发送
          </button>
        </div>
      </div>
    </div>
  );
}

function LLMStatusPanel({ llms, settings }: { llms: LLMStatus[]; settings: AppSettings }) {
  const [expanded, setExpanded] = useState<string | null>(null);

  const statusColor = (s: LLMStatus["status"]) => {
    switch (s) {
      case "idle": return "bg-[var(--idle)]";
      case "working": return "bg-[var(--working)]";
      case "error": return "bg-[var(--error)]";
      case "degraded": return "bg-[var(--degraded)]";
      case "inactive": return "bg-[var(--inactive)]";
    }
  };

  const statusLabel = (s: LLMStatus["status"]) => {
    switch (s) {
      case "idle": return "空闲";
      case "working": return "工作中";
      case "error": return "错误";
      case "degraded": return "降级";
      case "inactive": return "未激活";
    }
  };

  const isConfigured = (name: string): boolean => {
    const n = name.toLowerCase();
    if (n.includes("chat")) return !!settings.chat_endpoint;
    if (n.includes("director")) return !!settings.director_endpoint;
    if (n.includes("state") || n === "write") return !!settings.state_endpoint;
    return false;
  };

  return (
    <div className="space-y-1">
      {llms.map((llm) => {
        const configured = isConfigured(llm.name);
        return (
          <div
            key={llm.name}
            className="flex items-center gap-1.5 px-2 py-1 rounded bg-[var(--bg-card)] cursor-pointer hover:bg-[var(--bg-hover)] transition-colors"
            onClick={() => setExpanded(expanded === llm.name ? null : llm.name)}
          >
            <span className={`w-2 h-2 rounded-full ${configured ? statusColor(llm.status) : "bg-[var(--inactive)]"}`} />
            <span className="text-xs">{llm.name}</span>
            {!configured && (
              <span className="text-[10px] text-[var(--inactive)]">●</span>
            )}
            <span className="text-xs text-[var(--fg-muted)] ml-auto">{configured ? statusLabel(llm.status) : "未配置"}</span>
          </div>
        );
      })}
      {expanded && (
        <div className="mt-2 p-2 bg-[var(--bg-card)] border border-[var(--border)] rounded text-xs space-y-1">
          <div>状态: {statusLabel(llms.find(l => l.name === expanded)?.status || "idle")}</div>
          <div>队列: {llms.find(l => l.name === expanded)?.queueDepth} 个任务</div>
          {llms.find(l => l.name === expanded)?.lastCall && (
            <div>最近: {llms.find(l => l.name === expanded)?.lastCall}</div>
          )}
          <div>错误: {llms.find(l => l.name === expanded)?.errorCount} 次</div>
          <div className="text-[var(--fg-muted)]">
            端点: {(() => {
              const n = expanded.toLowerCase();
              if (n.includes("chat")) return settings.chat_endpoint || "(未设置)";
              if (n.includes("director")) return settings.director_endpoint || "(未设置)";
              if (n.includes("state")) return settings.state_endpoint || "(未设置)";
              return "(未知)";
            })()}
          </div>
          <div className="text-[var(--fg-muted)]">
            模型: {(() => {
              const n = expanded.toLowerCase();
              if (n.includes("chat")) return settings.chat_model || "(未设置)";
              if (n.includes("director")) return settings.director_model || "(未设置)";
              if (n.includes("state")) return settings.state_model || "(未设置)";
              return "(未知)";
            })()}
          </div>
        </div>
      )}
    </div>
  );
}

function WorldPanel({ location, characters }: { location: WorldLocation | null; characters: Character[] }) {
  const presentChars = characters.filter(c => c.active);

  if (!location) {
    return (
      <div className="text-xs text-[var(--fg-muted)]">暂无场景信息</div>
    );
  }

  return (
    <div className="space-y-2 text-xs">
      <div className="space-y-1">
        <div className="flex gap-1">
          <span className="text-[var(--fg-muted)]">L1</span>
          <span>{location.realm}</span>
        </div>
        <div className="flex gap-1 pl-3">
          <span className="text-[var(--fg-muted)]">L2</span>
          <span>{location.zone}</span>
        </div>
        <div className="flex gap-1 pl-6">
          <span className="text-[var(--fg-muted)]">L3</span>
          <span>{location.scene}</span>
        </div>
        <div className="flex gap-1 pl-9">
          <span className="text-[var(--fg-muted)]">L4</span>
          <span>{location.detail}</span>
        </div>
      </div>
      <div className="pt-1 text-[var(--fg-muted)]">在场人物</div>
      {presentChars.map(c => (
        <div key={c.id} className="pl-2">
          {c.name} — {c.location} — {c.health}
        </div>
      ))}
    </div>
  );
}

// --- Map Approval Panel ---

function MapApprovalPanel() {
  const [pendingChanges, setPendingChanges] = useState<PendingMapChange[]>([]);
  const [loading, setLoading] = useState(false);

  const fetchPending = useCallback(async () => {
    setLoading(true);
    try {
      const changes = await invoke<PendingMapChange[]>("list_pending_changes");
      setPendingChanges(changes || []);
    } catch {
      // Chat not started or no store — keep previous list
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    fetchPending();
  }, [fetchPending]);

  const handleApprove = async (id: number) => {
    try {
      await invoke("approve_map_change", { changeId: id });
      setPendingChanges((prev) => prev.filter((c) => c.id !== id));
    } catch (e) {
      console.error("Approve failed:", e);
    }
  };

  const handleReject = async (id: number) => {
    try {
      await invoke("reject_map_change", { changeId: id });
      setPendingChanges((prev) => prev.filter((c) => c.id !== id));
    } catch (e) {
      console.error("Reject failed:", e);
    }
  };

  const layerLabel = (layer: number) => {
    switch (layer) {
      case 1: return "realm";
      case 2: return "zone";
      case 3: return "scene";
      default: return "?";
    }
  };

  if (pendingChanges.length === 0 && !loading) {
    return (
      <div className="space-y-1 text-xs">
        <div className="flex items-center gap-1 px-2 py-1 rounded bg-[var(--bg-card)]">
          <span className="text-[var(--fg-muted)]">没有待审批的地图变更</span>
          <button
            onClick={fetchPending}
            className="ml-auto text-[10px] text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors"
            title="刷新"
          >
            ↻
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className="space-y-2 text-xs">
      <div className="flex items-center px-2">
        <span className="text-[var(--fg-muted)]">待审批变更</span>
        <button
          onClick={fetchPending}
          disabled={loading}
          className="ml-auto text-[10px] text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors disabled:opacity-50"
          title="刷新"
        >
          {loading ? "…" : "↻"}
        </button>
      </div>
      {pendingChanges.map((c) => (
        <div key={c.id} className="p-2 rounded bg-[var(--bg-card)] border border-[var(--border)] space-y-1">
          <div className="flex items-center gap-1">
            <span className="font-mono text-[10px] text-[var(--accent)]">#{c.id}</span>
            <span className="text-[var(--fg-muted)]">[{layerLabel(c.layer)}]</span>
            <span>{c.action}</span>
          </div>
          <div className="font-medium">{c.name}</div>
          {c.reason && (
            <div className="text-[10px] text-[var(--fg-muted)]">{c.reason}</div>
          )}
          <div className="flex gap-2 pt-1">
            <button
              onClick={() => handleApprove(c.id)}
              className="px-2 py-0.5 rounded bg-[var(--success)] text-[var(--bg)] text-[10px] font-medium hover:opacity-80 transition-opacity"
            >
              批准
            </button>
            <button
              onClick={() => handleReject(c.id)}
              className="px-2 py-0.5 rounded bg-[var(--error)] text-[var(--bg)] text-[10px] font-medium hover:opacity-80 transition-opacity"
            >
              驳回
            </button>
          </div>
        </div>
      ))}
    </div>
  );
}

// --- Long-term Audit Panel (debt-2 phase 10) ---

// ⭐ Read-only by default. The one action here — rollback — confirms first
// and reports what actually happened, including a refusal. Nothing in this panel
// decides anything: a trigger is a scheduling record, and a card version is
// something the State LLM proposed and the mechanical checks accepted.
function LongTermAuditPanel({ characters }: { characters: Character[] }) {
  const [counts, setCounts] = useState<DivergenceCount[]>([]);
  const [triggers, setTriggers] = useState<LongTermTrigger[]>([]);
  const [selected, setSelected] = useState<string | null>(null);
  const [history, setHistory] = useState<CardVersionView[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  // Which character the card history is showing. Defaults to the first in the
  // roster, because an empty panel with a character list beside it reads as
  // "nothing has happened" rather than "pick someone".
  useEffect(() => {
    if (!selected && characters.length > 0) {
      setSelected(characters[0].id);
    }
  }, [characters, selected]);

  const refresh = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [c, t] = await Promise.all([
        invoke<DivergenceCount[]>("get_divergence_counts"),
        invoke<LongTermTrigger[]>("get_long_term_triggers"),
      ]);
      setCounts(c);
      setTriggers(t);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { refresh(); }, [refresh]);

  const loadHistory = useCallback(async (characterId: string) => {
    setSelected(characterId);
    setNotice(null);
    try {
      setHistory(await invoke<CardVersionView[]>("get_card_history", { characterId }));
    } catch (e) {
      setError(String(e));
    }
  }, []);

  // A rollback is an operator action on somebody's long-term model, so it asks
  // first and says what it did afterwards. A refusal is shown as the refusal it
  // is — not as a failure of the app, and not as a silent no-op.
  const rollback = async (version: number) => {
    if (!selected) return;
    const reason = window.prompt(`回退 ${selected} 到 v${version}？请说明原因（会记录在版本历史里）：`);
    if (reason === null) return;
    try {
      const result = await invoke<string>("rollback_card_version", {
        characterId: selected,
        targetVersion: version,
        reason,
      });
      setNotice(result);
      await loadHistory(selected);
    } catch (e) {
      setNotice(`回退被拒绝: ${e}`);
    }
  };

  const fieldLabel = (field: string) =>
    field === "relationship_state" ? "关系" : field === "emotional_state" ? "情绪" : field;

  return (
    <div className="space-y-3 text-xs">
      <div className="flex items-center justify-between">
        <span className="text-[var(--fg-muted)]">
          {loading ? "读取中…" : `阈值 ${counts.length > 0 ? "" : ""}`}
        </span>
        <button
          onClick={refresh}
          className="px-2 py-0.5 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-[10px] transition-colors"
        >
          刷新
        </button>
      </div>

      {error && <div className="text-[var(--error)]">读取失败: {error}</div>}

      {/* Current streaks. A zero row is shown, not hidden: "back at the
          baseline" and "never observed" are different facts. */}
      <div>
        <div className="text-[var(--fg-muted)] mb-1">当前偏离计数</div>
        {counts.length === 0 ? (
          <div className="text-[var(--fg-muted)]">暂无记录</div>
        ) : (
          counts.map(c => (
            <div key={`${c.character}:${c.field}`} className="flex justify-between py-0.5 border-b border-[var(--border)]">
              <span className="truncate">{c.character} · {fieldLabel(c.field)}</span>
              <span className={c.count > 0 ? "text-[var(--degraded)]" : "text-[var(--fg-muted)]"}>
                {c.count}
              </span>
            </div>
          ))
        )}
      </div>

      {/* When an evaluation last fired, and whether it concluded. `status` is
          the honest difference between "we decided to look" and "looking found
          something" — a pending job is not a verdict. */}
      <div>
        <div className="text-[var(--fg-muted)] mb-1">最近长期评估</div>
        {triggers.length === 0 ? (
          <div className="text-[var(--fg-muted)]">尚未触发</div>
        ) : (
          triggers.slice(0, 8).map(t => (
            <div key={`${t.character}:${t.field}:${t.created_at}`} className="py-0.5 border-b border-[var(--border)]">
              <div className="flex justify-between">
                <span className="truncate">{t.character} · {fieldLabel(t.field)}</span>
                <span className={t.status === "done" ? "text-[var(--idle)]" : "text-[var(--degraded)]"}>
                  {t.status}
                </span>
              </div>
              <div className="text-[var(--fg-muted)] text-[10px]">
                离离 {t.observations} 次 / 阈值 {t.threshold}
              </div>
            </div>
          ))
        )}
      </div>

      {/* Card version history, field diffs, and rollback. */}
      <div>
        <div className="text-[var(--fg-muted)] mb-1">角色卡版本</div>
        {characters.length > 1 && (
          <select
            value={selected ?? ""}
            onChange={(e) => loadHistory(e.target.value)}
            className="w-full mb-1 bg-[var(--bg-card)] border border-[var(--border)] rounded px-2 py-1 text-xs focus:outline-none focus:border-[var(--accent)]"
          >
            {characters.map(c => (
              <option key={c.id} value={c.id}>{c.name}</option>
            ))}
          </select>
        )}
        {history.length === 0 ? (
          <div className="text-[var(--fg-muted)]">暂无版本记录</div>
        ) : (
          [...history].reverse().map(v => (
            <div key={v.version} className="py-1 border-b border-[var(--border)]">
              <div className="flex justify-between items-center">
                <span>
                  v{v.version}
                  {v.is_head && <span className="text-[var(--accent)]"> · 生效中</span>}
                </span>
                {!v.is_head && v.version !== history[history.length - 1].version && (
                  <button
                    onClick={() => rollback(v.version)}
                    className="px-1.5 py-0.5 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-[10px] transition-colors"
                  >
                    回退
                  </button>
                )}
              </div>
              {v.reason && <div className="text-[var(--fg-muted)] text-[10px] break-words">{v.reason}</div>}
              {v.changes.map(c => (
                <div key={c.field} className="text-[10px] break-words">
                  <span className="text-[var(--fg-muted)]">{c.field}</span>:{" "}
                  <span className="line-through opacity-60">{c.before ?? "—"}</span>{" "}
                  <span>→</span> <span>{c.after ?? "—"}</span>
                </div>
              ))}
            </div>
          ))
        )}
      </div>

      {notice && <div className="text-[var(--fg-muted)] break-words">{notice}</div>}
    </div>
  );
}

// --- Right Sidebar ---

function RightSidebar({ characters, llms, worldLocation, settings }: { characters: Character[]; llms: LLMStatus[]; worldLocation: WorldLocation | null; settings: AppSettings }) {
  const { width, collapsed, setCollapsed, onMouseDown, containerRef } = useRightResizableSidebar(256, 200, 480);

  const statusColor = (s: LLMStatus["status"]) => {
    switch (s) {
      case "idle": return "bg-[var(--idle)]";
      case "working": return "bg-[var(--working)]";
      case "error": return "bg-[var(--error)]";
      case "degraded": return "bg-[var(--degraded)]";
      case "inactive": return "bg-[var(--inactive)]";
    }
  };

  if (collapsed) {
    const displayLocation = worldLocation;
    return (
      <div className="w-10 border-l border-[var(--border)] bg-[var(--bg-card)] flex flex-col items-center py-2 gap-2">
        <button
          onClick={() => setCollapsed(false)}
          className="text-[var(--fg-muted)] hover:text-[var(--fg)] text-lg transition-colors"
          title="展开"
        >
          ◀
        </button>
        <div className="text-[10px] text-[var(--fg-muted)]" style={{ writingMode: "vertical-rl" }}>
          {displayLocation ? `${displayLocation.realm}·${displayLocation.zone}·${displayLocation.scene}·${displayLocation.detail}` : "未连接"}
        </div>
        <div className="mt-auto flex flex-col items-center gap-2 pb-2">
          <div className="w-6 border-t border-[var(--border)]" />
          {llms.map((llm) => (
            <span key={llm.name} className={`w-2 h-2 rounded-full ${statusColor(llm.status)}`} title={`${llm.name}: ${llm.status}`} />
          ))}
        </div>
      </div>
    );
  }

  return (
    <div className="flex" ref={containerRef}>
      <div
        className="w-1 flex-shrink-0 cursor-col-resize bg-[var(--border)] hover:bg-[var(--accent)] transition-colors"
        onMouseDown={onMouseDown}
      />
      <aside className="border-l border-[var(--border)] bg-[var(--bg-card)] flex flex-col overflow-y-auto" style={{ width }}>
        <div className="flex items-center justify-end px-2 py-1 border-b border-[var(--border)]">
          <button
            onClick={() => setCollapsed(true)}
            className="text-[10px] text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors"
            title="折叠"
          >
            ▶
          </button>
        </div>
        <CollapsibleSection title="当前场景">
          <WorldPanel location={worldLocation} characters={characters} />
        </CollapsibleSection>
        <CollapsibleSection title="在场人物">
          <div className="space-y-1 text-xs">
            {characters.filter(c => c.active).map(c => (
              <div key={c.id}>{c.name} — {c.location} — {c.health}</div>
            ))}
          </div>
        </CollapsibleSection>
        <CollapsibleSection title="地图审批" defaultOpen={true}>
          <MapApprovalPanel />
        </CollapsibleSection>
        <CollapsibleSection title="长期演化审计" defaultOpen={false}>
          <LongTermAuditPanel characters={characters} />
        </CollapsibleSection>
        <CollapsibleSection title="后台任务" className="mt-auto">
          <LLMStatusPanel llms={llms} settings={settings} />
        </CollapsibleSection>
      </aside>
    </div>
  );
}

// --- Character Card Modal ---

/**
 * ⭐ One field's edit row: the value, an explicit edit toggle, and a save button
 * that exists only while the value actually differs.
 *
 * Both affordances are conditional, and each for a reason. The toggle is
 * explicit because six always-open textareas turn a detail view into a form the
 * user has to read past to find the name. The save button is conditional because
 * an always-enabled save on an unchanged value would surface "this field
 * already reads the proposed value" as an error the user caused, which is a
 * confusing way to say "nothing happened because you typed nothing".
 */
function CardFieldEditor({
  field,
  card,
  onSaved,
  disabled,
}: {
  field: EditableCardField;
  card: CharacterCardData;
  onSaved: (result: CardEditResult) => void;
  disabled: boolean;
}) {
  const current = field.read(card);
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState(current);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // Re-seed whenever the displayed value changes underneath, so a save that
  // lands a *normalised* value (a list re-split on "; ", say) shows what was
  // stored rather than what was typed.
  useEffect(() => { setValue(current); }, [current]);

  const dirty = value !== current;
  if (!editing) {
    return (
      <div className="flex items-start justify-between gap-2">
        <div className="min-w-0 flex-1">
          <div className="text-sm font-semibold text-[var(--fg-muted)] mb-1">{field.label}</div>
          <div className="text-sm break-words whitespace-pre-wrap">{current}</div>
        </div>
        <button
          onClick={() => { setEditing(true); setError(null); }}
          disabled={disabled}
          className="text-xs text-[var(--fg-muted)] hover:text-[var(--accent)] shrink-0 disabled:opacity-50"
        >
          编辑
        </button>
      </div>
    );
  }

  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      const result = await invoke<CardEditResult>("edit_card_field", {
        characterId: card.character_id,
        field: field.path,
        value: field.write(value),
      });
      setEditing(false);
      onSaved(result);
    } catch (e: any) {
      setError(e?.toString() || "保存失败");
    } finally {
      setSaving(false);
    }
  };

  return (
    <div>
      <div className="text-sm font-semibold text-[var(--fg-muted)] mb-1">{field.label}</div>
      <textarea
        value={value}
        onChange={(e) => setValue(e.target.value)}
        disabled={saving || disabled}
        rows={2}
        className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)] disabled:opacity-50"
      />
      {error && <div className="text-xs text-[var(--error)] mt-1">{error}</div>}
      <div className="flex items-center gap-2 mt-1">
        <button
          onClick={save}
          // Disabled until the value differs, so the button never reports a
          // refusal the user did not cause.
          disabled={!dirty || saving || disabled}
          className="px-2 py-0.5 rounded bg-[var(--accent)] text-[var(--bg)] text-xs disabled:opacity-50"
        >
          {saving ? "保存中…" : "保存"}
        </button>
        <button
          onClick={() => { setValue(current); setError(null); setEditing(false); }}
          disabled={saving || disabled}
          className="px-2 py-0.5 rounded bg-[var(--bg-hover)] text-xs disabled:opacity-50"
        >
          取消
        </button>
      </div>
    </div>
  );
}

function CharacterCardModal({ character, cardsDir, onClose }: {
  character: Character;
  cardsDir: string;
  onClose: () => void;
}) {
  const [cardData, setCardData] = useState<CharacterCardData | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  // ⭐ Consequences of edits just made, shown but never acted on. A blocking
  // confirmation here would be a dialog asking whether the user may do the
  // thing they opened this screen to do; the answer is always yes, so the
  // dialog would only ever teach them to click through it.
  const [warnings, setWarnings] = useState<CardEditResult["warnings"]>([]);
  const [lastVersion, setLastVersion] = useState<number | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const card = await invoke<CharacterCardData>("get_character_card", {
        cardsDir: cardsDir,
        characterId: character.id,
      });
      setCardData(card);
    } catch (e: any) {
      setError(e?.toString() || "无法加载角色卡");
    } finally {
      setLoading(false);
    }
  }, [character.id, cardsDir]);

  useEffect(() => { load(); }, [load]);

  // The edit wrote a new *version*; the JSON file on disk is the authored card
  // and is deliberately never rewritten, so the value on screen is updated from
  // what the backend says it stored rather than from the local textarea.
  const onSaved = async (result: CardEditResult) => {
    setWarnings(result.warnings);
    setLastVersion(result.version);
    await load();
  };

  return (
    <div className="fixed inset-0 bg-black/50 flex items-center justify-center z-50" onClick={onClose}>
      <div
        className="bg-[var(--bg-card)] border border-[var(--border)] rounded-lg p-6 w-[600px] max-h-[80vh] overflow-y-auto"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between mb-4">
          <h3 className="text-lg font-bold text-[var(--accent)]">角色详情</h3>
          <button
            onClick={onClose}
            className="text-[var(--fg-muted)] hover:text-[var(--fg)] text-lg transition-colors"
          >
            ✕
          </button>
        </div>

        {loading && <div className="text-[var(--fg-muted)]">加载中…</div>}
        {error && <div className="text-[var(--error)]">{error}</div>}

        {warnings.length > 0 && (
          <div className="mb-3 p-2 border border-[var(--warning,var(--border))] rounded text-xs text-[var(--fg-muted)] space-y-1">
            <div className="text-[var(--fg)]">已保存，但请注意：</div>
            {warnings.map((w, i) => (
              <div key={i}>· {w.message}</div>
            ))}
          </div>
        )}
        {lastVersion !== null && (
          <div className="mb-3 text-xs text-[var(--fg-muted)]">
            已写入版本 v{lastVersion}，可在右侧「长期观察」面板查看历史或回退。
          </div>
        )}

        {cardData && (
          <div className="space-y-4">
            <div className="border-b border-[var(--border)] pb-3">
              <div className="text-xl font-bold text-[var(--fg)]">{cardData.core.name}</div>
              <div className="text-sm text-[var(--fg-muted)]">{cardData.character_id} — {cardData.core.species}</div>
            </div>

            <div className="text-xs text-[var(--fg-muted)] border-b border-[var(--border)] pb-2">
              手动编辑会作为新版本记入历史，随时可以回退。列表字段用 <code>; </code> 分隔多项。
            </div>

            {EDITABLE_CARD_FIELDS.map((f) => (
              <CardFieldEditor
                key={f.path}
                field={f}
                card={cardData}
                onSaved={onSaved}
                disabled={loading}
              />
            ))}

            <div className="border-t border-[var(--border)] pt-3 text-xs text-[var(--fg-muted)]">
              版本: {cardData.schema_version}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

// --- New Story Dialog ---

function NewStoryDialog({ onClose, onStart }: {
  onClose: () => void;
  onStart: (config: {
    store: string;
    session: string;
    user: string;
    characters: string[];
    cards_dir: string;
    window: number;
  }) => void;
}) {
  const [store, setStore] = useState("");
  const [session, setSession] = useState("");
  const [user, setUser] = useState("user_00000001");
  const [cardsDir, setCardsDir] = useState("");
  const [charInput, setCharInput] = useState("");
  const [windowSize, setWindowSize] = useState(20);

  const handleStart = () => {
    const chars = charInput.split(",").map(s => s.trim()).filter(Boolean);
    onStart({
      store,
      session: session || `story_${Date.now()}`,
      user,
      characters: chars,
      cards_dir: cardsDir,
      window: windowSize,
    });
  };

  return (
    <div className="fixed inset-0 bg-[var(--bg)] z-50 overflow-y-auto">
      <div className="max-w-2xl mx-auto py-8 px-4">
        <div className="flex items-center justify-between mb-6">
          <h2 className="text-xl font-bold text-[var(--accent)]">新建故事</h2>
          <button
            onClick={onClose}
            className="px-3 py-1 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-sm transition-colors"
          >
            取消
          </button>
        </div>

        <div className="space-y-4">
          <div>
            <label className="block text-sm text-[var(--fg-muted)] mb-1">故事名称（Session）</label>
            <input
              value={session}
              onChange={(e) => setSession(e.target.value)}
              placeholder="留空自动生成"
              className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
            />
          </div>
          <div>
            <label className="block text-sm text-[var(--fg-muted)] mb-1">数据库路径（Store）</label>
            <input
              value={store}
              onChange={(e) => setStore(e.target.value)}
              placeholder="留空使用默认路径"
              className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
            />
          </div>
          <div>
            <label className="block text-sm text-[var(--fg-muted)] mb-1">角色卡目录</label>
            <input
              value={cardsDir}
              onChange={(e) => setCardsDir(e.target.value)}
              placeholder="留空使用默认路径"
              className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
            />
          </div>
          <div>
            <label className="block text-sm text-[var(--fg-muted)] mb-1">用户 ID</label>
            <input
              value={user}
              onChange={(e) => setUser(e.target.value)}
              className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
            />
          </div>
          <div>
            <label className="block text-sm text-[var(--fg-muted)] mb-1">角色列表（逗号分隔）</label>
            <input
              value={charInput}
              onChange={(e) => setCharInput(e.target.value)}
              placeholder="char_00000113, char_00000125"
              className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
            />
          </div>
          <div>
            <label className="block text-sm text-[var(--fg-muted)] mb-1">窗口大小</label>
            <input
              type="number"
              value={windowSize}
              onChange={(e) => setWindowSize(parseInt(e.target.value) || 20)}
              min={5}
              max={100}
              className="w-32 bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
            />
          </div>
        </div>

        <div className="mt-8 flex gap-3">
          <button
            onClick={handleStart}
            className="px-6 py-2 bg-[var(--accent)] text-[var(--bg)] rounded font-medium hover:bg-[var(--accent-dim)] transition-colors"
          >
            开始故事
          </button>
          <button
            onClick={onClose}
            className="px-4 py-2 bg-[var(--bg-hover)] hover:bg-[var(--border)] rounded transition-colors"
          >
            取消
          </button>
        </div>
      </div>
    </div>
  );
}

function SettingsPage({ onClose, onSave }: {
  onClose: () => void;
  onSave: (settings: AppSettings) => void;
}) {
  const [settings, setSettings] = useState<AppSettings>(defaultSettings);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    invoke<AppSettings>("get_settings").then((s) => {
      setSettings(s);
      setLoading(false);
    }).catch(() => setLoading(false));
  }, []);

  const update = (key: keyof AppSettings, value: string | number | boolean | null) => {
    setSettings(prev => ({ ...prev, [key]: value }));
  };

  const handleSave = () => {
    onSave(settings);
    onClose();
  };

  if (loading) {
    return (
      <div className="fixed inset-0 bg-[var(--bg)] z-50 flex items-center justify-center">
        <span className="text-[var(--fg-muted)]">加载中…</span>
      </div>
    );
  }

  return (
    <div className="fixed inset-0 bg-[var(--bg)] z-50 overflow-y-auto">
      <div className="max-w-3xl mx-auto py-8 px-4">
        <div className="flex items-center justify-between mb-6">
          <h2 className="text-xl font-bold text-[var(--accent)]">设置</h2>
          <button
            onClick={onClose}
            className="px-3 py-1 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-sm transition-colors"
          >
            关闭
          </button>
        </div>

        <div className="space-y-6">
          {/* Chat LLM */}
          <section>
            <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">Chat LLM</h3>
            <div className="space-y-3">
              <Field label="Endpoint" value={settings.chat_endpoint} onChange={(v) => update("chat_endpoint", v)} placeholder="https://api.openai.com/v1/chat/completions" />
              <Field label="Model" value={settings.chat_model} onChange={(v) => update("chat_model", v)} placeholder="gpt-4o" />
              <Field label="API Key" value={settings.chat_api_key} onChange={(v) => update("chat_api_key", v)} placeholder="sk-..." password />
              <Field label="Timeout (secs)" value={settings.chat_timeout_secs} onChange={(v) => update("chat_timeout_secs", v === "" ? null : parseInt(v))} placeholder="120" type="number" />
              <div className="flex items-center gap-2">
                <input type="checkbox" checked={settings.chat_thinking} onChange={(e) => update("chat_thinking", e.target.checked)} className="rounded" />
                <label className="text-xs text-[var(--fg-muted)]">启用思考模式 (chat_thinking)</label>
              </div>
            </div>
          </section>

          {/* Write LLM */}
          <section>
            <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">Write LLM</h3>
            <div className="space-y-3">
              <Field label="Endpoint" value={settings.write_endpoint} onChange={(v) => update("write_endpoint", v)} placeholder="https://api.openai.com/v1/chat/completions" />
              <Field label="Model" value={settings.write_model} onChange={(v) => update("write_model", v)} placeholder="gpt-4o" />
              <Field label="API Key" value={settings.write_api_key} onChange={(v) => update("write_api_key", v)} placeholder="sk-..." password />
              <Field label="Timeout (secs)" value={settings.write_timeout_secs} onChange={(v) => update("write_timeout_secs", v === "" ? null : parseInt(v))} placeholder="(default)" type="number" />
            </div>
          </section>

          {/* Director LLM */}
          <section>
            <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">Director LLM</h3>
            <div className="space-y-3">
              <Field label="Endpoint" value={settings.director_endpoint} onChange={(v) => update("director_endpoint", v)} placeholder="https://api.openai.com/v1/chat/completions" />
              <Field label="Model" value={settings.director_model} onChange={(v) => update("director_model", v)} placeholder="gpt-4o" />
              <Field label="API Key" value={settings.director_api_key} onChange={(v) => update("director_api_key", v)} placeholder="sk-..." password />
              <Field label="Timeout (secs)" value={settings.director_timeout_secs} onChange={(v) => update("director_timeout_secs", v === "" ? null : parseInt(v))} placeholder="(default)" type="number" />
              <Field label="Max Retries" value={settings.director_max_retries} onChange={(v) => update("director_max_retries", parseInt(v) || 0)} type="number" />
              <Field label="Retry Delay (ms)" value={settings.director_retry_delay_ms} onChange={(v) => update("director_retry_delay_ms", parseInt(v) || 0)} type="number" />
            </div>
          </section>

          {/* State LLM */}
          <section>
            <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">State LLM</h3>
            <div className="space-y-3">
              <Field label="Endpoint" value={settings.state_endpoint} onChange={(v) => update("state_endpoint", v)} placeholder="https://api.openai.com/v1/chat/completions" />
              <Field label="Model" value={settings.state_model} onChange={(v) => update("state_model", v)} placeholder="gpt-4o" />
              <Field label="API Key" value={settings.state_api_key} onChange={(v) => update("state_api_key", v)} placeholder="sk-..." password />
              <Field label="Timeout (secs)" value={settings.state_timeout_secs} onChange={(v) => update("state_timeout_secs", v === "" ? null : parseInt(v))} placeholder="(default)" type="number" />
              <Field label="Max Retries" value={settings.state_max_retries} onChange={(v) => update("state_max_retries", parseInt(v) || 0)} type="number" />
              <Field label="Retry Delay (ms)" value={settings.state_retry_delay_ms} onChange={(v) => update("state_retry_delay_ms", parseInt(v) || 0)} type="number" />
            </div>
          </section>

          {/* Tool Budget */}
          <section>
            <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">工具预算 (Tool Budget)</h3>
            <div className="space-y-3">
              <Field label="Max Tool Iterations" value={settings.max_tool_iterations} onChange={(v) => update("max_tool_iterations", parseInt(v) || 0)} type="number" />
              <Field label="Max Tool Calls / Iteration" value={settings.max_tool_calls_per_iteration} onChange={(v) => update("max_tool_calls_per_iteration", parseInt(v) || 0)} type="number" />
            </div>
          </section>

          {/* ⭐ debt-2 phase 10: long-term evolution */}
          <section>
            <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">长期演化 (Long-term)</h3>
            <div className="space-y-3">
              <Field
                label="偏离阈值 Divergence Threshold (轮)"
                value={settings.divergence_threshold}
                onChange={(v) => update("divergence_threshold", Math.max(1, parseInt(v) || 1))}
                placeholder="10"
                type="number"
              />
              <p className="text-xs text-[var(--fg-muted)] leading-relaxed">
                一个角色的某个字段连续偏离角色卡基线多少轮后，触发一次 State LLM 长期评估。
                最小为 1：轮换掉一只是时钟，不是阈值。修改后下次启动生效。
              </p>
            </div>
          </section>

          {/* Multi-char */}
          <section>
            <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">多角色 (Multi-Char)</h3>
            <div className="space-y-3">
              <Field label="Hard Cap" value={settings.hard_cap} onChange={(v) => update("hard_cap", parseInt(v) || 0)} type="number" />
              <Field label="Decay Factor" value={settings.decay_factor} onChange={(v) => update("decay_factor", parseFloat(v) || 0)} type="number" step="0.1" />
            </div>
          </section>
        </div>

        <div className="mt-8 flex gap-3">
          <button
            onClick={handleSave}
            className="px-4 py-2 bg-[var(--accent)] text-[var(--bg)] rounded font-medium hover:bg-[var(--accent-dim)] transition-colors"
          >
            保存
          </button>
          <button
            onClick={onClose}
            className="px-4 py-2 bg-[var(--bg-hover)] hover:bg-[var(--border)] rounded transition-colors"
          >
            取消
          </button>
        </div>
      </div>
    </div>
  );
}

function Field({ label, value, onChange, placeholder, type = "text", password = false, step }: {
  label: string;
  value: string | number | boolean | null;
  onChange: (v: string) => void;
  placeholder?: string;
  type?: string;
  password?: boolean;
  step?: string;
}) {
  const displayValue = value === null || value === undefined ? "" : String(value);
  return (
    <div>
      <label className="block text-xs text-[var(--fg-muted)] mb-1">{label}</label>
      <input
        type={password ? "password" : type}
        step={step}
        value={displayValue}
        onChange={(e) => onChange(e.target.value)}
        placeholder={placeholder}
        className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
      />
    </div>
  );
}

// --- Main App ---

export default function App() {
  const [messages, setMessages] = useState<Message[]>([]);
  const [characters, setCharacters] = useState<Character[]>([]);
  const [llms, setLlms] = useState<LLMStatus[]>([
    { name: "Chat LLM", status: "inactive", queueDepth: 0, errorCount: 0 },
    { name: "Director", status: "inactive", queueDepth: 0, errorCount: 0 },
    { name: "State", status: "inactive", queueDepth: 0, errorCount: 0 },
  ]);
  const [input, setInput] = useState("");
  const [showSettings, setShowSettings] = useState(false);
  const [showNewStory, setShowNewStory] = useState(false);
  const [hoveredChar, setHoveredChar] = useState<Character | null>(null);
  const [chatStarted, setChatStarted] = useState(false);
  const [sessionName, setSessionName] = useState<string | undefined>();
  const [cardsDir, setCardsDir] = useState<string>("");
  const [showCardModal, setShowCardModal] = useState<Character | null>(null);
  const [settings, setSettings] = useState<AppSettings>(defaultSettings);
  const [worldLocation, setWorldLocation] = useState<WorldLocation | null>(null);
  const consumedCount = useRef(0);

  // Load settings on mount
  useEffect(() => {
    invoke<AppSettings>("get_settings").then((s) => {
      setSettings(s);
    }).catch(() => {});
  }, []);

  // Poll LLM status and world state
  useEffect(() => {
    if (!chatStarted) return;
    const interval = setInterval(async () => {
      try {
        const statuses = await invoke<LLMStatus[]>("get_llm_status");
        if (statuses) setLlms(statuses);
      } catch {}
      try {
        const world = await invoke<WorldState>("get_world_state");
        if (world && world.characters.length > 0) {
          setCharacters(world.characters.map((c, i) => ({
            id: `char_${i}`,
            name: c.name,
            active: true,
            health: c.health,
            location: c.location,
          })));
          // Derive world location from first character
          const firstChar = world.characters[0];
          if (firstChar.location && firstChar.location.includes(":")) {
            const parts = firstChar.location.split(":");
            if (parts.length >= 4) {
              setWorldLocation({
                realm: parts[0],
                zone: parts[1],
                scene: parts[2],
                detail: parts[3],
              });
            }
          }
        }
      } catch {}
    }, 1000);
    return () => clearInterval(interval);
  }, [chatStarted]);

  // Poll CLI output and append new messages
  useEffect(() => {
    if (!chatStarted) return;
    const interval = setInterval(async () => {
      try {
        const output = await invoke<ChatOutput[]>("get_output");
        if (output && output.length > consumedCount.current) {
          const newItems = output.slice(consumedCount.current);
          consumedCount.current = output.length;
          setMessages((prev) => [
            ...prev,
            ...newItems.map((item, i) => ({
              id: `out_${Date.now()}_${i}`,
              role: (item.character_name ? "character" : "system") as "character" | "system",
              text: item.text,
              characterName: item.character_name ?? undefined,
              timestamp: Date.now(),
            })),
          ]);
        }
      } catch {}
    }, 1000);
    return () => clearInterval(interval);
  }, [chatStarted]);

  const handleSend = async () => {
    if (!input.trim()) return;
    const text = input.trim();
    setMessages((prev) => [...prev, {
      id: String(Date.now()),
      role: "user",
      text,
      timestamp: Date.now(),
    }]);
    setInput("");

    if (chatStarted) {
      try {
        await invoke("send_message", { message: text });
      } catch (e) {
        console.error("Send failed:", e);
      }
    }
  };

  const handleStartChat = async (config: {
    store: string;
    session: string;
    user: string;
    characters: string[];
    cards_dir: string;
    window: number;
  }) => {
    try {
      setSessionName(config.session);
      setCardsDir(config.cards_dir);
      await invoke("start_chat", { config });
      setChatStarted(true);
      setShowNewStory(false);
      setMessages([]);
      consumedCount.current = 0;
    } catch (e) {
      console.error("Start chat failed:", e);
    }
  };

  const handleStopChat = async () => {
    try {
      await invoke("stop_chat");
      setChatStarted(false);
      setMessages([]);
      consumedCount.current = 0;
    } catch (e) {
      console.error("Stop chat failed:", e);
    }
  };

  const handleSummon = async (char: Character) => {
    if (!worldLocation) return;
    try {
      await invoke("summon_character", {
        characterId: char.id,
        targetRealm: worldLocation.realm,
        targetZone: worldLocation.zone,
        targetScene: worldLocation.scene,
      });
    } catch (e) {
      console.error("Summon failed:", e);
    }
  };

  const handleShowDetails = (char: Character) => {
    setShowCardModal(char);
  };

  const handleSaveSettings = async (s: AppSettings) => {
    setSettings(s);
    try {
      await invoke("save_settings", { settings: s });
    } catch (e) {
      console.error("Save settings failed:", e);
    }
  };

  return (
    <div className="h-full flex flex-col">
      <TopBar
        sessionName={sessionName}
        onNewStory={() => setShowNewStory(true)}
        onOpenSettings={() => setShowSettings(true)}
        onStop={handleStopChat}
        chatStarted={chatStarted}
      />
      <div className="flex-1 flex overflow-hidden">
        <CharacterList
          characters={characters}
          onHover={setHoveredChar}
          cardsDir={cardsDir}
        />
        <ChatArea
          messages={messages}
          input={input}
          onInputChange={setInput}
          onSend={handleSend}
          characters={characters}
        />
        <RightSidebar characters={characters} llms={llms} worldLocation={worldLocation} settings={settings} />
      </div>

      {showNewStory && (
        <NewStoryDialog
          onClose={() => setShowNewStory(false)}
          onStart={handleStartChat}
        />
      )}

      {showSettings && (
        <SettingsPage
          onClose={() => setShowSettings(false)}
          onSave={handleSaveSettings}
        />
      )}

      {hoveredChar && (
        <div className="fixed bottom-4 left-1/2 -translate-x-1/2 bg-[var(--bg-card)] border border-[var(--border)] rounded-lg px-4 py-2 shadow-lg flex gap-3 z-40">
          <button
            className="text-xs text-[var(--accent)] hover:underline cursor-pointer"
            onClick={() => handleSummon(hoveredChar)}
          >
            召唤
          </button>
          <button
            className="text-xs text-[var(--fg-muted)] hover:underline cursor-pointer"
            onClick={() => handleShowDetails(hoveredChar)}
          >
            详细信息
          </button>
        </div>
      )}

      {showCardModal && (
        <CharacterCardModal
          character={showCardModal}
          cardsDir={cardsDir}
          onClose={() => setShowCardModal(null)}
        />
      )}
    </div>
  );
}
