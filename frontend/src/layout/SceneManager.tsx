import { useEffect, useState } from "react";
import { ChevronRight, Plus, Save, X } from "lucide-react";
import { toast } from "sonner";
import { MANAGER_TOKENS_CSS } from "./managerTokens";
import {
  createSceneNode,
  deleteSceneNode,
  getSceneTree,
  listSessions,
  renamePlace,
  type SessionSummaryDto,
} from "../api";
import { SessionListColumn } from "./SessionListColumn";
import { useBackGuard } from "./useBackGuard";
import { ManagerListChrome, ManagerListToggle, usePhoneListDrawer } from "./phoneListDrawer";
import type { SceneTreeDto, SceneTreeNodeDto } from "../types/SceneTreeDto";

/**
 * 场景页：**左 = 世界（会话）列表，右 = 场景树（横向）**。
 *
 * - 左列一行一个世界（`SessionListColumn`），回答「在给哪个世界改」；
 *   点一行 = 右栏换那个世界的树，改名也落在那个世界。
 * - 右列是界 › 域 › 场 › 处 的树，根在左、子节点向右展开，回答「世界由哪些地方组成」；
 *   选中一个节点，下方就地改名（级联在 store 的一个事务里完成）。
 *
 * 树的数据来自 `get_scene_tree`（位置列的投影，按会话读）：某个角色站在
 * 那里，节点才存在。没有对话在跑也能浏览和改名 —— 树是位置的事实，不依赖
 * 正在进行的对话。
 */

const CSS_VARS = `
${MANAGER_TOKENS_CSS}
.sc-root {
  background: var(--background); color: var(--foreground); font-size: 12px;
}
.sc-root button { cursor: pointer; }
.sc-root button:disabled { cursor: default; opacity: .45; }
.sc-root button:focus-visible, .sc-root input:focus-visible {
  outline: 1px solid var(--primary); outline-offset: 2px;
}
.sc-node {
  display: inline-flex; align-items: center; gap: 6px;
  padding: 4px 10px; border: 1px solid color-mix(in srgb, var(--border) 50%, transparent); border-radius: 8px;
  background: var(--muted); color: var(--foreground); font-size: 12px; white-space: nowrap;
}
.sc-node:hover { background: var(--accent); }
/* 选中态：实心填充，文字换 primary-foreground。hover 保持实心只压暗一档。 */
.sc-node[data-active="true"] {
  color: var(--primary-foreground);
  background: var(--primary);
  border-color: var(--primary);
}
.sc-node[data-active="true"]:hover { background: var(--primary); filter: brightness(0.94); }
/* 新建支线：一条暗色短线，hover 才亮起来；末端是加号。 */
.sc-add { display: inline-flex; align-items: center; gap: 4px; color: color-mix(in srgb, var(--muted-foreground) 60%, transparent); font-size: 11px; }
.sc-add .stub { display: block; width: 22px; height: 1px; background: var(--border); transition: background .15s; }
.sc-add:hover { color: var(--foreground); }
.sc-add:hover .stub { background: var(--muted-foreground); }
/* 行尾删除：平时不占视觉，行 hover 才出现；自己 hover 变红。 */
.sc-del { opacity: 0; margin-left: 2px; padding: 2px; border-radius: 4px; color: color-mix(in srgb, var(--muted-foreground) 60%, transparent); transition: opacity .15s, color .15s; }
.sc-row:hover .sc-del { opacity: 1; }
.sc-del:hover { color: var(--destructive); }
`;

const LEVEL_LABEL: Record<number, string> = { 1: "界", 2: "域", 3: "场", 4: "处" };

export interface SceneManagerProps {
  /** 角色 id → 名字；到场角色的显示名从这里取，缺了显示 id。 */
  names?: Record<string, string>;
  /** 当前在跑的会话 id（左列「当前」徽章 + 初始选中）。 */
  sessionId?: string | null;
  onClose: () => void;
}

