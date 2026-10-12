import { useState, useRef, useCallback, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import "./index.css";
import { CharacterCardPage } from "./character/CharacterCardPage";
import { WorldPage } from "./character/WorldPage";
import { useRetrievalAttribution } from "./hooks/useRetrievalAttribution";
import { useTauriEvent } from "./hooks/useTauriEvent";
import type { ToolCallEvent, ChatOutputEvent, LLMStatusEvent, WorldStateEvent } from "./types/TauriEvents";
import { ToolCallPanel } from "./components/ToolCallPanel";
import { SessionSwitcher, type SessionSummary } from "./components/SessionSwitcher";
import { RightSidebar } from "./components/RightSidebar";

// --- Types ---

interface Message {
  id: string;
  turn_id?: string;
  role: "user" | "character" | "system";
  text: string;
  characterName?: string;
  timestamp: number;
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

// ⭐ debt-2 phase 10: the audit surface's types live in ./character/types and
// are imported above. They mirror the Tauri commands field for field; none of
// them is computed in the frontend, because a number the UI derives is a second
// opinion about the runtime's own state.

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
  role_anchor_unlock_turn: number;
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
  role_anchor_unlock_turn: 50,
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

function TopBar({ sessionName, onNewStory, onOpenSettings, onOpenWorld, onStop, chatStarted, onSwitchSession, sessions, sessionsLoading }: {
  sessionName?: string;
  onNewStory: () => void;
  onOpenSettings: () => void;
  onOpenWorld: () => void;
  onStop: () => void;
  chatStarted: boolean;
  onSwitchSession: (sessionId: string) => void;
  sessions: SessionSummary[];
  sessionsLoading: boolean;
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
      <div className="flex gap-2 items-center">
        <SessionSwitcher currentSessionId={sessionName} onSwitchSession={onSwitchSession} sessions={sessions} loading={sessionsLoading} />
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
          onClick={onOpenWorld}
          className="px-3 py-1 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-sm transition-colors"
        >
          世界设定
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
  const { attributions, loading, error } = useRetrievalAttribution(message.turn_id);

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
        {message.turn_id && (
          <CollapsibleSection title="检索来源" defaultOpen={false}>
            {loading && <div className="text-xs text-[var(--fg-muted)]">加载中...</div>}
            {error && <div className="text-xs text-yellow-500">BackendUnavailable</div>}
            {!loading && !error && attributions.map((attr, i) => (
              <div key={i} className="text-xs text-[var(--fg-muted)] border-t border-[var(--border)] mt-1 pt-1">
                <p className="break-words">{attr.content_preview}</p>
                <p>lexical: {attr.inter}/{attr.q_total}</p>
                {attr.similarity !== null && <p>semantic: {attr.similarity}</p>}
                <p>authority_gate: {attr.was_filtered ? 'filtered' : 'pass'}</p>
                {attr.filter_reason && <p>reason: {attr.filter_reason}</p>}
              </div>
            ))}
          </CollapsibleSection>
        )}
      </div>
    </div>
  );
}

function ChatArea({ messages, input, onInputChange, onSend, characters, notice, loading }: {
  messages: Message[];
  input: string;
  onInputChange: (v: string) => void;
  onSend: () => void;
  characters: Character[];
  notice?: string | null;
  loading?: boolean;
}) {
  const [mentionQuery, setMentionQuery] = useState("");
  const [mentionStartIndex, setMentionStartIndex] = useState(-1);
  const [selectedMentionIndex, setSelectedMentionIndex] = useState(0);
  const [showMentionSuggestions, setShowMentionSuggestions] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  const [hasToolCalls, setHasToolCalls] = useState(false);

  useTauriEvent<ToolCallEvent>('tool-call', () => {
    setHasToolCalls(true);
  });

  // 处理输入变化，检测 @mention
  const handleInputChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    const value = e.target.value;
    onInputChange(value);

    // 检测 @mention
    const cursorPos = e.target.selectionStart || value.length;
    const textBeforeCursor = value.substring(0, cursorPos);
    const mentionMatch = textBeforeCursor.match(/@([^\s]*)$/);

    if (mentionMatch) {
      setMentionQuery(mentionMatch[1]);
      setMentionStartIndex(cursorPos - mentionMatch[0].length);
      setShowMentionSuggestions(true);
      setSelectedMentionIndex(0);
    } else {
      setShowMentionSuggestions(false);
      setMentionQuery("");
      setMentionStartIndex(-1);
    }
  };

  // 过滤匹配的角色
  const filteredCharacters = mentionQuery
    ? characters.filter(c => c.name.toLowerCase().includes(mentionQuery.toLowerCase()))
    : characters;

  // 处理键盘事件
  const handleKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (showMentionSuggestions && filteredCharacters.length > 0) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setSelectedMentionIndex(prev => (prev + 1) % filteredCharacters.length);
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        setSelectedMentionIndex(prev => (prev - 1 + filteredCharacters.length) % filteredCharacters.length);
        return;
      }
      if (e.key === "Tab" || (e.key === "Enter" && showMentionSuggestions)) {
        e.preventDefault();
        selectMention(filteredCharacters[selectedMentionIndex]);
        return;
      }
      if (e.key === "Escape") {
        setShowMentionSuggestions(false);
        return;
      }
    }

    if (e.key === "Enter") {
      onSend();
    }
  };

  // 选择 mention
  const selectMention = (character: Character) => {
    if (mentionStartIndex < 0) return;

    const beforeMention = input.substring(0, mentionStartIndex);
    const afterMention = input.substring(mentionStartIndex + 1 + mentionQuery.length);
    const newValue = `${beforeMention}@${character.name} ${afterMention}`;

    onInputChange(newValue);
    setShowMentionSuggestions(false);
    setMentionQuery("");
    setMentionStartIndex(-1);

    // 将光标移到 @角色名 之后
    setTimeout(() => {
      if (inputRef.current) {
        const newCursorPos = beforeMention.length + character.name.length + 2;
        inputRef.current.setSelectionRange(newCursorPos, newCursorPos);
        inputRef.current.focus();
      }
    }, 0);
  };

  // 高亮匹配的字符
  const highlightMatch = (name: string, query: string) => {
    if (!query) return name;
    const index = name.toLowerCase().indexOf(query.toLowerCase());
    if (index === -1) return name;
    return (
      <>
        {name.substring(0, index)}
        <span className="text-[var(--accent)] font-semibold">
          {name.substring(index, index + query.length)}
        </span>
        {name.substring(index + query.length)}
      </>
    );
  };

  return (
    <div className="flex-1 flex flex-col overflow-hidden">
      <div className="flex-1 overflow-y-auto px-4 py-2">
        {loading && (
          <div className="py-2 text-center">
            <span className="text-xs text-[var(--fg-muted)] italic">加载历史消息…</span>
          </div>
        )}
        {!loading && messages.length === 0 && notice && (
          <div className="py-2 text-center">
            <span className="text-xs text-[var(--fg-muted)] italic">{notice}</span>
          </div>
        )}
        {messages.map((m) => (
          <MessageBubble key={m.id} message={m} characters={characters} />
        ))}
      </div>
      {hasToolCalls && <ToolCallPanel />}
      <div className="border-t border-[var(--border)] p-3 relative">
        {/* @mention 建议列表 */}
        {showMentionSuggestions && filteredCharacters.length > 0 && (
          <div className="absolute bottom-full left-0 right-0 mb-1 bg-[var(--bg-card)] border border-[var(--border)] rounded-lg shadow-lg overflow-hidden z-50">
            {filteredCharacters.map((c, i) => (
              <div
                key={c.id}
                className={`px-3 py-2 cursor-pointer ${
                  i === selectedMentionIndex ? "bg-[var(--bg-hover)]" : "hover:bg-[var(--bg-hover)]"
                }`}
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => selectMention(c)}
                onMouseEnter={() => setSelectedMentionIndex(i)}
              >
                <span className="text-sm">
                  {highlightMatch(c.name, mentionQuery)}: <span className="text-[var(--fg-muted)]">{c.id}</span>
                </span>
              </div>
            ))}
          </div>
        )}
        <div className="flex gap-2">
          <input
            ref={inputRef}
            value={input}
            onChange={handleInputChange}
            onKeyDown={handleKeyDown}
            onBlur={() => setShowMentionSuggestions(false)}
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
              <Field
                label="角色定位解锁轮 Role Anchor Unlock (轮)"
                value={settings.role_anchor_unlock_turn}
                onChange={(v) => update("role_anchor_unlock_turn", Math.max(0, parseInt(v) || 0))}
                placeholder="50"
                type="number"
              />
              <p className="text-xs text-[var(--fg-muted)] leading-relaxed">
                第几轮之后，角色才可以自己写下它在这个故事里扮演的角色
                （妖修 / 寻人者 / 债主）。此前这个工具根本不提供给模型。
                填 0 表示从第一轮就开放。修改后下次启动生效。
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

