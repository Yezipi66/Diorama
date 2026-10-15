import { useEffect, useState, useCallback, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useRetrievalAttribution } from "../hooks/useRetrievalAttribution";
import { CollapsibleSection } from "./CollapsibleSection";
import { withCharacterLinks } from "../utils/characterLinks";
import type { Message } from "../types/Message";

// ── Avatar cache (shared across all MessageBubble instances) ──
const avatarCache: Record<string, string> = {};

interface Character {
  id: string;
  name: string;
  active: boolean;
  health?: string;
  location?: string;
}

export interface MessageBubbleProps {
  message: Message;
  characters: Character[];
  selectedCharacterId?: string | null;
  onPerspectiveToggle?: (characterId: string) => void;
  onRegenerate?: (turnId: string) => void;
  onEdit?: (turnId: string, newText: string) => void;
  onDelete?: (turnId: string) => void;
}

// ── Typewriter hook ──
function useTypewriter(text: string, enabled: boolean, speed: number = 25) {
  const [displayed, setDisplayed] = useState(enabled ? "" : text);
  const [done, setDone] = useState(!enabled);
  const idxRef = useRef(0);

  useEffect(() => {
    if (!enabled) {
      setDisplayed(text);
      setDone(true);
      return;
    }
    setDisplayed("");
    setDone(false);
    idxRef.current = 0;

    const timer = setInterval(() => {
      idxRef.current += 1;
      if (idxRef.current >= text.length) {
        setDisplayed(text);
        setDone(true);
        clearInterval(timer);
      } else {
        setDisplayed(text.slice(0, idxRef.current));
      }
    }, speed);

    return () => clearInterval(timer);
  }, [text, enabled, speed]);

  const skip = useCallback(() => {
    setDisplayed(text);
    setDone(true);
  }, [text]);

  return { displayed, done, skip };
}

// ── Nameplate colour palette (8-colour cycle) ──
const NAMEPLATE_COLORS = [
  "#e06c75", // red
  "#98c379", // green
  "#e5c07b", // yellow
  "#61afef", // blue
  "#c678dd", // purple
  "#56b6c2", // cyan
  "#be8c6a", // brown
  "#7f9f7f", // sage
];

function colorForName(name: string): string {
  let hash = 0;
  for (let i = 0; i < name.length; i++) {
    hash = ((hash << 5) - hash + name.charCodeAt(i)) | 0;
  }
  return NAMEPLATE_COLORS[Math.abs(hash) % NAMEPLATE_COLORS.length];
}

