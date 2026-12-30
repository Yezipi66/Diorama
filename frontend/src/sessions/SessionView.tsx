import { useEffect, useMemo, useState } from "react";
import { ArrowLeft } from "lucide-react";
import { Button } from "../components/ui/button";
import { ScrollArea } from "../components/ui/scroll-area";
import { getSessionHistoryPage, groupTurns, type SessionSummaryDto } from "../api";
import { buildStreamSections } from "../narrative/mergeSpeakerRuns";
import { joinTurnGroups, type TurnGroupDto } from "../narrative/joinTurnGroups";
import { TurnGroup } from "../narrative/TurnGroup";
import type { Message } from "../types/Message";
import { SkeletonList } from "../components/skeleton/Skeleton";

/**
 * 会话的只读预览。
 *
 * 复用叙事流的渲染（`TurnGroup`），**只读、无输入框**：
 * 这是「看看这个世界里发生了什么」，不是「在这里说话」。
 * 能说话的地方是中间栏 —— 进了会话之后。
 *
 * 分组数据用 `group_turns(sessionId, …)`，历史用 `get_session_history`，
 * 两者按 turn_id join —— 与实时流（`useNarrativeStream`）同一套做法。
 *
 * 注意 `get_visibility_map` / `get_world_state` 这些命令**要求有活跃会话**
 * （后端 `session_for`），所以预览**不**查可见性：查了就会在没有活跃
 * 会话时抛错。可见性是「从某个角色的视角看」的过滤，只读预览是全知的。
 */

export interface SessionViewProps {
  /** 要看的会话。 */
  session: SessionSummaryDto;
  /** 返回（回到列表）。 */
  onBack?: () => void;
  /** 「进入这个会话」—— 走 App 层的停进程 + 二次确认流程。 */
  onEnter?: (session: SessionSummaryDto) => void;
}

export function SessionView({ session, onBack, onEnter }: SessionViewProps) {
  const [messages, setMessages] = useState<Message[]>([]);
  const [groups, setGroups] = useState<TurnGroupDto[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    setMessages([]);
    setGroups([]);

    void Promise.all([
      //  分组与历史必须**同一把尺子**：实时流按用户回合取页，这里一次取全
      //  （回合数给到发言记录数即可，行数 ≥ 回合数）。原先「最近 50 行 + 最近
      //  50 组」两把尺子对不上：行窗口只盖住靠后的组，靠前的组 join 不到
      //  消息，整屏只剩组头场景行（真机 2026-12-30）。
      getSessionHistoryPage(session.session_id, null, session.turn_count),
      groupTurns(session.session_id, session.turn_count + 1),
    ])
      .then(([page, groupDtos]) => {
        if (cancelled) return;
        setMessages(page.messages);
        setGroups((groupDtos ?? []) as TurnGroupDto[]);
      })
      .catch((e) => {
        if (!cancelled) setError(String(e));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [session.session_id]);

  // 与实时流同一套 join（joinTurnGroups）：分组为准，join 不上的按原顺序进尾组。
  const sections = useMemo(
    () => buildStreamSections(joinTurnGroups(messages, groups)),
    [groups, messages],
  );

  return (
    <div data-slot="session-view" className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 items-center gap-3 border-b px-4 py-2">
        {onBack ? (
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label="返回世界列表"
            title="返回世界列表"
            onClick={onBack}
          >
            <ArrowLeft className="size-4" />
          </Button>
        ) : null}
        <div className="min-w-0">
          <div className="truncate font-serif text-sm">{session.title}</div>
          <div className="text-micro text-muted-foreground">
            {session.session_id} · {session.turn_count} 条发言记录 · 只读预览
          </div>
        </div>
        {onEnter ? (
          <Button
            className="ml-auto shrink-0"
            size="sm"
            onClick={() => onEnter(session)}
          >
            进入世界
          </Button>
        ) : null}
      </div>

      <ScrollArea className="min-h-0 flex-1">
        <div className="flex flex-col items-center gap-6 px-6 py-4">
          {loading ? (
            <SkeletonList rows={4} lines={2} testId="session-view-skeleton" className="flex w-full max-w-2xl flex-col gap-5 py-2" />
          ) : null}

          {error ? (
            <p className="py-2 text-xs text-destructive">读取失败：{error}</p>
          ) : null}

          {!loading && !error && sections.length === 0 ? (
            <p className="py-2 text-xs text-muted-foreground italic">
              该世界尚无发言记录。
            </p>
          ) : null}

          {sections.map((section) => (
            <TurnGroup
              key={section.key}
              sceneAtStart={section.sceneAtStart}
              sceneShiftAtStart={section.sceneShiftAtStart}
              runs={section.runs}
            />
          ))}
        </div>
      </ScrollArea>
    </div>
  );
}
