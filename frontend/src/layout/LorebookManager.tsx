import { useEffect, useRef, useState } from "react";
import { MANAGER_TOKENS_CSS } from "./managerTokens";
import { BookOpen, ChevronDown, ChevronRight, FileText, Plus, Save } from "lucide-react";
import { AlertDialog } from "radix-ui";
import { armWorldReplay, getWorldLorebook, listSessions, revertWorldLorebook, saveWorldLorebook, setWorldEntryEnabled,
  type SessionSummaryDto, type WorldChapterInputDto, type WorldViewDto } from "../api";
import { SessionListColumn } from "./SessionListColumn";
import { useBackGuard } from "./useBackGuard";
import { ManagerListChrome, ManagerListToggle, usePhoneListDrawer } from "./phoneListDrawer";

export interface LorebookManagerProps {
  /**
   * 当前在跑的会话 id（左列「当前」徽章；打开时默认选它）。
   *
   * 设定集**按世界分开**：左列是选择器，点一行 = 右栏换那个世界的设定集。
   * 「选中」与「当前」是两件事：前者是「在编辑谁」，后者是「哪个在跑」。
   */
  sessionId?: string | null;
  onClose: () => void;
}

/**
 * 异常 → 界面文字。
 *
 * 后端失败给的是可展示的中文串；`Error` 只取 `message`，不把 `Error: ` 前缀
 * 摊给用户（`String(e)` 会带上它）。
 */
function failureText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

const CSS_VARS = `
${MANAGER_TOKENS_CSS}
.lb-root {
  background: var(--background); color: var(--foreground); font-size: 12px;
}
.lb-root button { cursor: pointer; }
.lb-root button:disabled { cursor: default; opacity: .45; }
.lb-root button:focus-visible, .lb-root input:focus-visible, .lb-root textarea:focus-visible {
  outline: 1px solid var(--primary); outline-offset: 2px;
}
.lb-tree-row { border-left: 2px solid transparent; }
.lb-tree-row:hover { background: var(--accent); }
.lb-tree-row[data-active="true"] { background: var(--accent); border-left-color: var(--primary); }
`;

type DraftEntry = { key: string; id: string; name: string; content: string; keys: string[]; keysText: string };
type DraftChapter = { key: string; id: string; title: string; entries: DraftEntry[] };
type Selection = { chapterKey: string; entryKey: string | null } | null;

function makeDraft(view: WorldViewDto): DraftChapter[] {
  return view.chapters.map((chapter) => ({
    key: chapter.id, id: chapter.id, title: chapter.title,
    entries: chapter.entries.map((entry) => ({
      key: entry.id, id: entry.id, name: entry.name, content: entry.content,
      keys: entry.keys,
      keysText: entry.keys.join("\n"),
    })),
  }));
}

function toInput(chapters: DraftChapter[]): WorldChapterInputDto[] {
  return chapters.map((chapter) => ({
    id: chapter.id, title: chapter.title,
    entries: chapter.entries.map((entry) => ({
      id: entry.id, name: entry.name, content: entry.content,
      // 未编辑时保留原始数组，避免整树保存重写含换行或空白的关键词。
      keys: entry.keysText === entry.keys.join("\n")
        ? entry.keys
        : entry.keysText.split("\n").map((key) => key.trim()).filter(Boolean),
    })),
  }));
}

