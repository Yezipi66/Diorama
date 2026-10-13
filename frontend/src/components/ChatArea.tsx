import { useState, useRef } from "react";
import { MessageBubble } from "./MessageBubble";
import { ToolCallPanel } from "./ToolCallPanel";
import { useTauriEvent } from "../hooks/useTauriEvent";
import type { ToolCallEvent } from "../types/TauriEvents";
import type { Message } from "../types/Message";

interface Character {
  id: string;
  name: string;
  active: boolean;
  health?: string;
  location?: string;
}

const REPLY_ORDER_LABELS: Record<string, string> = {
  natural: "Natural",
  list: "List",
  auto: "Auto",
};

export function ChatArea({ messages, input, onInputChange, onSend, characters, notice, loading, replyOrder, onRegenerate, onEdit, onDelete }: {
  messages: Message[];
  input: string;
  onInputChange: (v: string) => void;
  onSend: () => void;
  characters: Character[];
  notice?: string | null;
  loading?: boolean;
  replyOrder?: string;
  onRegenerate?: (turnId: string) => void;
  onEdit?: (turnId: string, newText: string) => void;
  onDelete?: (turnId: string) => void;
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
          <MessageBubble key={m.id} message={m} characters={characters} onRegenerate={onRegenerate} onEdit={onEdit} onDelete={onDelete} />
        ))}
      </div>
      {hasToolCalls && <ToolCallPanel />}
      {replyOrder && (
        <div className="px-1 pb-1">
          <span className="text-[10px] text-[var(--fg-muted)] bg-[var(--bg-hover)] px-1.5 py-0.5 rounded">
            {REPLY_ORDER_LABELS[replyOrder] ?? replyOrder} order
          </span>
        </div>
      )}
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
