import type { Message } from "../types/Message";
import { NarrativeMessage } from "./NarrativeMessage";
import { mergeSpeakerRuns } from "./mergeSpeakerRuns";

/**
 * 一组按因果聚合的叙事。demo 的结构：cue rail（左侧 2px 竖条）+ 消息序列。
 *
 * 组头只显示场景路径。章节和轮次不显示 —— 后端没有数据，
 * 写了就是假的。
 *
 * 组内按**说话人**再并一层容器：同一个角色的连续发言（哪怕分属两条 turn）
 * 合成一个容器，名牌只出现一次。见 `mergeSpeakerRuns`。
 */

export interface TurnGroupProps {
  /** 场景路径，形如「酒馆 › 大厅」；空字符串则不显示组头。 */
  sceneAtStart: string;
  messages: Message[];
  /** 视角选中的角色 id。 */
  perspectiveCharacterId?: string | null;
  /** 可见性：turn_id → (character_id → verdict)。 */
  visibilityMap?: Map<string, Map<string, string>>;
  /** 当前轮到的说话人 id。 */
  activeSpeakerId?: string | null;
  /** 角色 id → 头像 data URL。 */
  avatars?: Record<string, string>;
  /** 角色 id → 位置字符串。 */
  positions?: Record<string, string>;
}

export function TurnGroup({
  sceneAtStart,
  messages,
  perspectiveCharacterId,
  visibilityMap,
  activeSpeakerId,
  avatars,
  positions,
}: TurnGroupProps) {
  return (
    <section className="w-full max-w-[680px] relative pl-[18px]">
      {/* cue rail：左侧 2px 竖条 */}
      <div className="absolute left-0 top-0.5 bottom-0.5 w-0.5 rounded-sm bg-border" />

      {sceneAtStart ? (
        <div className="text-[10px] text-muted-foreground mb-2">{sceneAtStart}</div>
      ) : null}

      <div>
        {mergeSpeakerRuns(messages).map((run) => (
          <div key={run.key}>
            {run.messages.map((m, index) => {
              const speakerId = m.character_id ?? null;
              // 视角变暗：当前视角看不到这条。
              let dimmed = false;
              if (perspectiveCharacterId && visibilityMap && m.turn_id) {
                const perCharacter = visibilityMap.get(m.turn_id);
                const verdict = perCharacter?.get(perspectiveCharacterId);
                if (verdict === "filtered") dimmed = true;
              }

              return (
                <NarrativeMessage
                  key={m.id}
                  text={m.text}
                  characterName={m.characterName ?? null}
                  speakerId={speakerId}
                  position={speakerId ? positions?.[speakerId] ?? null : null}
                  avatarUrl={speakerId ? avatars?.[speakerId] ?? null : null}
                  perspectiveCharacterId={perspectiveCharacterId}
                  dimmed={dimmed}
                  speaking={speakerId != null && speakerId === activeSpeakerId}
                  // 一个容器一个名牌：同一角色的后续发言不再重复画头。
                  showHeader={index === 0}
                />
              );
            })}
          </div>
        ))}
      </div>
    </section>
  );
}
