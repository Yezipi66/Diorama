import { useCallback, useEffect, useMemo, useState } from "react";
import { selectedMemoriesCopy } from "../uiCopy";
import { toast } from "sonner";
import {
  addMemory,
  chapterMemorySources,
  deleteMemory,
  deleteUnifiedMemories,
  getMemories,
  listChapters,
  updateMemory,
  type ChapterDto,
  type ChapterMemorySourceDto,
} from "../api";
import type { MemoryDto } from "../types/MemoryDto";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "../components/ui/alert-dialog";
import { SkeletonList } from "../components/skeleton/Skeleton";

function SectionTitle({ children }: { children: React.ReactNode }) {
  return (
    <div
      style={{
        fontSize: "var(--text-micro)",
        fontWeight: 600,
        letterSpacing: "0.09em",
        textTransform: "uppercase",
        color: "var(--subtle-foreground)",
        marginBottom: 8,
      }}
    >
      {children}
    </div>
  );
}

/** 筛选：全部 / 只看统一记忆 / 某一章（含下级）。 */
type Filter = { kind: "all" } | { kind: "unified" } | { kind: "chapter"; id: string };

/** 一个章节与它全部下级的 id。 */
export function subtreeIds(chapters: ChapterDto[], root: string): Set<string> {
  const out = new Set([root]);
  let grew = true;
  while (grew) {
    grew = false;
    for (const c of chapters) {
      if (out.has(c.parent) && !out.has(c.id)) {
        out.add(c.id);
        grew = true;
      }
    }
  }
  return out;
}

/**
 * 这个角色在**某个世界**里的记忆：看、改、删、手动加。
 *
 * 记忆依赖世界（同一个角色换一个世界就是另一套记忆）。改是追加修订，删是软删，
 * 两者都留在审计里。出自章节的记忆标出来源；统一写入的记忆带专门标记，只有
 * 它们可以多选、批量删除。
 *
 * `chapters` 给了就只列出自这些章节（含下级）的记忆（故事书里点角色时用）。
 */
