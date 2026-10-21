import { useEffect, useMemo, useState } from "react";
import { ArrowLeft, Loader2 } from "lucide-react";
import { Button } from "../components/ui/button";
import { ScrollArea } from "../components/ui/scroll-area";
import { getSessionHistory, groupTurns, type SessionSummaryDto } from "../api";
import { buildStreamSections } from "../narrative/mergeSpeakerRuns";
import { TurnGroup } from "../narrative/TurnGroup";
import type { Message } from "../types/Message";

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

interface TurnGroupDto {
  group_id: string;
  user_turn_id: string | null;
  turn_ids: string[];
  scene_at_start: string;
  reply_count: number;
  round_index: number;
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
      getSessionHistory(session.session_id),
      groupTurns(session.session_id, 50) as Promise<TurnGroupDto[]>,
    ])
      .then(([history, groupDtos]) => {
        if (cancelled) return;
        setMessages(history);
        setGroups(groupDtos ?? []);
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

  // 与实时流同一套 join：分组为准，join 不上的进「未分组」尾组。
  const sections = useMemo(() => {
    if (messages.length === 0) return [];
    if (groups.length === 0) {
      return buildStreamSections([
        { groupId: "__ungrouped__", sceneAtStart: "", messages },
      ]);
    }

    const byTurnId = new Map<string, Message[]>();
    for (const m of messages) {
      const key = m.turn_id ?? "__no_turn__";
      const list = byTurnId.get(key);
      if (list) list.push(m);
      else byTurnId.set(key, [m]);
    }

    const consumed = new Set<string>();
    const grouped = groups.map((g) => {
      const ids = [g.user_turn_id, ...g.turn_ids].filter(
        (id): id is string => typeof id === "string" && id.length > 0,
      );
      const msgs: Message[] = [];
      for (const id of ids) {
        const found = byTurnId.get(id);
        if (found) {
          msgs.push(...found);
          consumed.add(id);
        }
      }
      return {
        groupId: g.group_id,
        sceneAtStart: g.scene_at_start ?? "",
        messages: msgs,
      };
    });

    const leftovers: Message[] = [];
    for (const [key, list] of byTurnId) {
      if (!consumed.has(key)) leftovers.push(...list);
    }
    if (leftovers.length > 0) {
      grouped.push({
        groupId: "__ungrouped__",
        sceneAtStart: "",
        messages: leftovers,
      });
    }

    return buildStreamSections(grouped);
  }, [groups, messages]);

  return (
    <div data-slot="session-view" className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 items-center gap-3 border-b px-4 py-2">
        {onBack ? (
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label="返回会话列表"
            title="返回会话列表"
            onClick={onBack}
          >
            <ArrowLeft className="size-4" />
          </Button>
        ) : null}
        <div className="min-w-0">
          <div className="truncate font-serif text-sm">{session.title}</div>
          <div className="text-[10px] text-muted-foreground">
            {session.session_id} · {session.turn_count} 轮 · 只读预览
          </div>
        </div>
        {onEnter ? (
          <Button
            className="ml-auto shrink-0"
            size="sm"
            onClick={() => onEnter(session)}
          >
            进入这个会话
          </Button>
        ) : null}
      </div>

      <ScrollArea className="min-h-0 flex-1">
        <div className="flex flex-col items-center gap-6 px-6 py-4">
          {loading ? (
            <p className="flex items-center gap-2 py-2 text-xs text-muted-foreground">
              <Loader2 className="size-3.5 animate-spin" />
              正在读取…
            </p>
          ) : null}

          {error ? (
            <p className="py-2 text-xs text-destructive">读取失败：{error}</p>
          ) : null}

          {!loading && !error && sections.length === 0 ? (
            <p className="py-2 text-xs text-muted-foreground italic">
              这个世界还没有说过话。
            </p>
          ) : null}

          {sections.map((section) => (
            <TurnGroup
              key={section.key}
              sceneAtStart={section.sceneAtStart}
              runs={section.runs}
            />
          ))}
        </div>
      </ScrollArea>
    </div>
  );
}
