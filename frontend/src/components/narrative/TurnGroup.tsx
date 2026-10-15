import type { Message } from "../../types/Message";
import { MessageBubble } from "../MessageBubble";
import { DirectorBar } from "./DirectorBar";
import type { VisibilityMap } from "./useVisibilityMap";

interface Character {
  id: string;
  name: string;
  active: boolean;
  health?: string;
  location?: string;
}

interface TurnGroupProps {
  groupId: string;
  sceneAtStart: string;
  roundIndex: number;
  groupIndex: number;
  messages: Message[];
  characters: Character[];
  activeSpeaker?: string | null;
  selectedCharacterId?: string | null;
  visibilityMap?: VisibilityMap;
  onPerspectiveToggle?: (characterId: string) => void;
  onRegenerate?: (turnId: string) => void;
  onEdit?: (turnId: string, newText: string) => void;
  onDelete?: (turnId: string) => void;
}

export function TurnGroup({
  sceneAtStart,
  roundIndex,
  groupIndex,
  messages,
  characters,
  activeSpeaker,
  selectedCharacterId,
  visibilityMap,
  onPerspectiveToggle,
  onRegenerate,
  onEdit,
  onDelete,
}: TurnGroupProps) {
  const roundLabel = groupIndex === 0 ? "上一轮" : groupIndex === 1 ? "这一轮" : `第 ${roundIndex} 轮`;

  return (
    <section className="w-full max-w-[680px] relative pl-[18px]">
      {/* cue rail — 只标记当前说话者，无角色色 */}
      <div className="absolute left-0 top-[2px] bottom-[2px] w-[2px] rounded-[1px] bg-[var(--edge-border)]" />
      <div className="absolute left-0 w-[2px] rounded-[1px] bg-[var(--accent)] top-[2px] h-[60px]" />

      {/* group head */}
      <div className="text-[10px] text-[var(--fg-faint)] mb-2 flex gap-[10px] items-baseline">
        {sceneAtStart && <span>{sceneAtStart}</span>}
        <span className="text-[var(--fg-subtle)] [font-variant-numeric:tabular-nums]">{roundLabel}</span>
        <span>未命名篇章</span>
      </div>

      {/* Director bar */}
      <DirectorBar messages={messages} characters={characters} activeSpeaker={activeSpeaker} />

      {/* messages */}
      <div>
        {messages.map((m) => {
          let dimmed = false;
          if (selectedCharacterId && visibilityMap && m.turn_id) {
            const charVis = visibilityMap.get(m.turn_id);
            if (charVis) {
              const verdict = charVis.get(selectedCharacterId);
              if (verdict === "filtered") {
                dimmed = true;
              }
            }
          }

          return (
            <div key={m.id} className={`mb-4 last:mb-0 ${dimmed ? "opacity-28" : ""}`}>
              <MessageBubble
                message={m}
                characters={characters}
                selectedCharacterId={selectedCharacterId}
                onPerspectiveToggle={onPerspectiveToggle}
                onRegenerate={onRegenerate}
                onEdit={onEdit}
                onDelete={onDelete}
              />
            </div>
          );
        })}
      </div>
    </section>
  );
}
