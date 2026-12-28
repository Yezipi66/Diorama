import type { SessionSummaryDto } from "../api";
import { formatLastActive, lastActiveAt } from "../sessions/sessionList";
import { SkeletonList } from "../components/skeleton/Skeleton";

/**
 * 会话列表列：场景页与世界设定页的左栏（替代逐条消息记录）。
 *
 * 左栏列的是**世界**（会话），不是这个世界的说话记录 —— 管理页要回答
 * 「在给哪个世界改」，一行一个世界（世界名 + 发言数 + 最近活跃）。
 *
 * 两页都可点选，切换的是右栏内容：场景页换那棵场景树，世界设定页换那个
 * 世界的设定集。选中高亮与「当前」徽章是两回事：前者是「在看谁」，后者是
 * 「哪一个在跑」。
 *
 * 计数单位：`turn_count` 数的是 `turns` 表的行（发言记录条数），不是用户
 * 回合数 —— 标签写「条发言记录」，不冒充回合。
 *
 * 纯展示：取数在页面层（`listSessions`），本组件只管一行行怎么长。
 */

export interface SessionListColumnProps {
  /** 世界的清单（`listSessions`）。 */
  sessions: SessionSummaryDto[];
  /** 正在读取（行还没来）。 */
  loading?: boolean;
  /** 读取失败的原因。给了就显示失败态，而不是「还没有任何世界」。 */
  error?: string | null;
  /** 失败态里的重试。 */
  onRetry?: () => void;
  /** 当前在跑的会话 id（「当前」徽章）。 */
  currentSessionId?: string | null;
  /** 选中的会话 id（高亮）。 */
  selectedId?: string | null;
  /** 点选回调。行是按钮，点一行就把这个世界的 id 交出去。 */
  onSelect?: (sessionId: string) => void;
}

export function SessionListColumn({
  sessions,
  loading = false,
  error = null,
  onRetry,
  currentSessionId,
  selectedId,
  onSelect,
}: SessionListColumnProps) {
  return (
    <div
      className="flex min-h-0 flex-1 flex-col overflow-y-auto px-3 py-3"
      data-testid="session-list-column"
    >
      {loading ? (
        <SkeletonList rows={4} lines={2} testId="session-list-skeleton" className="flex flex-col gap-1" rowClassName="px-2 py-1.5" />
      ) : error ? (
        <div className="flex flex-col items-start gap-2">
          <p className="text-caption leading-relaxed text-destructive">
            读取世界列表失败：{error}
          </p>
          {onRetry ? (
            <button type="button" className="cm-btn" style={{ padding: "3px 10px", fontSize: "var(--text-caption)" }} onClick={onRetry}>
              重新读取
            </button>
          ) : null}
        </div>
      ) : sessions.length === 0 ? (
        <p className="text-caption leading-relaxed text-muted-foreground">还没有任何世界。</p>
      ) : (
        <ul className="flex flex-col gap-1">
          {sessions.map((session) => {
            const isCurrent = session.session_id === currentSessionId;
            const isSelected = session.session_id === selectedId;
            const meta = `${session.turn_count} 条发言记录 · ${formatLastActive(lastActiveAt(session))}`;
            return (
              <li key={session.session_id}>
                <button
                  type="button"
                  data-testid="session-list-row"
                  data-id={session.session_id}
                  data-selected={isSelected}
                  onClick={() => onSelect?.(session.session_id)}
                  className={`w-full rounded-md px-2 py-1.5 text-left transition-colors ${
                    isSelected ? "bg-muted/60" : "hover:bg-hover-surface"
                  }`}
                >
                  <RowTitle title={session.title} isCurrent={isCurrent} />
                  <span className="mt-0.5 block text-micro leading-relaxed text-muted-foreground">
                    {meta}
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

function RowTitle({ title, isCurrent }: { title: string; isCurrent: boolean }) {
  return (
    <span className="flex items-center gap-1.5">
      <span className="truncate font-serif text-body">{title}</span>
      {isCurrent ? (
        <span className="shrink-0 rounded-full border px-1.5 text-micro text-muted-foreground">
          当前
        </span>
      ) : null}
    </span>
  );
}
