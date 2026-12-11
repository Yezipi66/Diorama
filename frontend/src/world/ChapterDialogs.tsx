import { useEffect, useMemo, useState } from "react";
import { toast } from "sonner";
import { Button } from "../components/ui/button";
import { Textarea } from "../components/ui/textarea";
import { Input } from "../components/ui/input";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "../components/ui/dialog";
import {
  createChapter,
  draftChapterSummary,
  draftUnifiedMemories,
  listChapters,
  saveChapterSummary,
  saveUnifiedMemories,
  draftChapterEach,
  saveChapterEach,
  type ChapterDto,
  type EachDraftItemDto,
  type ChapterLevel,
  type UnifiedDraftDto,
} from "../api";

/** 层级的叫法。 */
export const LEVEL_NAME: Record<ChapterLevel, string> = { 1: "章", 2: "节", 3: "小节" };

/** 玩家没有记忆：写入记忆时从出场角色里去掉。 */
export function isPlayer(id: string): boolean {
  return id.startsWith("user_");
}

/**
 * 能挂这组发言的上级：恰好高一级、且包含全部所选发言的章节。
 *
 * 不许跳级：节只能挂在章下，小节只能挂在节下。
 */
export function parentsFor(chapters: ChapterDto[], level: ChapterLevel, turnIds: string[]): ChapterDto[] {
  if (level === 1) return [];
  return chapters.filter(
    (c) => c.level === level - 1 && turnIds.every((t) => c.turn_ids.includes(t)),
  );
}

/** 同一级里已被别的章节占用的发言。 */
export function takenAt(chapters: ChapterDto[], level: ChapterLevel, turnIds: string[]): string[] {
  const taken = new Set(chapters.filter((c) => c.level === level).flatMap((c) => c.turn_ids));
  return turnIds.filter((t) => taken.has(t));
}

// ── 用多选的发言建章节 ───────────────────────────────────────────────