// ⭐ A roster entry's id has to be the runtime's own `char_…` id, not a
// position in an array.
//
// The world dump writes `陆迟 (char_00000113) | 位置: …`, and the Tauri parser
// keeps that whole left segment as the name and throws the id away. Synthesising
// `char_${i}` from the array index — which is what this used to do — is a lie
// that happens to look right: a card file is named by the real id, so a link
// built from a synthesised one resolves to nothing. The id is recoverable from
// the text that was kept, so it is recovered here rather than in Rust.
const ROSTER_ID = /\((char_[0-9a-zA-Z]+)\)/;

function rosterId(name: string, index: number): string {
  const m = ROSTER_ID.exec(name);
  return m ? m[1] : `char_${index}`;
}

/** The display name with the trailing `(char_…)` id removed when present. */
function rosterName(raw: string): string {
  return raw.replace(/\s*\((char_[0-9a-zA-Z]+)\)\s*$/, "").trim() || raw;
}

/**
 * ⭐ The `#/character/<id>` route, read from the hash and kept in step with it.
 *
 * A hash route rather than a real path because the app is loaded from
 * `tauri://localhost` with no server to rewrite paths — a `history.pushState`
 * route would resolve to a file that does not exist on reload. The hash is the
 * only part of the URL that survives both the load and a reload.
 *
 * Reading `hashchange` rather than only the initial hash is what makes the
 * in-prose links (`#/character/…`) work: they change the hash without a
 * re-render, so a page that never listened would sit there showing the chat.
 */
