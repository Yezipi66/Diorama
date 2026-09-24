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

interface PendingMapChange {
  id: number;
  layer: number;
  action: string;
  parent_id: string;
  name: string;
  reason: string;
  proposed_at: string;
}

interface Settings {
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
}

// --- Mock Data (fallback) ---

const currentLocation: WorldLocation = {
  realm: "世界",
  zone: "长安",
  scene: "酒馆",
  detail: "大厅",
};

const initialCharacters: Character[] = [
  { id: "char_00000113", name: "狐妖", active: true, health: "健康", location: "大厅" },
  { id: "char_00000125", name: "剑修", active: false, health: "受伤", location: "后院" },
  { id: "char_00000130", name: "云锦", active: false, health: "健康", location: "后院" },
];



const defaultLLMs: LLMStatus[] = [
  { name: "Chat LLM", status: "idle", queueDepth: 0, lastCall: "3s 前", errorCount: 0 },
  { name: "Director", status: "inactive", queueDepth: 0, errorCount: 0 },
  { name: "State", status: "idle", queueDepth: 0, lastCall: "1m 前", errorCount: 0 },
  { name: "Memory", status: "working", queueDepth: 2, lastCall: "刚刚", errorCount: 0 },
];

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

function TopBar({ sessionName, onNewStory, onOpenSettings }: {
  sessionName?: string;
  onNewStory: () => void;
  onOpenSettings: () => void;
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
  };
  cold_start: any;
  adaptive_interface: any;
  extensions: any;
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
          {characters.map((c) => (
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
          ))}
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

function MessageBubble({ message }: { message: Message }) {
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
        <div className="message-text">{message.text}</div>
      </div>
    </div>
  );
}

