/**
 * 世界设定管理页 — **只读骨架**。
 *
 * 和角色管理同一套横向布局：顶栏（返回 + 标题）→ 左章节树（240px）+ 右详情。
 *
 * # 这一批只读
 *
 * 编辑（改章节/条目、开关、保存、版本历史）留到下一阶段。这里只回答
 * 「这个世界现在写着什么」：章节树 + 选中章节/条目的详情。**没有输入框、
 * 没有保存按钮、没有版本历史** —— 给了入口却不给改动，比不给入口更糟，
 * 所以顶栏右侧挂一个「只读」标记，让边界一眼可见。
 *
 * 开关状态照 `WorldView.enabled`（运行时开关，按 entry id 索引）显示；
 * 缺键回落到条目自己存的 `enabled`。两者不是一回事（见 `api/index.ts` 里
 * `WorldEntryDto` 的注释），所以这里**显示**而不**改**。
 *
 * 读的是运行配置里的 store，不需要会话 id —— 但后端仍要求有活跃会话
 * （`get_world_lorebook` 从 `state.config` 取 store），没开局时读不到，
 * 界面如实显示那条错误，不假装有一个空世界。
 */

import { useEffect, useMemo, useState } from "react";
import { BookOpen, ChevronDown, ChevronRight, FileText } from "lucide-react";
import {
  getWorldLorebook,
  type WorldChapterDto,
  type WorldEntryDto,
  type WorldViewDto,
} from "../api";

export interface LorebookManagerProps {
  onClose: () => void;
}

// ── CSS 变量（与角色管理同一套 oklch 色板）──────────────────────────────
const CSS_VARS = `
:root {
  --cm-bg-canvas: oklch(0.165 0.012 270);
  --cm-bg-rail: oklch(0.196 0.013 270);
  --cm-bg-raised: oklch(0.232 0.014 270);
  --cm-bg-overlay: oklch(0.268 0.015 270);
  --cm-fg: oklch(0.97 0.004 270);
  --cm-fg-muted: oklch(0.74 0.012 270);
  --cm-fg-subtle: oklch(0.60 0.014 270);
  --cm-fg-faint: oklch(0.48 0.012 270);
  --cm-edge-hairline: oklch(1 0 0 / 7%);
  --cm-edge-border: oklch(1 0 0 / 12%);
  --cm-edge-strong: oklch(1 0 0 / 20%);
  --cm-accent: oklch(0.80 0.11 82);
  --cm-degraded: oklch(0.78 0.14 80);
  --cm-serif: "Noto Serif SC", "Source Han Serif SC", "Songti SC", serif;
}
/* 一块面板装一组字段；面板本身很淡，不铺厚磨砂 */
.lb-panel {
  background: transparent;
  border: 1px solid var(--cm-edge-hairline);
  border-radius: 10px;
}
`;

/** 选中的东西：章节，或章节里的某一条。 */
type Selection = { chapterId: string; entryId: string | null } | null;