export function LorebookManager({ sessionId, onClose }: LorebookManagerProps) {
  // 左列选中的世界。打开时默认当前在跑的那个；没有的话等清单回来取第一个。
  const [selectedSession, setSelectedSession] = useState<string | null>(sessionId ?? null);
  const [view, setView] = useState<WorldViewDto | null>(null);
  const [draft, setDraft] = useState<DraftChapter[]>([]);
  const [baseline, setBaseline] = useState("[]");
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const [needsReload, setNeedsReload] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [reason, setReason] = useState("");
  const [mode, setMode] = useState<"current" | "history">("current");
  const [selectedVersion, setSelectedVersion] = useState<number | null>(null);
  const [revertReason, setRevertReason] = useState("");
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());
  const [selection, setSelection] = useState<Selection>(null);
  // tone 决定确认按钮用哪一档：删除 / 丢弃 / 回退是危险动作（实红），
  // 重播这类可撤销的动作用强调色。
  const [confirmation, setConfirmation] = useState<
    { message: string; action: () => void; tone: "danger" | "accent" } | null
  >(null);
  // 左列的世界清单（只读展示，见 props 注释）。
  const [sessions, setSessions] = useState<SessionSummaryDto[]>([]);
  const [loadingSessions, setLoadingSessions] = useState(true);
  const dirty = JSON.stringify(draft) !== baseline;
  const locked = loading || busy || !view || needsReload;
  const chapter = draft.find((item) => item.key === selection?.chapterKey);
  const entry = chapter?.entries.find((item) => item.key === selection?.entryKey);
  const selectedTitle =
    sessions.find((row) => row.session_id === selectedSession)?.title
      ?? selectedSession
      ?? "";
  /** 重播只对正在跑的世界有意义：其余世界没有「下一个角色回合」可等。 */
  const isRunning = selectedSession !== null && selectedSession === sessionId;
  /** 重播按钮不可用的原因；可用时为 null，工具条不写常驻说明。
      读取中 / 读取失败 / 待重新读取时不说原因：那几种情况由对应的状态条说明，
      这里再写一句会把「还不知道」说成「没有」。 */
  const replayBlockedReason = !selectedSession || !view || needsReload
    ? null
    : !sessionId
      ? "当前没有正在运行的世界。"
      : !isRunning
        ? "重播只对正在运行的世界生效。"
        : !view.present
          ? "所选世界还没有设定集。"
          : null;
  const latestVersion = view?.history[0]?.version;
  const historical = view?.history.find((item) => item.version === selectedVersion) ?? view?.history[0];

  const acceptView = (next: WorldViewDto) => {
    const nextDraft = makeDraft(next);
    setView(next);
    setDraft(nextDraft);
    setBaseline(JSON.stringify(nextDraft));
    setReason("");
    setNeedsReload(false);
  };

  // 读的是**选中的那个世界**。切世界时先把上一份草稿清掉：留着会让
  // 右栏在世界 A 的内容上显示世界 B 的标题，保存时写错地方。
  useEffect(() => {
    if (!selectedSession) {
      setView(null);
      setDraft([]);
      setBaseline("[]");
      setLoading(false);
      return;
    }
    let cancelled = false;
    setLoading(true);
    setView(null);
    setDraft([]);
    setBaseline("[]");
    void getWorldLorebook(selectedSession)
      .then((raw) => { if (!cancelled) acceptView(raw as WorldViewDto); })
      .catch((e) => { if (!cancelled) setError(`读取世界设定失败：${failureText(e)}`); })
      .finally(() => { if (!cancelled) setLoading(false); });
    return () => { cancelled = true; };
  }, [selectedSession]);

  // 左列的世界清单（只读展示）。
  const [sessionsError, setSessionsError] = useState<string | null>(null);
  const [sessionsReload, setSessionsReload] = useState(0);
  useEffect(() => {
    let cancelled = false;
    setSessionsError(null);
    void listSessions()
      .then((rows) => { if (!cancelled) setSessions(rows); })
      .catch((e) => {
        // 读不到 ≠ 没有：吞成空数组会让空态说「还没有任何世界」。
        if (!cancelled) setSessionsError(String(e));
      })
      .finally(() => { if (!cancelled) setLoadingSessions(false); });
    return () => { cancelled = true; };
  }, [sessionsReload]);

  // 清单回来后再定默认值：当前在跑的那个优先，否则第一个世界。
  useEffect(() => {
    if (sessions.length === 0) return;
    setSelectedSession((prev) => {
      if (prev && sessions.some((row) => row.session_id === prev)) return prev;
      const running = sessions.find((row) => row.session_id === sessionId);
      return running?.session_id ?? sessions[0].session_id;
    });
  }, [sessions, sessionId]);

  useEffect(() => {
    if ((!dirty || needsReload) && !busy) return;
    const warn = (event: BeforeUnloadEvent) => { event.preventDefault(); event.returnValue = ""; };
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty, busy, needsReload]);

  const beginWrite = () => {
    if (busyRef.current) return false;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    setNotice(null);
    return true;
  };
  const endWrite = () => { busyRef.current = false; setBusy(false); };

  const reload = async () => {
    if (!beginWrite() || !selectedSession) return;
    try {
      acceptView(await getWorldLorebook(selectedSession) as WorldViewDto);
      setSelection(null);
      setCollapsed(new Set());
      setMode("current");
      setSelectedVersion(null);
      setRevertReason("");
    } catch (e) { setError(`读取世界设定失败：${failureText(e)}`); }
    finally { endWrite(); }
  };

  const save = async () => {
    if (locked || !dirty || !selectedSession || !beginWrite()) return;
    // 新行只有本地 key，保存时 id 留空；读回后才能使用后端分配的 id。
    const chapterIndex = draft.findIndex((item) => item.key === selection?.chapterKey);
    const entryIndex = chapter?.entries.findIndex((item) => item.key === selection?.entryKey) ?? -1;
    try {
      const version = await saveWorldLorebook(selectedSession, toInput(draft), reason);
      setNotice(`已保存为版本 ${version}`);
      setNeedsReload(true);
      try {
        const next = await getWorldLorebook(selectedSession) as WorldViewDto;
        acceptView(next);
        const savedChapter = next.chapters[chapterIndex];
        setSelection(savedChapter ? {
          chapterKey: savedChapter.id,
          entryKey: savedChapter.entries[entryIndex]?.id ?? null,
        } : null);
        setCollapsed(new Set());
      } catch (e) {
        setError(`保存已成功，但重新读取失败：${failureText(e)}。重新读取后可继续编辑。`);
      }
    } catch (e) { setError(`保存失败：${failureText(e)}`); }
    finally { endWrite(); }
  };

  const revert = async (to: number) => {
    if (locked || !view?.present || !selectedSession || to === latestVersion || !beginWrite()) return;
    try {
      const version = await revertWorldLorebook(selectedSession, to, revertReason);
      setNotice(`已回退到版本 ${to}，并追加为版本 ${version}`);
      setNeedsReload(true);
      try {
        acceptView(await getWorldLorebook(selectedSession) as WorldViewDto);
        setSelection(null);
        setCollapsed(new Set());
        setSelectedVersion(null);
        setRevertReason("");
        setMode("current");
      } catch (e) {
        setError(`回退已成功，但重新读取失败：${failureText(e)}。重新读取后可继续编辑。`);
      }
    } catch (e) { setError(`回退失败：${failureText(e)}`); }
    finally { endWrite(); }
  };

  const replay = async () => {
    if (locked || !view?.present || !selectedSession || !beginWrite()) return;
    try {
      await armWorldReplay(selectedSession);
      setNotice("已安排重播设定集，在下一个角色回合生效；生效时使用那一刻已保存的内容与开关状态。");
    } catch (e) { setError(`安排重播失败：${failureText(e)}`); }
    finally { endWrite(); }
  };

  const enabled = (item: DraftEntry) => view?.enabled[item.id] ?? true;

  const toggleEntry = async (item: DraftEntry) => {
    if (locked || !item.id || !selectedSession || !beginWrite()) return;
    const nextEnabled = !enabled(item);
    try {
      await setWorldEntryEnabled(selectedSession!, item.id, nextEnabled);
      setView((prev) => prev ? { ...prev, enabled: { ...prev.enabled, [item.id]: nextEnabled } } : prev);
      setNotice(nextEnabled ? "条目已启用（即时生效）" : "条目已停用（即时生效）");
    } catch (e) { setError(`开关更新失败：${failureText(e)}`); }
    finally { endWrite(); }
  };

  const updateChapter = (next: DraftChapter) => {
    setDraft((prev) => prev.map((item) => item.key === next.key ? next : item));
    setNotice(null);
  };
  const updateEntry = (next: DraftEntry) => {
    if (chapter) updateChapter({ ...chapter, entries: chapter.entries.map((item) => item.key === next.key ? next : item) });
  };
  const addChapter = () => {
    const next = { key: crypto.randomUUID(), id: "", title: "", entries: [] };
    setDraft((prev) => [...prev, next]);
    setSelection({ chapterKey: next.key, entryKey: null });
    setNotice(null);
  };
  const addEntry = () => {
    if (!chapter) return;
    const next = { key: crypto.randomUUID(), id: "", name: "", content: "", keys: [], keysText: "" };
    updateChapter({ ...chapter, entries: [...chapter.entries, next] });
    setCollapsed((prev) => { const copy = new Set(prev); copy.delete(chapter.key); return copy; });
    setSelection({ chapterKey: chapter.key, entryKey: next.key });
  };
  /** 切到一个世界：脏草稿先问一句（与返回、放弃修改同一套确认框）。 */
  const switchSession = (id: string) => {
    if (id === selectedSession) return;
    const go = () => {
      setSelectedSession(id);
      setSelection(null);
      setCollapsed(new Set());
      setMode("current");
      setSelectedVersion(null);
      setRevertReason("");
      setNotice(null);
      setError(null);
    };
    if (dirty && !needsReload) {
      confirm("放弃未保存的内容修改并切换到该世界？即时开关不受影响。", go);
      return;
    }
    go();
  };

  const confirm = (message: string, action: () => void, tone: "danger" | "accent" = "danger") =>
    setConfirmation({ message, action, tone });

  // 返回键和顶栏那颗「← 返回」是同一条路：有未保存的内容先问一句。
  // 手机上的世界列表抽屉在最上层，先收它 —— 与屏幕上的层序一致。
  // 自己写一套「直接关掉」会让这一页成为唯一一页会静默丢改动的地方。
  const listDrawer = usePhoneListDrawer();
  useBackGuard(() => {
    if (listDrawer.open) {
      listDrawer.hide();
      return;
    }
    if (dirty && !needsReload) {
      confirm("放弃未保存的内容修改并返回？即时开关不受影响。", onClose);
      return;
    }
    onClose();
  });
  const discard = () => {
    if (!view) return;
    acceptView(view);
    setSelection(null);
    setError(null);
    setNotice("已放弃内容修改；即时开关不受影响");
  };

  /**
   * 页头状态。空闲时给空串：没有未保存的修改这件事由禁用的「保存」按钮
   * 已经说明过一次，页头在 390px 上放不下第二遍。
   */
  const status = busy
    ? "正在处理…"
    : needsReload
      ? "正在重新读取…"
      : dirty
        ? "未保存"
        : "";

  return (
    <>
      <style>{CSS_VARS}</style>
      <div className="lb-root cm-root relative flex h-full flex-col overflow-hidden">
        <header className="flex shrink-0 items-center gap-2 border-b px-4 sm:gap-3" style={{ minHeight: 44, borderColor: "color-mix(in srgb, var(--border) 60%, transparent)" }}>
          <button className="cm-btn-page" disabled={busy} onClick={() => dirty && !needsReload ? confirm("放弃未保存的内容修改并返回？即时开关不受影响。", onClose) : onClose()}>← 返回</button>
          <span className="cm-page-title">世界设定</span>
          {listDrawer.phone && (
            <ManagerListToggle label="世界栏" expanded={listDrawer.open} onClick={listDrawer.toggle} />
          )}
          {/* 与场景页同一条：状态只在有话要说时出现，空闲的那句说明由禁用的
              「保存」按钮代劳。三个节点成组靠右，状态缺席时按钮不挪位。 */}
          <div className="flex items-center gap-2 sm:gap-3" style={{ marginLeft: "auto" }}>
            {status ? (
              <span role="status" style={{ color: dirty && !needsReload ? "var(--info)" : "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", fontSize: 11, whiteSpace: "nowrap" }}>
                {status}
              </span>
            ) : null}
            <button className="cm-btn-page" disabled={locked || !dirty || mode === "history"} onClick={() => confirm("放弃未保存的内容修改？即时开关不受影响。", discard)}>放弃修改</button>
            <button className="cm-btn-page" disabled={locked || !dirty || mode === "history"} onClick={() => void save()}><Save className="size-3" />保存</button>
          </div>
        </header>
        <div className="mgr-split min-h-0 flex-1 overflow-hidden" style={{ "--mgr-list-w": "220px" } as React.CSSProperties}>
          {/* 左：世界（会话）列表 —— 点一行换右栏的设定集；「当前」徽章另指正在跑的那个 */}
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
              selectedId={selectedSession}
              onSelect={switchSession}
            />
          </aside>
          <div data-slot="manager-detail" className="flex min-h-0 flex-col overflow-hidden">
            {/* 右栏工具条：这一行只管右栏显示当前设定还是版本历史，
                所以放在右栏里面，不横跨世界列表。 */}
            <div className="flex shrink-0 flex-wrap items-center gap-2 border-b px-3 py-2" style={{ borderColor: "color-mix(in srgb, var(--border) 50%, transparent)" }}>
              <button className="cm-btn-page" aria-pressed={mode === "current"} disabled={busy} onClick={() => setMode("current")}>当前设定</button>
              <button className="cm-btn-page" aria-pressed={mode === "history"} disabled={busy} onClick={() => setMode("history")}>版本历史</button>
              {/* 重播是动作，不是视图切换：靠右放，与两个视图按钮分开。
                  只在按钮不可用时说明原因；可用时不写常驻说明，确认框里会讲清生效时机。 */}
              <div className="ml-auto flex items-center gap-2">
                {replayBlockedReason && (
                  <span style={{ color: "var(--muted-foreground)", fontSize: 11 }}>{replayBlockedReason}</span>
                )}
                <button className="cm-btn-page" disabled={locked || !view?.present || !isRunning} onClick={() => confirm(
                  `重播「${selectedTitle}」的设定集？将在下一个角色回合生效，按届时已保存的内容和开关状态读取，不包含未保存草稿或预览中的历史版本；重复安排不会叠加。${dirty ? "当前有未保存修改，重播不会保存或替换草稿。" : ""}`,
                  () => void replay(),
                  "accent",
                )}>重播世界设定</button>
              </div>
            </div>
            {/* 错误与回执归右栏：它们说的是这一侧设定集的读取结果，不横贯左栏世界列表。
                三者收在同一行；失败时重试按钮就地跟着，不另起一段。 */}
            {(error || notice || (!loading && selectedSession && (!view || needsReload))) && (
              <div className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1 px-3 py-1.5">
                {error && <span role="alert" className="min-w-0 flex-1 text-[11px]" style={{ color: "var(--destructive)" }}>{error}</span>}
                {notice && <span role="status" className="min-w-0 flex-1 text-[11px]" style={{ color: "var(--muted-foreground)" }}>{notice}</span>}
                {!loading && selectedSession && (!view || needsReload) && (
                  <button className="cm-btn-page shrink-0" disabled={busy} onClick={() => void reload()}>重新读取</button>
                )}
              </div>
            )}
          {mode === "history" ? (
            <div data-split="two-col" className="grid min-h-0 flex-1 overflow-hidden" style={{ gridTemplateColumns: "240px minmax(0, 1fr)" }}>
            <aside className="flex min-h-0 flex-col overflow-hidden border-r" style={{ borderColor: "color-mix(in srgb, var(--border) 60%, transparent)" }}>
              {/* 标签页已经写着「版本历史」，这里只补排序，不重复栏目名。 */}
              <div className="px-3 py-3" style={{ color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>最新在前</div>
              <div className="min-h-0 flex-1 overflow-y-auto">
                {loading ? <p className="px-4 py-4">正在读取版本历史…</p> : !view ? <p className="px-4 py-4">无法读取版本历史。</p> : view.history.length === 0 ? (
                  <p className="px-4 py-4" style={{ color: "var(--muted-foreground)" }}>暂无版本历史。</p>
                ) : view.history.map((item) => <button key={item.version} data-testid="lorebook-version" aria-label={`版本 ${item.version}${item.version === latestVersion ? "（当前）" : ""}`}
                  aria-pressed={historical?.version === item.version} disabled={busy} onClick={() => setSelectedVersion(item.version)}
                  className="lb-tree-row flex w-full flex-col gap-2 px-3 py-3 text-left" data-active={historical?.version === item.version}>
                  <span>版本 {item.version}{item.version === latestVersion && <span style={{ color: "var(--primary)" }}> · 当前</span>}</span>
                  <time dateTime={new Date(item.recorded_at * 1000).toISOString()} style={{ color: "var(--muted-foreground)" }}>{new Date(item.recorded_at * 1000).toLocaleString()}</time>
                  {item.reason && (
                    <span style={{ color: "var(--muted-foreground)", whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>说明：{item.reason}</span>
                  )}
                  <span style={{ color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>父版本：{item.parent === null ? "无" : item.parent}</span>
                </button>)}
              </div>
            </aside>
            <section aria-label="历史版本预览" className="flex min-w-0 flex-col overflow-hidden">
              <div className="min-h-0 flex-1 space-y-5 overflow-y-auto p-6">
                {historical ? <>
                  <h2 style={{ fontWeight: 600, fontSize: 14 }}>版本 {historical.version} · 只读预览</h2>
                  <p style={{ color: "var(--muted-foreground)", lineHeight: 1.7 }}>历史启用快照仅记录该版本当时的状态，不代表当前运行时开关；回退不会更改运行时开关。</p>
                  {historical.chapters.length === 0 ? <p>此版本没有章节。</p> : historical.chapters.map((ch) => <div key={ch.id} className="space-y-3">
                    <h3 style={{ fontWeight: 600, fontSize: 14 }}>{ch.title || "（未命名章节）"}</h3>
                    {ch.entries.length === 0 ? <p style={{ color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>这一章还没有条目。</p> : ch.entries.map((item) => <article key={item.id} aria-label={item.name || "（未命名条目）"}
                      className="space-y-3 rounded-lg border p-4" style={{ borderColor: "var(--border)", background: "var(--muted)", overflowWrap: "anywhere" }}>
                      <h4 style={{ fontWeight: 600 }}>{item.name || "（未命名条目）"}</h4>
                      <div className="flex flex-wrap gap-x-4 gap-y-1" style={{ color: "var(--muted-foreground)", fontSize: 11 }}>
                        <span>历史启用快照：{item.enabled ? "已启用" : "已停用"}</span>
                        <span>当前运行时开关：{(view?.enabled[item.id] ?? true) ? "已启用" : "已停用"}</span>
                      </div>
                      <div style={{ color: "var(--muted-foreground)" }}>关键词：{item.keys.length === 0 ? "无关键词" : <ul className="list-inside list-disc">{item.keys.map((key, index) => <li key={index} style={{ whiteSpace: "pre-wrap" }}>{key}</li>)}</ul>}</div>
                      <p style={{ whiteSpace: "pre-wrap", lineHeight: 1.8, fontFamily: '"Noto Serif SC", "Source Han Serif SC", serif' }}>{item.content}</p>
                    </article>)}
                  </div>)}
                </> : <p style={{ color: "var(--muted-foreground)" }}>{loading ? "正在读取版本历史…" : !view ? "读取成功后可查看版本历史" : "没有可预览的历史版本"}</p>}
              </div>
              {historical && historical.version !== latestVersion && <div className="shrink-0 space-y-3 border-t px-6 py-3" style={{ borderColor: "color-mix(in srgb, var(--border) 50%, transparent)" }}>
                <label className="cm-field">版本说明（选填）<input className="cm-form-input" disabled={locked || !view?.present} value={revertReason} onChange={(e) => setRevertReason(e.target.value)} placeholder="例如：恢复该版本的内容" /></label>
                <button className="cm-btn-page" disabled={locked || !view?.present} onClick={() => confirm(
                  `回退到版本 ${historical.version}？这会将该版本的内容追加为一个新版本，保留全部历史和当前运行时开关。${dirty ? "回退成功后将替换未保存的草稿；取消或回退失败会保留草稿。" : ""}`,
                  () => void revert(historical.version),
                )}>回退到版本 {historical.version}</button>
              </div>}
            </section>
            </div>
          ) : (
          <section className="flex min-w-0 flex-col overflow-hidden">
            <div className="flex shrink-0 items-center justify-between px-3 py-2" style={{ color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>
              <span>章节</span><button className="cm-btn-page" disabled={locked} onClick={addChapter}><Plus className="size-3" />新增章节</button>
            </div>
            <div className="min-h-0 max-h-[45%] shrink-0 overflow-y-auto border-b" style={{ borderColor: "color-mix(in srgb, var(--border) 60%, transparent)" }}>
              {loading ? <p className="px-4 py-4">正在读取世界设定…</p> : !view ? <p className="px-4 py-4">无法读取世界设定。</p> : draft.length === 0 ? (
                <p className="px-4 py-4" style={{ color: "var(--muted-foreground)", lineHeight: 1.7 }}>{view.present ? "设定集尚无章节。" : "还没有写过设定集。"}<br />从新增章节开始。</p>
              ) : draft.map((ch) => {
                const isCollapsed = collapsed.has(ch.key);
                const label = ch.title || "（未命名章节）";
                return <div key={ch.key}>
                  <div className="lb-tree-row flex items-center gap-1" data-active={selection?.chapterKey === ch.key && !selection.entryKey}>
                    <button className="shrink-0 p-2" disabled={busy} aria-label={`${isCollapsed ? "展开" : "折叠"} ${label}`} aria-expanded={!isCollapsed} onClick={() => setCollapsed((prev) => {
                      const next = new Set(prev); if (next.has(ch.key)) next.delete(ch.key); else next.add(ch.key); return next;
                    })}>{isCollapsed ? <ChevronRight className="size-3" /> : <ChevronDown className="size-3" />}</button>
                    <button data-testid="lorebook-chapter" data-id={ch.id} disabled={busy} className="flex min-w-0 flex-1 items-center gap-2 py-2 pr-3 text-left" onClick={() => setSelection({ chapterKey: ch.key, entryKey: null })}>
                      <span className="min-w-0 flex-1 truncate" title={label}>{label}</span><span style={{ color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>{ch.entries.length} 条</span>
                    </button>
                  </div>
                  {!isCollapsed && ch.entries.map((item) => <button key={item.key} data-testid="lorebook-entry" data-id={item.id} data-active={selection?.entryKey === item.key} disabled={busy}
                    className="lb-tree-row flex w-full items-center gap-2 py-2 pr-3 pl-7 text-left" style={{ opacity: enabled(item) ? 1 : .45 }}
                    onClick={() => setSelection({ chapterKey: ch.key, entryKey: item.key })}>
                    <FileText className="size-3 shrink-0" /><span className="min-w-0 flex-1 truncate" title={item.name}>{item.name || "（未命名条目）"}</span>
                    {!enabled(item) && <span title="已停用" style={{ fontSize: 9 }}>停</span>}
                  </button>)}
                </div>;
              })}
            </div>
            <fieldset disabled={locked} className="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto p-6">
              {chapter ? <>
                <div className="flex items-center gap-2" style={{ color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>
                  {/* 章节名就地可改：名字显示在哪里，输入就在哪里。
                      条目模式下头部只读，避免改章名时误以为在改条目。 */}
                  {entry ? (
                    <span className="min-w-0 flex-1 truncate">{chapter.title || "（未命名章节）"}</span>
                  ) : (
                    <input
                      className="cm-form-input min-w-0 flex-1"
                      aria-label="章节标题"
                      placeholder="章节标题"
                      value={chapter.title}
                      onChange={(e) => updateChapter({ ...chapter, title: e.target.value })}
                    />
                  )}
                  <button className="cm-btn-page" onClick={addEntry}>新增条目</button>
                  <button className="cm-btn-page" onClick={() => entry ? confirm("删除此条目？保存后生效。", () => {
                    updateChapter({ ...chapter, entries: chapter.entries.filter((item) => item.key !== entry.key) });
                    setSelection({ chapterKey: chapter.key, entryKey: null });
                  }) : confirm(`删除此章节及其中 ${chapter.entries.length} 个条目？保存后生效。`, () => {
                    setDraft((prev) => prev.filter((item) => item.key !== chapter.key)); setSelection(null); setNotice(null);
                  })}>{entry ? "删除条目" : "删除章节"}</button>
                </div>
                {entry ? <>
                  <label className="cm-field">条目名称<input className="cm-form-input" value={entry.name} onChange={(e) => updateEntry({ ...entry, name: e.target.value })} /></label>
                  <div className="flex flex-wrap items-center gap-3">
                    <button className="cm-btn-page" role="switch" aria-label="条目启用" aria-checked={enabled(entry)} disabled={locked || !entry.id} onClick={() => void toggleEntry(entry)}>{enabled(entry) ? "已启用" : "已停用"}</button>
                    <span style={{ color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", fontSize: 11 }}>{entry.id ? "开关即时生效，只影响设定集的读取，不生成版本记录。" : "新条目默认启用，保存后可切换。"}</span>
                  </div>
                  <label className="cm-field">关键词（每行一个）<textarea className="cm-form-input" rows={3} value={entry.keysText} onChange={(e) => updateEntry({ ...entry, keysText: e.target.value })} /></label>
                  <label className="cm-field">内容<textarea className="cm-form-input" style={{ minHeight: 220, fontFamily: '"Noto Serif SC", "Source Han Serif SC", serif' }} rows={9} value={entry.content} onChange={(e) => updateEntry({ ...entry, content: e.target.value })} /></label>
                </> : <>
                  <p style={{ color: "var(--muted-foreground)" }}>共 {chapter.entries.length} 个条目</p>
                  {chapter.entries.length === 0 ? <p style={{ color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>这一章还没有条目。</p> : chapter.entries.map((item) => (
                    <button key={item.key} data-testid="lorebook-chapter-entry" data-id={item.id} className="cm-btn-page" style={{ justifyContent: "flex-start", opacity: enabled(item) ? 1 : .45 }} onClick={() => setSelection({ chapterKey: chapter.key, entryKey: item.key })}>
                      <FileText className="size-3" />{item.name || "（未命名条目）"}{!enabled(item) && " · 停"}
                    </button>
                  ))}
                </>}
              </> : <div className="flex h-full flex-col items-center justify-center gap-3" style={{ color: "var(--muted-foreground)" }}>
                <BookOpen className="size-14" style={{ opacity: .3 }} /><p>{loading ? "正在读取世界设定…" : !view ? "设定集暂不可用。" : "选择一个章节或条目，或新增章节"}</p>
              </div>}
            </fieldset>
            <div className="shrink-0 border-t px-6 py-3" style={{ borderColor: "color-mix(in srgb, var(--border) 50%, transparent)" }}>
              <label className="cm-field">版本说明（选填）<input className="cm-form-input" disabled={locked} value={reason} onChange={(e) => setReason(e.target.value)} placeholder="例如：补充关键词，修正内容顺序" /></label>
            </div>
          </section>
          )}
          </div>
        </div>
        <AlertDialog.Root open={confirmation !== null} onOpenChange={(open) => { if (!open) setConfirmation(null); }}>
          <AlertDialog.Overlay className="absolute inset-0 z-10 flex items-center justify-center p-6" style={{ background: "rgb(0 0 0 / 0.6)" }}>
            <AlertDialog.Content className="flex max-w-sm flex-col gap-5 rounded-xl border p-5" style={{ background: "var(--accent)", borderColor: "var(--border)" }}>
              <AlertDialog.Title className="sr-only">确认修改</AlertDialog.Title>
              <AlertDialog.Description>{confirmation?.message}</AlertDialog.Description>
              <div className="flex justify-end gap-2">
                <AlertDialog.Cancel className="cm-btn" style={{ padding: "6px 14px", fontSize: 12 }}>
                  取消
                </AlertDialog.Cancel>
                <AlertDialog.Action
                  className={confirmation?.tone === "accent" ? "cm-btn-accent" : "cm-btn-danger-solid"}
                  style={{ padding: "6px 14px", fontSize: 12 }}
                  onClick={() => confirmation?.action()}
                >
                  确认
                </AlertDialog.Action>
              </div>
            </AlertDialog.Content>
          </AlertDialog.Overlay>
        </AlertDialog.Root>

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
