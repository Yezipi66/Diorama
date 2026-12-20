import { useCallback, useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  NO_ACTIVE_SESSION,
  approveMapChange,
  editMapChange,
  listPendingChanges,
  rejectMapChange,
  type PendingMapChangeDto,
} from "@/api";
import { toast } from "sonner";

/**
 * 右栏的地图审批：一条待审批的地图提议，或者一个角色想去的地方。
 *
 * **两种长得不一样，因为它们不是一回事。** 一条世界地图的提议只说"这里要
 * 多一个地方"；一个移动请求还带着提出它的角色 —— 批准它，那个角色就真的
 * 站在那里了（`approve_map_change` 先把地方建出来，再把角色放进去，顺序在
 * `dio_app::map_moves` 里，和 CLI 的 `/map approve` 走的是同一条路）。
 *
 * **没开局不是错误。** 后端在没有活跃会话时回 `NO_ACTIVE_SESSION`，
 * 那是正常状态；弹错误框会把"你还没开局"说成"程序坏了"。所以这里把那个
 * 错误吞掉，列表保持空。
 */
export function MapApprovalPanel({ hasSession = false }: { hasSession?: boolean }) {
  const [rows, setRows] = useState<PendingMapChangeDto[]>([]);
  const [editing, setEditing] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      setError(null);
      setRows(await listPendingChanges());
    } catch (err) {
      const message = String(err);
      // 没有活跃会话是正常状态，不是错误。
      if (message.includes(NO_ACTIVE_SESSION)) {
        setError(null);
      } else {
        // 读失败和「没有待处理事项」是两件事：吞成空列表等于说没事。
        setError(message);
      }
      setRows([]);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const approve = useCallback(
    async (id: number) => {
      setBusy(true);
      try {
        await approveMapChange(id);
        await refresh();
      } catch (err) {
        toast.error(`批准失败：${String(err)}`);
      } finally {
        setBusy(false);
      }
    },
    [refresh],
  );

  const reject = useCallback(
    async (id: number) => {
      setBusy(true);
      try {
        await rejectMapChange(id);
        await refresh();
      } catch (err) {
        toast.error(`驳回失败：${String(err)}`);
      } finally {
        setBusy(false);
      }
    },
    [refresh],
  );

  const edit = useCallback(
    async (id: number, realm: string, zone: string, scene: string) => {
      setBusy(true);
      try {
        await editMapChange(id, realm, zone, scene);
        setEditing(null);
        await refresh();
      } catch (err) {
        toast.error(`修改失败：${String(err)}`);
      } finally {
        setBusy(false);
      }
    },
    [refresh],
  );

  // The empty state lives here rather than in the right panel, because the
  // panel is given a slot and a slot that renders nothing leaves the section
  // blank — no list and no word about why. "Not having a session" and
  // "nothing to answer" are different states, and the right panel already
  // words them differently; this says the same two things.
  if (error) {
    return (
      <div className="flex flex-col items-start gap-2">
        <p className="text-caption leading-relaxed text-destructive">
          读取待审批事项失败：{error}
        </p>
        <button type="button" className="cm-btn" style={{ padding: "3px 10px", fontSize: "var(--text-caption)" }} onClick={() => void refresh()}>
          重新读取
        </button>
      </div>
    );
  }

  if (rows.length === 0) {
    return (
      <p data-inbox-empty="" className="text-caption leading-relaxed text-muted-foreground">
        {hasSession ? "当前没有待处理事项。" : "未进入世界，暂无待处理事项。"}
      </p>
    );
  }

  return (
    <div className="flex flex-col gap-2" data-slot="map-approval-panel">
      {rows.map((row) => (
        <MapApprovalRow
          key={row.id}
          row={row}
          busy={busy}
          editing={editing === row.id}
          onEdit={() => setEditing(row.id)}
          onCancelEdit={() => setEditing(null)}
          onApprove={() => void approve(row.id)}
          onReject={() => void reject(row.id)}
          onSaveEdit={(realm, zone, scene) => void edit(row.id, realm, zone, scene)}
        />
      ))}
    </div>
  );
}

interface MapApprovalRowProps {
  row: PendingMapChangeDto;
  busy: boolean;
  editing: boolean;
  onEdit: () => void;
  onCancelEdit: () => void;
  onApprove: () => void;
  onReject: () => void;
  onSaveEdit: (realm: string, zone: string, scene: string) => void;
}

function MapApprovalRow({
  row,
  busy,
  editing,
  onEdit,
  onCancelEdit,
  onApprove,
  onReject,
  onSaveEdit,
}: MapApprovalRowProps) {
  const isMove = row.kind === "move";
  // 一条移动请求的 name 是整条路径（界/域/场）；一条地图提议的 name 只是一个名字。
  const segments = isMove ? row.name.split("/") : [];
  const [realm, setRealm] = useState(segments[0] ?? "");
  const [zone, setZone] = useState(segments[1] ?? "");
  const [scene, setScene] = useState(segments[2] ?? "");

  if (editing) {
    return (
      <div className="rounded-md border p-2 text-caption">
        <div className="mb-1 text-muted-foreground">
          地名以全径为准：界、域、场三段一同更定。
        </div>
        <div className="mb-2 flex gap-1">
          <Input
            value={realm}
            onChange={(e) => setRealm(e.target.value)}
            placeholder="界"
            className="h-7 text-caption"
          />
          <Input
            value={zone}
            onChange={(e) => setZone(e.target.value)}
            placeholder="域"
            className="h-7 text-caption"
          />
          <Input
            value={scene}
            onChange={(e) => setScene(e.target.value)}
            placeholder="场"
            className="h-7 text-caption"
          />
        </div>
        <div className="flex gap-1">
          <Button
            size="sm"
            className="h-7 text-caption"
            disabled={busy || !realm || !zone || !scene}
            onClick={() => onSaveEdit(realm, zone, scene)}
          >
            按此批准
          </Button>
          <Button size="sm" variant="ghost" className="h-7 text-caption" onClick={onCancelEdit}>
            取消
          </Button>
        </div>
      </div>
    );
  }

  return (
    <div className="rounded-md border p-2 text-caption">
      <div className="mb-1 font-medium">
        {isMove ? `${row.requested_by} 要去 ${row.name}` : `新增${layerName(row.layer)}：${row.name}`}
      </div>
      {row.reason ? (
        <div className="mb-1 text-muted-foreground">理由：{row.reason}</div>
      ) : null}
      <div className="flex gap-1">
        <Button size="sm" className="h-7 text-caption" disabled={busy} onClick={onApprove}>
          同意
        </Button>
        <Button size="sm" variant="ghost" className="h-7 text-caption" disabled={busy} onClick={onEdit}>
          编辑
        </Button>
        <Button size="sm" variant="ghost" className="h-7 text-caption" disabled={busy} onClick={onReject}>
          拒绝
        </Button>
      </div>
    </div>
  );
}

function layerName(layer: number): string {
  switch (layer) {
    case 1:
      return "界";
    case 2:
      return "域";
    case 3:
      return "场";
    default:
      return "层";
  }
}