export function SceneManager({ names, sessionId, onClose }: SceneManagerProps) {
  const [sessions, setSessions] = useState<SessionSummaryDto[]>([]);
  const [loadingSessions, setLoadingSessions] = useState(true);
  /** 在看哪个世界（左列选中行）。树与改名都跟着它走。 */
  const [selectedId, setSelectedId] = useState<string | null>(sessionId ?? null);
  const [tree, setTree] = useState<SceneTreeDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [selection, setSelection] = useState<string | null>(null);
  const [draftName, setDraftName] = useState("");

  const load = (forSession: string | null, select?: string) => {
    if (!forSession) {
      setTree(null);
      setLoading(false);
      return;
    }
    setLoading(true);
    setError(null);
    void getSceneTree(forSession)
      .then((next) => {
        setTree(next);
        const target = select ?? selection;
        const node = target ? next.nodes.find((item) => item.node_id === target) : undefined;
        if (node) {
          setSelection(node.node_id);
          setDraftName(node.name);
        } else {
          setSelection(null);
          setDraftName("");
        }
      })
      .catch((e) => {
        setError(String(e));
      })
      .finally(() => setLoading(false));
  };

  // 世界清单：打开时读一次。没选中的世界时默认选第一个（优先正在跑的那个
  // —— `sessionId` 已是 `selectedId` 的初值，这里只补「一个都没选」）。
  const [sessionsError, setSessionsError] = useState<string | null>(null);
  const [sessionsReload, setSessionsReload] = useState(0);
  useEffect(() => {
    let cancelled = false;
    setSessionsError(null);
    void listSessions()
      .then((rows) => {
        if (cancelled) return;
        setSessions(rows);
        setSelectedId((prev) => prev ?? rows[0]?.session_id ?? null);
      })
      .catch((e) => {
        // 读不到 ≠ 没有：吞成空数组会让空态说「还没有任何世界」。
        if (!cancelled) setSessionsError(String(e));
      })
      .finally(() => {
        if (!cancelled) setLoadingSessions(false);
      });
    return () => {
      cancelled = true;
    };
  }, [sessionsReload]);

  // 树跟着选中的世界走（换世界 = 重新读那棵树）。
  useEffect(() => {
    load(selectedId);
    // `load` 每次渲染都是新的；这里只在换世界时重读。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectedId]);

  const node = tree?.nodes.find((item) => item.node_id === selection) ?? null;
  const renameDirty = node !== null && draftName.trim() !== node.name;

  // 未保存改动守卫（与角色管理页同一套做法）：脏的时候换世界 / 换节点 /
  // 返回都先问一句 —— 静默丢掉刚敲的名字比多一次确认糟得多。
  const [pendingNav, setPendingNav] = useState<(() => void) | null>(null);
  // 新建：正在哪个节点下加子节点（null = 表单没开）。
  const [addingUnder, setAddingUnder] = useState<string | null>(null);
  const [addDraft, setAddDraft] = useState("");
  // 三种改动都先待在内存里，点「保存」才一起落盘：
  // 改名草稿（draftName）、待新建（pendingAdds）、待删除（pendingDeletes）。
  const [pendingAdds, setPendingAdds] = useState<{ parent: string; name: string }[]>([]);
  const [pendingDeletes, setPendingDeletes] = useState<ReadonlySet<string>>(new Set());
  const [pendingDelete, setPendingDelete] = useState<{ id: string; name: string } | null>(null);

  // 表单里已经敲了名字、还没点「创建」：那也是没保存的改动 —— 直接返回会
  // 把这句话静默丢掉，所以它必须算进脏状态（保存时一并落盘）。
  const formDirty = addingUnder !== null && addDraft.trim().length > 0;
  const dirty = renameDirty || pendingAdds.length > 0 || pendingDeletes.size > 0 || formDirty;
  const canSave =
    dirty && (!renameDirty || draftName.trim().length > 0) && !busy && !loading;

  /**
   * 页头状态。
   *
   * 空闲时给空串 —— 「没有未保存的修改」这件事由禁用的「保存」按钮已经
   * 说明过一次；在 390px 的页头上再写一遍，挤掉的是标题和栏入口。
   */
  const status = busy ? "正在处理…" : loading ? "正在读取…" : dirty ? "未保存" : "";

  const guard = (action: () => void) => {
    if (dirty && !busy) {
      setPendingNav(() => action);
      return;
    }
    action();
  };

  // 返回键和顶栏那颗「← 返回」是同一条路：有未保存的改动先问一句。
  // 手机上的世界列表抽屉在最上层，先收它 —— 与屏幕上的层序一致。
  const listDrawer = usePhoneListDrawer();
  useBackGuard(() => {
    if (listDrawer.open) {
      listDrawer.hide();
      return;
    }
    guard(onClose);
  });

  /** 保存：删除 → 改名 → 新建，逐条落盘；任何一步失败就停下并说明。 */
  const commitEdits = async (): Promise<boolean> => {
    if (!selectedId || !dirty) return false;
    setBusy(true);
    setError(null);
    const renamedId =
      renameDirty && node
        ? [...node.node_id.split("/").slice(0, -1), draftName.trim()].filter(Boolean).join("/")
        : null;
    try {
      // 1) 删除：由深到浅（先子后父），父节点删除会连带整枝。
      const deletes = [...pendingDeletes].sort(
        (a, b) => b.split("/").length - a.split("/").length,
      );
      for (const path of deletes) {
        await deleteSceneNode(path, selectedId);
      }
      // 2) 改名：当前选中节点的草稿。
      if (renameDirty && node) {
        await renamePlace(node.level, node.node_id, draftName.trim(), selectedId);
        toast(`已改名：${node.name} → ${draftName.trim()}`);
      }
      // 3) 新建：父路径由浅到深，先有父才有子。表单里还没点「创建」的
      //    名字也在这时候一起落盘 —— 点保存就不该丢掉刚敲的字。
      const adds = [
        ...pendingAdds,
        ...(formDirty && addingUnder !== null
          ? [{ parent: addingUnder, name: addDraft.trim() }]
          : []),
      ].sort((a, b) => a.parent.split("/").length - b.parent.split("/").length);
      for (const add of adds) {
        await createSceneNode(add.parent, add.name, selectedId);
      }
      setPendingDeletes(new Set());
      setPendingAdds([]);
      setAddingUnder(null);
      setAddDraft("");
      load(selectedId, renamedId ?? undefined);
      return true;
    } catch (e) {
      setError(String(e));
      return false;
    } finally {
      setBusy(false);
    }
  };

  const save = () => {
    void commitEdits();
  };

  /** 「保存并继续」：先落盘，再执行被守卫拦下的那一步。 */
  const saveAndContinue = () => {
    const nav = pendingNav;
    setPendingNav(null);
    void commitEdits().then((ok) => {
      if (ok) nav?.();
    });
  };

  /** 放弃修改：丢掉内存里的草稿（改名 / 待新建 / 待删除），重读树。 */
  const discardEdits = () => {
    setPendingAdds([]);
    setPendingDeletes(new Set());
    setAddingUnder(null);
    setAddDraft("");
    load(selectedId);
  };

  /**
   * 新建：只挂进内存（虚线幽灵行），保存时才落盘。
   *
   * `addingUnder` 用空串表示「顶层」——界可以有多个（仙界/人界/妖界），所以顶层
   * 也是一个合法的父级。`null` 才表示表单没开。
   */
  const submitAdd = () => {
    const parentId = addingUnder;
    const name = addDraft.trim();
    if (parentId === null || !name || busy) return;
    const clash =
      (tree?.nodes.some((n) => (n.parent_id ?? "") === parentId && n.name === name) ?? false) ||
      pendingAdds.some((a) => a.parent === parentId && a.name === name);
    if (clash) {
      setError(`同级已有同名节点：${name}。`);
      return;
    }
    setPendingAdds((prev) => [...prev, { parent: parentId, name }]);
    setAddingUnder(null);
    setAddDraft("");
    setError(null);
  };

  /** 删除：先弹二次确认，确认后只做「标记」——保存时才真正删。 */
  const confirmDelete = () => {
    const target = pendingDelete;
    if (!target || busy) return;
    setPendingDelete(null);
    setPendingDeletes((prev) => {
      const next = new Set(prev);
      next.add(target.id);
      return next;
    });
  };

  const unmarkDelete = (id: string) => {
    setPendingDeletes((prev) => {
      const next = new Set(prev);
      next.delete(id);
      return next;
    });
  };

  const childrenOf = (parent: string | null): SceneTreeNodeDto[] =>
    tree?.nodes.filter((item) => item.parent_id === parent) ?? [];

  /**
   * 一根枝：节点 + 向右展开的子节点 + 末尾的新建支线。
   *
   * - 行尾删除：平时不出现，行 hover 才出现，自己 hover 变红，点了要二次确认；
   * - 支线：一条暗色短线接在子节点方向，hover 亮起来，末端一个加号 ——
   *   点了在**这个节点下**开新建表单。第 4 层（处）之下不再长枝。
   */
  const Branch = ({ item }: { item: SceneTreeNodeDto }) => {
    const kids = childrenOf(item.node_id);
    const active = selection === item.node_id;
    const canAddChild = item.level < 4;
    const markedDelete = pendingDeletes.has(item.node_id);
    return (
      <div className="flex items-center">
        <div className="sc-row flex items-center">
          <button
            type="button"
            className="sc-node"
            data-active={active}
            data-pending-delete={markedDelete || undefined}
            data-testid="scene-tree-node"
            data-id={item.node_id}
            title={LEVEL_LABEL[item.level] ?? ""}
            onClick={() =>
              guard(() => {
                setSelection(item.node_id);
                setDraftName(item.name);
              })
            }
          >
            <span
              style={
                markedDelete
                  ? { textDecoration: "line-through", opacity: 0.6 }
                  : undefined
              }
            >
              {item.name}
            </span>
            {item.level < 4 && kids.length > 0 ? (
              <ChevronRight className="size-3" style={{ color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }} />
            ) : null}
            {item.character_ids.length > 0 ? (
              <span style={{ color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", fontSize: 10 }}>
                {item.character_ids.length}人
              </span>
            ) : null}
          </button>
          <button
            type="button"
            className="sc-del"
            data-testid="scene-node-delete"
            data-id={item.node_id}
            aria-label={markedDelete ? `撤销删除${item.name}` : `删除${item.name}`}
            title={markedDelete ? `撤销删除${item.name}` : `删除${item.name}`}
            style={markedDelete ? { opacity: 1, color: "var(--destructive)" } : undefined}
            onClick={() =>
              markedDelete
                ? unmarkDelete(item.node_id)
                : setPendingDelete({ id: item.node_id, name: item.name })
            }
          >
            <X className="size-3" />
          </button>
        </div>
        {kids.length > 0 || canAddChild ? (
          <div
            className="ml-3 flex flex-col"
            style={{ borderLeft: "1px solid color-mix(in srgb, var(--border) 50%, transparent)" }}
          >
            {kids.map((kid) => (
              <div key={kid.node_id} className="flex items-center py-1.5 pr-2">
                <span
                  style={{
                    display: "block",
                    width: 12,
                    height: 1,
                    background: "color-mix(in srgb, var(--border) 50%, transparent)",
                  }}
                />
                <Branch item={kid} />
              </div>
            ))}
            {pendingAdds
              .filter((add) => add.parent === item.node_id)
              .map((add) => (
                <div key={`pending-${add.name}`} className="flex items-center py-1.5 pr-2">
                  <span
                    style={{
                      display: "block",
                      width: 12,
                      height: 1,
                      background: "color-mix(in srgb, var(--border) 50%, transparent)",
                    }}
                  />
                  <span
                    className="sc-node"
                    data-testid="scene-pending-add"
                    style={{ borderStyle: "dashed", color: "var(--muted-foreground)" }}
                  >
                    {add.name}
                    <span style={{ fontSize: 10, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>待保存</span>
                  </span>
                  <button
                    type="button"
                    className="sc-del"
                    style={{ opacity: 1 }}
                    aria-label={`放弃新建${add.name}`}
                    title={`放弃新建${add.name}`}
                    onClick={() =>
                      setPendingAdds((prev) => prev.filter((candidate) => candidate !== add))
                    }
                  >
                    <X className="size-3" />
                  </button>
                </div>
              ))}
            {canAddChild ? (
              addingUnder === item.node_id ? (
                <div className="flex items-center gap-2 py-1.5 pr-2">
                  <span
                    style={{
                      display: "block",
                      width: 12,
                      height: 1,
                      background: "color-mix(in srgb, var(--border) 50%, transparent)",
                    }}
                  />
                  <input
                    autoFocus
                    className="cm-form-input"
                    style={{ width: 130, padding: "3px 8px", fontSize: 12 }}
                    data-testid="scene-add-input"
                    placeholder="新节点名称"
                    value={addDraft}
                    onChange={(event) => setAddDraft(event.target.value)}
                    onKeyDown={(event) => {
                      if (event.key === "Enter") void submitAdd();
                      if (event.key === "Escape") setAddingUnder(null);
                    }}
                  />
                  <button
                    className="cm-btn-page"
                    data-testid="scene-add-confirm"
                    disabled={!addDraft.trim() || busy}
                    onClick={() => void submitAdd()}
                  >
                    创建
                  </button>
                  <button className="cm-btn-page" onClick={() => setAddingUnder(null)}>
                    取消
                  </button>
                </div>
              ) : (
                <div className="flex items-center py-1.5 pr-2">
                  <span
                    style={{
                      display: "block",
                      width: 12,
                      height: 1,
                      background: "color-mix(in srgb, var(--border) 50%, transparent)",
                    }}
                  />
                  <button
                    type="button"
                    className="sc-add"
                    data-testid="scene-add-child"
                    data-id={item.node_id}
                    aria-label={`在${item.name}下新建子节点`}
                    title={`在${item.name}下新建子节点`}
                    onClick={() => {
                      setAddingUnder(item.node_id);
                      setAddDraft("");
                    }}
                  >
                    <span className="stub" />
                    <Plus className="size-3" />
                  </button>
                </div>
              )
            ) : null}
          </div>
        ) : null}
      </div>
    );
  };

  const roots = childrenOf(null);

  return (
    <>
      <style>{CSS_VARS}</style>
      <div className="sc-root relative flex h-full flex-col overflow-hidden" data-testid="scene-manager">
        <header
          className="flex shrink-0 items-center gap-2 border-b px-4 sm:gap-3"
          style={{ minHeight: 44, borderColor: "color-mix(in srgb, var(--border) 60%, transparent)" }}
        >
          <button className="cm-btn-page" disabled={busy} onClick={() => guard(onClose)}>
            ← 返回
          </button>
          <span className="cm-page-title">场景</span>
          {listDrawer.phone && (
            <ManagerListToggle label="世界栏" expanded={listDrawer.open} onClick={listDrawer.toggle} />
          )}
          {/* 状态只在有话要说时才占位置：「还没有未保存的修改」由禁用的
              「保存」按钮已经说明过一次，页头在 390px 上放不下第二遍。
              三个节点包成一组靠右，状态缺席时按钮仍在原位。 */}
          <div className="flex items-center gap-2 sm:gap-3" style={{ marginLeft: "auto" }}>
            {status ? (
              <span
                role="status"
                style={{
                  color: dirty ? "var(--info)" : "color-mix(in srgb, var(--muted-foreground) 60%, transparent)",
                  fontSize: 11,
                  whiteSpace: "nowrap",
                }}
              >
                {status}
              </span>
            ) : null}
            <button
              className="cm-btn-page"
              disabled={!dirty || busy || loading}
              onClick={discardEdits}
            >
              放弃修改
            </button>
            <button className="cm-btn-page" data-testid="scene-save" disabled={!canSave} onClick={save}>
              <Save className="size-3" />
              保存
            </button>
          </div>
        </header>

        {error ? (
          <div
            role="alert"
            className="px-4 py-2"
            style={{ color: "var(--destructive)", background: "color-mix(in srgb, var(--destructive) 12%, transparent)" }}
          >
            {error}
          </div>
        ) : null}

        <div className="mgr-split min-h-0 flex-1 overflow-hidden" style={{ "--mgr-list-w": "220px" } as React.CSSProperties}>
          {/* 左：世界（会话）列表 —— 在给哪个世界改 */}
          <aside
            data-slot="manager-list"
            data-open={listDrawer.open}
            className="flex min-h-0 flex-col overflow-hidden border-r"
            style={{ borderColor: "color-mix(in srgb, var(--border) 60%, transparent)" }}
          >
            <SessionListColumn
              sessions={sessions}
              loading={loadingSessions}
              error={sessionsError}
              onRetry={() => setSessionsReload((n) => n + 1)}
              currentSessionId={sessionId}
              selectedId={selectedId}
              onSelect={(id) => guard(() => setSelectedId(id))}
            />
          </aside>

          {/* 右：横向的场景树 + 选中节点的改名条 */}
          <section data-slot="manager-detail" className="flex min-w-0 flex-col overflow-hidden">
            {/* 界可以有多个（仙界/人界/妖界），所以顶层也是一个能新建的层级。 */}
            <div
              className="flex shrink-0 items-center justify-between px-6 pt-4"
              style={{ color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}
            >
              <span>界</span>
              <button
                className="cm-btn-page"
                data-testid="scene-add-realm"
                disabled={busy || loading || !selectedId}
                onClick={() => {
                  setAddingUnder("");
                  setAddDraft("");
                }}
              >
                <Plus className="size-3" />
                新建界
              </button>
            </div>
            <div className="min-h-0 flex-1 overflow-auto p-6">
              {loadingSessions || loading ? (
                <p style={{ color: "var(--muted-foreground)" }}>正在读取场景树…</p>
              ) : !selectedId ? (
                <div className="flex h-full items-center justify-center">
                  <p style={{ color: "var(--muted-foreground)", textAlign: "center", lineHeight: 1.7 }}>
                    还没有任何世界。
                  </p>
                </div>
              ) : !tree ? (
                <div className="flex h-full flex-col items-center justify-center gap-3">
                  <p style={{ color: "var(--muted-foreground)" }}>无法读取场景树。</p>
                  <button className="cm-btn-page" disabled={busy} onClick={() => load(selectedId)}>
                    重新读取
                  </button>
                </div>
              ) : roots.length === 0 &&
                addingUnder === null &&
                !pendingAdds.some((add) => add.parent === "") ? (
                <div className="flex h-full flex-col items-center justify-center gap-3">
                  <p style={{ color: "var(--muted-foreground)", textAlign: "center", lineHeight: 1.7 }}>
                    该世界还没有场景节点。
                  </p>
                  <button
                    className="cm-btn-page"
                    data-testid="scene-add-first-realm"
                    disabled={busy}
                    onClick={() => {
                      setAddingUnder("");
                      setAddDraft("");
                    }}
                  >
                    新建界
                  </button>
                </div>
              ) : (
                <div className="flex min-w-max flex-col gap-6">
                  {roots.map((root) => (
                    <Branch key={root.node_id} item={root} />
                  ))}
                  {/* 顶层待新建的界：跟节点下的幽灵行同一个样子。 */}
                  {pendingAdds
                    .filter((add) => add.parent === "")
                    .map((add) => (
                      <div key={`pending-realm-${add.name}`} className="flex items-center gap-2">
                        <span
                          className="sc-node"
                          data-testid="scene-pending-add"
                          style={{ borderStyle: "dashed", color: "var(--muted-foreground)" }}
                        >
                          {add.name}
                          <span style={{ fontSize: 10, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>待保存</span>
                        </span>
                        <button
                          type="button"
                          className="sc-del"
                          style={{ opacity: 1 }}
                          aria-label={`放弃新建${add.name}`}
                          title={`放弃新建${add.name}`}
                          onClick={() =>
                            setPendingAdds((prev) =>
                              prev.filter((candidate) => candidate !== add),
                            )
                          }
                        >
                          <X className="size-3" />
                        </button>
                      </div>
                    ))}
                  {addingUnder === ""
                    ? (
                        <div className="flex items-center gap-2">
                          <input
                            autoFocus
                            className="cm-form-input"
                            style={{ width: 130, padding: "3px 8px", fontSize: 12 }}
                            data-testid="scene-add-realm-input"
                            placeholder="界名称"
                            value={addDraft}
                            onChange={(event) => setAddDraft(event.target.value)}
                            onKeyDown={(event) => {
                              if (event.key === "Enter") void submitAdd();
                              if (event.key === "Escape") setAddingUnder(null);
                            }}
                          />
                          <button
                            className="cm-btn-page"
                            disabled={!addDraft.trim() || busy}
                            onClick={() => void submitAdd()}
                          >
                            创建
                          </button>
                          <button className="cm-btn-page" onClick={() => setAddingUnder(null)}>
                            取消
                          </button>
                        </div>
                      )
                    : null}
                </div>
              )}
            </div>

            {node ? (
              <div
                className="flex shrink-0 flex-col gap-2 border-t px-4 py-3"
                style={{ borderColor: "color-mix(in srgb, var(--border) 60%, transparent)" }}
              >
                <div className="flex items-center gap-3">
                  <label
                    className="cm-field flex-1"
                    style={{ flexDirection: "row", alignItems: "center" }}
                  >
                    名称
                    <input
                      className="cm-form-input"
                      data-testid="scene-name-input"
                      value={draftName}
                      disabled={busy || loading}
                      onChange={(event) => setDraftName(event.target.value)}
                    />
                  </label>
                  <span style={{ color: "var(--muted-foreground)", fontSize: 11, whiteSpace: "nowrap" }}>
                    在场角色：
                    {node.character_ids.length === 0
                      ? "无"
                      : node.character_ids.map((id) => names?.[id] ?? "未知角色").join("、")}
                  </span>
                </div>
                <p style={{ color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", fontSize: 11 }}>
                  改名会同步角色当前所在地点、历史记录与消息中的地点。
                </p>
              </div>
            ) : null}
          </section>
        </div>

        {/* 未保存改动确认框（与角色管理页同一个样式与语义）。 */}
        {pendingNav ? (
          <div
            data-testid="scene-unsaved-dialog"
            style={{
              position: "fixed",
              inset: 0,
              zIndex: 1800,
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              background: "rgb(0 0 0 / 0.5)",
            }}
          >
            <div
              style={{
                background: "var(--background)",
                border: "1px solid var(--border)",
                borderRadius: 12,
                padding: "20px 24px",
                maxWidth: 380,
                color: "var(--foreground)",
                boxShadow: "0 12px 40px rgb(0 0 0 / 0.5)",
              }}
            >
              <p style={{ fontSize: 14, marginBottom: 4 }}>检测到有未保存的改动</p>
              <p style={{ fontSize: 12, color: "var(--muted-foreground)", marginBottom: 18 }}>
                场景的改动尚未保存。可保存后再继续，也可丢弃这次修改。
              </p>
              <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
                <button
                  className="cm-btn"
                  style={{ padding: "6px 14px", fontSize: 12 }}
                  onClick={() => setPendingNav(null)}
                >
                  取消
                </button>
                <button
                  className="cm-btn-danger-solid"
                  style={{ padding: "6px 14px", fontSize: 12 }}
                  onClick={() => {
                    const nav = pendingNav;
                    setPendingNav(null);
                    nav?.();
                  }}
                >
                  不保存继续
                </button>
                <button
                  className="cm-btn-accent"
                  style={{ padding: "6px 14px", fontSize: 12 }}
                  data-testid="scene-save-continue"
                  disabled={!canSave || busy}
                  onClick={saveAndContinue}
                >
                  保存并继续
                </button>
              </div>
            </div>
          </div>
        ) : null}

        {/* 删除节点的二次确认。 */}
        {pendingDelete ? (
          <div
            data-testid="scene-delete-dialog"
            style={{
              position: "fixed",
              inset: 0,
              zIndex: 1800,
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              background: "rgb(0 0 0 / 0.5)",
            }}
          >
            <div
              style={{
                background: "var(--background)",
                border: "1px solid var(--border)",
                borderRadius: 12,
                padding: "20px 24px",
                maxWidth: 380,
                color: "var(--foreground)",
                boxShadow: "0 12px 40px rgb(0 0 0 / 0.5)",
              }}
            >
              <p style={{ fontSize: 14, marginBottom: 4 }}>删除节点</p>
              <p style={{ fontSize: 12, color: "var(--muted-foreground)", marginBottom: 18 }}>
                节点「{pendingDelete.name}」及其子节点在保存后删除。节点或子节点上仍有角色时，删除会被拒绝；角色移到其他地点后可删除。
              </p>
              <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
                <button
                  className="cm-btn"
                  style={{ padding: "6px 14px", fontSize: 12 }}
                  onClick={() => setPendingDelete(null)}
                >
                  取消
                </button>
                <button
                  className="cm-btn-danger-solid"
                  style={{ padding: "6px 14px", fontSize: 12 }}
                  data-testid="scene-delete-confirm"
                  onClick={() => void confirmDelete()}
                >
                  删除
                </button>
              </div>
            </div>
          </div>
        ) : null}

        {/* 世界列表抽屉的遮罩与「收起」：只在手机上、且抽屉开着时存在。 */}
        <ManagerListChrome
          phone={listDrawer.phone}
          open={listDrawer.open}
          onClose={listDrawer.hide}
        />
      </div>
    </>
  );
}