function ChatArea({ messages, input, onInputChange, onSend }: {
  messages: Message[];
  input: string;
  onInputChange: (v: string) => void;
  onSend: () => void;
}) {
  return (
    <div className="flex-1 flex flex-col overflow-hidden">
      <div className="flex-1 overflow-y-auto px-4 py-2">
        {messages.map((m) => (
          <MessageBubble key={m.id} message={m} />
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

function LLMStatusPanel({ llms }: { llms: LLMStatus[] }) {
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

  return (
    <div className="space-y-1">
      {llms.map((llm) => (
        <div
          key={llm.name}
          className="flex items-center gap-1.5 px-2 py-1 rounded bg-[var(--bg-card)] cursor-pointer hover:bg-[var(--bg-hover)] transition-colors"
          onClick={() => setExpanded(expanded === llm.name ? null : llm.name)}
        >
          <span className={`w-2 h-2 rounded-full ${statusColor(llm.status)}`} />
          <span className="text-xs">{llm.name}</span>
          <span className="text-xs text-[var(--fg-muted)] ml-auto">{statusLabel(llm.status)}</span>
        </div>
      ))}
      {expanded && (
        <div className="mt-2 p-2 bg-[var(--bg-card)] border border-[var(--border)] rounded text-xs space-y-1">
          <div>状态: {statusLabel(llms.find(l => l.name === expanded)?.status || "idle")}</div>
          <div>队列: {llms.find(l => l.name === expanded)?.queueDepth} 个任务</div>
          {llms.find(l => l.name === expanded)?.lastCall && (
            <div>最近: {llms.find(l => l.name === expanded)?.lastCall}</div>
          )}
          <div>错误: {llms.find(l => l.name === expanded)?.errorCount} 次</div>
        </div>
      )}
    </div>
  );
}

function WorldPanel({ location, characters }: { location: WorldLocation; characters: Character[] }) {
  const presentChars = characters.filter(c => c.active);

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

// --- Right Sidebar ---

function RightSidebar({ characters, llms }: { characters: Character[]; llms: LLMStatus[] }) {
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
          {currentLocation.realm}·{currentLocation.zone}·{currentLocation.scene}·{currentLocation.detail}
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
          <WorldPanel location={currentLocation} characters={characters} />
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
        <CollapsibleSection title="后台任务" className="mt-auto">
          <LLMStatusPanel llms={llms} />
        </CollapsibleSection>
      </aside>
    </div>
  );
}

// --- Character Card Modal ---

function CharacterCardModal({ character, cardsDir, onClose }: {
  character: Character;
  cardsDir: string;
  onClose: () => void;
}) {
  const [cardData, setCardData] = useState<CharacterCardData | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    invoke<CharacterCardData>("get_character_card", {
      cardsDir: cardsDir,
      characterId: character.id,
    })
      .then((card) => {
        setCardData(card);
        setLoading(false);
      })
      .catch((e: any) => {
        setError(e?.toString() || "无法加载角色卡");
        setLoading(false);
      });
  }, [character.id, cardsDir]);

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

        {cardData && (
          <div className="space-y-4">
            <div className="border-b border-[var(--border)] pb-3">
              <div className="text-xl font-bold text-[var(--fg)]">{cardData.core.name}</div>
              <div className="text-sm text-[var(--fg-muted)]">{cardData.character_id} — {cardData.core.species}</div>
            </div>

            <div>
              <div className="text-sm font-semibold text-[var(--fg-muted)] mb-1">核心身份</div>
              <div className="text-sm">{cardData.core.core_identity}</div>
            </div>

            {cardData.core.core_personality.length > 0 && (
              <div>
                <div className="text-sm font-semibold text-[var(--fg-muted)] mb-1">性格特征</div>
                <div className="flex flex-wrap gap-1">
                  {cardData.core.core_personality.map((p, i) => (
                    <span key={i} className="px-2 py-0.5 bg-[var(--bg-hover)] rounded text-xs">{p}</span>
                  ))}
                </div>
              </div>
            )}

            {cardData.core.core_principles.length > 0 && (
              <div>
                <div className="text-sm font-semibold text-[var(--fg-muted)] mb-1">核心原则</div>
                <ul className="text-sm list-disc pl-4 space-y-0.5">
                  {cardData.core.core_principles.map((p, i) => (
                    <li key={i}>{p}</li>
                  ))}
                </ul>
              </div>
            )}

            {cardData.core.role_anchors.length > 0 && (
              <div>
                <div className="text-sm font-semibold text-[var(--fg-muted)] mb-1">角色定位</div>
                <ul className="text-sm list-disc pl-4 space-y-0.5">
                  {cardData.core.role_anchors.map((r, i) => (
                    <li key={i}>{r}</li>
                  ))}
                </ul>
              </div>
            )}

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
  const [store, setStore] = useState("/tmp/diorama_story.db");
  const [session, setSession] = useState("");
  const [user, setUser] = useState("user_00000001");
  const [cardsDir, setCardsDir] = useState("/home/surfacepro7/diorama_tests/2026-09-13_multi_char_v3/cards");
  const [charInput, setCharInput] = useState("char_00000113");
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
              className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
            />
          </div>
          <div>
            <label className="block text-sm text-[var(--fg-muted)] mb-1">角色卡目录</label>
            <input
              value={cardsDir}
              onChange={(e) => setCardsDir(e.target.value)}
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
  onSave: (settings: Settings) => void;
}) {
  const [settings, setSettings] = useState<Settings>({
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
  });
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    invoke("get_settings").then((s) => {
      setSettings(s as Settings);
      setLoading(false);
    }).catch(() => setLoading(false));
  }, []);

  const update = (key: keyof Settings, value: string) => {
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
      <div className="max-w-2xl mx-auto py-8 px-4">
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
          <section>
            <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">Chat LLM</h3>
            <div className="space-y-3">
              <div>
                <label className="block text-xs text-[var(--fg-muted)] mb-1">Endpoint</label>
                <input
                  value={settings.chat_endpoint}
                  onChange={(e) => update("chat_endpoint", e.target.value)}
                  className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                  placeholder="https://…"
                />
              </div>
              <div>
                <label className="block text-xs text-[var(--fg-muted)] mb-1">Model</label>
                <input
                  value={settings.chat_model}
                  onChange={(e) => update("chat_model", e.target.value)}
                  className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                  placeholder="model-name"
                />
              </div>
              <div>
                <label className="block text-xs text-[var(--fg-muted)] mb-1">API Key</label>
                <input
                  type="password"
                  value={settings.chat_api_key}
                  onChange={(e) => update("chat_api_key", e.target.value)}
                  className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                  placeholder="sk-…"
                />
              </div>
            </div>
          </section>

          <section>
            <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">Write LLM</h3>
            <div className="space-y-3">
              <div>
                <label className="block text-xs text-[var(--fg-muted)] mb-1">Endpoint</label>
                <input
                  value={settings.write_endpoint}
                  onChange={(e) => update("write_endpoint", e.target.value)}
                  className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                  placeholder="https://…"
                />
              </div>
              <div>
                <label className="block text-xs text-[var(--fg-muted)] mb-1">Model</label>
                <input
                  value={settings.write_model}
                  onChange={(e) => update("write_model", e.target.value)}
                  className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                  placeholder="model-name"
                />
              </div>
              <div>
                <label className="block text-xs text-[var(--fg-muted)] mb-1">API Key</label>
                <input
                  type="password"
                  value={settings.write_api_key}
                  onChange={(e) => update("write_api_key", e.target.value)}
                  className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                  placeholder="sk-…"
                />
              </div>
            </div>
          </section>

          <section>
            <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">Director LLM</h3>
            <div className="space-y-3">
              <div>
                <label className="block text-xs text-[var(--fg-muted)] mb-1">Endpoint</label>
                <input
                  value={settings.director_endpoint}
                  onChange={(e) => update("director_endpoint", e.target.value)}
                  className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                  placeholder="https://…"
                />
              </div>
              <div>
                <label className="block text-xs text-[var(--fg-muted)] mb-1">Model</label>
                <input
                  value={settings.director_model}
                  onChange={(e) => update("director_model", e.target.value)}
                  className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                  placeholder="model-name"
                />
              </div>
              <div>
                <label className="block text-xs text-[var(--fg-muted)] mb-1">API Key</label>
                <input
                  type="password"
                  value={settings.director_api_key}
                  onChange={(e) => update("director_api_key", e.target.value)}
                  className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                  placeholder="sk-…"
                />
              </div>
            </div>
          </section>

          <section>
            <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">State LLM</h3>
            <div className="space-y-3">
              <div>
                <label className="block text-xs text-[var(--fg-muted)] mb-1">Endpoint</label>
                <input
                  value={settings.state_endpoint}
                  onChange={(e) => update("state_endpoint", e.target.value)}
                  className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                  placeholder="https://…"
                />
              </div>
              <div>
                <label className="block text-xs text-[var(--fg-muted)] mb-1">Model</label>
                <input
                  value={settings.state_model}
                  onChange={(e) => update("state_model", e.target.value)}
                  className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                  placeholder="model-name"
                />
              </div>
              <div>
                <label className="block text-xs text-[var(--fg-muted)] mb-1">API Key</label>
                <input
                  type="password"
                  value={settings.state_api_key}
                  onChange={(e) => update("state_api_key", e.target.value)}
                  className="w-full bg-[var(--bg-card)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                  placeholder="sk-…"
                />
              </div>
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

// --- Main App ---

export default function App() {
  const [messages, setMessages] = useState<Message[]>([]);
  const [characters, setCharacters] = useState<Character[]>(initialCharacters);
  const [llms, setLlms] = useState<LLMStatus[]>(defaultLLMs);
  const [input, setInput] = useState("");
  const [showSettings, setShowSettings] = useState(false);
  const [showNewStory, setShowNewStory] = useState(false);
  const [hoveredChar, setHoveredChar] = useState<Character | null>(null);
  const [chatStarted, setChatStarted] = useState(false);
  const [sessionName, setSessionName] = useState<string | undefined>();
  const [cardsDir, setCardsDir] = useState<string>("/home/surfacepro7/diorama_tests/2026-09-13_multi_char_v3/cards");
  const [showCardModal, setShowCardModal] = useState<Character | null>(null);
  const consumedCount = useRef(0);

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
    } catch (e) {
      console.error("Start chat failed:", e);
    }
  };

  const handleSummon = async (char: Character) => {
    try {
      await invoke("summon_character", {
        characterId: char.id,
        targetRealm: currentLocation.realm,
        targetZone: currentLocation.zone,
        targetScene: currentLocation.scene,
      });
    } catch (e) {
      console.error("Summon failed:", e);
    }
  };

  const handleShowDetails = (char: Character) => {
    setShowCardModal(char);
  };

  return (
    <div className="h-full flex flex-col">
      <TopBar
        sessionName={sessionName}
        onNewStory={() => setShowNewStory(true)}
        onOpenSettings={() => setShowSettings(true)}
      />
      <div className="flex-1 flex overflow-hidden">
        <CharacterList
          characters={characters}
          onHover={setHoveredChar}
          cardsDir={cardsDir}
        />
        <ChatArea messages={messages} input={input} onInputChange={setInput} onSend={handleSend} />
        <RightSidebar characters={characters} llms={llms} />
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
          onSave={async (s: Settings) => {
            try {
              await invoke("save_settings", {
                chatApiKey: s.chat_api_key,
                writeApiKey: s.write_api_key,
                directorApiKey: s.director_api_key,
                stateApiKey: s.state_api_key,
                chatEndpoint: s.chat_endpoint,
                chatModel: s.chat_model,
                writeEndpoint: s.write_endpoint,
                writeModel: s.write_model,
                directorEndpoint: s.director_endpoint,
                directorModel: s.director_model,
                stateEndpoint: s.state_endpoint,
                stateModel: s.state_model,
              });
            } catch (e) {
              console.error("Save settings failed:", e);
            }
          }}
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
