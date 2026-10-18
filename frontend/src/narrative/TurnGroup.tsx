import { NarrativeMessage } from "./NarrativeMessage";
import type { SpeakerRun } from "./mergeSpeakerRuns";

/**
 * 一段叙事：cue rail（左侧 2px 竖条）+ 场景行 + 若干发言容器。
 *
 * 场景行只显示场景路径。章节和轮次不显示 —— 后端没有数据，
 * 写了就是假的。
 *
 * `runs` 是**已经按说话人并好**的容器（见 `mergeSpeakerRuns` /
 * `buildStreamSections`）。容器可以跨数据库里的 turn 分组（同一角色连着说了
 * 两条 turn），所以这里接的是 runs 而不是消息列表：名牌只在容器的第一段发言
 * 上画一次。
 */

export interface TurnGroupProps {
  /** 场景路径，形如「酒馆 › 大厅」；空字符串则不显示组头。 */
  sceneAtStart: string;
  /** 发言容器，按顺序。 */
  runs: SpeakerRun[];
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
  runs,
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
        {runs.map((run) => (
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