// ── Component ──
export function MessageBubble({ message, characters, selectedCharacterId, onPerspectiveToggle, onRegenerate, onEdit, onDelete }: MessageBubbleProps) {
  const { attributions, loading, error } = useRetrievalAttribution(message.turn_id);
  const [showActions, setShowActions] = useState(false);
  const [editing, setEditing] = useState(false);
  const [editText, setEditText] = useState("");
  const [avatarUrl, setAvatarUrl] = useState<string | null>(null);

  const isUser = message.role === "user";
  const hasActions = message.turn_id && (onRegenerate || onEdit || onDelete);

  // ── Load avatar for character messages ──
  useEffect(() => {
    if (isUser || !message.characterName) {
      setAvatarUrl(null);
      return;
    }
    const matched = characters.find(c => c.name === message.characterName);
    if (!matched) {
      setAvatarUrl(null);
      return;
    }
    // Check cache first
    if (avatarCache[matched.id]) {
      setAvatarUrl(avatarCache[matched.id]);
      return;
    }
    invoke<string>("get_character_avatar", { characterId: matched.id })
      .then(url => {
        if (url) {
          avatarCache[matched.id] = url;
          setAvatarUrl(url);
        }
      })
      .catch(() => {});
  }, [isUser, message.characterName, characters]);

  // ── Typewriter (only for character messages) ──
  const typewriterEnabled = !isUser && !editing;
  const { displayed, done: typewriterDone, skip: skipTypewriter } = useTypewriter(
    message.text,
    typewriterEnabled
  );

  // ── Click / key handler to skip typewriter ──
  const handleClick = () => {
    if (!typewriterDone) {
      skipTypewriter();
    }
  };

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (!typewriterDone) {
      e.preventDefault();
      skipTypewriter();
    }
  };

  // ── Action handlers ──
  const handleRegenerate = () => {
    if (message.turn_id && onRegenerate) {
      onRegenerate(message.turn_id);
    }
  };

  const handleEditStart = () => {
    setEditText(message.text);
    setEditing(true);
  };

  const handleEditSubmit = () => {
    if (message.turn_id && onEdit && editText.trim()) {
      onEdit(message.turn_id, editText.trim());
    }
    setEditing(false);
    setEditText("");
  };

  const handleEditCancel = () => {
    setEditing(false);
    setEditText("");
  };

  const handleDelete = () => {
    if (message.turn_id && onDelete) {
      if (window.confirm("确定要删除这条消息吗？")) {
        onDelete(message.turn_id);
      }
    }
  };

  // ── System message ──
  if (message.role === "system") {
    return (
      <div className="py-1 text-center">
        <span className="text-xs text-[var(--fg-muted)] italic">{message.text}</span>
      </div>
    );
  }

  const nameColor = message.characterName ? colorForName(message.characterName) : undefined;

  return (
    <div
      className={`flex flex-col items-center py-1.5 group relative ${isUser ? "gap-1" : ""}`}
      onMouseEnter={() => setShowActions(true)}
      onMouseLeave={() => setShowActions(false)}
    >
      {/* ── Card row ── */}
      <div className={`flex w-full max-w-[70%] ${isUser ? "justify-end" : "justify-start"} gap-2.5`}>
        {/* Avatar (character messages only) */}
        {!isUser && (
          <div className="flex flex-col items-center gap-1 shrink-0 self-start">
            <div
              className="w-10 h-10 rounded-full overflow-hidden border-2"
              style={{ borderColor: nameColor ?? "var(--edge-border)" }}
            >
              {avatarUrl ? (
                <img
                  src={avatarUrl}
                  alt={message.characterName}
                  className="w-full h-full rounded-full object-cover"
                />
              ) : (
                <div className="w-full h-full rounded-full bg-[var(--bg-raised)] flex items-center justify-center text-[var(--fg-muted)]">
                  <span className="text-sm">{message.characterName?.[0] ?? "?"}</span>
                </div>
              )}
            </div>
          </div>
        )}

        {/* Content column */}
        <div className="flex flex-col gap-1 min-w-0 flex-1">
          {/* Nameplate */}
          {!isUser && message.characterName && (
            <div className="flex items-center gap-2">
              <span
                className="text-xs font-medium select-none"
                style={{ color: nameColor }}
              >
                {message.characterName}
              </span>
              {(() => {
                const char = characters.find(c => c.name === message.characterName);
                if (!char || !onPerspectiveToggle) return null;
                const isSelected = selectedCharacterId === char.id;
                return (
                  <button
                    onClick={(e) => { e.stopPropagation(); onPerspectiveToggle(char.id); }}
                    className="text-[9px] text-[var(--fg-faint)] hover:text-[var(--fg-muted)] border border-[var(--edge-border)] hover:border-[var(--edge-strong)] rounded px-1.5 py-0.5 transition-colors"
                    title="以此视角查看"
                  >
                    {isSelected ? "退出视角" : "以此视角查看"}
                  </button>
                );
              })()}
            </div>
          )}

          {/* Bubble */}
          <div
            onClick={handleClick}
            onKeyDown={handleKeyDown}
            tabIndex={!typewriterDone ? 0 : undefined}
            className={`rounded-lg px-3 py-2 ${
              isUser
                ? "bg-[var(--bg-overlay)]"
                : "bg-[var(--bg-raised)] border border-[var(--edge-border)]"
            } ${!typewriterDone ? "cursor-pointer" : ""}`}
          >
            {/* Edit mode */}
            {editing ? (
              <div className="space-y-2">
                <textarea
                  value={editText}
                  onChange={(e) => setEditText(e.target.value)}
                  className="w-full bg-[var(--bg-canvas)] border border-[var(--edge-border)] rounded px-2 py-1 text-sm focus:outline-none focus:border-[var(--accent)] min-h-[60px] resize-y"
                  autoFocus
                />
                <div className="flex gap-2 justify-end">
                  <button
                    onClick={handleEditCancel}
                    className="px-2 py-1 text-xs rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] transition-colors"
                  >
                    取消
                  </button>
                  <button
                    onClick={handleEditSubmit}
                    className="px-2 py-1 text-xs rounded bg-[var(--accent)] text-[var(--bg-canvas)] hover:opacity-85 transition-opacity"
                  >
                    保存
                  </button>
                </div>
              </div>
            ) : (
              <div className="message-text whitespace-pre-wrap break-words">
                {withCharacterLinks(displayed, characters)}
                {!typewriterDone && (
                  <span className="inline-block w-1.5 h-4 bg-[var(--accent)] animate-pulse ml-0.5 align-text-bottom" />
                )}
              </div>
            )}

            {/* Retrieval attribution */}
            {message.turn_id && !editing && typewriterDone && (
              <CollapsibleSection title="检索来源" defaultOpen={false}>
                {loading && <div className="text-xs text-[var(--fg-muted)]">加载中...</div>}
                {error && <div className="text-xs text-yellow-500">BackendUnavailable</div>}
                {!loading && !error && attributions.map((attr, i) => (
                  <div key={i} className="text-xs text-[var(--fg-muted)] border-t border-[var(--edge-border)] mt-1 pt-1">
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

        {/* Hover action menu — shown after typewriter completes */}
        {hasActions && showActions && !editing && typewriterDone && (
          <div className={`flex gap-1 z-10 self-start shrink-0`}>
            {onRegenerate && (
              <button
                onClick={handleRegenerate}
                className="w-7 h-7 flex items-center justify-center rounded bg-[var(--bg-raised)] border border-[var(--edge-border)] hover:bg-[var(--bg-overlay)] text-xs shadow-sm"
                title="重新生成"
              >
                🔄
              </button>
            )}
            {onEdit && (
              <button
                onClick={handleEditStart}
                className="w-7 h-7 flex items-center justify-center rounded bg-[var(--bg-raised)] border border-[var(--edge-border)] hover:bg-[var(--bg-overlay)] text-xs shadow-sm"
                title="编辑"
              >
                ✏️
              </button>
            )}
            {onDelete && (
              <button
                onClick={handleDelete}
                className="w-7 h-7 flex items-center justify-center rounded bg-[var(--bg-raised)] border border-[var(--edge-border)] hover:bg-red-900/30 hover:border-red-500/50 text-xs shadow-sm"
                title="删除"
              >
                🗑️
              </button>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
