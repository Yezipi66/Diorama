import { useState, useEffect, useCallback, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { CharacterCardData, CARD_FIELDS, CardEditResult, PortraitHue } from "./types";
import { CardFieldRow } from "./CardFieldRow";
import { VersionChain } from "./VersionChain";
import { DivergenceBadge } from "./DivergenceBadge";
import { useDivergenceCounts } from "./useDivergence";
import {
  PortraitAsset,
  clearPortrait,
  loadPortrait,
  loadPortraitFromCards,
  savePortrait,
  importPortraitFile,
} from "./portrait";
import { CharacterCreateForm, CreateCharacterResult } from "./CharacterCreateForm";
import type { CharacterSummary } from "./CharacterCardListPage";
import { Button } from "../components/ui/button";
import { Tabs, TabsList, TabsTrigger, TabsContent } from "../components/ui/tabs";

/**
 * ⭐ The character manager page (demo-v6 layout).
 *
 * The whole screen is one bordered container with three zones:
 *   - topbar: back + title (no portrait here)
 *   - left rail: character list + "new" button (no portrait here)
 *   - right detail: portrait as background + dark mask + shared identity
 *     header + tabbed field area
 *
 * The portrait covers the entire right detail area at 75% opacity, with a
 * left-dark-to-right-light gradient mask so text stays readable. Identity
 * (avatar + name + meta) is shared across both tabs and sits above the tab
 * switcher. Tabs toggle between editable "角色状态" and read-only "角色卡".
 *
 * Portrait zoom uses CSS `transform: scale()` on the background image;
 * upload reuses `importPortraitFile` + `savePortrait`.
 *
 * Color extraction tries the backend `get_portrait_hue` command; if it does
 * not exist or fails, the page falls back to a neutral hue (270).
 */
export function CharacterManagerPage({
  cardsDir,
  onClose,
}: {
  cardsDir: string;
  onClose: () => void;
}) {
  const [characters, setCharacters] = useState<CharacterSummary[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);

  // Card data for the selected character
  const [card, setCard] = useState<CharacterCardData | null>(null);
  const [cardLoading, setCardLoading] = useState(false);

  // Portrait for the selected character
  const [portrait, setPortrait] = useState<PortraitAsset | null>(null);
  const [portraitError, setPortraitError] = useState<string | null>(null);

  // Portrait zoom (100 = default)
  const [zoom, setZoom] = useState(100);

  // Active tab: "state" (editable) or "card" (read-only)
  const [activeTab, setActiveTab] = useState<"state" | "card">("state");

  // Color extraction result (null = neutral fallback)
  const [charHue, setCharHue] = useState<number | null>(null);

  // Divergence counts for the selected character
  const divergence = useDivergenceCounts(selectedId ?? "");

  // Warnings from the last card edit
  const [warnings, setWarnings] = useState<CardEditResult["warnings"]>([]);

  // Show the create-character form (replaces the detail area)
  const [showCreateForm, setShowCreateForm] = useState(false);

  // Remember which tab was active before entering create flow
  const tabBeforeCreateRef = useRef<"state" | "card">("state");

  // Avatar crop editing state
  const [editingAvatar, setEditingAvatar] = useState(false);
  const [avatarDraft, setAvatarDraft] = useState<import("./portrait").AvatarCrop | null>(null);

  const fileInputRef = useRef<HTMLInputElement>(null);

  // ---- Character list ----

  const loadCharacters = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const result = await invoke<CharacterSummary[]>("list_characters", { cardsDir });
      setCharacters(result);
      // Auto-select the first character if nothing is selected
      setSelectedId((prev) => prev ?? (result.length > 0 ? result[0].character_id : null));
    } catch (e: any) {
      setError(e?.toString() ?? "无法加载角色列表");
    } finally {
      setLoading(false);
    }
  }, [cardsDir]);

  useEffect(() => { void loadCharacters(); }, [loadCharacters]);

  // ---- Card data for selected character ----

  const loadCard = useCallback(async (characterId: string) => {
    setCardLoading(true);
    try {
      const data = await invoke<CharacterCardData>("get_character_card", {
        cardsDir,
        characterId,
      });
      setCard(data);
    } catch (e: any) {
      setCard(null);
      setError(e?.toString() ?? "无法加载角色卡");
    } finally {
      setCardLoading(false);
    }
  }, [cardsDir]);

  useEffect(() => {
    if (selectedId) void loadCard(selectedId);
  }, [selectedId, loadCard]);

  // ---- Portrait for selected character ----

  const loadPortraitFor = useCallback(async (characterId: string) => {
    setPortraitError(null);
    // Try cards directory first, then fallback to localStorage
    const fromCards = await loadPortraitFromCards(characterId, cardsDir);
    if (fromCards) {
      setPortrait(fromCards);
      return;
    }
    setPortrait(loadPortrait(characterId));
  }, [cardsDir]);

  useEffect(() => {
    if (selectedId) void loadPortraitFor(selectedId);
    else setPortrait(null);
  }, [selectedId, loadPortraitFor]);

  // ---- Color extraction ----

  useEffect(() => {
    if (!selectedId) {
      setCharHue(null);
      return;
    }
    let cancelled = false;
    (async () => {
      try {
        // ⭐ Try the backend color-extraction command. If it does not exist
        // or fails, fall back to a neutral hue — the page must never be
        // blocked by a missing command.
        const result = await invoke<PortraitHue>("get_portrait_hue", { characterId: selectedId });
        if (!cancelled && result.hue != null) {
          setCharHue(result.hue);
        }
      } catch {
        // Command does not exist or failed — keep neutral fallback
      }
    })();
    return () => { cancelled = true; };
  }, [selectedId]);

  // ---- Character operations ----

  const handleDelete = async (characterId: string, e: React.MouseEvent) => {
    e.stopPropagation();
    if (!window.confirm(`确定要删除角色 ${characterId} 吗？此操作不可恢复。`)) return;
    try {
      await invoke("delete_character", { cardsDir, characterId });
      setCharacters((prev) => prev.filter((c) => c.character_id !== characterId));
      if (selectedId === characterId) {
        setSelectedId(null);
        setCard(null);
        setPortrait(null);
      }
    } catch (err: any) {
      setError(err?.toString() ?? "删除角色失败");
    }
  };

  const handleToggleActive = async (characterId: string, currentlyActive: boolean, e: React.MouseEvent) => {
    e.stopPropagation();
    try {
      await invoke("set_character_active", {
        cardsDir,
        characterId,
        active: !currentlyActive,
      });
      setCharacters((prev) =>
        prev.map((c) =>
          c.character_id === characterId ? { ...c, active: !currentlyActive } : c
        )
      );
    } catch (err: any) {
      setError(err?.toString() ?? "切换角色状态失败");
    }
  };

  const handleCreateSuccess = async (result: CreateCharacterResult) => {
    setShowCreateForm(false);
    await loadCharacters();
    setSelectedId(result.character_id);
    setCard(null);
    setPortrait(null);
    setCharHue(null);
    // ⭐ Stay on the tab that was active before entering create flow
    setActiveTab(tabBeforeCreateRef.current);
  };

  // ---- Portrait upload ----

  const handlePortraitUpload = async (file: File) => {
    if (!selectedId) return;
    setPortraitError(null);
    const result = await importPortraitFile(file);
    if (result.error) {
      setPortraitError(result.error);
      return;
    }
    const problem = savePortrait(selectedId, result.asset);
    if (problem) {
      setPortraitError(problem);
      return;
    }
    setPortrait(result.asset);
  };

  const handlePortraitClear = () => {
    if (!selectedId) return;
    clearPortrait(selectedId);
    setPortrait(null);
  };

  // ---- Avatar editing ----

  const handleAvatarClick = () => {
    if (!portrait) return;
    setAvatarDraft(portrait.avatar);
    setEditingAvatar(true);
  };

  const handleAvatarCropSave = () => {
    if (!portrait || !avatarDraft || !selectedId) return;
    const updated = { ...portrait, avatar: avatarDraft };
    const problem = savePortrait(selectedId, updated);
    if (problem) {
      setPortraitError(problem);
      return;
    }
    setPortrait(updated);
    setEditingAvatar(false);
    setAvatarDraft(null);
  };

  const handleAvatarCropCancel = () => {
    setEditingAvatar(false);
    setAvatarDraft(null);
  };

  // ---- Card edit ----

  const onSaved = async (result: CardEditResult) => {
    setWarnings(result.warnings);
    if (selectedId) await loadCard(selectedId);
  };

  // ---- Derived state ----

  const selectedChar = characters.find((c) => c.character_id === selectedId) ?? null;
  const avatarDataUrl = portrait?.dataUrl ?? null;
  const avatarCrop = portrait?.avatar ?? null;

  // ---- Render ----

  return (
    <div
      className="h-full flex flex-col bg-[var(--bg-canvas)] overflow-hidden"
      style={{ "--char-hue": charHue ?? 270 } as React.CSSProperties}
    >
      {/* ── 顶栏 ── */}
      <header className="flex items-center gap-3 px-4 h-11 border-b border-[var(--edge-hairline)] bg-[var(--bg-rail)] shrink-0">
        <Button variant="ghost" size="sm" onClick={onClose} className="px-2 py-0.5 text-xs">
          ← 返回
        </Button>
        <span className="text-sm font-semibold text-[var(--fg)]">角色管理</span>
        <div className="flex-1" />
      </header>

      {/* ── 主体两栏 ── */}
      <div className="flex-1 grid grid-cols-[220px_1fr] overflow-hidden">
        {/* ── 左栏：角色列表 ── */}
        <aside className="border-r border-[var(--edge-hairline)] flex flex-col bg-[var(--bg-rail)] overflow-hidden">
          <div className="px-3 pt-3 pb-2 text-[10px] font-semibold uppercase tracking-[.09em] text-[var(--fg-faint)]">
            角色
          </div>
          <div className="flex-1 overflow-y-auto">
            {loading && <div className="text-xs text-[var(--fg-muted)] text-center py-4">加载中…</div>}
            {!loading && characters.length === 0 && (
              <div className="text-xs text-[var(--fg-faint)] text-center py-4">暂无角色</div>
            )}
            {!loading && characters.map((c) => (
              <div
                key={c.character_id}
                className={`group flex items-center gap-2.5 px-3 py-2 border-l-2 transition-colors cursor-pointer ${
                  c.character_id === selectedId
                    ? "border-l-[var(--char-600)] bg-[var(--bg-raised)]"
                    : "border-l-transparent hover:bg-[var(--bg-raised)]"
                }`}
                onClick={() => {
                  setSelectedId(c.character_id);
                  setWarnings([]);
                  setZoom(100);
                }}
              >
                {/* Avatar circle */}
                <span
                  className="w-8 h-8 rounded-full shrink-0 bg-[var(--bg-overlay)] border border-[var(--edge-border)] flex items-center justify-center font-serif text-sm text-[var(--fg-muted)] overflow-hidden"
                >
                  {c.name[0]}
                </span>
                <span className="min-w-0 flex-1">
                  <span className="block text-[13px] font-medium text-[var(--fg)] truncate">{c.name}</span>
                  <span className="block text-[10px] text-[var(--fg-faint)] truncate">
                    {c.species}{c.active ? "" : " · 未启用"}
                  </span>
                </span>
                <span
                  className={`w-1.5 h-1.5 rounded-full shrink-0 ${
                    c.active ? "bg-[var(--success)]" : "bg-[var(--idle)]"
                  }`}
                />
                {/* Row actions (visible on hover) */}
                <span className="hidden group-hover:flex items-center gap-1 shrink-0">
                  <Button
                    variant="ghost"
                    size="sm"
                    className="h-auto px-1 py-0 text-[10px] text-[var(--fg-faint)] hover:text-[var(--fg)]"
                    onClick={(e) => handleToggleActive(c.character_id, c.active, e)}
                  >
                    {c.active ? "停用" : "启用"}
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    className="h-auto px-1 py-0 text-[10px] text-[var(--error)] hover:opacity-80"
                    onClick={(e) => handleDelete(c.character_id, e)}
                  >
                    删除
                  </Button>
                </span>
              </div>
            ))}
          </div>
          <div className="p-3 border-t border-[var(--edge-hairline)]">
            <Button
              variant="outline"
              className="w-full py-2 border-dashed text-xs text-[var(--fg-faint)] hover:text-[var(--fg-muted)]"
              onClick={() => {
                tabBeforeCreateRef.current = activeTab;
                setShowCreateForm(true);
                setSelectedId(null);
                setError(null);
              }}
            >
              + 新建角色
            </Button>
          </div>
        </aside>

        {/* ── 右栏：详情 / 新建表单 ── */}
        <main className="relative flex flex-col overflow-hidden">
          {showCreateForm ? (
            <div className="relative z-10 flex-1 overflow-y-auto px-6 py-5">
              <CharacterCreateForm
                cardsDir={cardsDir}
                onCreated={handleCreateSuccess}
                onCancel={() => setShowCreateForm(false)}
              />
            </div>
          ) : (
            <>
          {/* 立绘背景 */}
          <div className="absolute inset-0 z-0">
            {portrait && (
              <img
                src={portrait.dataUrl}
                alt=""
                className="w-full h-full object-cover object-center-top"
                style={{
                  opacity: 0.75,
                  transform: `scale(${zoom / 100})`,
                  transformOrigin: "center top",
                }}
                draggable={false}
              />
            )}
            {/* 暗色蒙版：左暗 → 右亮 */}
            <div
              className="absolute inset-0"
              style={{
                background: portrait
                  ? "linear-gradient(90deg, oklch(.14 .012 270 / .92) 0%, oklch(.165 .012 270 / .78) 45%, oklch(.165 .012 270 / .35) 100%)"
                  : "none",
              }}
            />
          </div>

          {/* 缩放 + 上传控件（右上角） */}
          <div className="absolute top-3 right-3 z-10 flex items-center gap-2">
            <input
              ref={fileInputRef}
              type="file"
              accept="image/png,image/jpeg,image/webp"
              className="hidden"
              onChange={(e) => {
                const f = e.target.files?.[0];
                if (f && selectedId) void handlePortraitUpload(f);
                e.target.value = "";
              }}
            />
            {selectedId && (
              <>
                <Button
                  variant="outline"
                  size="sm"
                  className="px-2 py-1 text-xs backdrop-blur-sm bg-[var(--bg-overlay)]"
                  onClick={() => fileInputRef.current?.click()}
                >
                  上传立绘
                </Button>
                {portrait && (
                  <Button
                    variant="outline"
                    size="sm"
                    className="px-2 py-1 text-xs text-[var(--error)] backdrop-blur-sm bg-[var(--bg-overlay)]"
                    onClick={handlePortraitClear}
                  >
                    移除
                  </Button>
                )}
              </>
            )}
            {portrait && (
              <div className="flex items-center gap-1 px-2 py-1 rounded bg-[var(--bg-overlay)] backdrop-blur-sm">
                <Button
                  variant="ghost"
                  size="sm"
                  className="h-auto px-1 py-0 text-xs text-[var(--fg-muted)] hover:text-[var(--fg)]"
                  onClick={() => setZoom((z) => Math.max(50, z - 10))}
                >
                  −
                </Button>
                <span className="text-[10px] text-[var(--fg-muted)] tabular-nums w-8 text-center">
                  {zoom}%
                </span>
                <Button
                  variant="ghost"
                  size="sm"
                  className="h-auto px-1 py-0 text-xs text-[var(--fg-muted)] hover:text-[var(--fg)]"
                  onClick={() => setZoom((z) => Math.min(200, z + 10))}
                >
                  +
                </Button>
              </div>
            )}
          </div>

          {/* 共享身份段 */}
          <div className="relative z-10 flex items-center gap-4 px-6 py-3.5 border-b border-[var(--edge-hairline)] bg-[oklch(.165_.012_270_/.88)] backdrop-blur-sm shrink-0">
            {/* Avatar — click to edit */}
            <button
              type="button"
              onClick={handleAvatarClick}
              disabled={!portrait}
              className="w-12 h-12 rounded-full shrink-0 border-2 border-[var(--char-600)] bg-[var(--bg-overlay)] flex items-center justify-center overflow-hidden disabled:cursor-default cursor-pointer hover:opacity-80 transition-opacity"
              title={portrait ? "点击编辑头像" : undefined}
            >
              {avatarDataUrl && avatarCrop ? (
                <img
                  src={avatarDataUrl}
                  alt=""
                  className="absolute max-w-none"
                  style={{
                    width: `${(1 / avatarCrop.size) * 100}%`,
                    height: `${(1 / avatarCrop.size) * 100}%`,
                    left: `${(-avatarCrop.x / avatarCrop.size) * 100}%`,
                    top: `${(-avatarCrop.y / avatarCrop.size) * 100}%`,
                  }}
                />
              ) : (
                <span className="font-serif text-xl text-[var(--fg-muted)]">
                  {selectedChar?.name[0] ?? "?"}
                </span>
              )}
            </button>
            <div className="min-w-0">
              <div className="text-base font-semibold text-[var(--fg)] truncate">
                {selectedChar?.name ?? "选择角色"}
              </div>
              <div className="text-xs text-[var(--fg-muted)] mt-0.5">
                {card?.core.species ?? selectedChar?.species ?? ""}
                {card?.core.gender && card.core.gender !== "unspecified"
                  ? ` · ${genderLabel(card.core.gender)}`
                  : ""}
                {selectedChar && !selectedChar.active ? " · 未启用" : ""}
              </div>
            </div>
          </div>

          {/* 分页 tab — using shadcn/ui Tabs */}
          <div className="relative z-10 border-b border-[var(--edge-hairline)] bg-[oklch(.165_.012_270_/.88)] backdrop-blur-sm shrink-0">
            <Tabs value={activeTab} onValueChange={(v) => setActiveTab(v as "state" | "card")}>
              <TabsList className="bg-transparent h-auto px-5 py-0 rounded-none">
                <TabsTrigger
                  value="state"
                  className="px-4 py-2.5 text-xs rounded-none border-b-2 border-transparent data-[state=active]:border-[var(--char-600)] data-[state=active]:bg-transparent data-[state=active]:shadow-none"
                >
                  角色状态
                </TabsTrigger>
                <TabsTrigger
                  value="card"
                  className="px-4 py-2.5 text-xs rounded-none border-b-2 border-transparent data-[state=active]:border-[var(--char-600)] data-[state=active]:bg-transparent data-[state=active]:shadow-none"
                >
                  角色卡
                </TabsTrigger>
              </TabsList>
            </Tabs>
          </div>

          {/* 字段区 */}
          <div className="relative z-10 flex-1 overflow-y-auto px-6 py-5">
            {error && (
              <div className="mb-4 p-3 border border-[var(--error)] rounded text-sm text-[var(--error)] bg-[var(--bg-raised)]">
                {error}
              </div>
            )}

            {warnings.length > 0 && (
              <div className="mb-4 p-3 border border-[var(--warning)] rounded text-xs text-[var(--fg-muted)] bg-[var(--bg-raised)] space-y-1">
                <div className="text-[var(--fg)]">已保存，但请注意：</div>
                {warnings.map((w, i) => (
                  <div key={i}>· {w.message}</div>
                ))}
              </div>
            )}

            {!selectedId && (
              <div className="text-sm text-[var(--fg-faint)] text-center py-8">
                从左侧选择一个角色，或点击「+ 新建角色」
              </div>
            )}

            {selectedId && cardLoading && (
              <div className="text-sm text-[var(--fg-muted)] text-center py-8">加载中…</div>
            )}

            {selectedId && card && (
              <Tabs value={activeTab} onValueChange={(v) => setActiveTab(v as "state" | "card")}>
                <TabsContent value="state" className="mt-0">
                  <div className="space-y-6">
                    {/* 身份 section (editable) */}
                    <section>
                      <SectionTitle>身份</SectionTitle>
                      <div className="space-y-3">
                        {CARD_FIELDS.slice(0, 3).map((f) => (
                          <FieldCard key={f.path}>
                            <span className="text-xs text-[var(--fg-muted)] min-w-[72px] shrink-0">{f.label}</span>
                            <div className="flex-1 min-w-0">
                              <CardFieldRow
                                field={f}
                                card={card}
                                divergence={divergence}
                                onSaved={onSaved}
                                disabled={false}
                              />
                            </div>
                          </FieldCard>
                        ))}
                      </div>
                    </section>

                    {/* 性格内核 section (editable + badges) */}
                    <section>
                      <SectionTitle>性格内核</SectionTitle>
                      <div className="space-y-3">
                        {CARD_FIELDS.slice(3).map((f) => (
                          <FieldCard key={f.path}>
                            <span className="text-xs text-[var(--fg-muted)] min-w-[72px] shrink-0">{f.label}</span>
                            <div className="flex-1 min-w-0">
                              <CardFieldRow
                                field={f}
                                card={card}
                                divergence={divergence}
                                onSaved={onSaved}
                                disabled={false}
                              />
                            </div>
                            <DivergenceBadge counterKey={f.counterKey} view={divergence} />
                          </FieldCard>
                        ))}
                      </div>
                    </section>

                    {/* 冷启动 section (read-only, dimmed) */}
                    {card.cold_start && typeof card.cold_start === "object" && (
                      <section className="opacity-50">
                        <SectionTitle>冷启动</SectionTitle>
                        <div className="space-y-3">
                          <FieldCard>
                            <span className="text-xs text-[var(--fg-muted)] min-w-[72px] shrink-0">初始场景</span>
                            <span className="flex-1 text-[13px] text-[var(--fg)] font-serif break-words">
                              {String(card.cold_start.initial_scene ?? card.cold_start.scene ?? "—")}
                            </span>
                          </FieldCard>
                          <FieldCard>
                            <span className="text-xs text-[var(--fg-muted)] min-w-[72px] shrink-0">开场引导</span>
                            <span className="flex-1 text-[13px] text-[var(--fg)] font-serif break-words">
                              {String(card.cold_start.opening_hook ?? card.cold_start.greeting ?? "—")}
                            </span>
                          </FieldCard>
                        </div>
                      </section>
                    )}
                  </div>
                </TabsContent>

                <TabsContent value="card" className="mt-0">
                  <div className="space-y-6">
                    {/* 身份 section (read-only) */}
                    <section>
                      <SectionTitle>身份</SectionTitle>
                      <div className="space-y-3">
                        {CARD_FIELDS.slice(0, 3).map((f) => (
                          <FieldCard key={f.path}>
                            <span className="text-xs text-[var(--fg-muted)] min-w-[72px] shrink-0">{f.label}</span>
                            <span className="flex-1 text-[13px] text-[var(--fg)] font-serif break-words">
                              {f.read(card) || "—"}
                            </span>
                          </FieldCard>
                        ))}
                      </div>
                    </section>

                    {/* 性格内核 section (read-only) */}
                    <section>
                      <SectionTitle>性格内核</SectionTitle>
                      <div className="space-y-3">
                        {CARD_FIELDS.slice(3).map((f) => (
                          <FieldCard key={f.path}>
                            <span className="text-xs text-[var(--fg-muted)] min-w-[72px] shrink-0">{f.label}</span>
                            <span className="flex-1 text-[13px] text-[var(--fg)] font-serif break-words">
                              {f.read(card) || "—"}
                            </span>
                          </FieldCard>
                        ))}
                      </div>
                    </section>

                    {/* 冷启动 section (read-only) */}
                    {card.cold_start && typeof card.cold_start === "object" && (
                      <section>
                        <SectionTitle>冷启动</SectionTitle>
                        <div className="space-y-3">
                          <FieldCard>
                            <span className="text-xs text-[var(--fg-muted)] min-w-[72px] shrink-0">初始场景</span>
                            <span className="flex-1 text-[13px] text-[var(--fg)] font-serif break-words">
                              {String(card.cold_start.initial_scene ?? card.cold_start.scene ?? "—")}
                            </span>
                          </FieldCard>
                          <FieldCard>
                            <span className="text-xs text-[var(--fg-muted)] min-w-[72px] shrink-0">开场引导</span>
                            <span className="flex-1 text-[13px] text-[var(--fg)] font-serif break-words">
                              {String(card.cold_start.opening_hook ?? card.cold_start.greeting ?? "—")}
                            </span>
                          </FieldCard>
                        </div>
                      </section>
                    )}

                    {/* 版本链 */}
                    <section>
                      <SectionTitle>版本链</SectionTitle>
                      <VersionChain characterId={selectedId} />
                    </section>
                  </div>
                </TabsContent>
              </Tabs>
            )}

            {/* Portrait error */}
            {portraitError && (
              <div className="mt-4 text-xs text-[var(--error)] text-center">{portraitError}</div>
            )}
          </div>
            </>
          )}
        </main>
      </div>

      {/* ── Avatar crop modal ── */}
      {editingAvatar && portrait && avatarDraft && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60">
          <div className="bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded-lg p-6 max-w-sm w-full mx-4 space-y-4">
            <h3 className="text-sm font-semibold text-[var(--fg)]">编辑头像</h3>
            <p className="text-xs text-[var(--fg-muted)]">拖动框选区域，右下角缩放</p>
            <div className="flex justify-center">
              <div className="relative w-[200px] h-[200px] rounded-full border-2 border-[var(--char-600)] overflow-hidden bg-[var(--bg-overlay)]">
                <img
                  src={portrait.dataUrl}
                  alt=""
                  className="absolute max-w-none"
                  style={{
                    width: `${(1 / avatarDraft.size) * 100}%`,
                    height: `${(1 / avatarDraft.size) * 100}%`,
                    left: `${(-avatarDraft.x / avatarDraft.size) * 100}%`,
                    top: `${(-avatarDraft.y / avatarDraft.size) * 100}%`,
                  }}
                />
              </div>
            </div>
            <div className="flex justify-end gap-2">
              <Button variant="outline" size="sm" onClick={handleAvatarCropCancel}>
                取消
              </Button>
              <Button size="sm" onClick={handleAvatarCropSave} className="bg-[var(--accent)] text-[var(--bg-canvas)]">
                保存
              </Button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

/** ⭐ A labeled section heading. */
function SectionTitle({ children }: { children: React.ReactNode }) {
  return (
    <div className="text-[10px] font-semibold uppercase tracking-[.09em] text-[var(--fg-faint)] mb-2">
      {children}
    </div>
  );
}

/** ⭐ A field card row in the read-only / editable field list. */
function FieldCard({ children }: { children: React.ReactNode }) {
  return (
    <div className="flex items-center gap-3 px-3.5 py-2.5 bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded-lg hover:border-[var(--char-400)] transition-colors">
      {children}
    </div>
  );
}

/** ⭐ Gender label for the identity meta line. ⭐ Bilingual-ready */
function genderLabel(gender: string): string {
  switch (gender) {
    case "female":
      return "女";
    case "male":
      return "男";
    case "neutral":
      return "中性";
    default:
      return "未指定";
  }
}
