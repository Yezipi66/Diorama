import { useCallback, useEffect, useMemo, useState } from "react";
import { Loader2, Plus, Search } from "lucide-react";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { ScrollArea } from "../components/ui/scroll-area";
import { listSessions, type SessionSummaryDto } from "../api";
import {
  filterSessions,
  formatLastActive,
  lastActiveAt,
  sortSessions,
} from "./sessionList";

/**
 * 会话列表：从标题栏的世界名点开。
 *
 * 列的是**世界名 + 轮数 + 最后活跃时间**，按最后活跃倒序，没时间的排最后
 * （排序规则在 `sessionList.ts` 里，是纯函数，可以单独测）。
 *
 * 搜索框按世界名和会话 id 过滤。
 *
 * 「开新故事」走现有的 `StartChatDialog` —— 不在这里重写一个开局流程：
 * 开局要选玩家角色、要选出场角色、要给位置，那是 `StartChatDialog` 已经
 * 做过的事，两处做两份必然分叉。
 */

export interface SessionPickerProps {
  /**
   * 点「开新故事」时调用。
   *
   * 不在这里放 `StartChatDialog`：那个组件把 `open` 收在自己的 state 里
   * （没有 `open` prop 可控），而触发器一旦被弹层关掉就跟着卸载 ——
   * 对话框刚要开就没了。所以触发器留在外面，这里只管叫它。
   */
  onNewStory?: () => void;
  /** 选了一个会话（只读预览用）。 */
  onSelect?: (session: SessionSummaryDto) => void;
  /** 当前正在跑的会话 id（列表里标出来）。 */
  currentSessionId?: string | null;
}

export function SessionPicker({
  onNewStory,
  onSelect,
  currentSessionId,
}: SessionPickerProps) {
  const [sessions, setSessions] = useState<SessionSummaryDto[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState("");

  const refresh = useCallback(() => {
    setLoading(true);
    void listSessions()
      .then((rows) => {
        setSessions(rows);
        setError(null);
      })
      .catch((e) => {
        // 读不到会话列表不是致命错误 —— 用户可能还没开局过任何世界。
        // 显示原因，但页面其余部分还能用。
        setError(String(e));
        setSessions([]);
      })
      .finally(() => setLoading(false));
  }, []);

  useEffect(() => {
    refresh();
  }, [refresh]);

  // 排序在显示时做，不在存的时候做：后端给的顺序是「最近说过话」，
  // 裁决要的是「按最后活跃倒序」—— 这两个不是一回事（墙钟列比 seq 更准）。
  const visible = useMemo(
    () => sortSessions(filterSessions(sessions, query)),
    [sessions, query],
  );

  return (
    <div data-slot="session-picker" className="flex max-h-[26rem] flex-col">
      <div className="flex items-center gap-2 border-b px-3 py-2">
        <div className="relative flex-1">
          <Search className="pointer-events-none absolute left-2 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="搜索世界…"
            aria-label="搜索世界"
            className="h-7 pl-7 text-xs"
          />
        </div>
      </div>

      <ScrollArea className="max-h-[20rem] flex-1">
        <div className="p-1">
          {loading ? (
            <div className="flex items-center gap-2 px-2 py-3 text-xs text-muted-foreground">
              <Loader2 className="size-3.5 animate-spin" />
              正在读取会话…
            </div>
          ) : null}

          {!loading && error ? (
            <p className="px-2 py-3 text-xs text-muted-foreground">
              读不到会话列表：{error}
            </p>
          ) : null}

          {!loading && !error && visible.length === 0 ? (
            <p className="px-2 py-3 text-xs text-muted-foreground">
              {query.trim() === "" ? "还没有任何世界。" : "没有匹配的世界。"}
            </p>
          ) : null}

          {visible.map((session) => (
            <button
              key={session.session_id}
              type="button"
              data-slot="session-row"
              className="flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left transition-colors hover:bg-accent hover:text-accent-foreground"
              onClick={() => onSelect?.(session)}
            >
              <span className="min-w-0 flex-1">
                <span className="flex items-center gap-1.5">
                  <span className="truncate font-serif text-[13px]">
                    {session.title}
                  </span>
                  {session.session_id === currentSessionId ? (
                    <span className="shrink-0 rounded-full border px-1.5 text-[9px] text-muted-foreground">
                      当前
                    </span>
                  ) : null}
                </span>
                <span className="mt-0.5 block text-[10px] text-muted-foreground">
                  {session.turn_count} 轮 · {formatLastActive(lastActiveAt(session))}
                </span>
              </span>
            </button>
          ))}
        </div>
      </ScrollArea>

      <div className="border-t px-3 py-2">
        <Button
          variant="outline"
          size="sm"
          className="w-full gap-1.5"
          onClick={onNewStory}
        >
          <Plus className="size-3.5" />
          开新故事
        </Button>
      </div>
    </div>
  );
}
