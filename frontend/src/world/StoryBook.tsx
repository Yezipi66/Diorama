import { useCallback, useEffect, useMemo, useState } from "react";
import { toast } from "sonner";
import {
  chapterLines,
  characterChapterLines,
  deleteChapter,
  listChapters,
  renameChapter,
  type ChapterDto,
  type ChapterLineDto,
} from "../api";
import { AvatarBadge } from "../character/AvatarBadge";
import { useSquareAvatarMap } from "../character/useSquareAvatar";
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
import { CreateChapterDialog, LEVEL_NAME, SummaryDialog, WriteMemoryDialog } from "./ChapterDialogs";
import { MemoryPanel, subtreeIds } from "./MemoryPanel";
import { SkeletonList } from "../components/skeleton/Skeleton";

/**
 * 故事书：一个世界的章 / 节 / 小节，各带摘要与出场角色。
 *
 * 摘要只给读者看，不进模型上下文。原文在摘要保存或记忆写入之后变过的章节标
 * 「原文已改动」，可以重写摘要、重新写入记忆（按来源更新，不是再写一遍）。
 *
 * 点出场角色的头像：看 TA 在本章节（含下级）里参与过的对话，以及出自这些章节的记忆。
 */
export function StoryBook({ sessionId, names }: { sessionId: string; names: Record<string, string> }) {
  const [chapters, setChapters] = useState<ChapterDto[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [lines, setLines] = useState<ChapterLineDto[] | null>(null);
  const [focus, setFocus] = useState<string | null>(null);
  const [focusLines, setFocusLines] = useState<ChapterLineDto[] | null>(null);
  const [summaryFor, setSummaryFor] = useState<{ chapter: ChapterDto; prefill: boolean } | null>(null);
  const [memoryFor, setMemoryFor] = useState<ChapterDto | null>(null);
  const [picking, setPicking] = useState<Set<string> | null>(null);
  const [creating, setCreating] = useState<string[] | null>(null);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState<ChapterDto | null>(null);

  const reload = useCallback(async () => {
    try {
      const rows = await listChapters(sessionId);
      setChapters(rows);
      setError(null);
      setSelected((prev) => (prev && rows.some((c) => c.id === prev) ? prev : (rows[0]?.id ?? null)));
    } catch (e) {
      setChapters([]);
      setError(String(e));
    }
  }, [sessionId]);

  useEffect(() => {
    setChapters(null);
    setSelected(null);
    void reload();
  }, [reload]);

  const chapter = chapters?.find((c) => c.id === selected) ?? null;

  useEffect(() => {
    setLines(null);
    setFocus(null);
    setPicking(null);
    setRenaming(null);
    if (!selected) return;
    let cancelled = false;
    void chapterLines(selected)
      .then((rows) => !cancelled && setLines(rows))
      .catch((e) => !cancelled && setError(String(e)));
    return () => {
      cancelled = true;
    };
  }, [selected, chapters]);

  const scope = useMemo(
    () => (chapter && chapters ? [...subtreeIds(chapters, chapter.id)] : []),
    [chapter, chapters],
  );

  useEffect(() => {
    setFocusLines(null);
    if (!focus || !chapter) return;
    let cancelled = false;
    void characterChapterLines(sessionId, focus, [chapter.id])
      .then((rows) => !cancelled && setFocusLines(rows))
      .catch((e) => !cancelled && setError(String(e)));
    return () => {
      cancelled = true;
    };
  }, [focus, chapter, sessionId]);

  const allCast = useMemo(() => [...new Set((chapters ?? []).flatMap((c) => c.cast))], [chapters]);
  const avatars = useSquareAvatarMap(allCast);
  const nameOf = (id: string) => names[id] ?? (id.startsWith("user_") ? "玩家" : id);
  const stale = (c: ChapterDto) => c.summary_stale || c.memory_stale;
  const childLevel = chapter && chapter.level < 3 ? ((chapter.level + 1) as 2 | 3) : null;

  return (
    <div className="flex h-full min-h-0 flex-col sm:flex-row" data-testid="story-book">
      {/* 目录 */}
      <nav
        aria-label="章节目录"
        className="flex max-h-[40dvh] shrink-0 flex-col overflow-y-auto border-b p-3 sm:max-h-none sm:w-64 sm:border-b-0 sm:border-r"
        style={{ borderColor: "var(--border-hairline)" }}
      >
        {chapters === null ? (
          <SkeletonList rows={4} testId="story-book-skeleton" className="flex flex-col gap-3 px-2 py-1.5" />
        ) : chapters.length === 0 ? (
          <p className="text-xs leading-relaxed text-muted-foreground">
            还没有章节。在对话里长按一条发言，选「多选」，勾好发言后点「建章节」。
          </p>
        ) : (
          chapters.map((c) => (
            <button
              key={c.id}
              type="button"
              data-slot="chapter-row"
              aria-current={c.id === selected}
              className="flex items-center gap-2 rounded-md py-1.5 pr-2 text-left text-sm hover:bg-accent"
              style={{
                paddingLeft: 8 + (c.level - 1) * 14,
                background: c.id === selected ? "var(--accent)" : undefined,
              }}
              onClick={() => setSelected(c.id)}
            >
              <span className="min-w-0 flex-1 truncate">{c.title || `未命名${LEVEL_NAME[c.level]}`}</span>
              {stale(c) ? (
                <span className="shrink-0 rounded-full border px-1.5 text-micro text-amber-500">原文已改动</span>
              ) : null}
            </button>
          ))
        )}
        {error ? <p className="mt-2 text-xs text-destructive">{error}</p> : null}
      </nav>

      {/* 正文 */}
      <section className="min-h-0 min-w-0 flex-1 overflow-y-auto p-4 sm:p-6">
        {!chapter ? null : (
          <div className="flex flex-col gap-4">
            <header className="flex flex-wrap items-center gap-2">
              <span className="rounded-full border px-2 text-caption text-muted-foreground">{LEVEL_NAME[chapter.level]}</span>
              {renaming !== null ? (
                <span className="flex items-center gap-2">
                  <input
                    aria-label="章节标题"
                    className="cm-input"
                    style={{ fontSize: "var(--text-sm)", padding: "3px 8px" }}
                    value={renaming}
                    onChange={(e) => setRenaming(e.target.value)}
                  />
                  <button
                    className="cm-btn-page"
                    disabled={renaming.trim() === ""}
                    onClick={async () => {
                      try {
                        await renameChapter(chapter.id, renaming.trim());
                        setRenaming(null);
                        await reload();
                      } catch (e) {
                        toast.error(String(e));
                      }
                    }}
                  >
                    保存
                  </button>
                  <button className="cm-btn-page" onClick={() => setRenaming(null)}>
                    取消
                  </button>
                </span>
              ) : (
                <h2 className="font-serif text-lg">{chapter.title}</h2>
              )}
              <div className="ml-auto flex flex-wrap gap-2">
                {renaming === null ? (
                  <button className="cm-btn-page" onClick={() => setRenaming(chapter.title)}>
                    改名
                  </button>
                ) : null}
                <button className="cm-btn-page" onClick={() => setConfirmDelete(chapter)}>
                  删除
                </button>
              </div>
            </header>

            {/* 出场角色 */}
            {chapter.cast.length > 0 ? (
              <div className="flex flex-wrap items-center gap-2" aria-label="出场角色">
                <span className="text-xs text-muted-foreground">出场</span>
                {chapter.cast.map((id) => (
                  <button
                    key={id}
                    type="button"
                    data-slot="cast-avatar"
                    aria-pressed={focus === id}
                    aria-label={`看${nameOf(id)}在本章的对话与记忆`}
                    title={nameOf(id)}
                    className="rounded-full"
                    style={{ outline: focus === id ? "2px solid var(--primary)" : undefined, outlineOffset: 2 }}
                    onClick={() => setFocus((prev) => (prev === id ? null : id))}
                  >
                    <AvatarBadge src={avatars[id]} name={nameOf(id)} size={28} />
                  </button>
                ))}
              </div>
            ) : null}

            {/* 摘要 */}
            <div className="cm-panel flex flex-col gap-2">
              <div className="flex items-center gap-2">
                <span className="text-xs text-muted-foreground">摘要</span>
                {chapter.summary_stale ? <span className="text-caption text-amber-500">摘要保存之后原文有改动</span> : null}
                <button
                  className="cm-btn-page ml-auto"
                  onClick={() =>
                    setSummaryFor({ chapter, prefill: chapter.summary.trim() === "" || chapter.summary_stale })
                  }
                >
                  {chapter.summary.trim() === "" ? "写摘要" : chapter.summary_stale ? "重写摘要" : "修改摘要"}
                </button>
              </div>
              <p className="whitespace-pre-wrap text-sm leading-relaxed">
                {chapter.summary.trim() === "" ? (
                  <span className="text-muted-foreground">还没有摘要。</span>
                ) : (
                  chapter.summary
                )}
              </p>
            </div>

            {/* 记忆 */}
            <div className="flex flex-wrap items-center gap-2">
              <button className="cm-btn-page" onClick={() => setMemoryFor(chapter)}>
                {chapter.has_memories ? "重新写入记忆" : "写入记忆"}
              </button>
              {chapter.memory_stale ? (
                <span className="text-caption text-amber-500">记忆写入之后原文有改动</span>
              ) : null}
              {childLevel ? (
                picking ? (
                  <>
                    <span className="text-xs text-muted-foreground">已勾 {picking.size} 条</span>
                    <button
                      className="cm-btn-page"
                      disabled={picking.size === 0}
                      onClick={() => {
                        setCreating([...picking]);
                        setPicking(null);
                      }}
                    >
                      用勾选的发言建{LEVEL_NAME[childLevel]}
                    </button>
                    <button className="cm-btn-page" onClick={() => setPicking(null)}>
                      取消
                    </button>
                  </>
                ) : (
                  <button className="cm-btn-page" onClick={() => setPicking(new Set())}>
                    新建{LEVEL_NAME[childLevel]}
                  </button>
                )
              ) : null}
            </div>

            {/* 点了角色：TA 参与过的对话 + 出自本章的记忆 */}
            {focus ? (
              <div className="flex flex-col gap-3" data-slot="cast-focus">
                <p className="text-xs text-muted-foreground">
                  {nameOf(focus)}在「{chapter.title}」里参与过的对话
                </p>
                {focusLines === null ? (
                  <SkeletonList rows={3} className="flex flex-col gap-2" />
                ) : focusLines.length === 0 ? (
                  <p className="text-xs text-muted-foreground">本章里没有TA参与的对话。</p>
                ) : (
                  <ol className="flex flex-col gap-1.5">
                    {focusLines.map((l) => (
                      <li
                        key={l.turn_id}
                        className="text-sm leading-relaxed"
                        style={{ fontWeight: l.speaker === focus ? 600 : undefined }}
                      >
                        <span className="text-muted-foreground">{l.name ?? nameOf(l.speaker)}：</span>
                        {l.body}
                      </li>
                    ))}
                  </ol>
                )}
                {!focus.startsWith("user_") ? (
                  <MemoryPanel sessionId={sessionId} characterId={focus} chapters={scope} />
                ) : null}
              </div>
            ) : null}

            {/* 原文 */}
            <div className="flex flex-col gap-1.5">
              <span className="text-xs text-muted-foreground">原文</span>
              {lines === null ? (
                <SkeletonList rows={4} testId="chapter-lines-skeleton" className="flex flex-col gap-2" />
              ) : lines.length === 0 ? (
                <p className="text-xs text-muted-foreground">本章的发言都已撤回。</p>
              ) : (
                <ol className="flex flex-col gap-1.5">
                  {lines.map((l) => (
                    <li key={l.turn_id} className="flex items-start gap-2 text-sm leading-relaxed">
                      {picking ? (
                        <input
                          type="checkbox"
                          aria-label="勾选发言"
                          className="mt-1.5"
                          checked={picking.has(l.turn_id)}
                          onChange={() =>
                            setPicking((prev) => {
                              const next = new Set(prev ?? []);
                              if (next.has(l.turn_id)) next.delete(l.turn_id);
                              else next.add(l.turn_id);
                              return next;
                            })
                          }
                        />
                      ) : null}
                      <span>
                        <span className="text-muted-foreground">{l.name ?? nameOf(l.speaker)}：</span>
                        {l.body}
                      </span>
                    </li>
                  ))}
                </ol>
              )}
            </div>
          </div>
        )}
      </section>

      {summaryFor ? (
        <SummaryDialog
          chapter={summaryFor.chapter}
          prefill={summaryFor.prefill}
          onClose={() => setSummaryFor(null)}
          onSaved={() => {
            setSummaryFor(null);
            void reload();
          }}
        />
      ) : null}
      {memoryFor ? (
        <WriteMemoryDialog
          chapter={memoryFor}
          names={names}
          onClose={() => setMemoryFor(null)}
          onDone={() => {
            setMemoryFor(null);
            void reload();
          }}
        />
      ) : null}
      {creating ? (
        <CreateChapterDialog
          sessionId={sessionId}
          turnIds={creating}
          initialLevel={childLevel ?? undefined}
          initialParent={chapter?.id}
          onClose={() => setCreating(null)}
          onCreated={(made) => {
            setCreating(null);
            void reload().then(() => setSelected(made.id));
            setSummaryFor({ chapter: made, prefill: true });
          }}
        />
      ) : null}
      <AlertDialog open={confirmDelete !== null} onOpenChange={(open) => !open && setConfirmDelete(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>删除「{confirmDelete?.title}」</AlertDialogTitle>
            <AlertDialogDescription>
              章节和下级章节一并删除；发言原文与已写入的记忆保留，只断开与本章的来源关系。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>取消</AlertDialogCancel>
            <AlertDialogAction
              onClick={async () => {
                const target = confirmDelete;
                setConfirmDelete(null);
                if (!target) return;
                try {
                  await deleteChapter(target.id);
                  toast.success("章节已删除");
                  await reload();
                } catch (e) {
                  toast.error(String(e));
                }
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
