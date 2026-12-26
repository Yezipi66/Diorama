import { useCallback, useRef, useState, type ReactNode } from "react";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "./ui/alert-dialog";

/** 一次二次确认要说清楚的三件事：做什么、会怎样、按钮叫什么。 */
export interface ConfirmRequest {
  title: string;
  /** 按下之后会发生什么（连带影响写在这里）。 */
  detail: string;
  /** 确认按钮上的字，默认「删除」。 */
  action?: string;
}

/**
 * 删除类操作的二次确认。
 *
 * 所有者 2026-12-26：「删除操作居然不会要二次确认，这是非常不好的习惯」。
 * 所以删除类按钮一律走这里，不在各处各写一份弹窗 —— `confirmGuard.test.ts`
 * 盯着这条：带「删除 / 移除」字样的按钮，点击处理里要能看到 `confirm(`。
 *
 * 用法：`const [confirm, confirmDialog] = useConfirm();`，把 `confirmDialog`
 * 渲染在组件里，`if (await confirm({...})) doDelete()`。
 */
export function useConfirm(): [(request: ConfirmRequest) => Promise<boolean>, ReactNode] {
  const [request, setRequest] = useState<ConfirmRequest | null>(null);
  const resolver = useRef<((ok: boolean) => void) | null>(null);

  const confirm = useCallback((next: ConfirmRequest) => {
    resolver.current?.(false);
    setRequest(next);
    return new Promise<boolean>((resolve) => {
      resolver.current = resolve;
    });
  }, []);

  const settle = (ok: boolean) => {
    resolver.current?.(ok);
    resolver.current = null;
    setRequest(null);
  };

  const dialog = request ? (
    <AlertDialog open onOpenChange={(open) => (!open ? settle(false) : undefined)}>
      {/* 删除按钮常在自绘弹层里（表情管理 z-[1600]、角色页内的弹窗 z 1700–1900），
          确认框要压在所有层之上。 */}
      <AlertDialogContent className="z-[2100]" overlayClassName="z-[2100]">
        <AlertDialogHeader>
          <AlertDialogTitle>{request.title}</AlertDialogTitle>
          <AlertDialogDescription>{request.detail}</AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel onClick={() => settle(false)}>取消</AlertDialogCancel>
          <AlertDialogAction onClick={() => settle(true)}>{request.action ?? "删除"}</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  ) : null;

  return [confirm, dialog];
}