export function MemoryPanel({
  sessionId,
  characterId,
  chapters: onlyChapters,
}: {
  sessionId: string;
  characterId: string;
  chapters?: string[];
}) {
  const [items, setItems] = useState<MemoryDto[] | null>(null);
  const [sources, setSources] = useState<ChapterMemorySourceDto[]>([]);
  const [chapterList, setChapterList] = useState<ChapterDto[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const [adding, setAdding] = useState("");
  const [busy, setBusy] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState<MemoryDto | null>(null);
  const [confirmBatch, setConfirmBatch] = useState(false);
  const [filter, setFilter] = useState<Filter>({ kind: "all" });
  const [picked, setPicked] = useState<Set<string>>(new Set());

  const load = useCallback(async () => {
    try {
      const [memories, links, chapters] = await Promise.all([
        getMemories(characterId, sessionId),
        // 读不到来源不挡记忆本身：来源只是标签。
        Promise.resolve()
          .then(() => chapterMemorySources(sessionId, characterId))
          .then((rows) => rows ?? [])
          .catch(() => [] as ChapterMemorySourceDto[]),
        Promise.resolve()
          .then(() => listChapters(sessionId))
          .then((rows) => rows ?? [])
          .catch(() => [] as ChapterDto[]),
      ]);
      setItems(memories);
      setSources(links);
      setChapterList(chapters);
      setError(null);
    } catch (e) {
      setItems([]);
      setError(String(e));
    }
  }, [characterId, sessionId]);

  useEffect(() => {
    setItems(null);
    setEditingId(null);
    setPicked(new Set());
    void load();
  }, [load]);

  const sourceOf = useMemo(() => new Map(sources.map((s) => [s.memory_id, s])), [sources]);
  const titleOf = useMemo(() => new Map(chapterList.map((c) => [c.id, c.title])), [chapterList]);

  const visible = useMemo(() => {
    if (!items) return null;
    let rows = items;
    if (onlyChapters && onlyChapters.length > 0) {
      const allowed = new Set(onlyChapters.flatMap((id) => [...subtreeIds(chapterList, id)]));
      rows = rows.filter((m) => {
        const s = sourceOf.get(m.id);
        return s !== undefined && allowed.has(s.chapter_id);
      });
    }
    if (filter.kind === "unified") rows = rows.filter((m) => sourceOf.get(m.id)?.mode === "unified");
    if (filter.kind === "chapter") {
      const allowed = subtreeIds(chapterList, filter.id);
      rows = rows.filter((m) => {
        const s = sourceOf.get(m.id);
        return s !== undefined && allowed.has(s.chapter_id);
      });
    }
    return rows;
  }, [items, onlyChapters, filter, sourceOf, chapterList]);

  const run = async (action: () => Promise<unknown>, done: string) => {
    setBusy(true);
    try {
      await action();
      toast.success(done);
      await load();
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  };

  const filterValue = filter.kind === "chapter" ? `chapter:${filter.id}` : filter.kind;

  return (
    <div data-slot="memory-panel">
      <SectionTitle>记忆{visible ? `（${visible.length}）` : ""}</SectionTitle>
      <div className="cm-panel flex flex-col gap-[10px]" >
        {sources.length > 0 ? (
          <div className="flex items-center gap-2 text-xs" >
            <span className="text-muted-foreground" >筛选</span>
            <select
              aria-label="筛选记忆"
              className="cm-input"
              style={{ fontSize: "var(--text-xs)", padding: "3px 8px" }}
              value={filterValue}
              onChange={(e) => {
                const v = e.target.value;
                setPicked(new Set());
                if (v === "all" || v === "unified") setFilter({ kind: v });
                else setFilter({ kind: "chapter", id: v.slice("chapter:".length) });
              }}
            >
              <option value="all">全部记忆</option>
              <option value="unified">只看统一记忆</option>
              {chapterList.map((c) => (
                <option key={c.id} value={`chapter:${c.id}`}>
                  出自「{c.title}」
                </option>
              ))}
            </select>
          </div>
        ) : null}

        {picked.size > 0 ? (
          <div
            data-slot="memory-batch-bar"
            style={{
              display: "flex",
              alignItems: "center",
              gap: 8,
              fontSize: "var(--text-xs)",
              overflowX: "auto",
            }}
          >
            <span className="shrink-0 whitespace-nowrap text-muted-foreground">
              {selectedMemoriesCopy(picked.size)}
            </span>
            <button
              className="cm-btn shrink-0 whitespace-nowrap"
              style={{ padding: "4px 10px", fontSize: "var(--text-xs)" }}
              onClick={() => setPicked(new Set())}
            >
              取消选择
            </button>
            <button
              className="cm-btn shrink-0 whitespace-nowrap"
              style={{ padding: "4px 10px", fontSize: "var(--text-xs)" }}
              disabled={busy}
              onClick={() => setConfirmBatch(true)}
            >
              删除所选
            </button>
          </div>
        ) : null}

        {error ? <p className="text-xs text-destructive" >读取记忆失败：{error}</p> : null}
        {visible === null ? (
          <SkeletonList rows={3} lines={2} testId="memory-skeleton" className="flex flex-col gap-3" />
        ) : visible.length === 0 && !error ? (
          <p className="text-xs text-muted-foreground" >
            {items && items.length > 0 ? "没有符合筛选的记忆。" : "当前世界里还没有TA的记忆。"}
          </p>
        ) : (
          <ul className="flex flex-col gap-2" >
            {visible.map((m) => {
              const src = sourceOf.get(m.id);
              const unified = src?.mode === "unified";
              return (
                <li className="flex flex-col gap-[6px]" key={m.id} data-testid="memory-item" >
                  {editingId === m.id ? (
                    <>
                      <textarea
                        aria-label="编辑记忆"
                        className="cm-input"
                        value={draft}
                        onChange={(e) => setDraft(e.target.value)}
                        rows={3}
                        style={{ fontSize: "var(--text-body)", padding: "6px 10px", resize: "vertical" }}
                      />
                      <div className="flex gap-[6px] justify-end" >
                        <button className="cm-btn" style={{ padding: "4px 10px", fontSize: "var(--text-xs)" }} onClick={() => setEditingId(null)}>
                          取消
                        </button>
                        <button
                          className="cm-btn-accent"
                          style={{ padding: "4px 10px", fontSize: "var(--text-xs)" }}
                          disabled={busy || draft.trim() === "" || draft.trim() === m.content}
                          onClick={() =>
                            void run(async () => {
                              await updateMemory(m.id, draft.trim());
                              setEditingId(null);
                            }, "记忆已修改")
                          }
                        >
                          保存
                        </button>
                      </div>
                    </>
                  ) : (
                    <div className="flex items-start gap-2" >
                      {unified ? (
                        <input
                          type="checkbox"
                          aria-label="选中统一记忆"
                          style={{ marginTop: 4 }}
                          checked={picked.has(m.id)}
                          onChange={() =>
                            setPicked((prev) => {
                              const next = new Set(prev);
                              if (next.has(m.id)) next.delete(m.id);
                              else next.add(m.id);
                              return next;
                            })
                          }
                        />
                      ) : null}
                      <div className="flex-1 min-w-0" >
                        <p style={{ fontSize: "var(--text-body)", lineHeight: 1.6, whiteSpace: "pre-wrap", wordBreak: "break-word" }}>
                          {m.content}
                          {m.category ? (
                            <span className="ml-[6px] text-caption text-muted-foreground" >· {m.category}</span>
                          ) : null}
                        </p>
                        {src ? (
                          <p className="text-caption text-muted-foreground mt-[2px]" data-slot="memory-source" >
                            出自「{titleOf.get(src.chapter_id) ?? "已删除的章节"}」 ·{" "}
                            {unified ? (src.include_private ? "统一写入，含心声" : "统一写入") : "分视角写入"}
                          </p>
                        ) : null}
                      </div>
                      <button
                        aria-label="修改记忆"
                        className="cm-btn shrink-0"
                        style={{ padding: "4px 8px", fontSize: "var(--text-xs)" }}
                        onClick={() => {
                          setEditingId(m.id);
                          setDraft(m.content);
                        }}
                      >
                        修改
                      </button>
                      <button
                        aria-label="删除记忆"
                        className="cm-btn shrink-0"
                        style={{ padding: "4px 8px", fontSize: "var(--text-xs)" }}
                        onClick={() => setConfirmDelete(m)}
                      >
                        删除
                      </button>
                    </div>
                  )}
                </li>
              );
            })}
          </ul>
        )}
        {onlyChapters ? null : (
          <div className="flex gap-[6px] items-end" >
            <textarea
              aria-label="新记忆"
              className="cm-input"
              placeholder="手动加一条记忆"
              value={adding}
              onChange={(e) => setAdding(e.target.value)}
              rows={2}
              style={{ flex: 1, fontSize: "var(--text-body)", padding: "6px 10px", resize: "vertical" }}
            />
            <button
              className="cm-btn-accent shrink-0"
              style={{ padding: "6px 12px", fontSize: "var(--text-xs)" }}
              disabled={busy || adding.trim() === ""}
              onClick={() =>
                void run(async () => {
                  await addMemory(characterId, adding.trim(), sessionId);
                  setAdding("");
                }, "记忆已添加")
              }
            >
              添加
            </button>
          </div>
        )}
      </div>
      <AlertDialog open={confirmDelete !== null} onOpenChange={(open) => !open && setConfirmDelete(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>删除记忆</AlertDialogTitle>
            <AlertDialogDescription>{confirmDelete?.content}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>取消</AlertDialogCancel>
            <AlertDialogAction
              onClick={() => {
                const target = confirmDelete;
                setConfirmDelete(null);
                if (target) void run(() => deleteMemory(target.id), "记忆已删除");
              }}
            >
              删除
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
      <AlertDialog open={confirmBatch} onOpenChange={(open) => !open && setConfirmBatch(false)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>删除 {picked.size} 条统一记忆</AlertDialogTitle>
            <AlertDialogDescription>删除后召回不再使用所选记忆，审计记录保留。</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>取消</AlertDialogCancel>
            <AlertDialogAction
              onClick={() => {
                const ids = [...picked];
                setConfirmBatch(false);
                void run(async () => {
                  await deleteUnifiedMemories(sessionId, ids);
                  setPicked(new Set());
                }, `已删除 ${ids.length} 条统一记忆`);
              }}
            >
              删除
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
