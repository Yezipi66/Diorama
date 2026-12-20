import { Loader2 } from "lucide-react";

import { formatElapsed, useElapsedSeconds } from "./useElapsed";

export interface PendingLinesProps {
  /** 占位张数 = 将要拿到的句数，句子到了原位替换，版面不跳。 */
  count: number;
  /** 占位卡的 testid，测试按它数张数。 */
  testId?: string;
}

/**
 * 几句候选还没到时的占位卡：每张一个转圈加一条微光。
 *
 * 「帮我回复」与编辑面板的候选共用：先摆出将要出现的张数，等待有形状，结果到了
 * 一起替换，而不是一行「正在想…」之后突然弹出一堆字。
 */
export function PendingLines({ count, testId = "pending-line" }: PendingLinesProps) {
  const seconds = useElapsedSeconds(true);
  return (
    <div className="grid gap-1.5" role="status" aria-live="polite">
      {Array.from({ length: count }, (_, i) => (
        <div
          key={i}
          data-testid={testId}
          className="flex items-center gap-2.5 rounded-md border border-border-hairline bg-background/60 px-3 py-2.5"
        >
          <Loader2
            className="size-4 shrink-0 animate-spin text-muted-foreground"
            style={{ animationDelay: `${i * 120}ms` }}
            aria-hidden="true"
          />
          <span
            className="dio-shimmer h-3 flex-1 rounded"
            style={{ maxWidth: `${88 - i * 14}%`, animationDelay: `${i * 160}ms` }}
            aria-hidden="true"
          />
        </div>
      ))}
      <p className="px-1 text-right text-caption tabular-nums text-muted-foreground">{formatElapsed(seconds)}</p>
    </div>
  );
}