export function CreateChapterDialog({
  sessionId,
  turnIds,
  initialLevel,
  initialParent,
  onClose,
  onCreated,
}: {
  sessionId: string;
  turnIds: string[];
  initialLevel?: ChapterLevel;
  initialParent?: string;
  onClose: () => void;
  onCreated: (chapter: ChapterDto) => void;
}) {
  const [chapters, setChapters] = useState<ChapterDto[] | null>(null);
  const [level, setLevel] = useState<ChapterLevel>(initialLevel ?? 1);
  const [parent, setParent] = useState("");
  const [title, setTitle] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    void listChapters(sessionId)
      .then((rows) => !cancelled && setChapters(rows))
      .catch((e) => !cancelled && setError(`读取章节失败：${String(e)}`));
    return () => {
      cancelled = true;
    };
  }, [sessionId]);

  const parents = useMemo(() => (chapters ? parentsFor(chapters, level, turnIds) : []), [chapters, level, turnIds]);
  const clash = useMemo(() => (chapters ? takenAt(chapters, level, turnIds) : []), [chapters, level, turnIds]);

  useEffect(() => {
    const preferred = parents.find((p) => p.id === initialParent);
    setParent(preferred?.id ?? parents[0]?.id ?? "");
  }, [parents, initialParent]);

  useEffect(() => {
    if (!chapters) return;
    const count = chapters.filter((c) => c.level === level && (level === 1 || c.parent === parent)).length;
    setTitle(`第${count + 1}${LEVEL_NAME[level]}`);
  }, [chapters, level, parent]);

  const blocked =
    !chapters ||
    turnIds.length === 0 ||
    title.trim() === "" ||
    clash.length > 0 ||
    (level > 1 && parent === "");

  return (
    <Dialog open onOpenChange={(open) => !open && !busy && onClose()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>用所选的 {turnIds.length} 条发言建章节</DialogTitle>
          <DialogDescription>
            所选发言可以不连续。节放在章里，小节放在节里，层级不可跳过。
          </DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-3 text-sm">
          <div className="flex gap-2" role="radiogroup" aria-label="层级">
            {([1, 2, 3] as ChapterLevel[]).map((l) => (
              <Button
                key={l}
                size="sm"
                variant={level === l ? "default" : "outline"}
                role="radio"
                aria-checked={level === l}
                onClick={() => setLevel(l)}
              >
                {LEVEL_NAME[l]}
              </Button>
            ))}
          </div>
          {level > 1 ? (
            parents.length > 0 ? (
              <label className="flex items-center gap-2">
                <span className="shrink-0 text-muted-foreground">放在</span>
                <select
                  aria-label="上级章节"
                  className="min-w-0 flex-1 rounded-md border bg-background px-2 py-1"
                  value={parent}
                  onChange={(e) => setParent(e.target.value)}
                >
                  {parents.map((p) => (
                    <option key={p.id} value={p.id}>
                      {p.title}
                    </option>
                  ))}
                </select>
              </label>
            ) : (
              <p className="text-xs text-muted-foreground">
                所选发言没有全部落在同一{LEVEL_NAME[(level - 1) as ChapterLevel]}里，先建{LEVEL_NAME[(level - 1) as ChapterLevel]}。
              </p>
            )
          ) : null}
          <Input aria-label="标题" value={title} onChange={(e) => setTitle(e.target.value)} />
          {clash.length > 0 ? (
            <p className="text-xs text-destructive">
              其中 {clash.length} 条已经属于另一{LEVEL_NAME[level]}，同一层级的章节互不重叠。
            </p>
          ) : null}
          {error ? <p className="text-xs text-destructive">{error}</p> : null}
        </div>
        <DialogFooter>
          <Button variant="ghost" onClick={onClose} disabled={busy}>
            取消
          </Button>
          <Button
            disabled={blocked || busy}
            onClick={async () => {
              setBusy(true);
              setError(null);
              try {
                const id = await createChapter(sessionId, level, level === 1 ? "" : parent, title.trim(), turnIds);
                const rows = await listChapters(sessionId);
                const made = rows.find((c) => c.id === id);
                if (made) onCreated(made);
                else onClose();
              } catch (e) {
                setError(`建章节失败：${String(e)}`);
                setBusy(false);
              }
            }}
          >
            建立
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

// ── 摘要：AI 预填，用户确认后保存 ─────────────────────────────────────

export function SummaryDialog({
  chapter,
  prefill,
  onClose,
  onSaved,
}: {
  chapter: ChapterDto;
  /** 打开时就让 AI 预填（没写过摘要、或原文已改动时）。 */
  prefill: boolean;
  onClose: () => void;
  onSaved: () => void;
}) {
  const [value, setValue] = useState(chapter.summary);
  const [drafting, setDrafting] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const draft = async () => {
    setDrafting(true);
    setError(null);
    try {
      setValue(await draftChapterSummary(chapter.id));
    } catch (e) {
      setError(`预填失败：${String(e)}`);
    } finally {
      setDrafting(false);
    }
  };

  useEffect(() => {
    if (prefill) void draft();
    // 只在打开时预填一次。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <Dialog open onOpenChange={(open) => !open && !saving && onClose()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>「{chapter.title}」的摘要</DialogTitle>
          <DialogDescription>摘要只给读者看，收进故事书，不会进入模型的上下文。确认后才保存。</DialogDescription>
        </DialogHeader>
        <Textarea
          aria-label="摘要"
          value={value}
          placeholder={drafting ? "正在预填摘要…" : "写下这一段发生的事"}
          disabled={drafting}
          onChange={(e) => setValue(e.target.value)}
          rows={8}
          className="max-h-[50dvh]"
        />
        {error ? <p className="text-xs text-destructive">{error}</p> : null}
        <DialogFooter>
          <Button variant="outline" onClick={() => void draft()} disabled={drafting || saving}>
            {drafting ? "预填中…" : "AI 预填"}
          </Button>
          <Button variant="ghost" onClick={onClose} disabled={saving}>
            取消
          </Button>
          <Button
            disabled={drafting || saving || value.trim() === ""}
            onClick={async () => {
              setSaving(true);
              setError(null);
              try {
                await saveChapterSummary(chapter.id, value.trim());
                toast.success("摘要已保存");
                onSaved();
              } catch (e) {
                setError(`保存失败：${String(e)}`);
                setSaving(false);
              }
            }}
          >
            保存
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

// ── 写入记忆：分视角 / 统一 ───────────────────────────────────────────

type Mode = "each" | "unified";

/** 分视角预填的一组（一个角色），每条可改、可不保存。 */
interface EachGroup {
  character_id: string;
  name: string | null;
  items: (EachDraftItemDto & { keep: boolean })[];
}

export function WriteMemoryDialog({
  chapter,
  names,
  onClose,
  onDone,
}: {
  chapter: ChapterDto;
  /** 角色 id → 名字。 */
  names: Record<string, string>;
  onClose: () => void;
  onDone: () => void;
}) {
  const candidates = chapter.cast.filter((id) => !isPlayer(id));
  const [chosen, setChosen] = useState<Set<string>>(new Set(candidates));
  const [mode, setMode] = useState<Mode>("each");
  const [includePrivate, setIncludePrivate] = useState(false);
  const [drafts, setDrafts] = useState<UnifiedDraftDto[] | null>(null);
  const [eachDrafts, setEachDrafts] = useState<EachGroup[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const again = chapter.has_memories;
  const label = (id: string) => names[id] ?? id;

  const toggle = (id: string) => {
    setChosen((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
    setDrafts(null);
    setEachDrafts(null);
  };

  const report = (rows: { created: string[]; updated: string[] }[]) => {
    const created = rows.reduce((n, r) => n + r.created.length, 0);
    const updated = rows.reduce((n, r) => n + r.updated.length, 0);
    toast.success(`记忆已写入：新增 ${created} 条，更新 ${updated} 条`);
  };

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog open onOpenChange={(open) => !open && !busy && onClose()}>
      <DialogContent className="max-h-[90dvh] overflow-y-auto">
        <DialogHeader>
          <DialogTitle>{again ? "重新写入记忆" : "写入记忆"}：{chapter.title}</DialogTitle>
          <DialogDescription>
            {again
              ? "按来源找到上次从本章写出的记忆并更新，不会重复写一遍。"
              : "写入前先核对相似的旧记忆，相似的优先更新。"}
          </DialogDescription>
        </DialogHeader>

        <div className="flex flex-col gap-3 text-sm">
          <fieldset className="flex flex-wrap gap-2">
            <legend className="mb-1 text-xs text-muted-foreground">写给</legend>
            {candidates.length === 0 ? (
              <p className="text-xs text-muted-foreground">本章没有出场角色。</p>
            ) : (
              candidates.map((id) => (
                <label key={id} className="flex items-center gap-1.5 rounded-md border px-2 py-1">
                  <input type="checkbox" checked={chosen.has(id)} onChange={() => toggle(id)} />
                  {label(id)}
                </label>
              ))
            )}
          </fieldset>

          <div className="flex gap-2" role="radiogroup" aria-label="写入方式">
            <Button
              size="sm"
              role="radio"
              aria-checked={mode === "each"}
              variant={mode === "each" ? "default" : "outline"}
              onClick={() => {
                setMode("each");
                setDrafts(null);
              }}
            >
              分视角写入
            </Button>
            <Button
              size="sm"
              role="radio"
              aria-checked={mode === "unified"}
              variant={mode === "unified" ? "default" : "outline"}
              onClick={() => {
                setMode("unified");
                setEachDrafts(null);
              }}
            >
              统一写入
            </Button>
          </div>
          <p className="text-xs text-muted-foreground">
            {mode === "each"
              ? "每个角色只记下自己看到、听到的部分，允许误解。AI 预填，确认后保存。"
              : "上帝视角：每个角色得到一条完整的记忆，包括不在场时发生的事。AI 预填，确认后保存。统一记忆带有专门标记，可以批量管理。"}
          </p>

          {mode === "unified" ? (
            <label className="flex items-center gap-2 text-xs">
              <input
                type="checkbox"
                checked={includePrivate}
                onChange={(e) => {
                  setIncludePrivate(e.target.checked);
                  setDrafts(null);
                }}
              />
              包含心声与私语
            </label>
          ) : null}

          {mode === "each" && eachDrafts ? (
            <div className="flex flex-col gap-4">
              {eachDrafts.map((g, gi) => (
                <div key={g.character_id} className="flex flex-col gap-2">
                  <span className="text-xs font-medium">{g.name ?? label(g.character_id)}</span>
                  {g.items.length === 0 ? (
                    <p className="text-xs text-muted-foreground">本章没有值得记下的新内容。</p>
                  ) : (
                    g.items.map((item, ii) => {
                      const patch = (next: Partial<EachGroup["items"][number]>) =>
                        setEachDrafts((prev) =>
                          prev
                            ? prev.map((x, a) =>
                                a === gi
                                  ? { ...x, items: x.items.map((y, b) => (b === ii ? { ...y, ...next } : y)) }
                                  : x,
                              )
                            : prev,
                        );
                      return (
                        <div key={ii} className="flex flex-col gap-1 rounded-md border p-2">
                          <label className="flex items-center gap-2 text-xs text-muted-foreground">
                            <input
                              type="checkbox"
                              checked={item.keep}
                              onChange={(e) => patch({ keep: e.target.checked })}
                            />
                            {item.target_memory_id ? "更新旧记忆" : "新写一条"}
                          </label>
                          {item.target_body ? (
                            <p className="text-xs text-muted-foreground line-through">{item.target_body}</p>
                          ) : null}
                          <Textarea
                            aria-label={`${g.name ?? label(g.character_id)}的记忆 ${ii + 1}`}
                            value={item.body}
                            rows={3}
                            disabled={!item.keep}
                            onChange={(e) => patch({ body: e.target.value })}
                          />
                        </div>
                      );
                    })
                  )}
                </div>
              ))}
            </div>
          ) : null}

          {mode === "unified" && drafts ? (
            <div className="flex flex-col gap-3">
              {drafts.map((d, i) => (
                <label key={d.character_id} className="flex flex-col gap-1">
                  <span className="text-xs text-muted-foreground">
                    {d.name ?? d.character_id} · {d.updates_existing ? "更新已有的统一记忆" : "新写一条"}
                  </span>
                  <Textarea
                    aria-label={`${d.name ?? d.character_id}的统一记忆`}
                    value={d.body}
                    rows={5}
                    onChange={(e) =>
                      setDrafts((prev) =>
                        prev ? prev.map((x, j) => (j === i ? { ...x, body: e.target.value } : x)) : prev,
                      )
                    }
                  />
                </label>
              ))}
            </div>
          ) : null}

          {error ? <p className="text-xs text-destructive">{error}</p> : null}
        </div>

        <DialogFooter>
          <Button variant="ghost" onClick={onClose} disabled={busy}>
            取消
          </Button>
          {mode === "each" ? (
            eachDrafts === null ? (
              <Button
                disabled={busy || chosen.size === 0}
                onClick={() =>
                  void run(async () => {
                    const rows = await draftChapterEach(chapter.id, [...chosen]);
                    setEachDrafts(
                      rows.map((r) => ({ ...r, items: r.items.map((it) => ({ ...it, keep: true })) })),
                    );
                  })
                }
              >
                {busy ? "预填中…" : "AI 预填"}
              </Button>
            ) : (
              <Button
                disabled={busy || eachDrafts.every((g) => g.items.every((it) => !it.keep || it.body.trim() === ""))}
                onClick={() =>
                  void run(async () => {
                    report(
                      await saveChapterEach(
                        chapter.id,
                        eachDrafts.flatMap((g) =>
                          g.items
                            .filter((it) => it.keep && it.body.trim() !== "")
                            .map((it) => ({
                              character_id: g.character_id,
                              body: it.body.trim(),
                              target_memory_id: it.target_memory_id,
                              cite_turn_ids: it.cite_turn_ids,
                            })),
                        ),
                      ),
                    );
                    onDone();
                  })
                }
              >
                {busy ? "保存中…" : again ? "重新写入" : "保存"}
              </Button>
            )
          ) : drafts === null ? (
            <Button
              disabled={busy || chosen.size === 0}
              onClick={() =>
                void run(async () => {
                  setDrafts(await draftUnifiedMemories(chapter.id, [...chosen], includePrivate));
                })
              }
            >
              {busy ? "预填中…" : "AI 预填"}
            </Button>
          ) : (
            <Button
              disabled={busy || drafts.some((d) => d.body.trim() === "")}
              onClick={() =>
                void run(async () => {
                  report(
                    await saveUnifiedMemories(
                      chapter.id,
                      drafts.map((d) => ({ character_id: d.character_id, body: d.body.trim() })),
                      includePrivate,
                    ),
                  );
                  onDone();
                })
              }
            >
              {busy ? "保存中…" : "保存"}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
