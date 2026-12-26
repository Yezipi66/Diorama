import { Fragment } from "react";
import { NarrativeMessage } from "./NarrativeMessage";
import { SceneShift, sceneShiftBetween, type SceneShiftPair } from "./SceneShift";
import type { SpeakerRun } from "./mergeSpeakerRuns";
import { SelectMark, useLongPress, VersionSwitcher, type MenuPoint } from "./MessageActions";
import type { Message } from "../types/Message";
import { WORLD_CHANGED_PREFIX } from "./useNarrativeStream";

/** 长按菜单、多选、版本切换要的东西；不给就是只读的叙事流。 */
export interface MessageActionHooks {
  onOpenMenu: (message: Message, point: MenuPoint) => void;
  selecting: boolean;
  selected: ReadonlySet<string>;
  onToggleSelect: (message: Message) => void;
  /** turn_id → [第几版, 共几版]。 */
  versions: ReadonlyMap<string, [number, number]>;
  onSwitchVersion: (message: Message, step: -1 | 1) => void;
  /** 正在切版本的那一句。 */
  switching: string | null;
}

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
  /**
   * 本节第一条消息之前要显示的换场行 —— 上一组的末尾与本节的开头地点不同
   * 时由 `buildStreamSections` 算好。它让分组边界不吞掉换场。
   */
  sceneShiftAtStart?: SceneShiftPair | null;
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
  /** 读图用的会话 id；没有它就不显示附件缩略图。 */
  sessionId?: string | null;
  /** 用户在名册里的 id 与名字；用户发言据此取头像。 */
  userId?: string | null;
  userName?: string | null;
  /** 点头像：打开那个人的角色页。 */
  onAvatarClick?: (id: string) => void;
  /** 长按菜单、多选、版本切换。 */
  actions?: MessageActionHooks;
  /** 钉在某条消息之后的运行时状态行（移动回执等）：消息 id → 正文。 */
  notesAfter?: Map<string, string[]>;
}

export function TurnGroup({
  sceneAtStart,
  sceneShiftAtStart = null,
  runs,
  perspectiveCharacterId,
  visibilityMap,
  activeSpeakerId,
  avatars,
  positions,
  sessionId = null,
  userId = null,
  userName = null,
  onAvatarClick,
  actions,
  notesAfter,
}: TurnGroupProps) {
  //  换场行是**显示元素**，不往消息数组里塞假消息：消息 id、视角高亮、
  //  删除都按真实消息算，多一条就会被算进去。
  //
  //  这里只管本节内部的相邻两条；跨节的由 `sceneShiftAtStart` 承载。
  //  两侧任一为空都不插：说不出地点不是换场。
  let previousScene: string | undefined;
  const blocks = runs.map((run) => ({
    run,
    items: run.messages.map((message) => {
      const shift = sceneShiftBetween(previousScene, message.scene);
      previousScene = message.scene;
      return { message, shift };
    }),
  }));

  return (
    <section className="w-full max-w-[680px] relative pl-[18px]">
      {/* cue rail：左侧 2px 竖条 */}
      <div className="absolute left-0 top-0.5 bottom-0.5 w-0.5 rounded-sm bg-border" />

      {sceneAtStart ? (
        <div className="text-micro text-muted-foreground mb-2">{sceneAtStart}</div>
      ) : null}

      {sceneShiftAtStart ? (
        <SceneShift from={sceneShiftAtStart.from} to={sceneShiftAtStart.to} />
      ) : null}

      {/*
        间距在**容器之间**，不在每条消息自己身上。

        消息自己带边距的话，间距就成了「谁紧跟谁，谁就没有上边距」：
        两个用户气泡之间只剩第一个的下边距（16px），而同一个角色的连续
        发言**一点间距都没有** —— 那是「挤在一起」的直接原因。

        所以这里给每个容器 `space-y-3`（容器之间 12px），消息自己不再带
        `mb-4`。容器**内部**的连续发言仍然紧挨着 —— 那是同一个人的一段
        连续的话，本来就该连着读。
      */}
      <div className="space-y-3">
        {blocks.map(({ run, items }) => (
          <div key={run.key}>
            {items.map(({ message: m, shift }, index) => {
              const speakerId = m.character_id ?? null;
              // 视角变暗：当前视角看不到这条。
              let dimmed = false;
              if (perspectiveCharacterId && visibilityMap && m.turn_id) {
                const perCharacter = visibilityMap.get(m.turn_id);
                const verdict = perCharacter?.get(perspectiveCharacterId);
                //  `dropped` = 三级里有一级不同，整段不进这个角色的提示。
                //  `unknown` = 说不出说话人或观察者站在哪 —— 同样整段不进，
                //  只是理由是"不知道"而不是"不在一起"。
                //  `filtered` 是改名之前写下的同一件事（那时它声称做过裁剪）。
                if (verdict === "dropped" || verdict === "unknown" || verdict === "filtered") {
                  dimmed = true;
                }
              }

              return (
                <Fragment key={m.id}>
                  {shift ? <SceneShift from={shift.from} to={shift.to} /> : null}
                  <MessageShell message={m} actions={actions}>
                  <NarrativeMessage
                    text={m.text}
                    messageId={m.id}
                    typewriter={m.id.startsWith("live_") && !m.alreadyStreamed}
                    characterName={m.characterName ?? null}
                    speakerId={speakerId}
                    position={speakerId ? positions?.[speakerId] ?? null : null}
                    avatarUrl={speakerId ? avatars?.[speakerId] ?? null : null}
                    perspectiveCharacterId={perspectiveCharacterId}
                    dimmed={dimmed}
                    speaking={speakerId != null && speakerId === activeSpeakerId}
                    // 一个容器一个名牌：同一角色的后续发言不再重复画头。
                    showHeader={index === 0}
                    attachments={m.attachments}
                    sessionId={sessionId}
                    userName={userName}
                    userAvatarUrl={userId ? avatars?.[userId] ?? null : null}
                    onAvatarClick={
                      onAvatarClick
                        ? () => {
                            const target = speakerId ?? userId;
                            if (target) onAvatarClick(target);
                          }
                        : undefined
                    }
                  />
                  </MessageShell>
                  {notesAfter?.get(m.id)?.map((text) => <RuntimeNoteLine key={text} text={text} />)}
                </Fragment>
              );
            })}
          </div>
        ))}
      </div>
    </section>
  );
}

