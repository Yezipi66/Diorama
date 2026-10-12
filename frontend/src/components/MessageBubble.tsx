import { useRetrievalAttribution } from "../hooks/useRetrievalAttribution";
import { CollapsibleSection } from "./CollapsibleSection";
import { withCharacterLinks } from "../utils/characterLinks";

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

export function MessageBubble({ message, characters }: { message: Message; characters: Character[] }) {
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
