import { useState, useRef } from "react";
import { ToolCallPanel } from "./ToolCallPanel";
import { useTauriEvent } from "../hooks/useTauriEvent";
import type { ToolCallEvent } from "../types/TauriEvents";
import type { Message } from "../types/Message";
import { useTurnGroups } from "./narrative/useTurnGroups";
import { TurnGroup } from "./narrative/TurnGroup";
import { useNarrativePerspective } from "./narrative/useNarrativePerspective";
import { useVisibilityMap } from "./narrative/useVisibilityMap";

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
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const [hasToolCalls, setHasToolCalls] = useState(false);
  const [oocMode, setOocMode] = useState(false);
  const [activeSpeaker, setActiveSpeaker] = useState<string | null>(null);

  const { data: groupedData } = useTurnGroups(messages);
  const perspective = useNarrativePerspective();
  const { map: visibilityMap } = useVisibilityMap(messages);

  useTauriEvent<{ character_id: string }>('speaker-change', (event) => {
    setActiveSpeaker(event.character_id);
  });

  useTauriEvent<ToolCallEvent>('tool-call', () => {
    setHasToolCalls(true);
  });

  // 处理输入变化，检测 @mention
  const handleInputChange = (e: React.ChangeEvent<HTMLTextAreaElement>) => {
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
  const handleKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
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

    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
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

  const handleOocToggle = () => {
    if (!oocMode) {
      onInputChange("(OOC) " + input);
    } else {
      onInputChange(input.replace(/^\(OOC\)\s*/, ""));
    }
    setOocMode(!oocMode);
  };

  const handleMemoryRecall = () => {
    if (!input.trim()) {
      onInputChange("/memory ");
    } else {
      onInputChange(input + " /memory ");
    }
  };

  const handleEmojiInsert = () => {
    onInputChange(input + "😊");
  };

  return (
    <div className="flex-1 flex flex-col overflow-hidden">
      <div className="flex-1 overflow-y-auto flex flex-col items-center gap-[26px] px-6 py-[18px]">
        {loading && (
          <div className="w-full py-2 text-center">
            <span className="text-xs text-[var(--fg-muted)] italic">加载历史消息…</span>
          </div>
        )}
        {!loading && messages.length === 0 && notice && (
          <div className="w-full py-2 text-center">
            <span className="text-xs text-[var(--fg-muted)] italic">{notice}</span>
          </div>
        )}
        {!loading && messages.length === 0 && !notice && (
          <div className="w-full py-2 text-center">
            <span className="text-xs text-[var(--fg-muted)] italic">暂无消息</span>
          </div>
        )}
        {!loading && groupedData.groups.map((groupData) => (
          <TurnGroup
            key={groupData.group.groupId}
            groupId={groupData.group.groupId}
            sceneAtStart={groupData.group.sceneAtStart}
            roundIndex={groupData.group.roundIndex}
            messages={groupData.messages}
            characters={characters}
            activeSpeaker={activeSpeaker}
            selectedCharacterId={perspective.selected}
            visibilityMap={visibilityMap}
            onPerspectiveToggle={perspective.toggle}
            onRegenerate={onRegenerate}
            onEdit={onEdit}
            onDelete={onDelete}
            actIndex={groupedData.ruler?.actIndex ?? null}
            actTitle={groupedData.ruler?.actTitle ?? null}
          />
        ))}
      </div>
      {hasToolCalls && <ToolCallPanel />}
      {replyOrder && (
        <div className="px-1 pb-1">
          <span className="text-[10px] text-[var(--fg-muted)] bg-[var(--bg-overlay)] px-1.5 py-0.5 rounded">
            {REPLY_ORDER_LABELS[replyOrder] ?? replyOrder} order
          </span>
        </div>
      )}

      {/* 输入区 */}
      <div className="border-t border-[var(--edge-border)] bg-[var(--bg-raised)] p-3 shrink-0">
        {/* @mention 建议列表 */}
        {showMentionSuggestions && filteredCharacters.length > 0 && (
          <div className="absolute bottom-full left-0 right-0 mb-1 bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded-lg shadow-lg overflow-hidden z-50">
            {filteredCharacters.map((c, i) => (
              <div
                key={c.id}
                className={`px-3 py-2 cursor-pointer ${
                  i === selectedMentionIndex ? "bg-[var(--bg-overlay)]" : "hover:bg-[var(--bg-overlay)]"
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

        {/* 快捷工具栏 */}
        <div className="flex items-center gap-1 mb-2">
          <button
            onClick={handleEmojiInsert}
            className="px-2 py-0.5 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-xs transition-colors"
            title="插入 emoji"
          >
            😊
          </button>
          <button
            onClick={handleOocToggle}
            className={`px-2 py-0.5 rounded text-xs transition-colors ${
              oocMode ? "bg-[var(--accent)]/20 text-[var(--accent)]" : "bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)]"
            }`}
            title="OOC 模式"
          >
            OOC
          </button>
          <button
            onClick={handleMemoryRecall}
            className="px-2 py-0.5 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-xs transition-colors"
            title="记忆召回"
          >
            /memory
          </button>
          {oocMode && (
            <span className="text-[10px] text-[var(--accent)] ml-1">OOC 模式</span>
          )}
        </div>

        {/* 输入行 */}
        <div className="flex gap-2 items-end">
          <textarea
            ref={inputRef}
            value={input}
            onChange={handleInputChange}
            onKeyDown={handleKeyDown}
            onBlur={() => setShowMentionSuggestions(false)}
            placeholder="输入消息… (Enter 发送, Shift+Enter 换行, @ 提及角色)"
            rows={1}
            className="flex-1 bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded-xl px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)] transition-colors resize-none"
          />
          <button
            onClick={onSend}
            className="w-9 h-9 rounded-full bg-[var(--accent)] text-[var(--bg-canvas)] flex items-center justify-center hover:opacity-85 transition-opacity shrink-0"
            title="发送"
          >
            <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
              <path d="M22 2 11 13" />
              <path d="M22 2 15 22l-4-9-9-4 20-7z" />
            </svg>
          </button>
        </div>
      </div>
    </div>
  );
}