/**
 * 一条消息外面那一层：长按 / 右键开菜单，多选时点一下就勾上，多版本时画「‹ 2/3 ›」。
 *
 * 没有 turn_id 的消息（实时流里 @turn 还没到的那一瞬）不接任何操作：
 * 编辑、切版本、复制所选都要靠 turn_id 找到那一行。
 */
function MessageShell({
  message,
  actions,
  children,
}: {
  message: Message;
  actions?: MessageActionHooks;
  children: React.ReactNode;
}) {
  const turnId = message.turn_id ?? null;
  const enabled = !!actions && !!turnId && !actions.selecting;
  const press = useLongPress((point) => actions?.onOpenMenu(message, point), enabled);
  if (!actions || !turnId) return <>{children}</>;

  const version = actions.versions.get(turnId);
  const isSelected = actions.selected.has(turnId);

  if (actions.selecting) {
    return (
      <div
        role="checkbox"
        aria-checked={isSelected}
        tabIndex={0}
        data-slot="message-shell"
        data-turn-id={turnId}
        onClick={() => actions.onToggleSelect(message)}
        onKeyDown={(e) => {
          if (e.key === " " || e.key === "Enter") {
            e.preventDefault();
            actions.onToggleSelect(message);
          }
        }}
        className={`dio-message dio-press-surface -mx-2 flex cursor-pointer gap-2 rounded-md px-2 py-1 ${isSelected ? "bg-primary-soft" : ""}`}
      >
        <SelectMark selected={isSelected} />
        <div className="min-w-0 flex-1">{children}</div>
      </div>
    );
  }

  return (
    <div data-slot="message-shell" className="dio-message dio-press-surface -mx-2 rounded-md px-2 py-0.5" {...press}>
      {children}
      {version ? (
        <VersionSwitcher
          index={version[0]}
          total={version[1]}
          busy={actions.switching === turnId}
          onPrev={() => actions.onSwitchVersion(message, -1)}
          onNext={() => actions.onSwitchVersion(message, 1)}
        />
      ) : null}
    </div>
  );
}

/**
 * 一行运行时状态（不是谁说的话）：居中、小字、斜体。
 *
 * 「世界变化：…」是一次落地的回执，用强调色淡入；其余（移动成功、跟到了）
 * 用弱化色。流底部那些没地方钉的状态行也用这个组件，两处长得一样。
 */
export function RuntimeNoteLine({ text }: { text: string }) {
  return (
    <div
      data-slot="runtime-note"
      className={`w-full max-w-[680px] text-center font-serif text-caption italic text-muted-foreground py-1 select-none ${
        text.startsWith(WORLD_CHANGED_PREFIX) ? "dio-enter text-primary/80" : ""
      }`}
    >
      {text}
    </div>
  );
}