export function LorebookManager({ onClose }: LorebookManagerProps) {
  const [view, setView] = useState<WorldViewDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  /** 折叠着的章节 id。默认全展开 —— 树只有两层，收起不是默认该藏的东西。 */
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());
  const [selection, setSelection] = useState<Selection>(null);

  useEffect(() => {
    let cancelled = false;
    void getWorldLorebook()
      .then((raw) => {
        if (cancelled) return;
        // `getWorldLorebook` 是既有 wrapper，返回 unknown —— 形状由后端
        // `WorldView` 定义，这里显式断言成前端契约类型（不改既有 wrapper）。
        setView(raw as WorldViewDto);
        setError(null);
      })
      .catch((e) => {
        if (cancelled) return;
        setError(String(e));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const chapterById = useMemo(() => {
    const map = new Map<string, WorldChapterDto>();
    for (const ch of view?.chapters ?? []) map.set(ch.id, ch);
    return map;
  }, [view]);

  const selectedChapter = selection ? (chapterById.get(selection.chapterId) ?? null) : null;
  const selectedEntry = useMemo(
    () => selectedChapter?.entries.find((e) => e.id === selection?.entryId) ?? null,
    [selectedChapter, selection],
  );

  const toggleChapter = (id: string) => {
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const chapters = view?.chapters ?? [];
  const present = view?.present ?? false;

  return (
    <>
      <style>{CSS_VARS}</style>
      <div
        className="cm-root flex h-full flex-col overflow-hidden"
        style={{ background: "var(--cm-bg-canvas)", color: "var(--cm-fg)" }}
      >
        {/* ── 顶栏 ── */}
        <header
          className="flex items-center gap-3 px-4 border-b"
          style={{
            height: 44,
            borderColor: "var(--cm-edge-hairline)",
            background: "color-mix(in srgb, var(--cm-bg-rail) 95%, transparent)",
          }}
        >
          <button
            onClick={onClose}
            className="rounded-md transition-colors"
            style={{
              padding: "4px 10px",
              border: "1px solid var(--cm-edge-border)",
              background: "var(--cm-bg-overlay)",
              color: "var(--cm-fg-muted)",
              fontSize: 11,
            }}
          >
            ← 返回
          </button>
          <span style={{ color: "var(--cm-fg)", fontWeight: 600, fontSize: 13 }}>世界设定</span>
          {/* 只读标记：这一批能看不能改，边界要写明，别让人找一个不存在的保存按钮。 */}
          <span
            style={{
              marginLeft: "auto",
              fontSize: 10,
              color: "var(--cm-fg-faint)",
              border: "1px solid var(--cm-edge-hairline)",
              borderRadius: 999,
              padding: "2px 8px",
            }}
          >
            只读
          </span>
        </header>

        {/* 全局错误条：读不到设定集（比如没开局）时如实说明，不假装是空世界。 */}
        {error && (
          <div
            className="flex items-center gap-2 px-4 py-1.5"
            style={{
              background: "oklch(0.78 0.14 80 / 0.18)",
              color: "var(--cm-degraded)",
              fontSize: 12,
              borderBottom: "1px solid var(--cm-edge-hairline)",
            }}
          >
            <span className="flex-1">{error}</span>
            <button
              onClick={() => setError(null)}
              style={{ color: "var(--cm-fg-muted)", fontSize: 11 }}
            >
              ✕
            </button>
          </div>
        )}

        {/* ── 主体：左章节树 + 右详情 ── */}
        <div
          className="grid flex-1 min-h-0 overflow-hidden"
          style={{ gridTemplateColumns: "240px 1fr" }}
        >
          {/* 左栏：Chapter → 条目 树（只读）。 */}
          <aside
            className="flex flex-col overflow-hidden border-r"
            style={{
              borderColor: "var(--cm-edge-hairline)",
              background: "color-mix(in srgb, var(--cm-bg-rail) 95%, transparent)",
              width: 240,
              minWidth: 240,
              maxWidth: 240,
              flexShrink: 0,
            }}
          >
            <div
              style={{
                fontSize: 10,
                fontWeight: 600,
                letterSpacing: "0.09em",
                textTransform: "uppercase",
                color: "var(--cm-fg-faint)",
                padding: "12px 14px 8px",
              }}
            >
              章节
            </div>
            <div className="flex-1 overflow-y-auto">
              {loading ? (
                <p
                  style={{
                    padding: "16px 14px",
                    fontSize: 11,
                    color: "var(--cm-fg-faint)",
                    textAlign: "center",
                  }}
                >
                  正在读取世界设定…
                </p>
              ) : !present ? (
                <p
                  style={{
                    padding: "16px 14px",
                    fontSize: 11,
                    lineHeight: 1.7,
                    color: "var(--cm-fg-faint)",
                    textAlign: "center",
                  }}
                >
                  这个世界还没有设定。
                  <br />
                  开一局之后在这里写下它的章节与条目。
                </p>
              ) : chapters.length === 0 ? (
                <p
                  style={{
                    padding: "16px 14px",
                    fontSize: 11,
                    color: "var(--cm-fg-faint)",
                    textAlign: "center",
                  }}
                >
                  设定集是空的。
                </p>
              ) : (
                chapters.map((ch) => {
                  const isCollapsed = collapsed.has(ch.id);
                  const chapterActive = selection?.chapterId === ch.id && selection.entryId === null;
                  const label = ch.title || "（未命名章节）";
                  return (
                    <div key={ch.id}>
                      {/* 章节行：点它 = 看这一章的详情；箭头 = 展开/折叠。两件事分开，
                          免得想选中时顺手把树折起来。 */}
                      <div
                        data-testid="lorebook-chapter"
                        data-id={ch.id}
                        onClick={() => setSelection({ chapterId: ch.id, entryId: null })}
                        className="flex items-center gap-1.5 cursor-pointer"
                        style={{
                          padding: "7px 10px 7px 12px",
                          borderLeft: `2px solid ${chapterActive ? "var(--cm-accent)" : "transparent"}`,
                          background: chapterActive ? "var(--cm-bg-raised)" : "transparent",
                        }}
                        onMouseEnter={(e) => {
                          if (!chapterActive) e.currentTarget.style.background = "var(--cm-bg-raised)";
                        }}
                        onMouseLeave={(e) => {
                          if (!chapterActive) e.currentTarget.style.background = "transparent";
                        }}
                      >
                        <button
                          onClick={(e) => {
                            e.stopPropagation();
                            toggleChapter(ch.id);
                          }}
                          aria-label={isCollapsed ? `展开 ${label}` : `折叠 ${label}`}
                          className="shrink-0 cursor-pointer rounded-sm transition-colors"
                          style={{
                            padding: 1,
                            color: "var(--cm-fg-faint)",
                            border: "1px solid transparent",
                          }}
                          onMouseEnter={(e) => {
                            e.currentTarget.style.color = "var(--cm-fg-muted)";
                            e.currentTarget.style.borderColor = "var(--cm-edge-border)";
                          }}
                          onMouseLeave={(e) => {
                            e.currentTarget.style.color = "var(--cm-fg-faint)";
                            e.currentTarget.style.borderColor = "transparent";
                          }}
                        >
                          {isCollapsed ? (
                            <ChevronRight className="size-3" />
                          ) : (
                            <ChevronDown className="size-3" />
                          )}
                        </button>
                        <span
                          className="min-w-0 flex-1 truncate"
                          style={{ fontSize: 12, color: "var(--cm-fg)" }}
                          title={label}
                        >
                          {label}
                        </span>
                        <span
                          className="shrink-0 tabular-nums"
                          style={{ fontSize: 10, color: "var(--cm-fg-faint)" }}
                        >
                          {ch.entries.length}
                        </span>
                      </div>

                      {/* 条目行：缩进到章节标题之下，停用的变暗（视觉上的「关掉」）。 */}
                      {!isCollapsed &&
                        ch.entries.map((entry) => {
                          const entryActive = selection?.entryId === entry.id;
                          const enabled = view?.enabled?.[entry.id] ?? entry.enabled;
                          return (
                            <div
                              key={entry.id}
                              data-testid="lorebook-entry"
                              data-id={entry.id}
                              onClick={() =>
                                setSelection({ chapterId: ch.id, entryId: entry.id })
                              }
                              className="flex items-center gap-2 cursor-pointer"
                              style={{
                                padding: "6px 12px 6px 28px",
                                borderLeft: `2px solid ${entryActive ? "var(--cm-accent)" : "transparent"}`,
                                background: entryActive ? "var(--cm-bg-raised)" : "transparent",
                                opacity: enabled ? 1 : 0.45,
                              }}
                              onMouseEnter={(e) => {
                                if (!entryActive)
                                  e.currentTarget.style.background = "var(--cm-bg-raised)";
                              }}
                              onMouseLeave={(e) => {
                                if (!entryActive)
                                  e.currentTarget.style.background = "transparent";
                              }}
                            >
                              <FileText
                                className="size-3 shrink-0"
                                style={{ color: "var(--cm-fg-faint)" }}
                              />
                              <span
                                className="min-w-0 flex-1 truncate"
                                style={{ fontSize: 12, color: "var(--cm-fg)" }}
                                title={entry.name}
                              >
                                {entry.name}
                              </span>
                              {!enabled && (
                                <span
                                  className="shrink-0"
                                  style={{ fontSize: 9, color: "var(--cm-fg-faint)" }}
                                  title="已停用"
                                >
                                  停
                                </span>
                              )}
                            </div>
                          );
                        })}
                    </div>
                  );
                })
              )}
            </div>
          </aside>

          {/* 右栏：选中章节 / 条目的详情（只读）。 */}
          <section
            className="relative flex flex-col overflow-hidden h-full"
            style={{ backgroundColor: "var(--cm-bg-canvas)" }}
          >
            <div
              className="flex-1 overflow-y-auto"
              style={{
                padding: "20px 24px",
                display: "flex",
                flexDirection: "column",
                gap: 16,
              }}
            >
              {selectedEntry && selectedChapter ? (
                <EntryDetail
                  chapter={selectedChapter}
                  entry={selectedEntry}
                  enabled={view?.enabled?.[selectedEntry.id] ?? selectedEntry.enabled}
                />
              ) : selectedChapter ? (
                <ChapterDetail
                  chapter={selectedChapter}
                  enabled={view?.enabled ?? {}}
                  onSelectEntry={(entryId) =>
                    setSelection({ chapterId: selectedChapter.id, entryId })
                  }
                />
              ) : (
                <EmptyDetail present={present} />
              )}
            </div>
          </section>
        </div>
      </div>
    </>
  );
}

// ── 详情块 ─────────────────────────────────────────────────────────────

/** 没选中任何东西时的空态。 */
function EmptyDetail({ present }: { present: boolean }) {
  return (
    <div
      className="flex h-full flex-col items-center justify-center"
      style={{ gap: 8, textAlign: "center" }}
    >
      <BookOpen
        className="size-14"
        style={{ color: "var(--cm-fg-faint)", opacity: 0.3 }}
      />
      <p style={{ color: "var(--cm-fg-muted)", fontSize: 13 }}>选择一个章节或条目</p>
      {!present && (
        <p style={{ color: "var(--cm-fg-faint)", fontSize: 11, lineHeight: 1.7 }}>
          这个世界还没有设定 —— 开一局之后在这里写下它的章节与条目。
        </p>
      )}
    </div>
  );
}

function SectionTitle({ children }: { children: string }) {
  return (
    <div
      style={{
        fontSize: 10,
        fontWeight: 600,
        letterSpacing: "0.09em",
        textTransform: "uppercase",
        color: "var(--cm-fg-faint)",
        marginBottom: 6,
      }}
    >
      {children}
    </div>
  );
}

/** 条目详情：名字、出处、开关状态、关键词、正文。全部只读。 */
function EntryDetail({
  chapter,
  entry,
  enabled,
}: {
  chapter: WorldChapterDto;
  entry: WorldEntryDto;
  enabled: boolean;
}) {
  return (
    <>
      <div>
        <SectionTitle>条目</SectionTitle>
        <h2 style={{ fontSize: 18, fontWeight: 600, color: "var(--cm-fg)" }}>{entry.name}</h2>
        <div
          style={{ fontSize: 11, color: "var(--cm-fg-muted)", marginTop: 4 }}
          className="truncate"
          title={entry.id}
        >
          {chapter.title || "（未命名章节）"} · {entry.id}
        </div>
        <div style={{ marginTop: 8 }}>
          <span
            style={{
              fontSize: 10,
              borderRadius: 999,
              padding: "2px 8px",
              border: `1px solid ${enabled ? "var(--cm-edge-border)" : "var(--cm-edge-strong)"}`,
              color: enabled ? "var(--cm-fg-muted)" : "var(--cm-fg-faint)",
              background: enabled ? "transparent" : "oklch(0.196 0.013 270 / 0.6)",
            }}
          >
            {enabled ? "已启用" : "已停用"}
          </span>
        </div>
      </div>

      {entry.keys.length > 0 && (
        <div>
          <SectionTitle>关键词</SectionTitle>
          <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
            {entry.keys.map((k) => (
              <span
                key={k}
                style={{
                  fontSize: 11,
                  color: "var(--cm-fg-muted)",
                  border: "1px solid var(--cm-edge-hairline)",
                  borderRadius: 6,
                  padding: "2px 8px",
                  background: "oklch(0.196 0.013 270 / 0.5)",
                }}
              >
                {k}
              </span>
            ))}
          </div>
        </div>
      )}

      <div>
        <SectionTitle>内容</SectionTitle>
        <div className="lb-panel" style={{ padding: "12px 14px" }}>
          <p
            style={{
              fontSize: 13,
              lineHeight: 1.8,
              whiteSpace: "pre-wrap",
              color: "var(--cm-fg)",
              fontFamily: "var(--cm-serif)",
            }}
          >
            {entry.content || "—"}
          </p>
        </div>
      </div>
    </>
  );
}

/** 章节详情：标题、id、条目数，以及它的条目清单（点一条 = 看那条）。 */
function ChapterDetail({
  chapter,
  enabled,
  onSelectEntry,
}: {
  chapter: WorldChapterDto;
  enabled: Record<string, boolean>;
  onSelectEntry: (entryId: string) => void;
}) {
  return (
    <>
      <div>
        <SectionTitle>章节</SectionTitle>
        <h2 style={{ fontSize: 18, fontWeight: 600, color: "var(--cm-fg)" }}>
          {chapter.title || "（未命名章节）"}
        </h2>
        <div
          style={{ fontSize: 11, color: "var(--cm-fg-muted)", marginTop: 4 }}
          className="truncate"
          title={chapter.id}
        >
          {chapter.id} · {chapter.entries.length} 条
        </div>
      </div>

      <div>
        <SectionTitle>条目</SectionTitle>
        {chapter.entries.length === 0 ? (
          <p style={{ fontSize: 12, color: "var(--cm-fg-faint)" }}>这一章还没有条目。</p>
        ) : (
          <div className="lb-panel">
            {chapter.entries.map((entry, i) => {
              const on = enabled[entry.id] ?? entry.enabled;
              return (
                <div
                  key={entry.id}
                  data-testid="lorebook-chapter-entry"
                  data-id={entry.id}
                  onClick={() => onSelectEntry(entry.id)}
                  className="flex items-center gap-2 cursor-pointer"
                  style={{
                    padding: "9px 12px",
                    borderBottom: i === chapter.entries.length - 1 ? "none" : "1px solid oklch(1 0 0 / 5%)",
                    opacity: on ? 1 : 0.5,
                  }}
                  onMouseEnter={(e) => {
                    e.currentTarget.style.background = "oklch(0.196 0.013 270 / 0.45)";
                  }}
                  onMouseLeave={(e) => {
                    e.currentTarget.style.background = "transparent";
                  }}
                >
                  <FileText
                    className="size-3 shrink-0"
                    style={{ color: "var(--cm-fg-faint)" }}
                  />
                  <span
                    className="min-w-0 flex-1 truncate"
                    style={{ fontSize: 12, color: "var(--cm-fg)" }}
                  >
                    {entry.name}
                  </span>
                  {!on && (
                    <span
                      className="shrink-0"
                      style={{ fontSize: 9, color: "var(--cm-fg-faint)" }}
                      title="已停用"
                    >
                      停
                    </span>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>
    </>
  );
}
