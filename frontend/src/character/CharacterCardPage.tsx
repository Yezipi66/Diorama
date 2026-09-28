import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { PortraitPanel } from "./PortraitPanel";
import { CardFieldRow } from "./CardFieldRow";
import { VersionChain } from "./VersionChain";
import { SkinPanel } from "./SkinPanel";
import { CARD_FIELDS, CardEditResult, CharacterCardData } from "./types";
import {
  PortraitAsset,
  clearPortrait,
  loadPortrait,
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
}: {
  characterId: string;
  cardsDir: string;
  runtime: CharacterRuntime | null;
  onClose: () => void;
}) {
  const [card, setCard] = useState<CharacterCardData | null>(null);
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

  const applySkin = (next: CardSkin) => {
    setSkin(next);
    saveSkin(next);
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

  useEffect(() => {
    setPortrait(loadPortrait(characterId));
    setPortraitError(null);
    setWarnings([]);
    setLastVersion(null);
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
                className="px-2 py-0.5 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-xs text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors"
              >
                {showSkin ? "收起皮肤" : "皮肤"}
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

          {warnings.length > 0 && (
            <div className="mb-3 p-2 border border-[var(--warning, var(--border))] rounded text-xs text-[var(--fg-muted)] space-y-1">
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
                  <div className="border-b border-[var(--cc-border, var(--border))] pb-3">
                    <div className="text-xl font-bold text-[var(--fg)]">{card.core.name}</div>
                    <div className="text-sm text-[var(--fg-muted)]">
                      {card.character_id} — {card.core.species}
                    </div>
                  </div>

                  <div className="cc-section">
                    <SectionTitle>角色卡</SectionTitle>
                    <div className="space-y-4">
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
                  </div>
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

              {card && (
                <div className="cc-section">
                  <SectionTitle>版本链</SectionTitle>
                  <VersionChain characterId={characterId} />
                </div>
              )}

              {card && (
                <div className="text-xs text-[var(--fg-muted)] border-t border-[var(--cc-border, var(--border))] pt-3">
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

function SectionTitle({ children }: { children: React.ReactNode }) {
  return (
    <div className="text-xs font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-2">
      {children}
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
