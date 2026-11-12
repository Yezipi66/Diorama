import { useEffect, useRef, useState } from "react";
import { BookOpen, ChevronDown, ChevronRight, FileText, Plus, Save } from "lucide-react";
import { AlertDialog } from "radix-ui";
import { armWorldReplay, getWorldLorebook, revertWorldLorebook, saveWorldLorebook, setWorldEntryEnabled,
  type WorldChapterInputDto, type WorldViewDto } from "../api";

export interface LorebookManagerProps { onClose: () => void; }

const CSS_VARS = `
.lb-root {
  --cm-bg-canvas: oklch(0.165 0.012 270);
  --cm-bg-rail: oklch(0.196 0.013 270);
  --cm-bg-raised: oklch(0.232 0.014 270);
  --cm-bg-overlay: oklch(0.268 0.015 270);
  --cm-fg: oklch(0.97 0.004 270);
  --cm-fg-muted: oklch(0.74 0.012 270);
  --cm-fg-faint: oklch(0.48 0.012 270);
  --cm-edge-hairline: oklch(1 0 0 / 7%);
  --cm-edge-border: oklch(1 0 0 / 12%);
  --cm-accent: oklch(0.80 0.11 82);
  --cm-dirty: oklch(0.72 0.12 225);
  --cm-degraded: oklch(0.78 0.14 80);
  background: var(--cm-bg-canvas); color: var(--cm-fg); font-size: 12px;
}
.lb-root button { cursor: pointer; }
.lb-root button:disabled { cursor: default; opacity: .45; }
.lb-root button:focus-visible, .lb-root input:focus-visible, .lb-root textarea:focus-visible {
  outline: 1px solid var(--cm-accent); outline-offset: 2px;
}
.lb-button {
  display: inline-flex; align-items: center; justify-content: center; gap: 6px;
  padding: 5px 10px; border: 1px solid var(--cm-edge-border); border-radius: 6px;
  color: var(--cm-fg-muted); background: var(--cm-bg-overlay); font-size: 11px;
}
.lb-button:hover:not(:disabled) { color: var(--cm-fg); background: var(--cm-bg-raised); }
.lb-button[aria-pressed="true"] { color: var(--cm-accent); border-color: var(--cm-accent); }
.lb-field { display: flex; flex-direction: column; gap: 7px; color: var(--cm-fg-muted); }
.lb-input {
  width: 100%; padding: 9px 12px; border: 1px solid var(--cm-edge-border); border-radius: 8px;
  background: var(--cm-bg-rail); color: var(--cm-fg); font-size: 13px; line-height: 1.7;
}
.lb-input:disabled { opacity: .6; }
.lb-tree-row { border-left: 2px solid transparent; }
.lb-tree-row:hover { background: var(--cm-bg-raised); }
.lb-tree-row[data-active="true"] { background: var(--cm-bg-raised); border-left-color: var(--cm-accent); }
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

export function LorebookManager({ onClose }: LorebookManagerProps) {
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
  const [confirmation, setConfirmation] = useState<{ message: string; action: () => void } | null>(null);
  const dirty = JSON.stringify(draft) !== baseline;
  const locked = loading || busy || !view || needsReload;
  const chapter = draft.find((item) => item.key === selection?.chapterKey);
  const entry = chapter?.entries.find((item) => item.key === selection?.entryKey);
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

  useEffect(() => {
    let cancelled = false;
    void getWorldLorebook()
      .then((raw) => { if (!cancelled) acceptView(raw as WorldViewDto); })
      .catch((e) => { if (!cancelled) setError(String(e)); })
      .finally(() => { if (!cancelled) setLoading(false); });
    return () => { cancelled = true; };
  }, []);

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
    if (!beginWrite()) return;
    try {
      acceptView(await getWorldLorebook() as WorldViewDto);
      setSelection(null);
      setCollapsed(new Set());
      setMode("current");
      setSelectedVersion(null);
      setRevertReason("");
    } catch (e) { setError(`读取世界设定失败：${e}`); }
    finally { endWrite(); }
  };

  const save = async () => {
    if (locked || !dirty || !beginWrite()) return;
    // 新行只有本地 key，保存时 id 留空；读回后才能使用后端分配的 id。
    const chapterIndex = draft.findIndex((item) => item.key === selection?.chapterKey);
    const entryIndex = chapter?.entries.findIndex((item) => item.key === selection?.entryKey) ?? -1;
    try {
      const version = await saveWorldLorebook(toInput(draft), reason);
      setNotice(`已保存为版本 ${version}`);
      setNeedsReload(true);
      try {
        const next = await getWorldLorebook() as WorldViewDto;
        acceptView(next);
        const savedChapter = next.chapters[chapterIndex];
        setSelection(savedChapter ? {
          chapterKey: savedChapter.id,
          entryKey: savedChapter.entries[entryIndex]?.id ?? null,
        } : null);
        setCollapsed(new Set());
      } catch (e) {
        setError(`保存已成功，但重新读取失败：${e}。请重新读取后继续编辑。`);
      }
    } catch (e) { setError(`保存失败：${e}`); }
    finally { endWrite(); }
  };

  const revert = async (to: number) => {
    if (locked || !view?.present || to === latestVersion || !beginWrite()) return;
    try {
      const version = await revertWorldLorebook(to, revertReason);
      setNotice(`已回退到版本 ${to}，并追加为版本 ${version}`);
      setNeedsReload(true);
      try {
        acceptView(await getWorldLorebook() as WorldViewDto);
        setSelection(null);
        setCollapsed(new Set());
        setSelectedVersion(null);
        setRevertReason("");
        setMode("current");
      } catch (e) {
        setError(`回退已成功，但重新读取失败：${e}。请重新读取后继续编辑。`);
      }
    } catch (e) { setError(`回退失败：${e}`); }
    finally { endWrite(); }
  };

  const replay = async () => {
    if (locked || !view?.present || !beginWrite()) return;
    try {
      await armWorldReplay();
      setNotice("已安排当前会话一次重播，由后续一个角色回合消费（实际注入以执行时已保存内容和开关为准）");
    } catch (e) { setError(`安排重播失败：${e}`); }
    finally { endWrite(); }
  };

  const enabled = (item: DraftEntry) => view?.enabled[item.id] ?? true;

  const toggleEntry = async (item: DraftEntry) => {
    if (locked || !item.id || !beginWrite()) return;
    const nextEnabled = !enabled(item);
    try {
      await setWorldEntryEnabled(item.id, nextEnabled);
      setView((prev) => prev ? { ...prev, enabled: { ...prev.enabled, [item.id]: nextEnabled } } : prev);
      setNotice(nextEnabled ? "条目已启用（即时生效）" : "条目已停用（即时生效）");
    } catch (e) { setError(`开关更新失败：${e}`); }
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
  const confirm = (message: string, action: () => void) => setConfirmation({ message, action });
  const discard = () => {
    if (!view) return;
    acceptView(view);
    setSelection(null);
    setError(null);
    setNotice("已放弃内容修改；即时开关不受影响");
  };

  return (
    <>
      <style>{CSS_VARS}</style>
      <div className="lb-root cm-root relative flex h-full flex-col overflow-hidden">
        <header className="flex shrink-0 items-center gap-3 border-b px-4" style={{ minHeight: 44, borderColor: "var(--cm-edge-hairline)", background: "var(--cm-bg-rail)" }}>
          <button className="lb-button" disabled={busy} onClick={() => dirty && !needsReload ? confirm("放弃未保存的内容修改并返回？即时开关不受影响。", onClose) : onClose()}>← 返回</button>
          <span style={{ fontWeight: 600, fontSize: 13 }}>世界设定</span>
          <span role="status" style={{ marginLeft: "auto", color: dirty && !needsReload ? "var(--cm-dirty)" : "var(--cm-fg-faint)", fontSize: 11 }}>
            {busy ? "正在处理…" : needsReload ? "已保存，等待读回" : dirty ? "未保存" : view ? "无未保存修改" : ""}
          </span>
          <button className="lb-button" disabled={locked || !dirty || mode === "history"} onClick={() => confirm("放弃未保存的内容修改？即时开关不受影响。", discard)}>放弃修改</button>
          <button className="lb-button" disabled={locked || !dirty || mode === "history"} onClick={() => void save()}><Save className="size-3" />保存</button>
        </header>
        <div className="flex shrink-0 flex-wrap items-center gap-2 border-b px-4 py-2" style={{ borderColor: "var(--cm-edge-hairline)" }}>
          <button className="lb-button" aria-pressed={mode === "current"} disabled={busy} onClick={() => setMode("current")}>当前设定</button>
          <button className="lb-button" aria-pressed={mode === "history"} disabled={busy} onClick={() => setMode("history")}>版本历史</button>
          <button className="lb-button" disabled={locked || !view?.present} onClick={() => confirm(
            `安排当前会话一次世界设定重播？由后续一个角色回合消费，不是全员广播；仅使用执行时已保存的当前内容和运行时开关，不包含未保存草稿或正在预览的历史版本；不会立即执行一轮。${dirty ? "当前有未保存修改，重播不会保存或替换草稿。" : ""}`,
            () => void replay(),
          )}>重播世界设定</button>
          <span style={{ color: "var(--cm-fg-muted)", fontSize: 11 }}>后续一个角色回合重播已保存设定；重复安排不会叠加。</span>
        </div>
        {error && <div role="alert" className="px-4 py-2" style={{ color: "var(--cm-degraded)", background: "oklch(0.78 0.14 80 / 0.12)" }}>{error}</div>}
        {notice && <div role="status" className="px-4 py-2" style={{ color: "var(--cm-fg-muted)" }}>{notice}</div>}
        {!loading && (!view || needsReload) && <div className="px-4 py-2"><button className="lb-button" disabled={busy} onClick={() => void reload()}>重新读取</button></div>}

        <div className="grid min-h-0 flex-1 overflow-hidden" style={{ gridTemplateColumns: "240px minmax(0, 1fr)" }}>
          {mode === "history" ? <>
            <aside className="flex min-h-0 flex-col overflow-hidden border-r" style={{ background: "var(--cm-bg-rail)", borderColor: "var(--cm-edge-hairline)" }}>
              <div className="px-3 py-3" style={{ color: "var(--cm-fg-faint)" }}>版本历史 · 最新在前</div>
              <div className="min-h-0 flex-1 overflow-y-auto">
                {loading ? <p className="px-4 py-4">正在读取版本历史…</p> : !view ? <p className="px-4 py-4">无法读取版本历史。</p> : view.history.length === 0 ? (
                  <p className="px-4 py-4" style={{ color: "var(--cm-fg-muted)" }}>暂无版本历史。</p>
                ) : view.history.map((item) => <button key={item.version} data-testid="lorebook-version" aria-label={`版本 ${item.version}${item.version === latestVersion ? "（当前）" : ""}`}
                  aria-pressed={historical?.version === item.version} disabled={busy} onClick={() => setSelectedVersion(item.version)}
                  className="lb-tree-row flex w-full flex-col gap-2 px-3 py-3 text-left" data-active={historical?.version === item.version}>
                  <span>版本 {item.version}{item.version === latestVersion && <span style={{ color: "var(--cm-accent)" }}> · 当前</span>}</span>
                  <time dateTime={new Date(item.recorded_at * 1000).toISOString()} style={{ color: "var(--cm-fg-muted)" }}>{new Date(item.recorded_at * 1000).toLocaleString()}</time>
                  <span style={{ color: "var(--cm-fg-muted)", whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>说明：{item.reason}</span>
                  <span style={{ color: "var(--cm-fg-faint)" }}>父版本：{item.parent === null ? "无" : item.parent}</span>
                </button>)}
              </div>
            </aside>
            <section aria-label="历史版本预览" className="flex min-w-0 flex-col overflow-hidden">
              <div className="min-h-0 flex-1 space-y-5 overflow-y-auto p-6">
                {historical ? <>
                  <h2 style={{ fontWeight: 600, fontSize: 14 }}>版本 {historical.version} · 只读预览</h2>
                  <p style={{ color: "var(--cm-fg-muted)", lineHeight: 1.7 }}>历史启用快照仅记录该版本当时的状态，不代表当前运行时开关；回退不会更改运行时开关。</p>
                  {historical.chapters.length === 0 ? <p>此版本没有章节。</p> : historical.chapters.map((ch) => <div key={ch.id} className="space-y-3">
                    <h3 style={{ fontWeight: 600, fontSize: 14 }}>{ch.title || "（未命名章节）"}</h3>
                    {ch.entries.length === 0 ? <p style={{ color: "var(--cm-fg-faint)" }}>这一章还没有条目。</p> : ch.entries.map((item) => <article key={item.id} aria-label={item.name || "（未命名条目）"}
                      className="space-y-3 rounded-lg border p-4" style={{ borderColor: "var(--cm-edge-border)", background: "var(--cm-bg-rail)", overflowWrap: "anywhere" }}>
                      <h4 style={{ fontWeight: 600 }}>{item.name || "（未命名条目）"}</h4>
                      <div className="flex flex-wrap gap-x-4 gap-y-1" style={{ color: "var(--cm-fg-muted)", fontSize: 11 }}>
                        <span>历史启用快照：{item.enabled ? "已启用" : "已停用"}</span>
                        <span>当前运行时开关：{(view?.enabled[item.id] ?? true) ? "已启用" : "已停用"}</span>
                      </div>
                      <div style={{ color: "var(--cm-fg-muted)" }}>关键词：{item.keys.length === 0 ? "无关键词" : <ul className="list-inside list-disc">{item.keys.map((key, index) => <li key={index} style={{ whiteSpace: "pre-wrap" }}>{key}</li>)}</ul>}</div>
                      <p style={{ whiteSpace: "pre-wrap", lineHeight: 1.8, fontFamily: '"Noto Serif SC", "Source Han Serif SC", serif' }}>{item.content}</p>
                    </article>)}
                  </div>)}
                </> : <p style={{ color: "var(--cm-fg-muted)" }}>{loading ? "正在读取版本历史…" : !view ? "读取成功后可查看版本历史" : "没有可预览的历史版本"}</p>}
              </div>
              {historical && historical.version !== latestVersion && <div className="shrink-0 space-y-3 border-t px-6 py-3" style={{ borderColor: "var(--cm-edge-hairline)" }}>
                <label className="lb-field">回退说明（选填）<input className="lb-input" disabled={locked || !view?.present} value={revertReason} onChange={(e) => setRevertReason(e.target.value)} /></label>
                <button className="lb-button" disabled={locked || !view?.present} onClick={() => confirm(
                  `回退到版本 ${historical.version}？这会将该版本的内容追加为一个新版本，保留全部历史和当前运行时开关。${dirty ? "回退成功后将替换未保存的草稿；取消或回退失败会保留草稿。" : ""}`,
                  () => void revert(historical.version),
                )}>回退到版本 {historical.version}</button>
              </div>}
            </section>
          </> : <>
          <aside className="flex min-h-0 flex-col overflow-hidden border-r" style={{ background: "var(--cm-bg-rail)", borderColor: "var(--cm-edge-hairline)" }}>
            <div className="flex items-center justify-between px-3 py-3" style={{ color: "var(--cm-fg-faint)" }}>
              <span>章节</span><button className="lb-button" disabled={locked} onClick={addChapter}><Plus className="size-3" />新增章节</button>
            </div>
            <div className="min-h-0 flex-1 overflow-y-auto">
              {loading ? <p className="px-4 py-4">正在读取世界设定…</p> : !view ? <p className="px-4 py-4">无法读取世界设定。</p> : draft.length === 0 ? (
                <p className="px-4 py-4" style={{ color: "var(--cm-fg-muted)", lineHeight: 1.7 }}>{view.present ? "设定集是空的。" : "这个世界还没有设定。"}<br />从新增章节开始。</p>
              ) : draft.map((ch) => {
                const isCollapsed = collapsed.has(ch.key);
                const label = ch.title || "（未命名章节）";
                return <div key={ch.key}>
                  <div className="lb-tree-row flex items-center gap-1" data-active={selection?.chapterKey === ch.key && !selection.entryKey}>
                    <button className="shrink-0 p-2" disabled={busy} aria-label={`${isCollapsed ? "展开" : "折叠"} ${label}`} aria-expanded={!isCollapsed} onClick={() => setCollapsed((prev) => {
                      const next = new Set(prev); if (next.has(ch.key)) next.delete(ch.key); else next.add(ch.key); return next;
                    })}>{isCollapsed ? <ChevronRight className="size-3" /> : <ChevronDown className="size-3" />}</button>
                    <button data-testid="lorebook-chapter" data-id={ch.id} disabled={busy} className="flex min-w-0 flex-1 items-center gap-2 py-2 pr-3 text-left" onClick={() => setSelection({ chapterKey: ch.key, entryKey: null })}>
                      <span className="min-w-0 flex-1 truncate" title={label}>{label}</span><span style={{ color: "var(--cm-fg-faint)" }}>{ch.entries.length}</span>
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
          </aside>
          <section className="flex min-w-0 flex-col overflow-hidden">
            <fieldset disabled={locked} className="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto p-6">
              {chapter ? <>
                <div className="flex items-center gap-2" style={{ color: "var(--cm-fg-faint)" }}>
                  <span className="min-w-0 flex-1 truncate">{chapter.title || "（未命名章节）"} · {entry ? entry.id || "新条目，保存后分配编号" : chapter.id || "新章节，保存后分配编号"}</span>
                  <button className="lb-button" onClick={addEntry}>新增条目</button>
                  <button className="lb-button" onClick={() => entry ? confirm("删除此条目？保存后生效。", () => {
                    updateChapter({ ...chapter, entries: chapter.entries.filter((item) => item.key !== entry.key) });
                    setSelection({ chapterKey: chapter.key, entryKey: null });
                  }) : confirm(`删除此章节及其中 ${chapter.entries.length} 个条目？保存后生效。`, () => {
                    setDraft((prev) => prev.filter((item) => item.key !== chapter.key)); setSelection(null); setNotice(null);
                  })}>{entry ? "删除条目" : "删除章节"}</button>
                </div>
                {entry ? <>
                  <label className="lb-field">条目名称<input className="lb-input" value={entry.name} onChange={(e) => updateEntry({ ...entry, name: e.target.value })} /></label>
                  <div className="flex flex-wrap items-center gap-3">
                    <button className="lb-button" role="switch" aria-label="条目启用" aria-checked={enabled(entry)} disabled={locked || !entry.id} onClick={() => void toggleEntry(entry)}>{enabled(entry) ? "已启用" : "已停用"}</button>
                    <span style={{ color: "var(--cm-fg-faint)", fontSize: 11 }}>{entry.id ? "开关即时生效，只影响注入，不产生版本。" : "新条目默认启用，保存后可切换。"}</span>
                  </div>
                  <label className="lb-field">关键词（每行一个）<textarea className="lb-input" rows={3} value={entry.keysText} onChange={(e) => updateEntry({ ...entry, keysText: e.target.value })} /></label>
                  <label className="lb-field">内容<textarea className="lb-input" style={{ minHeight: 220, fontFamily: '"Noto Serif SC", "Source Han Serif SC", serif' }} rows={9} value={entry.content} onChange={(e) => updateEntry({ ...entry, content: e.target.value })} /></label>
                </> : <>
                  <label className="lb-field">章节标题<input className="lb-input" value={chapter.title} onChange={(e) => updateChapter({ ...chapter, title: e.target.value })} /></label>
                  <p style={{ color: "var(--cm-fg-muted)" }}>{chapter.entries.length} 条设定</p>
                  {chapter.entries.length === 0 ? <p style={{ color: "var(--cm-fg-faint)" }}>这一章还没有条目。</p> : chapter.entries.map((item) => (
                    <button key={item.key} data-testid="lorebook-chapter-entry" data-id={item.id} className="lb-button" style={{ justifyContent: "flex-start", opacity: enabled(item) ? 1 : .45 }} onClick={() => setSelection({ chapterKey: chapter.key, entryKey: item.key })}>
                      <FileText className="size-3" />{item.name || "（未命名条目）"}{!enabled(item) && " · 停"}
                    </button>
                  ))}
                </>}
              </> : <div className="flex h-full flex-col items-center justify-center gap-3" style={{ color: "var(--cm-fg-muted)" }}>
                <BookOpen className="size-14" style={{ opacity: .3 }} /><p>{loading ? "正在读取世界设定…" : !view ? "读取成功后可编辑世界设定" : "选择一个章节或条目，或新增章节"}</p>
              </div>}
            </fieldset>
            <div className="shrink-0 border-t px-6 py-3" style={{ borderColor: "var(--cm-edge-hairline)" }}>
              <label className="lb-field">修改说明（选填）<input className="lb-input" disabled={locked} value={reason} onChange={(e) => setReason(e.target.value)} placeholder="这次修改了什么" /></label>
            </div>
          </section>
          </>}
        </div>
        <AlertDialog.Root open={confirmation !== null} onOpenChange={(open) => { if (!open) setConfirmation(null); }}>
          <AlertDialog.Overlay className="absolute inset-0 z-10 flex items-center justify-center p-6" style={{ background: "oklch(0 0 0 / .6)" }}>
            <AlertDialog.Content className="flex max-w-sm flex-col gap-5 rounded-xl border p-5" style={{ background: "var(--cm-bg-raised)", borderColor: "var(--cm-edge-border)" }}>
              <AlertDialog.Title className="sr-only">确认修改</AlertDialog.Title>
              <AlertDialog.Description>{confirmation?.message}</AlertDialog.Description>
              <div className="flex justify-end gap-2">
                <AlertDialog.Cancel className="lb-button">取消</AlertDialog.Cancel>
                <AlertDialog.Action className="lb-button" onClick={() => confirmation?.action()}>确认</AlertDialog.Action>
              </div>
            </AlertDialog.Content>
          </AlertDialog.Overlay>
        </AlertDialog.Root>
      </div>
    </>
  );
}