function useCharacterRoute(): string | null {
  const read = useCallback(() => {
    const m = /^#\/character\/(.+)$/.exec(window.location.hash);
    return m ? decodeURIComponent(m[1]) : null;
  }, []);

  const [id, setId] = useState<string | null>(read);

  useEffect(() => {
    const onChange = () => setId(read());
    window.addEventListener("hashchange", onChange);
    return () => window.removeEventListener("hashchange", onChange);
  }, [read]);

  return id;
}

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
  // ⭐ The world is shared by every character, so it is a top-level page rather
  // than a panel on a character card — the card shows what one character makes of
  // it, which is a different thing and lives there.
  const [showWorld, setShowWorld] = useState(false);
  const [showNewStory, setShowNewStory] = useState(false);
  const [hoveredChar, setHoveredChar] = useState<Character | null>(null);
  const [chatStarted, setChatStarted] = useState(false);
  const [sessionName, setSessionName] = useState<string | undefined>();
  const [cardsDir, setCardsDir] = useState<string>("");
  const routeCharacterId = useCharacterRoute();
  const [settings, setSettings] = useState<AppSettings>(defaultSettings);
  const [worldLocation, setWorldLocation] = useState<WorldLocation | null>(null);
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [sessionsLoading, setSessionsLoading] = useState(true);
  const [emptySessionNotice, setEmptySessionNotice] = useState<string | null>(null);

  // Load session list on mount
  useEffect(() => {
    invoke<SessionSummary[]>("list_sessions")
      .then((result) => {
        setSessions(result);
        setSessionsLoading(false);
      })
      .catch(() => setSessionsLoading(false));
  }, []);

  const fetchCharacters = useCallback(async () => {
    try {
      const world = await invoke<WorldState>("get_world_state");
      if (world && world.characters.length > 0) {
        setCharacters(world.characters.map((c, i) => ({
          id: rosterId(c.name, i),
          name: rosterName(c.name),
          active: true,
          health: c.health,
          location: c.location,
        })));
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
  }, []);

  // Load settings on mount
  useEffect(() => {
    invoke<AppSettings>("get_settings").then((s) => {
      setSettings(s);
    }).catch(() => {});
  }, []);

  // Live update via Tauri events (replaces polling)
  useTauriEvent<LLMStatusEvent>("llm-status", (status) => {
    setLlms((prev) => {
      const idx = prev.findIndex((l) => l.name === status.name);
      if (idx >= 0) {
        const updated = [...prev];
        updated[idx] = {
          ...updated[idx],
          status: status.status as LLMStatus["status"],
          queueDepth: status.queue_depth,
          lastCall: status.last_call ?? undefined,
          errorCount: status.error_count,
        };
        return updated;
      }
      return [
        ...prev,
        {
          name: status.name,
          status: status.status as LLMStatus["status"],
          queueDepth: status.queue_depth,
          lastCall: status.last_call ?? undefined,
          errorCount: status.error_count,
        },
      ];
    });
  });

  useTauriEvent<WorldStateEvent>("world-state", (world) => {
    setCharacters(
      world.characters.map((c, i) => ({
        id: rosterId(c.name, i),
        name: rosterName(c.name),
        active: true,
        health: c.health,
        location: c.location,
      })),
    );
    const firstChar = world.characters[0];
    if (firstChar && firstChar.location && firstChar.location.includes(":")) {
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
  });

  useTauriEvent<ChatOutputEvent>("chat-output", (output) => {
    setMessages((prev) => [
      ...prev,
      {
        id: `out_${Date.now()}_${prev.length}`,
        turn_id: output.turn_id ?? undefined,
        role: (output.character_name ? "character" : "system") as "character" | "system",
        text: output.text,
        characterName: output.character_name ?? undefined,
        timestamp: Date.now(),
      },
    ]);
  });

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
    } catch (e) {
      console.error("Start chat failed:", e);
    }
  };

  const handleStopChat = async () => {
    try {
      await invoke("stop_chat");
      setChatStarted(false);
      setMessages([]);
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
    // A link, not a state flag: the in-prose links already point here, and two
    // ways into one page would drift the moment either one gained a behaviour
    // the other lacked.
    window.location.hash = `#/character/${encodeURIComponent(char.id)}`;
  };

  const handleSaveSettings = async (s: AppSettings) => {
    setSettings(s);
    try {
      await invoke("save_settings", { settings: s });
    } catch (e) {
      console.error("Save settings failed:", e);
    }
  };

  const [historyLoading, setHistoryLoading] = useState(false);

  const handleSwitchSession = async (sessionId: string) => {
    setSessionName(sessionId);
    setMessages([]);
    setHistoryLoading(true);
    try {
      const history = await invoke<{ text: string; character_name: string | null; turn_id: string | null }[]>(
        "get_session_history",
        { sessionId, limit: 50 }
      );
      const msgs: Message[] = history.map((h, i) => ({
        id: `hist_${i}_${h.turn_id ?? ""}`,
        turn_id: h.turn_id ?? undefined,
        role: (h.character_name ? "character" : "user") as "character" | "user",
        text: h.text,
        characterName: h.character_name ?? undefined,
        timestamp: Date.now(),
      }));
      setMessages(msgs);
      const target = sessions.find((s) => s.session_id === sessionId);
      if (target && target.turn_count === 0) {
        setEmptySessionNotice("空会话，发送消息后激活");
      } else {
        setEmptySessionNotice(null);
      }
    } catch (e) {
      console.error("Failed to load session history:", e);
      const target = sessions.find((s) => s.session_id === sessionId);
      if (target && target.turn_count === 0) {
        setEmptySessionNotice("空会话，发送消息后激活");
      } else {
        setEmptySessionNotice(null);
      }
    } finally {
      setHistoryLoading(false);
    }
  };

  return (
    <div className="h-full flex flex-col">
      <TopBar
        sessionName={sessionName}
        onNewStory={() => setShowNewStory(true)}
        onOpenSettings={() => setShowSettings(true)}
        onOpenWorld={() => setShowWorld(true)}
        onStop={handleStopChat}
        chatStarted={chatStarted}
        onSwitchSession={handleSwitchSession}
        sessions={sessions}
        sessionsLoading={sessionsLoading}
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
          notice={emptySessionNotice}
          loading={historyLoading}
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

      {showWorld && (
        <div
          className="fixed inset-0 z-40 bg-[var(--bg)] overflow-y-auto"
          onClick={(e) => {
            if (e.target === e.currentTarget) setShowWorld(false);
          }}
        >
          <div className="max-w-2xl mx-auto p-6 space-y-4">
            <div className="flex items-center justify-between">
              <span />
              <button
                onClick={() => setShowWorld(false)}
                className="px-3 py-1 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-sm"
              >
                关闭
              </button>
            </div>
            <WorldPage />
          </div>
        </div>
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

      {routeCharacterId && (
        <div className="fixed inset-0 z-40 bg-[var(--bg)]">
          <CharacterCardPage
            characterId={routeCharacterId}
            cardsDir={cardsDir}
            runtime={
              characters.find((c) => c.id === routeCharacterId) ?? null
            }
            onClose={() => {
              window.location.hash = "";
            }}
            onImportSuccess={() => {
              fetchCharacters();
            }}
          />
        </div>
      )}
    </div>
  );
}
