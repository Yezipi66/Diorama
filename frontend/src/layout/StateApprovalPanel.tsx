import { useCallback, useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  NO_ACTIVE_SESSION,
  approveStateChange,
  listPendingStateChanges,
  rejectStateChange,
  reviewStateChangeByStateLlm,
  type PendingStateChangeDto,
} from "@/api";
import { toast } from "sonner";

/**
 * 右栏的状态审批：角色提议改另一位角色的健康或位置，由主人裁决。
 *
 * 提议自带改前与改后值。允许即按改后值写入客观状态层，并重置静默计数；
 * 编辑是先改写后值再允许；拒绝不改动状态；交由状态模型则把提议作为一条
 * 主张送回模型，由它对照对话证据重新判定。
 *
 * 没进入世界是正常状态，后端回 NO_ACTIVE_SESSION，吞掉即可，不弹错误。
 */
export function StateApprovalPanel({ hasSession = false }: { hasSession?: boolean }) {
  const [rows, setRows] = useState<PendingStateChangeDto[]>([]);
  const [editing, setEditing] = useState<number | null>(null);
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      setError(null);
      setRows(await listPendingStateChanges());
    } catch (err) {
      const message = String(err);
      if (message.includes(NO_ACTIVE_SESSION)) {
        setError(null);
      } else {
        setError(message);
      }
      setRows([]);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const act = useCallback(
    async (run: () => Promise<unknown>, failure: string) => {
      setBusy(true);
      try {
        await run();
        setEditing(null);
        await refresh();
      } catch (err) {
        toast.error(`${failure}：${String(err)}`);
      } finally {
        setBusy(false);
      }
    },
    [refresh],
  );

  if (error) {
    return (
      <section className="grid gap-2" data-testid="state-approval-error">
        <p role="alert" className="text-xs text-destructive">
          读取待审核提议失败：{error}
        </p>
      </section>
    );
  }

  if (rows.length === 0) {
    return (
      <section className="grid gap-2" data-testid="state-approval-empty" data-inbox-empty="">
        <p className="text-xs text-muted-foreground">
          {hasSession ? "当前没有待处理事项。" : "未进入世界，暂无待处理事项。"}
        </p>
      </section>
    );
  }

  return (
    <section className="grid gap-3" data-testid="state-approval-panel">
      <h3 className="text-sm font-medium">状态提议</h3>
      <ul className="grid gap-3">
        {rows.map((row) => {
          const fieldLabel = row.field === "health" ? "健康" : "位置";
          const isEditing = editing === row.id;
          return (
            <li key={row.id} className="grid gap-2 rounded-md border border-border p-3">
              <p className="text-xs">
                {row.proposed_by} 提议将 {row.target_id} 的{fieldLabel}由 {row.before_value} 改为{" "}
                {row.after_value}
              </p>
              <p className="text-caption text-muted-foreground">{row.reason}</p>
              {isEditing ? (
                <div className="flex items-center gap-2">
                  <Input
                    aria-label="改后值"
                    value={draft}
                    onChange={(event) => setDraft(event.target.value)}
                    className="h-8 text-xs"
                  />
                  <Button
                    type="button"
                    size="sm"
                    disabled={busy || draft.trim() === ""}
                    onClick={() =>
                      void act(() => approveStateChange(row.id, draft.trim()), "批准失败")
                    }
                  >
                    按此批准
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    disabled={busy}
                    onClick={() => setEditing(null)}
                  >
                    取消
                  </Button>
                </div>
              ) : (
                <div className="flex flex-wrap gap-2">
                  <Button
                    type="button"
                    size="sm"
                    disabled={busy}
                    onClick={() => void act(() => approveStateChange(row.id), "批准失败")}
                  >
                    允许
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    disabled={busy}
                    onClick={() => {
                      setEditing(row.id);
                      setDraft(row.after_value);
                    }}
                  >
                    编辑
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    disabled={busy}
                    onClick={() => void act(() => rejectStateChange(row.id), "驳回失败")}
                  >
                    拒绝
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    disabled={busy}
                    onClick={() =>
                      void act(() => reviewStateChangeByStateLlm(row.id), "提交审理失败")
                    }
                  >
                    交由状态模型
                  </Button>
                </div>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}
