import { useState } from "react";
import { useRetrievalAttribution } from "../hooks/useRetrievalAttribution";
import { CollapsibleSection } from "./CollapsibleSection";
import { withCharacterLinks } from "../utils/characterLinks";
import type { Message } from "../types/Message";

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
  onRegenerate?: (turnId: string) => void;
  onEdit?: (turnId: string, newText: string) => void;
  onDelete?: (turnId: string) => void;
}

export function MessageBubble({ message, characters, onRegenerate, onEdit, onDelete }: MessageBubbleProps) {
  const { attributions, loading, error } = useRetrievalAttribution(message.turn_id);
  const [showActions, setShowActions] = useState(false);
  const [editing, setEditing] = useState(false);
  const [editText, setEditText] = useState("");

  if (message.role === "system") {
    return (
      <div className="py-1 text-center">
        <span className="text-xs text-[var(--fg-muted)] italic">{message.text}</span>
      </div>
    );
  }

  const isUser = message.role === "user";
  const hasActions = message.turn_id && (onRegenerate || onEdit || onDelete);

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

  return (
    <div
      className={`flex ${isUser ? "justify-end" : "justify-start"} py-1 group relative`}
      onMouseEnter={() => setShowActions(true)}
      onMouseLeave={() => setShowActions(false)}
    >
      {/* Hover action menu */}
      {hasActions && showActions && !editing && (
        <div className={`absolute top-0 ${isUser ? "left-0 -translate-x-full pr-1" : "right-0 translate-x-full pl-1"} flex gap-1 z-10`}>
          {onRegenerate && (
            <button
              onClick={handleRegenerate}
              className="w-7 h-7 flex items-center justify-center rounded bg-[var(--bg-card)] border border-[var(--border)] hover:bg-[var(--bg-hover)] text-xs shadow-sm"
              title="重新生成"
            >
              🔄
            </button>
          )}
          {onEdit && (
            <button
              onClick={handleEditStart}
              className="w-7 h-7 flex items-center justify-center rounded bg-[var(--bg-card)] border border-[var(--border)] hover:bg-[var(--bg-hover)] text-xs shadow-sm"
              title="编辑"
            >
              ✏️
            </button>
          )}
          {onDelete && (
            <button
              onClick={handleDelete}
              className="w-7 h-7 flex items-center justify-center rounded bg-[var(--bg-card)] border border-[var(--border)] hover:bg-red-900/30 hover:border-red-500/50 text-xs shadow-sm"
              title="删除"
            >
              🗑️
            </button>
          )}
        </div>
      )}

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

        {/* Edit mode */}
        {editing ? (
          <div className="space-y-2">
            <textarea
              value={editText}
              onChange={(e) => setEditText(e.target.value)}
              className="w-full bg-[var(--bg)] border border-[var(--border)] rounded px-2 py-1 text-sm focus:outline-none focus:border-[var(--accent)] min-h-[60px] resize-y"
              autoFocus
            />
            <div className="flex gap-2 justify-end">
              <button
                onClick={handleEditCancel}
                className="px-2 py-1 text-xs rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] transition-colors"
              >
                取消
              </button>
              <button
                onClick={handleEditSubmit}
                className="px-2 py-1 text-xs rounded bg-[var(--accent)] text-[var(--bg)] hover:bg-[var(--accent-dim)] transition-colors"
              >
                保存
              </button>
            </div>
          </div>
        ) : (
          <div className="message-text">{withCharacterLinks(message.text, characters)}</div>
        )}

        {message.turn_id && !editing && (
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
