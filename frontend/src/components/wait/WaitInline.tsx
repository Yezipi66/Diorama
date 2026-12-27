import { Loader2 } from "lucide-react";

import { formatElapsed, useDelayedReveal, useElapsedSeconds } from "./useElapsed";
import { Button } from "../ui/button";

export interface WaitInlineProps {
  open: boolean;
  /** 在等的事，例：「正在获取模型列表」。 */
  label: string;
  /** 缺省时不给取消键（调用无法作废的场合）。 */
  onCancel?: () => void;
}

/**
 * 等模型的**内联**进度条：转圈、计时、取消，占一行。
 *
 * 设置弹窗里的长任务（获取模型列表、合成试听）用它，不再盖一层整屏弹窗 ——
 * 弹窗套弹窗是 UI 第二守则 #3 明令禁止的形状。整屏的 `WaitDialog` 只留给
 * 顶层动作（提案车卡、角色生成）：那里盖住表单反而是保护。
 */
export function WaitInline({ open, label, onCancel }: WaitInlineProps) {
  const seconds = useElapsedSeconds(open);
  const cancelShown = useDelayedReveal(open);
  if (!open) return null;
  return (
    <div
      data-testid="wait-inline"
      role="status"
      aria-label={label}
      className="flex items-center gap-2 rounded-md border border-border-hairline bg-muted/40 px-3 py-2"
    >
      <Loader2 className="size-3.5 animate-spin text-primary" aria-hidden="true" />
      <span className="min-w-0 flex-1 truncate text-xs">{label}</span>
      <span data-testid="wait-elapsed" className="shrink-0 text-caption tabular-nums text-muted-foreground">
        {formatElapsed(seconds)}
      </span>
      {onCancel && cancelShown ? (
        <Button
          type="button"
          size="sm"
          variant="outline"
          className="h-7 shrink-0 px-2 text-xs"
          onClick={onCancel}
        >
          取消
        </Button>
      ) : null}
    </div>
  );
}
