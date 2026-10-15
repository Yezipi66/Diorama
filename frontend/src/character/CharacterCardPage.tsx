import { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { PortraitPanel } from "./PortraitPanel";
import { CardFieldRow } from "./CardFieldRow";
import { VersionChain } from "./VersionChain";
import { SkinPanel } from "./SkinPanel";
import { MemoryBrowser } from "../components/MemoryBrowser";
import { CharacterStatusEditor } from "../components/CharacterStatusEditor";
import { CARD_FIELDS, CardEditResult, CharacterCardData } from "./types";
import {
  PortraitAsset,
  clearPortrait,
  loadPortrait,
  loadPortraitFromCards,
  savePortrait,
} from "./portrait";
import { CardSkin, loadSkin, saveSkin, skinVars } from "./skin";
import { useDivergenceCounts } from "./useDivergence";
import { DivergenceBadge } from "./DivergenceBadge";

/** ⭐ Runtime state, as the world dump reports it. */
export interface CharacterRuntime {
  health?: string;
  location?: string;
}

/** Cold start status returned by the get_cold_start_status command. */
interface ColdStartStatus {
  is_active: boolean;
  rounds_remaining: number | null;
  policy: string;
}


/**
 * ⭐ The character card page.
 *
 * The whole screen is one bordered, textured container, because the ceremony
 * the layout is after comes from the frame rather than from decoration: a title
 * bar with a gradient under it is a heading, and a box you can see the edges of
 * is a card. Everything inside is then free to be plain.
 *
 * The card's fields and the character's state are in separate blocks and are
 * labelled as such, because they answer different questions and have different
 * fates: the card is who somebody *is* and travels when shared, while the state
 * is who they have *become* in this story and never leaves this machine.
 */
export function CharacterCardPage({
  characterId,
  cardsDir,
  runtime,
  onClose,
  onImportSuccess,
  onRuntimeUpdated,
}: {
  characterId: string;
  cardsDir: string;
  runtime: CharacterRuntime | null;
  onClose: () => void;
  /** Called after a successful import so the parent can refresh the character list. */
  onImportSuccess?: (name: string) => void;
  /** Called after a successful status update so the parent can refresh runtime state. */
  onRuntimeUpdated?: () => void;
}) {
  const [card, setCard] = useState<CharacterCardData | null>(null);
  // ⭐ Read once per character, and not re-read on a timer. A role-world changes
  // every fifty turns, so polling for it would be polling far faster than it can
  // possibly change — and this page has no notification when one lands. The
  // honest shape is a fetch when the page opens; if a later pass wants it live,
  // that wants an event from the write lane, not a tighter interval.
  const [loadedReading, setLoadedReading] = useState<string | null>(null);
  const [readingFailed, setReadingFailed] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  // ⭐ Consequences of edits just made, shown but never acted on. A blocking
  // confirmation here would be a dialog asking whether the user may do the
  // thing they opened this screen to do; the answer is always yes, so the
  // dialog would only ever teach them to click through it.
  const [warnings, setWarnings] = useState<CardEditResult["warnings"]>([]);
  const [lastVersion, setLastVersion] = useState<number | null>(null);
  const [portrait, setPortrait] = useState<PortraitAsset | null>(null);
  const [portraitError, setPortraitError] = useState<string | null>(null);
  // ⭐ One skin for the whole app, not one per character. A card is a document
  // about somebody; the frame around it is the furniture of the room the
  // document is in, and a per-character frame would mean a different looking
  // card for every person with no way to see them side by side.
  const [skin, setSkin] = useState<CardSkin>(loadSkin);
  const [showSkin, setShowSkin] = useState(false);
  // ⭐ Live, not fetched once: a counter that only refreshes on a page reload
  // is a counter nobody watches.
  const divergence = useDivergenceCounts(characterId);
  // ⭐ Tab switch between the card fields and the memory browser. A simple
  // state, not a tab component: the page already has one primary tab (the
  // card), and a second panel for memories is enough of a reason to split —
  // a full tab chrome would be overkill for two panels.
  const [activeTab, setActiveTab] = useState<"card" | "memory" | "status">("card");

  // ⭐ Collapsible advanced definitions: the editable card fields are the
  // "advanced" part of the page — they are what a person changes, not what
  // they read. Collapsed by default so the page opens to the portrait and
  // the character's name, not to a wall of text inputs. A chevron + 150ms
  // transition follows the Rivet accordion pattern: the toggle is always
  // visible, the body slides open and shut.
  const [advancedOpen, setAdvancedOpen] = useState(false);

  // ⭐ Multi-greeting state. A card may carry one or more alternative
  // greetings; if there is more than one the user can cycle through them
  // with left/right arrows. A single greeting shows without chrome —
  // adding arrows to a one-item carousel would be a control that does
  // nothing.
  const [greetingIndex, setGreetingIndex] = useState(0);
  const greetings = useMemo(() => {
    const raw = card?.cold_start;
    if (!raw) return [];
    // The backend stores greetings as either a single string or an array.
    // Accept both shapes so a card written either way displays.
    const list = Array.isArray(raw) ? raw : [raw];
    return list.filter((g): g is string => typeof g === "string" && g.trim().length > 0);
  }, [card]);

  // ⭐ Add-to-session state. The same command the sidebar uses, surfaced
  // on the card page so a person reading a card can act on what they
  // read without going back to the sidebar first.
  const [addingToSession, setAddingToSession] = useState(false);
  const [addToSessionError, setAddToSessionError] = useState<string | null>(null);

  // ⭐ Cold start status and retire state. The status is fetched once per
  // character and after a retire action. The retire button only shows when
  // the cold start is still active.
  const [coldStartStatus, setColdStartStatus] = useState<ColdStartStatus | null>(null);
  const [retiringColdStart, setRetiringColdStart] = useState(false);
  const [retireError, setRetireError] = useState<string | null>(null);

  const handleAddToSession = async () => {
    setAddingToSession(true);
    setAddToSessionError(null);
    try {
      await invoke("add_character_to_session", {
        cardsDir,
        characterId,
      });
      onClose();
    } catch (e: any) {
      setAddToSessionError(e?.toString() || "添加角色失败");
    } finally {
      setAddingToSession(false);
    }
  };

  const loadColdStartStatus = useCallback(async () => {
    try {
      const status = await invoke<ColdStartStatus>("get_cold_start_status", {
        cardsDir,
        characterId,
      });
      setColdStartStatus(status);
    } catch {
      // Non-fatal: the status section will just not show.
    }
  }, [characterId, cardsDir]);

  const handleRetireColdStart = async () => {
    setRetiringColdStart(true);
    setRetireError(null);
    try {
      await invoke("retire_cold_start", { characterId });
      await loadColdStartStatus();
    } catch (e: any) {
      setRetireError(e?.toString() || "退役失败");
    } finally {
      setRetiringColdStart(false);
    }
  };

  // ⭐ Export/import state: a single in-flight flag and a result line. The
  // result is shown inline rather than as a toast because a user who has just
  // exported a character wants to see *where* it went, and a toast that
  // disappears after three seconds is not an answer to that.
  const [exporting, setExporting] = useState(false);
  const [exportResult, setExportResult] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);
  const [importResult, setImportResult] = useState<string | null>(null);

  const applySkin = (next: CardSkin) => {
    setSkin(next);
    saveSkin(next);
  };

  const handleExport = async () => {
    setExporting(true);
    setExportResult(null);
    try {
      const outPath = await invoke<string | null>("save_file_dialog");
      if (!outPath) {
        setExporting(false);
        return;
      }
      const result = await invoke<{
        character_id: string;
        message: string;
        path: string;
        versions: number;
        baseline_version: number;
        name: string;
      }>("export_character_char", { characterId, outPath });
      setExportResult(result.message);
    } catch (e: any) {
      setExportResult(e?.toString() || "导出失败");
    } finally {
      setExporting(false);
    }
  };

  const handleImport = async () => {
    setImporting(true);
    setImportResult(null);
    try {
      const path = await invoke<string | null>("open_file_dialog");
      if (!path) {
        setImporting(false);
        return;
      }
      const result = await invoke<{
        character_id: string;
        message: string;
        path: string;
        versions: number;
        baseline_version: number;
        name: string;
      }>("import_character_char", { path });
      setImportResult(result.message);
      onImportSuccess?.(result.name);
    } catch (e: any) {
      setImportResult(e?.toString() || "导入失败");
    } finally {
      setImporting(false);
    }
  };

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const data = await invoke<CharacterCardData>("get_character_card", {
        cardsDir,
        characterId,
      });
      setCard(data);
    } catch (e: any) {
      setError(e?.toString() || "无法加载角色卡");
    } finally {
      setLoading(false);
    }
  }, [characterId, cardsDir]);

  useEffect(() => { void load(); }, [load]);

  useEffect(() => { void loadColdStartStatus(); }, [loadColdStartStatus]);

  useEffect(() => {
    setPortraitError(null);
    setWarnings([]);
    setLastVersion(null);

    // ⭐ Reset before fetching, so switching from a character who has a reading
    // to one who does not shows "not yet" immediately rather than the previous
    // character's opinion for as long as the fetch takes. The stale value would
    // otherwise be on screen under a different name.
    setLoadedReading(null);
    setReadingFailed(false);

    // Try cards directory first, then fallback to localStorage
    void (async () => {
      const fromCards = await loadPortraitFromCards(characterId, cardsDir);
      if (fromCards) {
        setPortrait(fromCards);
        return;
      }
      setPortrait(loadPortrait(characterId));
    })();

    void (async () => {
      try {
        const reading = await invoke<string | null>("get_role_world", {
          character: characterId,
        });
        setLoadedReading(reading);
      } catch {
        // ⚠ Reported as "cannot read", not as "no reading". A character with no
        // reading and a store that would not answer are different facts, and the
        // second one is worth knowing about — it is the difference between a
        // character being new and the page being broken.
        setReadingFailed(true);
      }
    })();
  }, [characterId]);

  const putPortrait = (asset: PortraitAsset) => {
    const problem = savePortrait(characterId, asset);
    setPortraitError(problem);
    if (!problem) setPortrait(asset);
  };

  // The edit wrote a new *version*; the JSON file on disk is the authored card
  // and is deliberately never rewritten, so the value on screen is updated from
  // what the backend says it stored rather than from the local textarea.
  const onSaved = async (result: CardEditResult) => {
    setWarnings(result.warnings);
    setLastVersion(result.version);
    await load();
  };

  // The backdrop is the portrait itself, defocused. No portrait means no
  // backdrop: an empty card with a texture reads as a card, and a card with a
  // grey rectangle where a person should be reads as a broken one.
  const backdrop =
    skin.backdropSource === "portrait" && portrait ? portrait.dataUrl : null;

  return (
    <div className="cc-root h-full" style={skinVars(skin, backdrop)}>
      {/* Two stacked layers, not one: the backdrop is blurred, and a blur on
          the container would blur the text sitting on top of it as well. */}
      <div className="cc-backdrop" aria-hidden="true" />
      <div className="cc-scroll">
        <div className="cc-frame" style={{ borderRadius: "var(--cc-frame-radius)" }}>
          <div className="flex items-center justify-between mb-4">
            <h2 className="text-lg font-bold text-[var(--cc-accent, var(--accent))]">
              {card?.core.name ?? characterId}
            </h2>
            <div className="flex items-center gap-2">
              <button
                onClick={() => setShowSkin(!showSkin)}
                className="px-2 py-0.5 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-xs text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors"
              >
                {showSkin ? "收起皮肤" : "皮肤"}
              </button>
              <button
                onClick={handleExport}
                disabled={exporting}
                className="px-2 py-0.5 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-xs text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors disabled:opacity-50"
                title="导出为 .char 文件"
              >
                {exporting ? "导出中…" : "导出 .char"}
              </button>
              <button
                onClick={handleImport}
                disabled={importing}
                className="px-2 py-0.5 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-xs text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors disabled:opacity-50"
                title="从 .char 文件导入"
              >
                {importing ? "导入中…" : "导入 .char"}
              </button>
              <button
                onClick={handleAddToSession}
                disabled={addingToSession}
                className="px-2 py-0.5 rounded bg-[var(--accent)] text-[var(--bg-canvas)] text-xs font-medium hover:opacity-85 transition-opacity disabled:opacity-50"
                title="添加到当前会话"
              >
                {addingToSession ? "添加中…" : "添加到会话"}
              </button>
              <button
                onClick={onClose}
                className="text-[var(--fg-muted)] hover:text-[var(--fg)] text-lg transition-colors"
                title="关闭"
              >
                ✕
              </button>
            </div>
          </div>

          {showSkin && (
            <div className="cc-section mb-4">
              <SectionTitle>皮肤</SectionTitle>
              <SkinPanel
                skin={skin}
                onChange={applySkin}
                hasPortrait={portrait !== null}
              />
            </div>
          )}

          {loading && <div className="text-[var(--fg-muted)]">加载中…</div>}
          {error && <div className="text-[var(--error)] break-words">{error}</div>}
          {exportResult && (
            <div className="mb-3 p-2 border border-[var(--cc-border, var(--edge-border))] rounded text-xs text-[var(--fg-muted)] break-words">
              {exportResult}
            </div>
          )}
          {importResult && (
            <div className="mb-3 p-2 border border-[var(--cc-border, var(--edge-border))] rounded text-xs text-[var(--fg-muted)] break-words">
              {importResult}
            </div>
          )}

          {warnings.length > 0 && (
            <div className="mb-3 p-2 border border-[var(--warning, var(--edge-border))] rounded text-xs text-[var(--fg-muted)] space-y-1">
              <div className="text-[var(--fg)]">已保存，但请注意：</div>
              {warnings.map((w, i) => (
                <div key={i}>· {w.message}</div>
              ))}
            </div>
          )}
          {lastVersion !== null && (
            <div className="mb-3 text-xs text-[var(--fg-muted)]">
              已写入版本 v{lastVersion}，可在下方「版本链」查看历史或切回基线。
            </div>
          )}

          <div className="flex flex-col xl:flex-row gap-6">
            <div className="shrink-0">
              <PortraitPanel
                asset={portrait}
                onAssetChange={putPortrait}
                onClear={() => {
                  clearPortrait(characterId);
                  setPortrait(null);
                }}
                saveError={portraitError}
              />
            </div>

            <div className="flex-1 min-w-0 space-y-4">
              {card && (
                <>
                  <div className="border-b border-[var(--cc-border, var(--edge-border))] pb-3">
                    <div className="text-xl font-bold text-[var(--fg)]">{card.core.name}</div>
                    <div className="text-sm text-[var(--fg-muted)]">
                      {card.character_id} — {card.core.species}
                    </div>
                  </div>

                  {greetings.length > 0 && (
                    <div className="cc-section">
                      <SectionTitle>开场白</SectionTitle>
                      {greetings.length === 1 ? (
                        <p className="text-xs leading-relaxed break-words whitespace-pre-wrap text-[var(--fg)]">
                          {greetings[0]}
                        </p>
                      ) : (
                        <div className="space-y-2">
                          <div className="flex items-center gap-2">
                            <button
                              onClick={() => setGreetingIndex((i) => (i - 1 + greetings.length) % greetings.length)}
                              className="px-2 py-0.5 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-xs text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors"
                              title="上一条"
                            >
                              ←
                            </button>
                            <span className="text-xs text-[var(--fg-muted)]">
                              {greetingIndex + 1} / {greetings.length}
                            </span>
                            <button
                              onClick={() => setGreetingIndex((i) => (i + 1) % greetings.length)}
                              className="px-2 py-0.5 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-xs text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors"
                              title="下一条"
                            >
                              →
                            </button>
                          </div>
                          <p className="text-xs leading-relaxed break-words whitespace-pre-wrap text-[var(--fg)]">
                            {greetings[greetingIndex]}
                          </p>
                        </div>
                      )}
                    </div>
                  )}

                  {addToSessionError && (
                    <div className="mb-3 p-2 border border-[var(--error, var(--edge-border))] rounded text-xs text-[var(--error)] break-words">
                      {addToSessionError}
                    </div>
                  )}

                  {/*
                    Tab bar: card fields vs. memories. The card is who somebody
                    *is* and travels when shared; the memory is what they have
                    *become* in this story and never leaves this machine. The
                    tabs keep both reachable without making the page a pile of
                    sections nobody can scan.
                  */}
                  <div className="flex gap-1 border-b border-[var(--cc-border, var(--edge-border))] pb-0">
                    <TabButton
                      active={activeTab === "card"}
                      onClick={() => setActiveTab("card")}
                    >
                      角色卡
                    </TabButton>
                    <TabButton
                      active={activeTab === "memory"}
                      onClick={() => setActiveTab("memory")}
                    >
                      记忆
                    </TabButton>
                    <TabButton
                      active={activeTab === "status"}
                      onClick={() => setActiveTab("status")}
                    >
                      状态
                    </TabButton>
                  </div>

                  {activeTab === "card" && (
                    <div className="cc-section">
                      <button
                        onClick={() => setAdvancedOpen(!advancedOpen)}
                        className="w-full flex items-center justify-between group"
                      >
                        <SectionTitle>角色卡</SectionTitle>
                        <span className="text-[var(--fg-muted)] group-hover:text-[var(--fg)] transition-colors text-xs">
                          {advancedOpen ? "▲" : "▼"}
                        </span>
                      </button>
                      {advancedOpen && (
                        <div className="space-y-4 mt-2">
                          {CARD_FIELDS.map((f) => (
                            <CardFieldRow
                              key={f.path}
                              field={f}
                              card={card}
                              divergence={divergence}
                              onSaved={onSaved}
                              disabled={loading}
                            />
                          ))}
                        </div>
                      )}
                    </div>
                  )}

                  {activeTab === "memory" && (
                    <div className="cc-section">
                      <SectionTitle>记忆</SectionTitle>
                      <MemoryBrowser characterId={characterId} />
                    </div>
                  )}

                  {activeTab === "status" && (
                    <div className="space-y-4">
                      <div className="cc-section">
                        <SectionTitle>状态修改</SectionTitle>
                        <p className="text-xs text-[var(--fg-muted)] mb-2">
                          手动修改角色位置和健康状态。如果有 StateLlm 后台任务正在运行，修改会被拒绝。
                        </p>
                        <CharacterStatusEditor
                          characterId={characterId}
                          initialHealth={runtime?.health}
                          initialLocation={runtime?.location}
                          onUpdated={() => {
                            load();
                            onRuntimeUpdated?.();
                          }}
                        />
                      </div>

                      {coldStartStatus && coldStartStatus.policy !== "None" && (
                        <div className="cc-section">
                          <SectionTitle>冷启动</SectionTitle>
                          <div className="flex items-center justify-between text-xs mb-2">
                            <span className="text-[var(--fg-muted)]">
                              策略：{coldStartStatus.policy}
                            </span>
                            <span className={coldStartStatus.is_active ? "text-[var(--fg)]" : "text-[var(--inactive)]"}>
                              {coldStartStatus.is_active ? "生效中" : "已退役"}
                            </span>
                          </div>
                          {coldStartStatus.is_active && (
                            <div className="space-y-2">
                              {coldStartStatus.rounds_remaining !== null && (
                                <p className="text-xs text-[var(--fg-muted)]">
                                  剩余轮次：{coldStartStatus.rounds_remaining}
                                </p>
                              )}
                              <button
                                onClick={handleRetireColdStart}
                                disabled={retiringColdStart}
                                className="px-3 py-1 text-xs rounded bg-[var(--error)] text-[var(--fg)] hover:opacity-85 transition-opacity disabled:opacity-50"
                              >
                                {retiringColdStart ? "退役中…" : "退役冷启动"}
                              </button>
                              {retireError && (
                                <p className="text-xs text-[var(--error)]">{retireError}</p>
                              )}
                            </div>
                          )}
                        </div>
                      )}
                    </div>
                  )}
                </>
              )}

              {/*
                The state block reads from what the runtime reports about this
                character, not from the card. Health and location are all the world
                dump carries today; emotion and relationships have no command yet,
                so they are marked absent rather than filled with the card's own
                defaults — showing a default as if it were the current value would
                be a lie about a running story.
              */}
              <div className="cc-section">
                <SectionTitle>角色状态（不参与分享）</SectionTitle>
                <div className="grid grid-cols-2 gap-x-4 gap-y-1 text-xs">
                  <StateCell label="健康" value={runtime?.health} />
                  <StateCell label="位置" value={runtime?.location} />
                  {/* Emotion and relationships are observed fields, so they get
                      a counter even though nothing reports their value yet: the
                      streak is real and is exactly what the page can honestly
                      show about them. */}
                  <StateCell
                    label="情绪"
                    value={undefined}
                    missing
                    badge={<DivergenceBadge counterKey="emotional_state" view={divergence} />}
                  />
                  <StateCell
                    label="关系"
                    value={undefined}
                    missing
                    badge={<DivergenceBadge counterKey="relationship_state" view={divergence} />}
                  />
                </div>
              </div>

              {/*
                ⭐ Outside the `{card && ...}` guard on purpose. A role-world is
                keyed by (session, character) and belongs to a story, not to a
                card — and `project_character_state_only` sets it to None for
                every card, so a character whose card failed to load can still
                have an opinion the page should show. Gating it on the card would
                hide exactly the case where there is something to say.
              */}
              <RoleWorldPanel
                reading={loadedReading}
                failed={readingFailed}
              />

              {card && (
                <div className="cc-section">
                  <SectionTitle>版本链</SectionTitle>
                  <VersionChain characterId={characterId} />
                </div>
              )}

              {card && (
                <div className="text-xs text-[var(--fg-muted)] border-t border-[var(--cc-border, var(--edge-border))] pt-3">
                  手动编辑会作为新版本记入历史，随时可以切回基线。列表字段用{" "}
                  <code>; </code> 分隔多项。 · schema {card.schema_version}
                </div>
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}

function TabButton({
  active,
  onClick,
  children,
}: {
  active: boolean;
  onClick: () => void;
  children: React.ReactNode;
}) {
  return (
    <button
      onClick={onClick}
      className={`px-3 py-1 text-xs font-semibold rounded-t transition-colors ${
        active
          ? "bg-[var(--cc-bg, var(--bg-raised))] border border-b-0 border-[var(--cc-border, var(--edge-border))] text-[var(--fg)] -mb-px"
          : "text-[var(--fg-muted)] hover:text-[var(--fg)]"
      }`}
    >
      {children}
    </button>
  );
}

function SectionTitle({ children }: { children: React.ReactNode }) {
  return (
    <div className="text-xs font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-2">
      {children}
    </div>
  );
}

/**
 * ⭐ feat/worldview: this character's own reading of the world's rules.
 *
 * A block of prose rather than a `StateCell`, because it is a paragraph and not
 * a value: a reading runs to a few sentences, and truncating it to a two-column
 * grid cell would show a fragment of an opinion and present it as the whole of
 * it.
 *
 * Its own section, below the state, for the reason the page already draws
 * elsewhere — the state is facts an observer would agree on, and this is one
 * character's conclusion, which may be wrong and may differ from a second
 * character in the same room. The heading says which, so a reader does not have
 * to know the difference.
 *
 * Three states, all distinguished: formed, not yet, and unreadable. "Not yet" is
 * the ordinary case for roughly the first twenty turns and is not a defect, so
 * it is not styled as one.
 */
function RoleWorldPanel({
  reading,
  failed,
}: {
  reading: string | null;
  failed: boolean;
}) {
  if (failed) {
    return (
      <div className="cc-section">
        <SectionTitle>角色立场</SectionTitle>
        <p className="text-xs text-[var(--inactive)]">
          读取失败 — 存储没有回答。这与「尚未形成立场」不同。
        </p>
      </div>
    );
  }
  if (reading === null) {
    return (
      <div className="cc-section">
        <SectionTitle>角色立场</SectionTitle>
        <p className="text-xs text-[var(--inactive)]">
          尚未形成 — 约二十轮后由后台生成，也可在对话中由角色自己要求重想。
        </p>
      </div>
    );
  }
  return (
    <div className="cc-section">
      <SectionTitle>角色立场（他怎么看这个世界）</SectionTitle>
      <p className="text-xs leading-relaxed break-words whitespace-pre-wrap text-[var(--fg)]">
        {reading}
      </p>
    </div>
  );
}

function StateCell({
  label,
  value,
  missing,
  badge,
}: {
  label: string;
  value: string | undefined;
  missing?: boolean;
  /** A counter for a field the runtime observes but does not yet report. */
  badge?: React.ReactNode;
}) {
  return (
    <div className="flex gap-2">
      <span className="text-[var(--fg-muted)] shrink-0">{label}</span>
      <span className={missing ? "text-[var(--inactive)]" : "break-words"}>
        {value ?? (missing ? "未接入" : "—")}
      </span>
      {badge && <span className="ml-auto shrink-0">{badge}</span>}
    </div>
  );
}
