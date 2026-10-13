import { useState, useCallback, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import "./index.css";
import { CharacterCardPage } from "./character/CharacterCardPage";
import { CharacterCardListPage } from "./character/CharacterCardListPage";
import { WorldPage } from "./character/WorldPage";
import { useTauriEvent } from "./hooks/useTauriEvent";
import type { ChatOutputEvent, LLMStatusEvent, WorldStateEvent } from "./types/TauriEvents";
import type { SessionSummary } from "./components/SessionSwitcher";
import { RightSidebar } from "./components/RightSidebar";
import { useCharacterRoute } from './hooks/useCharacterRoute';
import { rosterId, rosterName } from './utils/roster';
import { TopBar } from './components/TopBar';
import { CharacterList } from './components/CharacterList';
import { ChatArea } from './components/ChatArea';
import { NewStoryDialog } from './components/NewStoryDialog';
import { SettingsPage } from './components/SettingsPage';

import type { Message } from './types/Message';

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
  reply_order: string; // "natural" | "list" | "auto"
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
  reply_order: "natural",
};

// --- Resizable Sidebar Hooks ---


export default function App() {
  const [messages, setMessages] = useState<Message[]>([]);
  const [characters, setCharacters] = useState<Character[]>([]);
  const [llms, setLlms] = useState<LLMStatus[]>([
    { name: "对话 LLM", status: "inactive", queueDepth: 0, errorCount: 0 },
    { name: "记忆提取 LLM", status: "inactive", queueDepth: 0, errorCount: 0 },
    { name: "导演 LLM", status: "inactive", queueDepth: 0, errorCount: 0 },
    { name: "状态 LLM", status: "inactive", queueDepth: 0, errorCount: 0 },
  ]);
  const [input, setInput] = useState("");
  const [showSettings, setShowSettings] = useState(false);
  // ⭐ The world is shared by every character, so it is a top-level page rather
  // than a panel on a character card — the card shows what one character makes of
  // it, which is a different thing and lives there.
  const [showWorld, setShowWorld] = useState(false);
  const [showNewStory, setShowNewStory] = useState(false);
  const [showCharacterManager, setShowCharacterManager] = useState(false);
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
        role: (output.character_name ? "character" : "user") as "character" | "user",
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

  const [lastChatConfig, setLastChatConfig] = useState<{
    store: string;
    session: string;
    user: string;
    characters: string[];
    cards_dir: string;
    window: number;
  } | null>(null);

  const handleRegenerate = async (turnId: string) => {
    try {
      await invoke("regenerate_turn", { turnId });
    } catch (e) {
      console.error("Regenerate failed:", e);
    }
  };

  const handleEdit = async (turnId: string, newText: string) => {
    try {
      await invoke("edit_turn", { turnId, newText });
    } catch (e) {
      console.error("Edit failed:", e);
    }
  };

  const handleDelete = async (turnId: string) => {
    try {
      await invoke("delete_turn", { turnId });
    } catch (e) {
      console.error("Delete failed:", e);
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
      setLastChatConfig(config);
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

    // If chat is running, restart runtime with the new session
    if (chatStarted && lastChatConfig) {
      try {
        await invoke("stop_chat");
        setChatStarted(false);
      } catch (e) {
        console.error("Stop chat during session switch failed:", e);
      }
      try {
        const newConfig = { ...lastChatConfig, session: sessionId };
        setCardsDir(newConfig.cards_dir);
        await invoke("start_chat", { config: newConfig });
        setChatStarted(true);
      } catch (e) {
        console.error("Start chat during session switch failed:", e);
      }
    }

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
          onOpenCharacterManager={() => setShowCharacterManager(true)}
        />
        <ChatArea
          messages={messages}
          input={input}
          onInputChange={setInput}
          onSend={handleSend}
          characters={characters}
          notice={emptySessionNotice}
          loading={historyLoading}
          replyOrder={settings.reply_order}
          onRegenerate={handleRegenerate}
          onEdit={handleEdit}
          onDelete={handleDelete}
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

      {showCharacterManager && (
        <div className="fixed inset-0 z-40 bg-[var(--bg)]">
          <CharacterCardListPage
            cardsDir={cardsDir}
            onClose={() => setShowCharacterManager(false)}
          />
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
