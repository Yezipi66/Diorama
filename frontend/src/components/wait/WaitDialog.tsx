import { Loader2 } from "lucide-react";

import { Button } from "../ui/button";

import { formatElapsed, useDelayedReveal, useElapsedSeconds } from "./useElapsed";

export interface WaitDialogProps {
  open: boolean;
  /** 在等的事，例：「正在生成角色卡」。 */
  label: string;
  /** 缺省时不给取消键（调用无法作废的场合）。 */
  onCancel?: () => void;
}

/**
 * 等模型的整屏弹窗：转圈、计时、取消。
 *
 * 只给顶层动作（生成角色卡、提案车卡）：弹窗盖住下面的表单，
 * 等待期间无法误改输入；点遮罩、按返回都不会关掉它 —— 离开等待的唯一出口是
 * 「取消」，这样用户不会以为自己取消了、请求却还在落盘。
 *
 * 弹窗里的长任务用内联的 `WaitInline`（UI 第二守则 #3）；能 import 本组件的文件
 * 由 styleguard 的白名单管着。
 */
export function WaitDialog({ open, label, onCancel }: WaitDialogProps) {
  const seconds = useElapsedSeconds(open);
  const cancelShown = useDelayedReveal(open);
  if (!open) return null;
  return (
    <div
      data-testid="wait-dialog"
      role="alertdialog"
      aria-modal="true"
      aria-label={label}
      className="fixed inset-0 z-[1900] flex items-center justify-center bg-scrim p-4 animate-in fade-in-0"
    >
      <div className="dio-enter flex w-[300px] max-w-full flex-col items-center gap-3 rounded-xl border bg-background px-6 py-5 text-center shadow-xl">
        <Loader2 className="size-7 animate-spin text-primary" aria-hidden="true" />
        <div className="grid gap-1">
          <p className="text-sm font-medium">{label}</p>
          <p className="text-xs text-muted-foreground">正在生成，稍候片刻</p>
        </div>
        <p role="status" data-testid="wait-elapsed" className="text-xs tabular-nums text-muted-foreground">
          {formatElapsed(seconds)}
        </p>
        {onCancel ? (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            data-testid="wait-cancel"
            onClick={onCancel}
            className={`transition-opacity duration-300 ${cancelShown ? "opacity-100" : "pointer-events-none opacity-0"}`}
            aria-hidden={!cancelShown}
            tabIndex={cancelShown ? 0 : -1}
          >
            取消
          </Button>
        ) : null}
      </div>
    </div>
  );
}
