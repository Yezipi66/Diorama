/**
 * 角色管理页面 — 对照 `~/character-page-demo-v6.html`。
 *
 * 角色状态 tab：身份 / 性格内核（只读）+ 健康、位置（显式保存）
 * 角色卡 tab：立绘 + 主题色 + 身份 / 性格内核字段（可编辑，带 diff）
 *
 * 字段卡片带半透明底（立绘在后面看得见）。
 */

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Edit2, ImagePlus, Palette, Save, Trash2, Upload, User, Download, Crop } from "lucide-react";
import { CropEditor } from "./CropEditor";
import { CharExchange } from "./CharExchange";
import { invoke } from "@tauri-apps/api/core";
import {
  getCharacterCard,
  getStartupInfo,
  editCardField,
  updateCharacterHealth,
  updateCharacterPosition,
  getPortraitHue,
  retireColdStart,
  getCharacterRuntimeState,
  updateCharacterEmotionalState,
  addCharacterToSession,
  updateCharacterRelationship,
  deleteCharacterRelationship,
  updateCharacterInterior,
  createCharacter,
  saveCharacterPortrait,
  listPortraitVersions,
  deletePortraitVersion,
  type RuntimeStateDto,
  type PortraitVersionDto,
} from "../api";
import type { CharacterCardData } from "../character/types";
import type { CharacterSummaryDto, SessionRosterEntryDto } from "../api";
import { CARD_FIELDS, DASH } from "../character/types";
import {
  importPortraitFile,
  loadPortrait,
  loadPortraitFromCards,
  renderAvatarSquare,
  clearPortrait,
  bakePortraitCrop,
  type PortraitAsset,
  type AvatarCrop,
  type RectCrop,
} from "../character/portrait";
import { AvatarBadge } from "../character/AvatarBadge";
import { useSquareAvatar, invalidateSquareAvatar } from "../character/useSquareAvatar";
import { getThemeOverride, setThemeOverride } from "./themeColor";
import { healthLampClass, positionText } from "./rosterLibrary";

/** 列表行的圆头像：读卡目录里取景好的方形头像，没有就画首字。 */
function RowAvatar({ id, name, size = 32 }: { id: string; name: string; size?: number }) {
  const src = useSquareAvatar(id);
  return <AvatarBadge src={src} name={name} size={size} />;
}

export interface CharacterManagerProps {
  sessionId: string | null;
  onClose: () => void;
  /**
   * 当前选中的角色 —— **由外部持有**。
   *
   * 入口有两个：「角色库」标题（`null`，不选任何人）和左栏具体角色行
   * （那个角色的 id）。选择状态住在 `App`，这样点角色行时能把 id 递进来，
   * 页面开着的时候再点另一行也能切过去。
   */
  selectedId: string | null;
  onSelect: (id: string | null) => void;
}

// ── CSS 变量（对照 demo 的 oklch 色板）──────────────────────────────────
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
  /* 改过但未保存：冷色，和暖金聚焦色拉开，别再用那个丑黄 */
  --cm-dirty: oklch(0.72 0.12 225);
  --cm-serif: "Noto Serif SC", "Source Han Serif SC", "Songti SC", serif;
  /* 字段区：极淡的半透明，而不是厚磨砂 —— 厚磨砂会把立绘糊掉（用户指出）。
     薄到能透出立绘、又够压住底色让文字站得住。 */
  --cm-panel-bg: transparent;
  --cm-panel-bg-solid: oklch(0.18 0.012 270 / 0.5);
}
/* 一块面板装一组字段；面板本身很淡，靠纯色把立绘压住（不用 backdrop-filter，跨平台稳） */
.cm-panel {
  background: var(--cm-panel-bg);
  border: 1px solid var(--cm-edge-hairline);
  border-radius: 10px;
  /* overflow:hidden 也会破坏 webkit2gtk IME 候选词窗口，改为 visible */
  overflow: visible;
}
/* 编辑态：稍实一点，输入框才看得清 */
.cm-panel.is-editing {
  background: var(--cm-panel-bg-solid);
}
/* 面板里的一行：没有自己的底色，只有一条极淡的分隔线 */
.cm-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 10px 14px;
  border-bottom: 1px solid oklch(1 0 0 / 5%);
  transition: background .15s;
}
.cm-row:last-child {
  border-bottom: none;
}
.cm-row:hover {
  background: oklch(0.196 0.013 270 / 0.45);
}
.cm-row {
  background: transparent;
}
.cm-input {
  /* 全透明，和「角色卡」tab 的透明行同一套观感：立绘直接透出来。
     边框默认不可见，只在 focus（金色）/ 改过（蓝色）时才出现。 */
  background: transparent;
  border: 1px solid transparent;
  color: var(--cm-fg);
  border-radius: 6px;
  outline: none;
}
.cm-input:focus { border-color: var(--cm-accent); }
/* 改过、但没聚焦：用边框提示，而不是旁边挂一个「改」字 */
.cm-input.is-changed { border-color: var(--cm-dirty); }
.cm-input.is-changed:focus { border-color: var(--cm-accent); }
.cm-input::placeholder { color: var(--cm-fg-faint); }
/* 原生 select 的箭头在暗色下几乎是黑的，自己画一个 */
.cm-select {
  appearance: none;
  -webkit-appearance: none;
  background-image: linear-gradient(45deg, transparent 50%, var(--cm-fg-muted) 50%),
    linear-gradient(135deg, var(--cm-fg-muted) 50%, transparent 50%);
  background-position: calc(100% - 14px) 50%, calc(100% - 9px) 50%;
  background-size: 5px 5px, 5px 5px;
  background-repeat: no-repeat;
  padding-right: 26px;
}
.cm-select option {
  background: oklch(0.196 0.013 270);
  color: var(--cm-fg);
}
/* 通用按钮三态：幽灵 / 危险 / 强调，全部带 hover。
   之前关系的「编辑/删除」、立绘的「更换/删除」只有静态边框、没有 hover，
   用户指出不足 —— 这里统一补上。 */
.cm-btn {
  border-radius: 6px;
  border: 1px solid var(--cm-edge-border);
  background: transparent;
  color: var(--cm-fg-muted);
  transition: background .14s, color .14s, border-color .14s;
  cursor: pointer;
}
.cm-btn:hover:not(:disabled) {
  background: var(--cm-bg-overlay);
  color: var(--cm-fg);
  border-color: var(--cm-edge-strong);
}
.cm-btn-danger {
  border-radius: 6px;
  border: 1px solid var(--cm-edge-border);
  background: transparent;
  color: var(--cm-fg-faint);
  transition: background .14s, color .14s, border-color .14s;
  cursor: pointer;
}
.cm-btn-danger:hover:not(:disabled) {
  background: oklch(0.55 0.17 25 / 0.18);
  color: oklch(0.85 0.16 25);
  border-color: oklch(0.55 0.17 25 / 0.5);
}
/* 丢弃改动这种高风险操作：实心鲜红，别用那种灰扑扑的描边 */
.cm-btn-danger-solid {
  border-radius: 6px;
  border: 1px solid transparent;
  background: oklch(0.62 0.235 27);
  color: oklch(0.99 0.005 27);
  font-weight: 600;
  transition: background .14s, filter .14s;
  cursor: pointer;
}
.cm-btn-danger-solid:hover:not(:disabled) { background: oklch(0.68 0.24 27); }
.cm-btn-danger-solid:disabled { opacity: 0.5; cursor: not-allowed; }
.cm-btn-accent {
  border-radius: 6px;
  border: 1px solid transparent;
  background: var(--cm-accent);
  color: var(--cm-bg-canvas);
  transition: filter .14s, background .14s, color .14s;
  cursor: pointer;
}
.cm-btn-accent:hover:not(:disabled) { filter: brightness(1.08); }
.cm-btn:disabled, .cm-btn-danger:disabled { opacity: 0.5; cursor: not-allowed; }
.cm-btn-accent:disabled {
  background: var(--cm-bg-raised);
  color: var(--cm-fg-faint);
  cursor: not-allowed;
}
`;

// ── 字段分组 ───────────────────────────────────────────────────────────
const IDENTITY_PATHS = ["core.name", "core.species", "core.gender"];
const CORE_PATHS = [
  "core.core_identity",
  "core.core_personality",
  "core.core_principles",
  "core.role_anchors",
  "core.long_term_goals",
];
/// v2 开场设定：三问 + 启用 + 策略。运行时把三问无标签拼成一段。
const COLD_PATHS = [
  "cold_start.enabled",
  "cold_start.expiry_policy",
  "cold_start.relationship_premise",
  "cold_start.first_meeting_context",
  "cold_start.initial_user_assumption",
];
/// adaptive 里唯一给人改的：开场默认情绪。
const ADAPTIVE_PATHS = ["adaptive.default_emotional_state"];
/// 三问是一件事的三个角度 —— 界面上装进**一行**，里面三个子项（所有者裁决）。
const COLD_PROSE = [
  { path: "cold_start.relationship_premise", sub: "关系前提", hint: "你们开场时已经是什么关系？" },
  { path: "cold_start.first_meeting_context", sub: "相遇情境", hint: "何时何地、怎么碰上的？" },
  { path: "cold_start.initial_user_assumption", sub: "我的预设", hint: "你以为我是谁 / 来做什么？" },
];

/** 主题色预设（冷色 → 暖色，覆盖常见立绘色）。 */
const THEME_PRESETS = [
  "#64ffda", "#7dd3fc", "#a78bfa", "#f472b6",
  "#fbbf24", "#fb923c", "#f87171", "#4ade80",
];


function genderLabel(g?: string): string {
  if (!g || g === "unspecified") return "未指定";
  if (g === "female") return "女（用 她）";
  if (g === "male") return "男（用 他）";
  if (g === "neutral") return "中性（用 TA）";
  return g;
}

function readFieldValue(card: CharacterCardData, field: (typeof CARD_FIELDS)[number]): string {
  return field.read(card);
}

export function CharacterManager({ sessionId, onClose, selectedId, onSelect }: CharacterManagerProps) {
  const [cardsDir, setCardsDir] = useState<string | null>(null);
  const [characters, setCharacters] = useState<CharacterSummaryDto[]>([]);
  const [userCards, setUserCards] = useState<CharacterSummaryDto[]>([]);
  // 顶栏视图：library（角色管理两栏）/ exchange（角色包管理，统一导入/导出）
  const [view, setView] = useState<"library" | "exchange">("library");
  // 角色包管理里的 tab：import（角色导入）/ export（角色导出）
  const [exchangeTab, setExchangeTab] = useState<"import" | "export">("import");
  // 从角色卡「导出角色」进来时让此人默认勾选（选成「用户进页就要找谁」，省得空降页）。
  const preSelectedIds = useMemo(
    () => (exchangeTab === "export" && selectedId ? [selectedId] : []),
    [exchangeTab, selectedId],
  );
  const [activeTab, setActiveTab] = useState<"state" | "card">("state");
  const [cardData, setCardData] = useState<CharacterCardData | null>(null);
  const [portraitDataUrl, setPortraitDataUrl] = useState<string | null>(null);
  const [roster, setRoster] = useState<SessionRosterEntryDto[]>([]);
  const [rosterError, setRosterError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const [fieldValues, setFieldValues] = useState<Record<string, string>>({});
  const [diff, setDiff] = useState<Array<{ field: string; label: string; before: string; after: string }>>([]);
  const [editing, setEditing] = useState(false);
  const [isDraft, setIsDraft] = useState(false);
  // 计算值：直接比 fieldValues 和 cardData，改回原值自动归零——不用布尔 state。
  // 草稿的 cardData 是 draft 对象，fieldValues 从 draft 初始化，所以同一套比较即可。
  const hasUnsavedChanges = useMemo(() => {
    if (!editing || !cardData) return false;
    return CARD_FIELDS.some(
      (f) => (fieldValues[f.path] ?? readFieldValue(cardData, f)) !== readFieldValue(cardData, f),
    );
  }, [editing, cardData, fieldValues]);
  const [showConfirmDialog, setShowConfirmDialog] = useState(false);
  const saveEditRef = useRef<() => void>(() => {});
  const pendingNavRef = useRef<(() => void) | null>(null);

  // 离开（切换角色 / 返回）前，若有未保存改动，先问用户。
  const requestSelect = useCallback((id: string | null) => {
    if (hasUnsavedChanges) {
      pendingNavRef.current = () => onSelect(id);
      setShowConfirmDialog(true);
      return;
    }
    onSelect(id);
  }, [hasUnsavedChanges, onSelect]);

  const requestClose = useCallback(() => {
    if (hasUnsavedChanges) {
      pendingNavRef.current = () => onClose();
      setShowConfirmDialog(true);
      return;
    }
    onClose();
  }, [hasUnsavedChanges, onClose]);

  // 进入角色包管理页同样要过"未保存改动"守卫（否则卡编辑区的内容会被静默丢掉）。
  const requestView = useCallback(
    (v: "library" | "exchange", targetTab?: "import" | "export") => {
      if (v === view && !targetTab) return;
      if (hasUnsavedChanges) {
        pendingNavRef.current = () => {
          setView(v);
          if (targetTab) setExchangeTab(targetTab);
        };
        setShowConfirmDialog(true);
        return;
      }
      setView(v);
      if (targetTab) setExchangeTab(targetTab);
    },
    [hasUnsavedChanges, view],
  );
  const [saving, setSaving] = useState(false);

  // 刷新角色列表（导入 .char 后重新拉一遍 cast）。
  const refreshCast = useCallback(() => {
    void getStartupInfo()
      .then((info) => {
        setCardsDir(info.cards_dir);
        setCharacters(info.characters);
        setUserCards(info.user_cards);
      })
      .catch((e) => setError(`刷新角色列表失败：${e}`));
  }, []);

  // 立绘 / 主题色
  const [localPortrait, setLocalPortrait] = useState<PortraitAsset | null>(null);
  // 取景好的方形头像（卡目录）：头部圆框用它，和列表 / 聊天读的是同一张。
  const squareAvatar = useSquareAvatar(selectedId ?? null);
  const [themeColor, setThemeColor] = useState<string | null>(null);
  const [portraitBusy, setPortraitBusy] = useState(false);
  // [废案] 白底抠图（阈值算法误伤率高，浅色人物 50%+ 像素被误抠）。
  // 后续改用 flood-fill 版本，写新代码时去掉这些注释。
  // const [stripWhiteBg, setStripWhiteBg] = useState(true);
  const portraitFileRef = useRef<HTMLInputElement>(null);

  /** 全量运行状态（情绪/关系/内在/冷启动）。只在会话里有意义。 */
  const [runtime, setRuntime] = useState<RuntimeStateDto | null>(null);
  const [runtimeError, setRuntimeError] = useState<string | null>(null);
  const loadRuntime = useCallback(async (id: string, sid: string) => {
    try {
      setRuntime(await getCharacterRuntimeState(sid, id));
      setRuntimeError(null);
    } catch (e) {
      setRuntime(null);
      setRuntimeError(String(e));
    }
  }, []);

  /** 读名册（状态属于某个世界；没有会话就没有状态行）。 */
  const reloadRoster = useCallback(async () => {
    if (!sessionId) {
      setRoster([]);
      setRosterError(null);
      return;
    }
    try {
      const rows = await invoke<SessionRosterEntryDto[]>("get_session_roster", { sessionId });
      setRoster(rows ?? []);
      setRosterError(null);
    } catch (e) {
      setRoster([]);
      setRosterError(String(e));
    }
  }, [sessionId]);

  // 加载：cards_dir + 角色列表 + 状态名册
  //
  //  不自动选第一个角色：入口的语义是「角色库标题 = 进来看，不选人」。
  //  没选中时右栏是「选择一个角色」的空态，点左栏具体角色行才有人。
  useEffect(() => {
    let cancelled = false;
    void getStartupInfo()
      .then((info) => {
        if (cancelled) return;
        setCardsDir(info.cards_dir);
        setCharacters(info.characters);
        setUserCards(info.user_cards);
      })
      .catch((e) => setError(`读取角色列表失败：${e}`));
    void reloadRoster();
    return () => { cancelled = true; };
  }, [reloadRoster]);

  // 换人：把上一人的卡片/立绘/编辑状态清掉，加载效果会接着把新的拉进来。
  //  （选择本身在外部 —— 见 props 注释。）
  useEffect(() => {
    setIsDraft(false);
    setCardData(null);
    setPortraitDataUrl(null);
    setLocalPortrait(null);
    setEditing(false);
    setDiff([]);
    setError(null);
    setNotice(null);
    setActiveTab("state");
  }, [selectedId]);

  // 加载选中角色的卡片 + 立绘（先卡片目录，再本机 localStorage）
  useEffect(() => {
    if (!selectedId || !cardsDir) return;
    let cancelled = false;
    void (async () => {
      try {
        const card = await getCharacterCard(selectedId, cardsDir);
        if (cancelled) return;
        setCardData(card);
        // 运行状态全量只在会话里存在。
        if (sessionId) void loadRuntime(selectedId, sessionId);
        else setRuntime(null);

        // 立绘：只认卡目录。没有时把本机旧副本（旧版本存 localStorage 的）一次性
        // 搬进卡目录，搬完清掉——此后立绘 / 头像都只活在角色卡里。
        const fromCards = await loadPortraitFromCards(selectedId);
        if (cancelled) return;
        if (fromCards) {
          setLocalPortrait(fromCards);
          setPortraitDataUrl(fromCards.dataUrl);
          clearPortrait(selectedId);
          invalidateSquareAvatar(selectedId);
        } else {
          const local = loadPortrait(selectedId);
          if (local) {
            const square = await renderAvatarSquare(local, 512);
            if (cancelled) return;
            try {
              await saveCharacterPortrait(selectedId, local.dataUrl, local.dataUrl, square, false);
              clearPortrait(selectedId);
              invalidateSquareAvatar(selectedId);
            } catch {
              // 迁移失败就保留本机副本，下次打开角色再试，不丢图。
            }
            setLocalPortrait(local);
            setPortraitDataUrl(local.dataUrl);
          } else {
            setLocalPortrait(null);
            setPortraitDataUrl(null);
          }
        }

        // 主题色：手动覆盖 → 立绘提取
        const override = getThemeOverride(selectedId);
        if (override) {
          setThemeColor(override);
        } else {
          try {
            const { hue } = await getPortraitHue(selectedId);
            setThemeColor(hue === null ? null : `hsl(${hue} 55% 55%)`);
          } catch {
            setThemeColor(null);
          }
        }
      } catch (e) {
        if (!cancelled) setError(`读取角色卡失败：${e}`);
      }
    })();
    return () => { cancelled = true; };
  }, [selectedId, cardsDir]);

  // ── 角色卡编辑 ────────────────────────────────────────────────────────
  const startEdit = useCallback(() => {
    if (!cardData) return;
    const values: Record<string, string> = {};
    for (const f of CARD_FIELDS) values[f.path] = readFieldValue(cardData, f);
    setFieldValues(values);
    setEditing(true);
    setDiff([]);
  }, [cardData]);

  const cancelEdit = useCallback(() => {
    if (hasUnsavedChanges && isDraft) {
      setShowConfirmDialog(true);
      return;
    }
    if (isDraft) {
      // 草稿取消：清除内存，不落盘
      setIsDraft(false);
      setCardData(null);
      setFieldValues({});
      setDiff([]);
      setEditing(false);
      return;
    }
    setEditing(false);
    setFieldValues({});
    setDiff([]);
  }, [isDraft, hasUnsavedChanges]);

  const onFieldChange = useCallback((path: string, value: string) => {
    setFieldValues((prev) => {
      const next = { ...prev, [path]: value };
      if (!cardData) return next;
      const newDiff: typeof diff = [];
      for (const f of CARD_FIELDS) {
        const before = readFieldValue(cardData, f);
        const after = next[f.path] ?? readFieldValue(cardData, f);
        if (before !== after) newDiff.push({ field: f.path, label: f.label, before, after });
      }
      setDiff(newDiff);
      return next;
    });
  }, [cardData]);

  const saveEdit = useCallback(async () => {
    if (!cardData) return;
    // 草稿：先落盘再初始化版本链
    if (isDraft) {
      if (!cardsDir) return;
      setSaving(true);
      setError(null);
      setNotice(null);
      try {
        const result = await createCharacter({
          cardsDir,
          name: fieldValues["core.name"] || "未命名",
          species: fieldValues["core.species"] || "human",
          coreIdentity: fieldValues["core.core_identity"] || "",
          corePersonality: (fieldValues["core.core_personality"] || "").split("; ").filter(Boolean),
          corePrinciples: (fieldValues["core.core_principles"] || "").split("; ").filter(Boolean),
          roleAnchors: (fieldValues["core.role_anchors"] || "").split("; ").filter(Boolean),
          longTermGoals: (fieldValues["core.long_term_goals"] || "").split("; ").filter(Boolean),
          gender: fieldValues["core.gender"] || "unspecified",
        });
        const newId = result.character_id;
        // 初始化版本链（需要会话，但新建时可能没有）
        // 选中新角色
        setIsDraft(false);
        onSelect(newId);
        setNotice(`已创建 ${result.name}`);
      } catch (e) {
        setError(`创建失败：${e}`);
      } finally {
        setSaving(false);
      }
      return;
    }
    if (!selectedId) return;
    setSaving(true);
    setError(null);
    setNotice(null);
    try {
      const changed = CARD_FIELDS.filter((f) => readFieldValue(cardData, f) !== fieldValues[f.path]);
      for (const f of changed) {
        await editCardField(selectedId, f.path, f.write(fieldValues[f.path]));
      }
      await new Promise((r) => setTimeout(r, 300));
      const refreshed = await getCharacterCard(selectedId, cardsDir ?? undefined);
      setCardData(refreshed);
      setEditing(false);
      setFieldValues({});
      setDiff([]);
      setNotice(`已保存 ${changed.length} 项（版本链可回溯）`);
    } catch (e) {
      setError(`保存失败：${e}`);
    } finally {
      setSaving(false);
    }
  }, [cardData, selectedId, cardsDir, fieldValues]);
  // keep ref in sync
  useEffect(() => { saveEditRef.current = saveEdit; }, [saveEdit]);

  // ── 状态编辑（旧版形式：显式保存按钮）───────────────────────────────
  const saveHealth = useCallback(async (health: string) => {
    if (!selectedId) return;
    setError(null);
    setNotice(null);
    try {
      await updateCharacterHealth(selectedId, health);
      await reloadRoster();
      if (sessionId) await loadRuntime(selectedId, sessionId);
      setNotice("健康状态已保存");
    } catch (e) {
      setError(`更新状态失败：${e}`);
    }
  }, [selectedId, reloadRoster, sessionId, loadRuntime]);

  const savePosition = useCallback(async (realm: string, zone: string, scene: string, detail: string) => {
    if (!selectedId) return;
    setError(null);
    setNotice(null);
    try {
      await updateCharacterPosition(selectedId, realm, zone, scene, detail);
      await reloadRoster();
      if (sessionId) await loadRuntime(selectedId, sessionId);
      setNotice("位置已保存");
    } catch (e) {
      setError(`更新位置失败：${e}`);
    }
  }, [selectedId, reloadRoster, sessionId, loadRuntime]);

  /** 情绪平时归角色自己写；这是主人的改道。空串 = 清掉。 */
  const saveEmotional = useCallback(async (value: string) => {
    if (!selectedId) return;
    setError(null);
    setNotice(null);
    try {
      await updateCharacterEmotionalState(selectedId, value);
      if (sessionId) await loadRuntime(selectedId, sessionId);
      setNotice(value.trim() ? "情绪状态已保存" : "情绪状态已清空");
    } catch (e) {
      setError(`更新情绪失败：${e}`);
    }
  }, [selectedId, sessionId, loadRuntime]);

  /** 把一张未导入的整库卡加进当前世界 —— 登场是显式动作，不是写了卡就自动发生。 */
  const importToWorld = useCallback(async (id: string) => {
    if (!cardsDir) return;
    setError(null);
    setNotice(null);
    try {
      const message = await addCharacterToSession(cardsDir, id);
      await reloadRoster();
      if (sessionId) await loadRuntime(id, sessionId);
      setNotice(message || "已导入本世界");
    } catch (e) {
      setError(`导入失败：${e}`);
    }
  }, [cardsDir, reloadRoster, sessionId, loadRuntime]);

  /** 改/加一条关系（upsert）。目标必须在本世界名册里。 */
  const saveRelationship = useCallback(async (targetId: string, summary: string) => {
    if (!selectedId) return;
    setError(null);
    setNotice(null);
    try {
      await updateCharacterRelationship(selectedId, targetId, summary);
      if (sessionId) await loadRuntime(selectedId, sessionId);
      setNotice("关系已保存");
    } catch (e) {
      setError(`更新关系失败：${e}`);
    }
  }, [selectedId, sessionId, loadRuntime]);

  /** 删一条关系。 */
  const removeRelationship = useCallback(async (targetId: string) => {
    if (!selectedId) return;
    setError(null);
    setNotice(null);
    try {
      await deleteCharacterRelationship(selectedId, targetId);
      if (sessionId) await loadRuntime(selectedId, sessionId);
      setNotice("关系已删除");
    } catch (e) {
      setError(`删除关系失败：${e}`);
    }
  }, [selectedId, sessionId, loadRuntime]);

  /** 改内在当前值 —— 认定他现在就是这样；卡不动，漂移即刻成立。 */
  const saveInterior = useCallback(
    async (interior: { personality: string; principles: string; long_term_goals: string; role_anchors: string }) => {
      if (!selectedId) return;
      setError(null);
      setNotice(null);
      try {
        await updateCharacterInterior(selectedId, interior);
        if (sessionId) await loadRuntime(selectedId, sessionId);
        setNotice("内在当前值已保存（卡未动，漂移即刻成立）");
      } catch (e) {
        setError(`更新内在失败：${e}`);
      }
    },
    [selectedId, sessionId, loadRuntime],
  );

  // ── 立绘 ──────────────────────────────────────────────────────────────
  // 三张图落角色卡目录（不再存 localStorage）：raw（原图）/ 立绘（烤好的取景）/
  // 头像（烤好的 1:1 方形）。各槽三态：null=不动、""=清除、dataURL=写入。
  // 成功后清掉旧本机副本、失效方形头像缓存（列表 / 聊天 / 头部下次读到新图）。
  const persistPortrait = useCallback(
    async (
      id: string,
      raw: string | null,
      portrait: string | null,
      avatar: string | null,
      archive: boolean,
    ): Promise<string | null> => {
      try {
        await saveCharacterPortrait(id, raw, portrait, avatar, archive);
        clearPortrait(id);
        invalidateSquareAvatar(id);
        return null;
      } catch (e) {
        return e instanceof Error ? e.message : String(e);
      }
    },
    [],
  );

  const pickPortrait = useCallback(
    async (file: File) => {
      if (!selectedId) return;
      setPortraitBusy(true);
      const result = await importPortraitFile(file);
      setPortraitBusy(false);
      if (result.error) {
        setError(result.error);
        return;
      }
      // 立即存原图（raw）；立绘先等于原图（还没裁剪），头像按默认取景烘出方形。
      const raw = result.asset.dataUrl;
      const square = await renderAvatarSquare(result.asset, 512);
      // 已有一代立绘 → 走版本链：旧一代归档进 {id}_old/v{n}/，不就地覆盖。
      const archive = localPortrait != null;
      const problem = await persistPortrait(selectedId, raw, raw, square, archive);
      if (problem) {
        setError(`立绘存不下：${problem}`);
        return;
      }
      setLocalPortrait(result.asset);
      setPortraitDataUrl(raw);
      setError(null);
      setNotice("立绘已保存");
      // 弹裁剪器让用户取景：「跳过」= 立绘维持原图，「确定」= 记录并烤出自由框。
      setCropTarget("portrait");
    },
    [selectedId, persistPortrait, localPortrait],
  );

  const removePortrait = useCallback(() => {
    if (!selectedId) return;
    void (async () => {
      try {
        await saveCharacterPortrait(selectedId, "", "", "", false);
        clearPortrait(selectedId);
        invalidateSquareAvatar(selectedId);
        setLocalPortrait(null);
        setPortraitDataUrl(null);
        setNotice("立绘已清除");
      } catch (e) {
        setError(`清除立绘失败：${e instanceof Error ? e.message : String(e)}`);
      }
    })();
  }, [selectedId]);

  // 立绘版本链：列出已归档的历史代（{id}_old/v{n}/），供用户在 CardTab 里选删。
  const [portraitVersions, setPortraitVersions] = useState<PortraitVersionDto[]>([]);
  useEffect(() => {
    if (!selectedId) { setPortraitVersions([]); return; }
    let cancelled = false;
    listPortraitVersions(selectedId)
      .then((v) => { if (!cancelled) setPortraitVersions(v); })
      .catch(() => { if (!cancelled) setPortraitVersions([]); });
    return () => { cancelled = true; };
  }, [selectedId]);

  const deleteVersion = useCallback(
    async (version: number) => {
      if (!selectedId) return;
      try {
        await deletePortraitVersion(selectedId, version);
        setPortraitVersions((prev) => prev.filter((v) => v.version !== version));
        setNotice(`已删除立绘版本 v${version}`);
      } catch (e) {
        setError(`删除立绘版本失败：${e instanceof Error ? e.message : String(e)}`);
      }
    },
    [selectedId],
  );

  // ── 立绘 / 头像 截取（基于原图烤出，非破坏性）──────────────────
  // 弹 CropEditor，基于 raw 原图取景。立绘框烤成「立绘」落盘（profile_image_ref）、
  // 头像框烤成 1:1 方形落盘（avatar_ref）；raw 原图不动 —— 随时能重新裁。
  // 「跳过」= 不裁：立绘维持原图，什么都不写。
  const [cropTarget, setCropTarget] = useState<"portrait" | "avatar" | null>(null);

  const commitCrop = useCallback(
    async (target: "portrait" | "avatar", crop: AvatarCrop | RectCrop) => {
      setCropTarget(null);
      if (!localPortrait) return;

      if (target === "portrait") {
        const next: PortraitAsset = { ...localPortrait, crop: crop as RectCrop };
        // 立绘 = 原图按 crop 烤出来；jsdom 里 canvas 解不出时回落原图。
        const baked = await bakePortraitCrop(localPortrait, crop as RectCrop);
        const portraitUrl = baked ?? localPortrait.dataUrl;
        const problem = await persistPortrait(selectedId!, null, portraitUrl, null, false);
        if (problem) {
          setError(`立绘存不下：${problem}`);
          return;
        }
        setLocalPortrait(next);
        setPortraitDataUrl(portraitUrl);
        setNotice("立绘截取已保存");
      } else {
        const next: PortraitAsset = { ...localPortrait, avatar: crop as AvatarCrop };
        // 头像 = 原图按 1:1 框烤出的方形；立绘不动。
        const square = await renderAvatarSquare(next, 512);
        const problem = await persistPortrait(selectedId!, null, null, square, false);
        if (problem) {
          setError(`头像存不下：${problem}`);
          return;
        }
        setLocalPortrait(next);
        setNotice("头像截取已保存");
      }
    },
    [localPortrait, selectedId, persistPortrait],
  );

  /**
   * 手动退役开场设定。
   *
   * 这是状态机事件（`character_states.cold_start_active = 0`），不是字段编辑：
   * 退役不会删掉作者写的那三问，只是让它们不再注入提示。反过来，改散文也
   * 不会让正在跑的这一局立刻失效 —— 两个动作各有各的意义。
   */
  const retireCold = useCallback(async () => {
    if (!selectedId || !cardsDir) return;
    setError(null);
    setNotice(null);
    try {
      await retireColdStart(selectedId);
      if (sessionId) await loadRuntime(selectedId, sessionId);
      setNotice("开场设定已退役");
    } catch (e) {
      setError(`退役失败：${e}`);
    }
  }, [selectedId, sessionId, cardsDir, loadRuntime]);

  // ── 立绘取景框（现场测量）─────────────────────────────────────────────
  // 立绘按 `contain` 贴右显示，盖在它上面那层 canvas 渐变要「长宽等于这张立绘」，
  // 就得知道 contain 之后实际占的那块矩形。这块矩形只能现场量：它同时取决于容器
  // 当前尺寸和图片自然尺寸，窗口一变就得重算 —— 所以它不是存进卡片的一个数。
  // 量不到（首帧之前、图片解不出）时退回整栏。
  const panelRef = useRef<HTMLDivElement | null>(null);
  const [portraitBox, setPortraitBox] = useState<{
    left: number;
    top: number;
    width: number;
    height: number;
  } | null>(null);

  useLayoutEffect(() => {
    if (!portraitDataUrl) {
      setPortraitBox(null);
      return;
    }
    const panel = panelRef.current;
    if (!panel) return;

    const dims = { w: 0, h: 0 };
    const measure = () => {
      const cw = panel.clientWidth;
      const ch = panel.clientHeight;
      if (cw === 0 || ch === 0 || dims.w === 0 || dims.h === 0) return;
      const scale = Math.min(cw / dims.w, ch / dims.h);
      const width = dims.w * scale;
      const height = dims.h * scale;
      // 和 `backgroundPosition: "right center"` 同一条对齐规则。
      setPortraitBox({ left: cw - width, top: (ch - height) / 2, width, height });
    };

    const img = new Image();
    let observer: ResizeObserver | null = null;
    img.onload = () => {
      dims.w = img.naturalWidth;
      dims.h = img.naturalHeight;
      measure();
      observer = new ResizeObserver(measure);
      observer.observe(panel);
    };
    img.src = portraitDataUrl;

    return () => {
      img.onload = null;
      observer?.disconnect();
    };
  }, [portraitDataUrl]);

  // ── 主题色 ────────────────────────────────────────────────────────────
  const chooseTheme = useCallback((hex: string | null) => {
    if (!selectedId) return;
    setThemeOverride(selectedId, hex);
    setThemeColor(hex);
    setNotice(hex ? "主题色已保存" : "主题色已恢复自动");
  }, [selectedId]);

  const rosterEntry = useMemo(() => roster.find((r) => r.character_id === selectedId), [roster, selectedId]);
  const selectedSummary = useMemo(() => characters.find((c) => c.character_id === selectedId), [characters, selectedId]);


  function detailMeta(): string {
    const parts: string[] = [];
    if (cardData?.core.species) parts.push(cardData.core.species);
    if (cardData?.core.gender && cardData.core.gender !== "unspecified") parts.push(genderLabel(cardData.core.gender));
    if (rosterEntry?.health) parts.push(rosterEntry.health);
    if (rosterEntry) {
      const pos = positionText({ realm: rosterEntry.realm, zone: rosterEntry.zone, scene: rosterEntry.scene, detail: rosterEntry.detail });
      if (pos) parts.push(pos);
    }
    return parts.join(" · ");
  }

  if (!cardsDir) {
    return (
      <div className="flex h-full items-center justify-center">
        <p className="text-sm text-muted-foreground">正在读取角色库…</p>
      </div>
    );
  }

  return (
    <>
      <style>{CSS_VARS}</style>
      <div
        className="cm-root flex h-full flex-col overflow-hidden"
        style={{ background: "var(--cm-bg-canvas)", color: "var(--cm-fg)" }}
      >
        {/* ── 顶栏 ── */}
        <header className="flex items-center gap-3 px-4 border-b" style={{ height: 44, borderColor: "var(--cm-edge-hairline)", background: "color-mix(in srgb, var(--cm-bg-rail) 95%, transparent)" }}>
          <button
            onClick={() => (view === "exchange" ? requestView("library") : requestClose())}
            className="rounded-md transition-colors"
            style={{ padding: "4px 10px", border: "1px solid var(--cm-edge-border)", background: "var(--cm-bg-overlay)", color: "var(--cm-fg-muted)", fontSize: 11 }}
          >
            ← {view === "exchange" ? "角色管理" : "返回"}
          </button>
          <span style={{ color: "var(--cm-fg)", fontWeight: 600, fontSize: 13 }}>
            {view === "exchange" ? "角色包管理" : "角色管理"}
          </span>
          {notice && <span style={{ marginLeft: "auto", fontSize: 11, color: "var(--cm-fg-muted)" }}>{notice}</span>}
        </header>

        {/* 全局错误条：状态编辑失败（比如没有活跃会话）必须看得见 */}
        {error && (
          <div className="flex items-center gap-2 px-4 py-1.5" style={{ background: "oklch(0.78 0.14 80 / 0.18)", color: "var(--cm-degraded)", fontSize: 12, borderBottom: "1px solid var(--cm-edge-hairline)" }}>
            <span className="flex-1">{error}</span>
            <button onClick={() => setError(null)} style={{ color: "var(--cm-fg-muted)", fontSize: 11 }}>✕</button>
          </div>
        )}

        {/* ── 主体：角色库（两栏）或 角色包管理（角色导入 / 角色导出） ── */}
        {view === "exchange" ? (
          <CharExchange
            characters={characters}
            onCastChanged={refreshCast}
            initialTab={exchangeTab}
            preSelectedIds={preSelectedIds}
          />
        ) : (
        <div className="grid flex-1 min-h-0 overflow-hidden" style={{ gridTemplateColumns: "220px 1fr" }}>
          {/* 左栏：角色列表（横向面板里保持 220px 正常宽度） */}
          <aside className="flex flex-col overflow-hidden border-r" style={{ borderColor: "var(--cm-edge-hairline)", background: "color-mix(in srgb, var(--cm-bg-rail) 95%, transparent)", width: 220, minWidth: 220, maxWidth: 220, flexShrink: 0 }}>
            <div style={{ fontSize: 10, fontWeight: 600, letterSpacing: "0.09em", textTransform: "uppercase", color: "var(--cm-fg-faint)", padding: "12px 14px 8px" }}>
              角色
            </div>
            <div className="flex-1 overflow-y-auto">
              {characters.length === 0 ? (
                <p style={{ padding: "16px 14px", fontSize: 11, color: "var(--cm-fg-faint)", textAlign: "center" }}>暂无角色卡</p>
              ) : (
                <>
                  {(() => {
                    //  两段：本世界（名册里有）在上，其余整库角色卡在下、更暗。
                    //  没进会话时名册是空的 —— 全库都算一组，不分段。
                    const worldIds = new Set(roster.map((r) => r.character_id));
                    const inWorld = characters.filter((c) => worldIds.has(c.character_id));
                    const others = characters.filter((c) => !worldIds.has(c.character_id));
                    const renderItem = (c: CharacterSummaryDto, dim: boolean) => {
                      const active = selectedId === c.character_id;
                      const entry = roster.find((r) => r.character_id === c.character_id);
                      return (
                        <div
                          key={c.character_id}
                          onClick={() => requestSelect(c.character_id)}
                          className="flex items-center gap-2.5 cursor-pointer transition-all"
                          style={{
                            padding: "8px 14px",
                            borderLeft: `2px solid ${active ? "var(--cm-accent)" : "transparent"}`,
                            background: active ? "var(--cm-bg-raised)" : "transparent",
                            opacity: dim && !active ? 0.45 : 1,
                          }}
                          onMouseEnter={(e) => { if (!active) e.currentTarget.style.background = "var(--cm-bg-raised)"; }}
                          onMouseLeave={(e) => { if (!active) e.currentTarget.style.background = "transparent"; }}
                        >
                          <RowAvatar id={c.character_id} name={c.name ?? c.character_id} />
                          <div className="min-w-0 flex-1">
                            <div style={{ color: "var(--cm-fg)", fontSize: 13, fontWeight: 500 }} className="truncate">
                              {c.name ?? c.character_id}
                            </div>
                            {c.species && (
                              <div style={{ fontSize: 10, color: "var(--cm-fg-faint)" }} className="truncate">
                                {c.species}
                              </div>
                            )}
                          </div>
                          {entry && (
                            <span className={`size-2 shrink-0 rounded-full ${healthLampClass(entry.health)}`} title={entry.health} />
                          )}
                          {/* 未导入 + 有会话 → 给一个显式的「导入本世界」：
                              写了卡不等于登场，登场要有动作。 */}
                          {dim && sessionId && (
                            <button
                              onClick={(e) => {
                                e.stopPropagation();
                                void importToWorld(c.character_id);
                              }}
                              className="cm-btn shrink-0"
                              style={{ padding: "2px 8px", fontSize: 10 }}
                              title="把这张卡加进当前世界（建名册行，开始有状态）"
                            >
                              导入
                            </button>
                          )}
                        </div>
                      );
                    };
                    return (
                      <>
                        {inWorld.map((c) => renderItem(c, false))}
                        {inWorld.length > 0 && others.length > 0 && (
                          <>
                            <div className="my-1 border-t" style={{ borderColor: "var(--cm-edge-hairline)" }} />
                            <div style={{ fontSize: 9, fontWeight: 600, letterSpacing: "0.09em", textTransform: "uppercase", color: "var(--cm-fg-faint)", padding: "4px 14px 2px" }}>
                              未导入本世界
                            </div>
                          </>
                        )}
                        {others.map((c) => renderItem(c, true))}
                      </>
                    );
                  })()}
                </>
              )}
            </div>
            {/* 用户：钉在左栏底部，从下往上长；不锁上限，全量展示
                （200 角色 / 20 user 也一个不漏）。 */}
            <div className="border-t" style={{ borderColor: "var(--cm-edge-hairline)" }}>
              <div style={{ fontSize: 9, fontWeight: 600, letterSpacing: "0.09em", textTransform: "uppercase", color: "var(--cm-fg-faint)", padding: "8px 14px 2px" }}>
                用户
              </div>
              <div className="overflow-y-auto" style={{ maxHeight: "38%", minHeight: "150px" }}>
                {userCards.length === 0 ? (
                  <div style={{ padding: "4px 14px 10px", fontSize: 11, color: "var(--cm-fg-faint)" }}>暂无用户卡</div>
                ) : (
                  userCards.map((u) => (
                    <div
                      key={u.character_id}
                      onClick={() => requestSelect(u.character_id)}
                      className="flex items-center gap-2.5 cursor-pointer transition-all"
                      style={{
                        padding: "8px 14px",
                        borderLeft: `2px solid ${selectedId === u.character_id ? "var(--cm-accent)" : "transparent"}`,
                        background: selectedId === u.character_id ? "var(--cm-bg-raised)" : "transparent",
                      }}
                      onMouseEnter={(e) => { if (selectedId !== u.character_id) e.currentTarget.style.background = "var(--cm-bg-raised)"; }}
                      onMouseLeave={(e) => { if (selectedId !== u.character_id) e.currentTarget.style.background = "transparent"; }}
                    >
                      <RowAvatar id={u.character_id} name={u.name ?? u.character_id} />
                      <div className="min-w-0 flex-1">
                        <div style={{ color: "var(--cm-fg)", fontSize: 13, fontWeight: 500 }} className="truncate">
                          {u.name ?? u.character_id}
                        </div>
                        {u.species && (
                          <div style={{ fontSize: 10, color: "var(--cm-fg-faint)" }} className="truncate">
                            {u.species}
                          </div>
                        )}
                      </div>
                    </div>
                  ))
                )}
              </div>
            </div>

            <div className="mt-auto border-t" style={{ padding: "10px 14px", borderColor: "var(--cm-edge-hairline)" }}>
              {/* 导入角色：点进去进入「角色包管理」的统一导入页，而不是直接弹文件框 */}
              <button
                className="w-full rounded-lg transition-colors mb-2 flex items-center justify-center gap-1.5"
                style={{ padding: 8, border: "1px dashed var(--cm-edge-border)", background: "transparent", color: "var(--cm-fg-faint)", fontSize: 12 }}
                onMouseEnter={(e) => { e.currentTarget.style.borderColor = "var(--cm-edge-strong)"; e.currentTarget.style.color = "var(--cm-fg-muted)"; }}
                onMouseLeave={(e) => { e.currentTarget.style.borderColor = "var(--cm-edge-border)"; e.currentTarget.style.color = "var(--cm-fg-faint)"; }}
                onClick={() => requestView("exchange", "import")}
                title="导入 .char 角色卡（永不覆盖，同名自动新号并存）"
              >
                <Upload style={{ width: 12, height: 12 }} /> 导入角色
              </button>
              <button
                className="w-full rounded-lg transition-colors"
                style={{ padding: 8, border: "1px dashed var(--cm-edge-border)", background: "transparent", color: "var(--cm-fg-faint)", fontSize: 12 }}
                onMouseEnter={(e) => { e.currentTarget.style.borderColor = "var(--cm-edge-strong)"; e.currentTarget.style.color = "var(--cm-fg-muted)"; }}
                onMouseLeave={(e) => { e.currentTarget.style.borderColor = "var(--cm-edge-border)"; e.currentTarget.style.color = "var(--cm-fg-faint)"; }}
                onClick={() => {
                  // 创建内存草稿，不落盘。
                  // 这里的 id 只是内存里的随机占位（用于前端 key / 心智模型），
                  // 绝不写盘；点「保存」时才调 create_character 由后端 mint 真实 id。
                  // 导入同理：必须走保存（mint），不能直接写文件，否则会和 mint 撞号。
                  const draft: CharacterCardData = {
                    schema_version: "v2",
                    character_id: `draft-${Math.random().toString(36).slice(2, 10)}`,
                    core: {
                      name: "未命名",
                      species: "human",
                      core_identity: "",
                      core_personality: [],
                      core_principles: [],
                      role_anchors: [],
                      long_term_goals: [],
                      gender: "unspecified",
                    },
                    cold_start: null,
                    adaptive_interface: {},
                    extensions: {},
                  };
                  setCardData(draft);
                  setIsDraft(true);
                  setEditing(true);
                  const values: Record<string, string> = {};
                  for (const f of CARD_FIELDS) values[f.path] = readFieldValue(draft, f);
                  setFieldValues(values);
                  setDiff([]);
                  setActiveTab("card");
                }}
              >
                + 新建角色
              </button>
            </div>
          </aside>

          {/* 右栏：详情。两层背景夹一层 —— 底色（本容器 backgroundColor）→ 立绘
              （自带 50% 遮罩）→ 与立绘同框的 canvas 渐变（最左完全不透明，向右
              透明度一路升到 100% 全透，人物就露出来）。内容层压在最上。 */}
          <div
            ref={panelRef}
            className="relative flex flex-col overflow-hidden h-full"
            style={{ backgroundColor: "var(--cm-bg-canvas)" }}
          >
            {portraitDataUrl && (
              <div className="absolute inset-0 z-0 pointer-events-none">
                {/* 立绘：contain 贴右。遮罩 70% —— 落在 CSS 上就是图片自身只剩
                    0.3 不透明度（遮罩越强 = 图越暗 = 字越清楚）。省掉一层独立阴影。 */}
                <div
                  style={{
                    position: "absolute",
                    inset: 0,
                    backgroundImage: `url("${portraitDataUrl}")`,
                    backgroundSize: "contain",
                    backgroundPosition: "right center",
                    backgroundRepeat: "no-repeat",
                    opacity: 0.3,
                  }}
                />
                {/* 上面一层 bg：canvas 平色，长宽 = 现场量出的立绘框；透明度 最左 0 → 最右 100%。 */}
                <div
                  style={{
                    position: "absolute",
                    ...(portraitBox ?? { inset: 0 }),
                    background: "linear-gradient(90deg, var(--cm-bg-canvas) 0%, transparent 100%)",
                  }}
                />
              </div>
            )}
            {/* 内容层：压在立绘之上 */}
            <div className="relative z-10 flex flex-col h-full">
            {(!selectedId && !isDraft) ? (
              <div className="flex h-full flex-col items-center justify-center">
                <User className="mb-3 size-16" style={{ color: "var(--cm-fg-faint)", opacity: 0.3 }} />
                <p style={{ color: "var(--cm-fg-muted)", fontSize: 14 }}>选择一个角色</p>
              </div>
            ) : (
              <>
                {/* 头部：头像 | 信息区(草稿提示) | 导出角色(右侧，上下居中) */}
                <div className="flex items-center gap-4 border-b" style={{ padding: "14px 24px", borderColor: "var(--cm-edge-hairline)", background: "transparent" }}>
                  <AvatarBadge
                    src={isDraft ? null : squareAvatar}
                    name={isDraft ? "草" : (selectedSummary?.name ?? selectedId ?? "")}
                    size={48}
                    border={`2px solid ${themeColor ?? "var(--cm-accent)"}`}
                  />
                  <div className="min-w-0 flex-1">
                    <div style={{ fontSize: 16, fontWeight: 600, color: "var(--cm-fg)" }} className="truncate">
                      {isDraft ? "未命名（草稿）" : (selectedSummary?.name ?? selectedId)}
                    </div>
                    <div style={{ fontSize: 11, color: "var(--cm-fg-muted)", marginTop: 2 }} className="truncate">
                      {detailMeta() || "—"}
                    </div>
                    {isDraft && (
                      <div style={{ fontSize: 10, color: "var(--cm-fg-faint)", marginTop: 2 }}>
                        新角色 ID 为临时随机值 · 保存后才分配真实 ID 并落盘
                      </div>
                    )}
                  </div>
                  {/* 导出角色：仅非草稿、已选中时显示；右侧贴边、上下居中 → 点进去进入「角色包管理」的统一导出页 */}
                  {selectedId && !isDraft && (
                    <button
                      onClick={() => requestView("exchange", "export")}
                      className="flex items-center gap-1.5 rounded-md transition-colors"
                      style={{
                        padding: "5px 12px",
                        fontSize: 12,
                        border: "1px solid var(--cm-edge-border)",
                        background: "transparent",
                        color: "var(--cm-fg-muted)",
                      }}
                      onMouseEnter={(e) => { e.currentTarget.style.borderColor = "var(--cm-edge-strong)"; e.currentTarget.style.color = "var(--cm-fg)"; }}
                      onMouseLeave={(e) => { e.currentTarget.style.borderColor = "var(--cm-edge-border)"; e.currentTarget.style.color = "var(--cm-fg-muted)"; }}
                      title="导出为 .char（含全版本链 + 立绘，可分享给别人）— 点这里进入「角色包管理」页"
                    >
                      <Download style={{ width: 12, height: 12 }} /> 导出角色
                    </button>
                  )}
                </div>

                {/* Tab */}
                <div className="flex border-b" style={{ padding: "0 20px", borderColor: "var(--cm-edge-hairline)", background: "transparent" }}>
                  {(["state", "card"] as const).map((tab) => (
                    <div
                      key={tab}
                      onClick={() => setActiveTab(tab)}
                      className="cursor-pointer transition-colors"
                      style={{
                        padding: "10px 16px",
                        fontSize: 12,
                        color: activeTab === tab ? "var(--cm-fg)" : "var(--cm-fg-faint)",
                        borderBottom: `2px solid ${activeTab === tab ? (themeColor ?? "var(--cm-accent)") : "transparent"}`,
                      }}
                    >
                      {tab === "state" ? "角色状态" : "角色卡"}
                    </div>
                  ))}
                </div>

                {/* 字段区：立绘展示块在上方，下方 tab + 字段滚动 */}
                <div className="flex-1 overflow-y-auto" style={{ padding: "20px 24px", display: "flex", flexDirection: "column", gap: 16 }}>
                  {activeTab === "state" ? (
                    <StateTab
                      entry={rosterEntry}
                      hasSession={!!sessionId}
                      rosterError={rosterError}
                      runtime={runtime}
                      runtimeError={runtimeError}
                      roster={roster}
                      onSaveHealth={saveHealth}
                      onSavePosition={savePosition}
                      onSaveEmotional={saveEmotional}
                      onSaveRelationship={saveRelationship}
                      onDeleteRelationship={removeRelationship}
                      onSaveInterior={saveInterior}
                      onRetireCold={retireCold}
                    />
                  ) : (
                    <CardTab
                      card={cardData}
                      characterId={isDraft ? "草稿（未保存）" : (selectedId ?? "")}
                      editing={editing}
                      fieldValues={fieldValues}
                      diff={diff}
                      onFieldChange={onFieldChange}
                      onStartEdit={startEdit}
                      onCancelEdit={cancelEdit}
                      onSaveEdit={saveEdit}
                      saving={saving}
                      portraitBusy={portraitBusy}
                      hasPortrait={!!portraitDataUrl}
                      isLocalPortrait={localPortrait !== null}
                      portraitFileRef={portraitFileRef}
                      onPickPortrait={(f) => void pickPortrait(f)}
                      onRemovePortrait={removePortrait}
                      onCropPortrait={() => setCropTarget("portrait")}
                      onCropAvatar={() => setCropTarget("avatar")}
                      themeColor={themeColor}
                      onChooseTheme={chooseTheme}
                      portraitVersions={portraitVersions}
                      onDeleteVersion={deleteVersion}
                    />
                  )}
                </div>
              </>
            )}
            </div>
          </div>
        </div>
        )}
      {/* 立绘 / 头像 截取器（非破坏性裁剪，原图保留） */}
      {cropTarget && localPortrait && (
        <CropEditor
          src={localPortrait.dataUrl}
          initial={
            cropTarget === "avatar"
              ? localPortrait.avatar
              : (localPortrait.crop ?? { x: 0, y: 0, w: 1, h: 1 })
          }
          square={cropTarget === "avatar"}
          onConfirm={(crop) => commitCrop(cropTarget, crop)}
          onCancel={() => setCropTarget(null)}
        />
      )}

      {/* 未保存改动确认对话框 —— 复用 .cm-btn 系列样式（自带 hover） */}
      {showConfirmDialog && (
        <div
          style={{
            position: "fixed",
            inset: 0,
            zIndex: 1000,
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            background: "oklch(0 0 0 / 0.5)",
          }}
        >
          <div
            style={{
              background: "var(--cm-bg-canvas)",
              border: "1px solid var(--cm-edge-border)",
              borderRadius: 12,
              padding: "20px 24px",
              maxWidth: 380,
              color: "var(--cm-fg)",
              boxShadow: "0 12px 40px oklch(0 0 0 / 0.5)",
            }}
          >
            <p style={{ fontSize: 14, marginBottom: 4 }}>检测到有未保存的改动</p>
            <p style={{ fontSize: 12, color: "var(--cm-fg-muted)", marginBottom: 18 }}>是否保存后再继续？</p>
            <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
              <button
                className="cm-btn"
                style={{ padding: "6px 14px", fontSize: 12 }}
                onClick={() => {
                  // 取消：留在编辑页，不导航、不退出
                  setShowConfirmDialog(false);
                  pendingNavRef.current = null;
                }}
              >
                取消
              </button>
              <button
                className="cm-btn-danger-solid"
                style={{ padding: "6px 14px", fontSize: 12 }}
                onClick={() => {
                  // 不保存继续：丢弃改动后执行待定导航（逃生口）
                  setShowConfirmDialog(false);
                  const pending = pendingNavRef.current;
                  pendingNavRef.current = null;
                  setIsDraft(false);
                  setCardData(null);
                  setFieldValues({});
                  setDiff([]);
                  setEditing(false);
                  if (pending) pending();
                }}
              >
                不保存继续
              </button>
              <button
                className="cm-btn-accent"
                style={{ padding: "6px 14px", fontSize: 12 }}
                onClick={() => {
                  // 保存并继续：先保存，再执行待定导航
                  setShowConfirmDialog(false);
                  const pending = pendingNavRef.current;
                  pendingNavRef.current = null;
                  void saveEditRef.current();
                  if (pending) pending();
                }}
              >
                保存并继续
              </button>
            </div>
          </div>
        </div>
      )}
      </div>
    </>
  );

}

// ── 角色状态 tab ────────────────────────────────────────────────────────
function StateTab({
  entry,
  hasSession,
  rosterError,
  runtime,
  runtimeError,
  roster,
  onSaveHealth,
  onSavePosition,
  onSaveEmotional,
  onSaveRelationship,
  onDeleteRelationship,
  onSaveInterior,
  onRetireCold,
}: {
  entry?: SessionRosterEntryDto;
  hasSession: boolean;
  rosterError: string | null;
  runtime: RuntimeStateDto | null;
  runtimeError: string | null;
  roster: SessionRosterEntryDto[];
  onSaveHealth: (h: string) => Promise<void>;
  onSavePosition: (r: string, z: string, s: string, d: string) => Promise<void>;
  onSaveEmotional: (v: string) => Promise<void>;
  onSaveRelationship: (targetId: string, summary: string) => Promise<void>;
  onDeleteRelationship: (targetId: string) => Promise<void>;
  onSaveInterior: (interior: {
    personality: string;
    principles: string;
    long_term_goals: string;
    role_anchors: string;
  }) => Promise<void>;
  onRetireCold: () => Promise<void>;
}) {
  // 位置输入（旧版形式：先改输入框，再按「保存位置」）
  const [realm, setRealm] = useState("");
  const [zone, setZone] = useState("");
  const [scene, setScene] = useState("");
  const [detail, setDetail] = useState("");
  // 健康（旧版形式：原生 select + 保存按钮）
  const [health, setHealth] = useState("Normal");
  // 情绪：同一条规则 —— 输入框里改，按「保存情绪」
  const [emotional, setEmotional] = useState("");

  useEffect(() => {
    if (entry) {
      setRealm(entry.realm);
      setZone(entry.zone);
      setScene(entry.scene);
      setDetail(entry.detail ?? "");
      setHealth(entry.health);
    }
  }, [entry]);

  // 情绪跟着全量运行状态走（保存/换人后都会重新读）。
  useEffect(() => {
    if (runtime) setEmotional(runtime.emotional_state ?? "");
  }, [runtime]);

  // 健康选项：只有名字，不带括号解释
  const healthOptions = [
    { value: "Normal", label: "正常" },
    { value: "Injured", label: "受伤" },
    { value: "Unconscious", label: "昏迷" },
    { value: "Sleeping", label: "睡着" },
    { value: "Dead", label: "死亡" },
  ];

  //  状态属于某个世界（character_states 按会话存储）。没有会话就没有
  //  状态行 —— 这时候不是「禁用」，是**根本不存在**，所以整块不给控件。
  if (!hasSession) {
    return (
      <div
        className="cm-panel flex flex-col items-center justify-center"
        style={{ padding: "40px 24px", textAlign: "center", gap: 6 }}
      >
        <User className="size-8" style={{ color: "var(--cm-fg-faint)", opacity: 0.4 }} />
        <p style={{ fontSize: 13, color: "var(--cm-fg-muted)" }}>角色状态只在会话里有意义</p>
        <p style={{ fontSize: 11, color: "var(--cm-fg-faint)", lineHeight: 1.7 }}>
          健康、位置、情绪、关系、内在的当前值 ——
          <br />
          全部存在某个世界的名册里。先进入一个会话，再回来看。
        </p>
      </div>
    );
  }

  return (
    <>
      {/* 健康状态 */}
      <div>
        <SectionTitle>健康状态</SectionTitle>
        <div className="cm-panel">
          <div className="cm-row">
            <span style={{ fontSize: 12, color: "var(--cm-fg-muted)", minWidth: 72 }}>健康</span>
            <select
              value={health}
              onChange={(e) => setHealth(e.target.value)}
              className="cm-input cm-select flex-1"
              style={{ padding: "6px 10px", fontSize: 12 }}
            >
              {healthOptions.map((o) => (
                <option key={o.value} value={o.value}>{o.label}</option>
              ))}
            </select>
            <button
              onClick={() => void onSaveHealth(health)}
              className="cm-btn-accent shrink-0"
              style={{ padding: "6px 12px", fontSize: 12 }}
            >
              保存状态
            </button>
          </div>
        </div>
        <p style={{ marginTop: 6, fontSize: 10, color: "var(--cm-fg-faint)" }}>
          正常、受伤可说话可行动；昏迷、睡着不可；死亡不可。
        </p>
      </div>

      {/* 四层位置 */}
      <div>
        <SectionTitle>四层位置</SectionTitle>
        <div className="cm-panel" style={{ padding: "12px 14px" }}>
          <div className="flex flex-wrap gap-2">
            {([["界", realm, setRealm], ["域", zone, setZone], ["场", scene, setScene], ["处", detail, setDetail]] as const).map(([label, val, setVal]) => (
              <div key={label} className="flex-1 min-w-[80px]">
                <label style={{ fontSize: 10, color: "var(--cm-fg-faint)", display: "block", marginBottom: 2 }}>{label}</label>
                <input
                  value={val}
                  onChange={(e) => setVal(e.target.value)}
                  className="cm-input w-full"
                  style={{ padding: "6px 8px", fontSize: 12, border: "1px solid var(--cm-edge-hairline)" }}
                />
              </div>
            ))}
          </div>
          <div className="flex items-center gap-2" style={{ marginTop: 8 }}>
            <span style={{ fontSize: 11, color: "var(--cm-fg-faint)", flex: 1 }}>
              {positionText({ realm, zone, scene, detail }) || "位置未设置"}
            </span>
            <button
              onClick={() => void onSavePosition(realm, zone, scene, detail)}
              className="cm-btn-accent shrink-0"
              style={{ padding: "6px 12px", fontSize: 12 }}
            >
              保存位置
            </button>
          </div>
        </div>
        {rosterError && (
          <p style={{ marginTop: 6, fontSize: 10, color: "var(--cm-degraded)" }}>读名册失败：{rosterError}</p>
        )}
      </div>

      {/* 情绪状态：角色自己写自己的心情；主人可以改道（空串 = 清掉） */}
      <div>
        <SectionTitle>情绪状态</SectionTitle>
        {runtimeError && (
          <p style={{ fontSize: 11, color: "var(--cm-degraded)", marginBottom: 6 }}>读运行状态失败：{runtimeError}</p>
        )}
        <div className="flex items-center gap-2">
          <input
            value={emotional}
            onChange={(e) => setEmotional(e.target.value)}
            placeholder="例：隐忍 / 悲恸 / 如释重负 —— 他自己的话"
            className="cm-input flex-1"
            style={{ padding: "6px 10px", fontSize: 12 }}
          />
          <button
            onClick={() => void onSaveEmotional(emotional)}
            className="cm-btn-accent shrink-0"
            style={{ padding: "6px 12px", fontSize: 12 }}
          >
            保存情绪
          </button>
        </div>
        <p style={{ marginTop: 4, fontSize: 10, color: "var(--cm-fg-faint)" }}>
          平时由角色自己写下（用他自己的话，不告诉任何人）；这里是主人的改道。清空 = 「还没说过」。
        </p>
      </div>

      {/* 关系：我对谁现在怎么想。角色自己写；主人可改/删/加 —— 与情绪同一性质 */}
      <RelationshipsSection
        runtime={runtime}
        roster={roster}
        selfId={entry?.character_id}
        onSave={onSaveRelationship}
        onDelete={onDeleteRelationship}
      />

      {/* 内在当前值：状态模型写的「他已经变成了谁」。主人可改 = 认定他现在
          就是这样；卡不动，漂移即刻成立。要连卡一起改（重定基线）去角色卡 tab。 */}
      <InteriorSection runtime={runtime} onSave={onSaveInterior} />

      {/* 开场设定的「运行状态」—— 本世界专属。作者配置/全局默认在「角色卡」tab。 */}
      {runtime?.cold_start && (
        <div>
          <SectionTitle>开场设定</SectionTitle>
          <FieldGroup>
            <FieldCard
              label="状态"
              value={`${runtime.cold_start.is_active ? "生效中" : "已退役"}${
                runtime.cold_start.is_active && runtime.cold_start.rounds_remaining !== null
                  ? ` · 剩 ${runtime.cold_start.rounds_remaining} 轮`
                  : ""
              } · ${runtime.cold_start.policy}`}
            />
          </FieldGroup>
          <div className="flex justify-end" style={{ marginTop: 8 }}>
            <button
              onClick={() => void onRetireCold()}
              disabled={!runtime.cold_start.is_active}
              className="cm-btn"
              style={{ padding: "3px 10px", fontSize: 11 }}
              title={
                runtime.cold_start.is_active
                  ? "让这段开场不再注入提示（不删作者写的内容）"
                  : "开场设定不在生效中，无需退役"
              }
            >
              手动退役
            </button>
          </div>
        </div>
      )}
    </>
  );
}

// ── 角色卡 tab ──────────────────────────────────────────────────────────
function CardTab({
  card,
  characterId,
  editing,
  fieldValues,
  diff,
  onFieldChange,
  onStartEdit,
  onCancelEdit,
  onSaveEdit,
  saving,
  portraitBusy,
  hasPortrait,
  isLocalPortrait,
  portraitFileRef,
  onPickPortrait,
  onRemovePortrait,
  onCropPortrait,
  onCropAvatar,
  themeColor,
  onChooseTheme,
  portraitVersions,
  onDeleteVersion,
}: {
  card: CharacterCardData | null;
  characterId: string;
  editing: boolean;
  fieldValues: Record<string, string>;
  diff: Array<{ field: string; label: string; before: string; after: string }>;
  onFieldChange: (path: string, value: string) => void;
  onStartEdit: () => void;
  onCancelEdit: () => void;
  onSaveEdit: () => void;
  saving: boolean;
  portraitBusy: boolean;
  hasPortrait: boolean;
  isLocalPortrait: boolean;
  portraitFileRef: React.RefObject<HTMLInputElement | null>;
  onPickPortrait: (file: File) => void;
  onRemovePortrait: () => void;
  onCropPortrait: () => void;
  onCropAvatar: () => void;
  themeColor: string | null;
  onChooseTheme: (hex: string | null) => void;
  portraitVersions: PortraitVersionDto[];
  onDeleteVersion: (version: number) => void;
}) {
  // IME 合成期间绝不触发 React 重渲染（用 ref，不用 state）——
  // webkit2gtk 会在重渲染/受控 value 回写时打断中文输入法合成。
  const composingRef = useRef(false);

  if (!card) return null;

  const renderField = (f: (typeof CARD_FIELDS)[number]) => {
    const current = editing ? (fieldValues[f.path] ?? readFieldValue(card, f)) : readFieldValue(card, f);
    // 直接比 fieldValues 和卡体原值，不绕 diff state —— 更稳，改过即亮。
    const changed = editing && (fieldValues[f.path] ?? "") !== readFieldValue(card, f);
    // 这一段是多行散文：列表字段本来就 2 行；开场三问与默认情绪是整句，也给 2 行。
    const isList =
      CORE_PATHS.slice(1).includes(f.path) ||
      f.path.startsWith("cold_start.") ||
      f.path.startsWith("adaptive.");

    // 「启用开场设定」那一行右侧挂一句边界说明，和按钮同一行、不换行。
    const rightHint =
      f.path === "cold_start.enabled"
        ? "改某个世界的状态请去该世界的「角色状态」"
        : null;

    return (
      <div key={f.path} className="cm-row" style={isList ? { alignItems: "center" } : undefined}>
        <span style={{ fontSize: 12, color: "var(--cm-fg-muted)", minWidth: 72 }}>{f.label}</span>
        {editing ? (
          // 性别与「启用」都是闭集：用分段按钮，和主题一致（原生 select 的
          // 深色箭头在暗色下几乎看不见）。
          f.path === "core.gender" || f.path === "cold_start.enabled" ? (
            <div className={`flex flex-wrap gap-1${rightHint ? "" : " flex-1"}`}>
              {f.choices?.map((c) => {
                const active = current === c.value;
                return (
                  <button
                    key={c.value}
                    onClick={() => onFieldChange(f.path, c.value)}
                    className="rounded-md transition-colors"
                    style={{
                      padding: "3px 9px",
                      fontSize: 11,
                      border: `1px solid ${active ? (themeColor ?? "var(--cm-accent)") : "var(--cm-edge-border)"}`,
                      background: active ? "oklch(0.268 0.015 270 / 0.9)" : "transparent",
                      color: active ? "var(--cm-fg)" : "var(--cm-fg-faint)",
                    }}
                  >
                    {c.label}
                  </button>
                );
              })}
            </div>
          ) : f.path === "cold_start.expiry_policy" ? (
            <ExpiryEditor
              value={current}
              onChange={(next) => onFieldChange(f.path, next)}
            />
          ) : (
            <textarea
              key={`${characterId}:${f.path}`}
              defaultValue={current}
              onChange={(e) => {
                if (composingRef.current) return;
                onFieldChange(f.path, e.target.value);
              }}
              onCompositionStart={() => { composingRef.current = true; }}
              onCompositionEnd={(e) => {
                composingRef.current = false;
                onFieldChange(f.path, e.currentTarget.value);
              }}
              rows={isList ? 2 : 1}
              className={`cm-input flex-1 resize-none${changed ? " is-changed" : ""}`}
              style={{ padding: "5px 8px", fontSize: 13, fontFamily: "var(--cm-serif)" }}
            />
          )
        ) : (
          <span
            className={rightHint ? "" : "flex-1"}
            style={{ fontSize: 13, color: "var(--cm-fg)", fontFamily: "var(--cm-serif)" }}
          >
            {current || DASH}
          </span>
        )}
        {rightHint && (
          <span
            style={{
              marginLeft: "auto",
              fontSize: 10,
              color: "var(--cm-fg-faint)",
              whiteSpace: "nowrap",
            }}
          >
            {rightHint}
          </span>
        )}
      </div>
    );
  };

  const identityFields = CARD_FIELDS.filter((f) => IDENTITY_PATHS.includes(f.path));
  const coreFields = CARD_FIELDS.filter((f) => CORE_PATHS.includes(f.path));
  const coldFields = CARD_FIELDS.filter((f) => COLD_PATHS.includes(f.path));
  // 三问单独装一行（一行三子项），这里只剩「启用」「过期策略」两个开关行。
  const coldSwitchFields = coldFields.filter(
    (f) => !COLD_PROSE.some((p) => p.path === f.path),
  );
  const adaptiveFields = CARD_FIELDS.filter((f) => ADAPTIVE_PATHS.includes(f.path));

  return (
    <>
      {/* 立绘 */}
      <div>
        <SectionTitle>立绘</SectionTitle>
        <div className="cm-panel" style={{ padding: "10px 14px" }}>
          {/* 单行：图标 + 状态文字（撑左）+ 按钮组（顶右），Crop 图标+文字同行，高度不变 */}
          <div className="flex items-center gap-3" style={{ flexWrap: "nowrap" }}>
            <ImagePlus className="size-4 shrink-0" style={{ color: "var(--cm-fg-faint)" }} />
            <span className="flex-1 min-w-0" style={{ fontSize: 12, color: hasPortrait ? "var(--cm-fg-muted)" : "var(--cm-fg-faint)" }}>
              {hasPortrait
                ? isLocalPortrait
                  ? "已有立绘（本机存储）"
                  : "已有立绘（卡片目录）"
                : "无立绘 — 上传 png / jpg / webp"}
            </span>
            <input
              ref={portraitFileRef}
              type="file"
              accept="image/png,image/jpeg,image/webp"
              className="hidden"
              onChange={(e) => {
                const f = e.target.files?.[0];
                if (f) onPickPortrait(f);
                e.target.value = "";
              }}
            />
            <button
              onClick={() => portraitFileRef.current?.click()}
              disabled={portraitBusy}
              className="cm-btn shrink-0"
              style={{ padding: "4px 10px", fontSize: 11, opacity: portraitBusy ? 0.5 : 1 }}
            >
              {hasPortrait ? "更换" : "上传"}
            </button>
            {hasPortrait && (
              <>
                <button
                  onClick={onCropPortrait}
                  className="cm-btn shrink-0"
                  style={{ padding: "4px 10px", fontSize: 11, display: "inline-flex", alignItems: "center", gap: 4 }}
                  title="非破坏性裁剪立绘显示区域，原图保留可随时重裁"
                >
                  <Crop style={{ width: 12, height: 12 }} /> 截取立绘
                </button>
                <button
                  onClick={onCropAvatar}
                  className="cm-btn shrink-0"
                  style={{ padding: "4px 10px", fontSize: 11, display: "inline-flex", alignItems: "center", gap: 4 }}
                  title="裁头像，用于列表小圆头像"
                >
                  <Crop style={{ width: 12, height: 12 }} /> 截取头像
                </button>
                <button
                  onClick={onRemovePortrait}
                  className="cm-btn-danger-solid shrink-0"
                  style={{ padding: "4px 8px", fontSize: 11 }}
                  title="清除本机立绘"
                >
                  <Trash2 className="size-3" style={{ color: "#fff" }} />
                </button>
              </>
            )}
          </div>
        </div>
      </div>

      {/* 立绘历史版本（版本链 B：重传时归档的旧代） */}
      {portraitVersions.length > 0 && (
        <div>
          <SectionTitle>立绘历史版本</SectionTitle>
          <div className="cm-panel">
            {portraitVersions.map((v) => (
              <div key={v.version} className="cm-row">
                <div className="flex items-center gap-2 flex-1 min-w-0">
                  {v.portrait ? (
                    <img
                      src={v.portrait}
                      alt={`v${v.version}`}
                      style={{ width: 36, height: 36, objectFit: "cover", borderRadius: 4 }}
                    />
                  ) : (
                    <div
                      style={{
                        width: 36,
                        height: 36,
                        borderRadius: 4,
                        background: "var(--cm-bg-raised)",
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "center",
                        fontSize: 10,
                        color: "var(--cm-fg-faint)",
                      }}
                    >
                      无图
                    </div>
                  )}
                  <span style={{ fontSize: 12, color: "var(--cm-fg-muted)" }}>
                    v{v.version}
                    {v.portrait ? "" : "（立绘缺失）"}
                  </span>
                </div>
                <button
                  onClick={() => void onDeleteVersion(v.version)}
                  className="cm-btn-danger shrink-0"
                  style={{ padding: "3px 8px", fontSize: 11 }}
                  title={`永久删除 v${v.version}（整个归档目录）`}
                >
                  <Trash2 style={{ width: 12, height: 12 }} /> 删除
                </button>
              </div>
            ))}
          </div>
          <p style={{ marginTop: 4, fontSize: 10, color: "var(--cm-fg-faint)" }}>
            删除版本后不可恢复；当前立绘不受影响。
          </p>
        </div>
      )}

      {/* 主题色 */}
      <div>
        <SectionTitle>主题色</SectionTitle>
        <div className="cm-panel flex items-center gap-2" style={{ padding: "10px 14px", flexWrap: "wrap" }}>
          <Palette className="size-4" style={{ color: "var(--cm-fg-faint)" }} />
          <span style={{ fontSize: 12, color: "var(--cm-fg-muted)", marginRight: 4 }}>
            {themeColor ? "当前" : "自动（无立绘或提取失败）"}
          </span>
          {THEME_PRESETS.map((hex) => (
            <button
              key={hex}
              onClick={() => onChooseTheme(hex)}
              className="rounded-full transition-transform"
              style={{
                width: 18,
                height: 18,
                background: hex,
                border: themeColor === hex ? "2px solid var(--cm-fg)" : "1px solid var(--cm-edge-border)",
              }}
              title={hex}
            />
          ))}
          <button
            onClick={() => onChooseTheme(null)}
            className="cm-btn"
            style={{ padding: "2px 8px", fontSize: 10 }}
          >
            自动
          </button>
        </div>
      </div>

      {/* 身份 */}
      <div>
        <SectionTitle>身份</SectionTitle>
        <FieldGroup editing={editing}>{identityFields.map(renderField)}</FieldGroup>
      </div>

      {/* 性格内核 */}
      <div>
        <SectionTitle>性格内核</SectionTitle>
        <FieldGroup editing={editing}>{coreFields.map(renderField)}</FieldGroup>
      </div>

      {/* 开场设定（v2：从五问收窄成三问）
          —— 这里是「作者配置 / 全局默认」，只影响下一局；
             正在跑的会话是否还生效、要不要退役，在「角色状态」tab 里。 */}
      <div>
        <div style={{ marginBottom: 8 }}>
          <span style={{ fontSize: 10, fontWeight: 600, letterSpacing: "0.09em", textTransform: "uppercase", color: "var(--cm-fg-faint)" }}>
            开场设定
          </span>
        </div>
        <FieldGroup editing={editing}>{coldSwitchFields.map(renderField)}</FieldGroup>
        {/* 三问是一件事的三个角度 —— 一行装下，里面三个子项（所有者裁决） */}
        <div className="cm-row" style={{ alignItems: "flex-start" }}>
          <span style={{ fontSize: 12, color: "var(--cm-fg-muted)", minWidth: 72, paddingTop: 4 }}>开场设定</span>
          <div className="flex flex-1 flex-col gap-1.5">
            {COLD_PROSE.map(({ path, sub, hint }) => {
              const f = CARD_FIELDS.find((x) => x.path === path)!;
              const current = editing ? (fieldValues[path] ?? readFieldValue(card, f)) : readFieldValue(card, f);
              return (
                <div key={path} className="flex items-start gap-2">
                  <span
                    title={hint}
                    style={{ fontSize: 11, color: "var(--cm-fg-faint)", width: 56, flexShrink: 0, paddingTop: 5 }}
                  >
                    {sub}
                  </span>
                  {editing ? (
                    <AutoTextarea
                      key={`${characterId}:${path}`}
                      defaultValue={current}
                      onChange={(e) => {
                        if (composingRef.current) return;
                        onFieldChange(path, e.target.value);
                      }}
                      onCompositionStart={() => { composingRef.current = true; }}
                      onCompositionEnd={(e) => {
                        composingRef.current = false;
                        onFieldChange(path, e.currentTarget.value);
                      }}
                      rows={1}
                      placeholder={hint}
                      className={`cm-input flex-1${(fieldValues[path] ?? "") !== readFieldValue(card, f) ? " is-changed" : ""}`}
                      style={{ padding: "5px 8px", fontSize: 12, fontFamily: "var(--cm-serif)" }}
                    />
                  ) : (
                    <span className="flex-1" style={{ fontSize: 13, color: "var(--cm-fg)", fontFamily: "var(--cm-serif)" }}>
                      {current || DASH}
                    </span>
                  )}
                </div>
              );
            })}
            <p style={{ marginTop: 2, fontSize: 10, color: "var(--cm-fg-faint)" }}>
              系统按「关系前提 → 相遇情境 → 我的预设」顺序拼成一段完整提示词。
            </p>
          </div>
        </div>
      </div>

      {/* 运行默认值（adaptive） */}
      <div>
        <SectionTitle>运行默认值</SectionTitle>
        <FieldGroup editing={editing}>{adaptiveFields.map(renderField)}</FieldGroup>
      </div>

      {/* 编辑操作 */}
      {editing ? (
        <div className="flex items-center justify-between gap-2" style={{ paddingTop: 8 }}>
          <button
            onClick={onCancelEdit}
            className="cm-btn"
            style={{ padding: "6px 12px", fontSize: 12 }}
          >
            取消
          </button>
          <button
            onClick={onSaveEdit}
            disabled={saving || diff.length === 0}
            className="flex items-center gap-1.5 cm-btn-accent"
            style={{ padding: "6px 12px", fontSize: 12, fontWeight: 500 }}
          >
            <Save className="size-3.5" />
            {diff.length === 0 ? "无变更" : saving ? "保存中…" : `保存 ${diff.length} 项`}
          </button>
        </div>
      ) : (
        <button
          onClick={onStartEdit}
          className="flex items-center justify-center gap-2 cm-btn rounded-lg"
          style={{ padding: "8px 16px", fontSize: 12 }}
        >
          <Edit2 className="size-3.5" /> 编辑卡片
        </button>
      )}
      <p style={{ fontSize: 10, color: "var(--cm-fg-faint)", textAlign: "center" }}>
        {characterId} · 每次编辑都会写入版本链，可在历史中回溯
      </p>
    </>
  );
}

// ── 通用小组件 ──────────────────────────────────────────────────────────
/**
 * 编辑态文本框：随内容行数自动撑高（不再固定 1 行被截断）。
 * 用法同 <textarea>，支持受控（value+onChange）与非受控（defaultValue）。
 * 保留纵向拖拽（resize-y），内容多时可手动再拉高。
 */
function autoGrow(el: HTMLTextAreaElement | null, minRows = 1, maxRows = 12) {
  if (!el) return;
  el.style.height = "auto";
  // 单行高度 = 行高 + 上下 padding + 边框；用 el.scrollHeight 量实际
  const lineH = parseFloat(getComputedStyle(el).lineHeight) || 18;
  const pad = parseFloat(getComputedStyle(el).paddingTop) + parseFloat(getComputedStyle(el).paddingBottom);
  const border = parseFloat(getComputedStyle(el).borderTopWidth) + parseFloat(getComputedStyle(el).borderBottomWidth);
  const minH = lineH * minRows + pad + border;
  const maxH = lineH * maxRows + pad + border;
  const next = Math.min(maxH, Math.max(minH, el.scrollHeight));
  el.style.height = `${next}px`;
}
function AutoTextarea(props: React.TextareaHTMLAttributes<HTMLTextAreaElement>) {
  const ref = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    autoGrow(ref.current);
  });
  return (
    <textarea
      ref={ref}
      rows={props.rows ?? 1}
      {...props}
      style={{ resize: "vertical", overflow: "hidden", ...props.style }}
    />
  );
}

function SectionTitle({ children }: { children: React.ReactNode }) {
  return (
    <div style={{ fontSize: 10, fontWeight: 600, letterSpacing: "0.09em", textTransform: "uppercase", color: "var(--cm-fg-faint)", marginBottom: 8 }}>
      {children}
    </div>
  );
}

/** 一组字段：整块磨砂面板，行之间只有极淡的分隔线。 */
function FieldGroup({ children, editing }: { children: React.ReactNode; editing?: boolean }) {
  return <div className={editing ? "cm-panel is-editing" : "cm-panel"}>{children}</div>;
}

/** 只读的一行字段卡。 */
function FieldCard({ label, value }: { label: string; value: string }) {
  return (
    <div className="cm-row">
      <span style={{ fontSize: 12, color: "var(--cm-fg-muted)", minWidth: 72 }}>{label}</span>
      <span className="flex-1" style={{ fontSize: 13, color: "var(--cm-fg)", fontFamily: "var(--cm-serif)" }}>{value}</span>
    </div>
  );
}

/**
 * 关系列表：可改、可删、可加。
 *
 * 与情绪同一性质的关系 —— 平时归角色自己写，主人改道同一张表同一列。
 * 行内编辑走显式保存；「添加」用名册下拉选目标（后端拒自己、拒不在场的）。
 */
function RelationshipsSection({
  runtime,
  roster,
  selfId,
  onSave,
  onDelete,
}: {
  runtime: RuntimeStateDto | null;
  roster: SessionRosterEntryDto[];
  selfId?: string;
  onSave: (targetId: string, summary: string) => Promise<void>;
  onDelete: (targetId: string) => Promise<void>;
}) {
  const [editingTarget, setEditingTarget] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const [addTarget, setAddTarget] = useState("");
  const [addSummary, setAddSummary] = useState("");

  const relationships = runtime?.relationships ?? [];
  const targets = roster.filter((r) => r.character_id !== selfId);

  return (
    <div>
      <SectionTitle>关系</SectionTitle>
      <div className="cm-panel">
        {relationships.length === 0 ? (
          <div className="cm-row" style={{ color: "var(--cm-fg-faint)", fontSize: 12 }}>
            还没有写下对谁的感觉。
          </div>
        ) : (
          relationships.map((r) => {
            const editing = editingTarget === r.target_id;
            return (
              <div key={r.target_id} className="cm-row" style={{ alignItems: "flex-start" }}>
                <span style={{ fontSize: 12, color: "var(--cm-fg)", minWidth: 96, paddingTop: 4 }} className="truncate">
                  {r.target_name ?? r.target_id}
                </span>
                {editing ? (
                  <textarea
                    value={draft}
                    onChange={(e) => setDraft(e.target.value)}
                    rows={2}
                    className="cm-input flex-1 resize-none"
                    style={{ padding: "5px 8px", fontSize: 12, fontFamily: "var(--cm-serif)" }}
                  />
                ) : (
                  <span className="flex-1" style={{ fontSize: 13, color: "var(--cm-fg-muted)", fontFamily: "var(--cm-serif)" }}>
                    {r.summary}
                  </span>
                )}
                {editing ? (
                  <>
                    <button
                      onClick={() => {
                        setEditingTarget(null);
                        void onSave(r.target_id, draft);
                      }}
                      className="cm-btn-accent shrink-0"
                      style={{ padding: "3px 9px", fontSize: 11 }}
                    >
                      保存
                    </button>
                    <button
                      onClick={() => setEditingTarget(null)}
                      className="cm-btn shrink-0"
                      style={{ padding: "3px 9px", fontSize: 11 }}
                    >
                      取消
                    </button>
                  </>
                ) : (
                  <>
                    <button
                      onClick={() => { setEditingTarget(r.target_id); setDraft(r.summary); }}
                      className="cm-btn shrink-0"
                      style={{ padding: "3px 9px", fontSize: 11 }}
                    >
                      编辑
                    </button>
                    <button
                      onClick={() => void onDelete(r.target_id)}
                      className="cm-btn-danger shrink-0"
                      style={{ padding: "3px 9px", fontSize: 11 }}
                      title="删掉这条感觉"
                    >
                      删除
                    </button>
                  </>
                )}
              </div>
            );
          })
        )}
        {/* 添加一条：目标从名册里选（排除自己），后端再验一次 */}
        <div className="cm-row" style={{ alignItems: "center" }}>
          <span style={{ fontSize: 12, color: "var(--cm-fg-muted)", minWidth: 96 }}>添加</span>
          <select
            value={addTarget}
            onChange={(e) => setAddTarget(e.target.value)}
            className="cm-input cm-select"
            style={{ padding: "4px 8px", fontSize: 11, width: 140, flexShrink: 0 }}
          >
            <option value="">选角色…</option>
            {targets.map((t) => (
              <option key={t.character_id} value={t.character_id}>
                {t.name ?? t.character_id}
              </option>
            ))}
          </select>
          <input
            value={addSummary}
            onChange={(e) => setAddSummary(e.target.value)}
            placeholder="我对他的感觉，用我的话"
            className="cm-input flex-1"
            style={{ padding: "5px 8px", fontSize: 12 }}
          />
          <button
            onClick={() => {
              if (!addTarget || !addSummary.trim()) return;
              void onSave(addTarget, addSummary);
              setAddTarget("");
              setAddSummary("");
            }}
            disabled={!addTarget || !addSummary.trim()}
            className="cm-btn-accent shrink-0"
            style={{ padding: "3px 9px", fontSize: 11 }}
          >
            添加
          </button>
        </div>
      </div>
      <p style={{ marginTop: 6, fontSize: 10, color: "var(--cm-fg-faint)" }}>
        平时由角色自己写下（他对别人的感觉，对方怎么想与他无关）；这里是主人的改道。每条一个方向 —— A→B 与 B→A 是两行。
      </p>
    </div>
  );
}

/**
 * 内在当前值：可编辑。语义在保存按钮旁写死 —— 改这里 = 认定他现在就是这样，
 * 卡不动，漂移即刻成立；要连卡一起改（重定基线）去「角色卡」tab。
 */
function InteriorSection({
  runtime,
  onSave,
}: {
  runtime: RuntimeStateDto | null;
  onSave: (interior: {
    personality: string;
    principles: string;
    long_term_goals: string;
    role_anchors: string;
  }) => Promise<void>;
}) {
  const [personality, setPersonality] = useState("");
  const [principles, setPrinciples] = useState("");
  const [goals, setGoals] = useState("");
  const [anchors, setAnchors] = useState("");

  useEffect(() => {
    if (runtime) {
      setPersonality(runtime.interior.personality.join("; "));
      setPrinciples(runtime.interior.principles.join("; "));
      setGoals(runtime.interior.long_term_goals.join("; "));
      setAnchors(runtime.interior.role_anchors.join("; "));
    }
  }, [runtime]);

  const dirty =
    runtime &&
    (personality !== runtime.interior.personality.join("; ") ||
      principles !== runtime.interior.principles.join("; ") ||
      goals !== runtime.interior.long_term_goals.join("; ") ||
      anchors !== runtime.interior.role_anchors.join("; "));

  const rows: [string, string, (v: string) => void][] = [
    ["性格特征", personality, setPersonality],
    ["核心原则", principles, setPrinciples],
    ["长期目标", goals, setGoals],
    ["角色定位", anchors, setAnchors],
  ];

  return (
    <div>
      <SectionTitle>内在当前值</SectionTitle>
      <FieldGroup>
        {rows.map(([label, value, set]) => (
          <div key={label} className="cm-row" style={{ alignItems: "center" }}>
            <span style={{ fontSize: 12, color: "var(--cm-fg-muted)", minWidth: 72 }}>{label}</span>
            <AutoTextarea
              value={value}
              onChange={(e) => set(e.target.value)}
              rows={1}
              className="cm-input flex-1"
              style={{ padding: "5px 8px", fontSize: 12, fontFamily: "var(--cm-serif)" }}
            />
          </div>
        ))}
      </FieldGroup>
      <div className="flex items-center gap-2" style={{ marginTop: 6 }}>
        <p style={{ fontSize: 10, color: "var(--cm-fg-faint)", flex: 1 }}>
          多项用「; 」分隔。改这里 = 认定他现在就是这样：卡不动，漂移即刻成立；
          要连卡一起改（重定基线）去「角色卡」tab。
        </p>
        <button
          onClick={() => void onSave({ personality, principles, long_term_goals: goals, role_anchors: anchors })}
          disabled={!dirty}
          className="cm-btn-accent shrink-0"
          style={{ padding: "6px 12px", fontSize: 12 }}
        >
          保存内在
        </button>
      </div>
    </div>
  );
}

/**
 * 过期策略编辑：三种形状（手动 / N 轮后 / 首次关系记忆后）。
 *
 * 值走点号形式 `manual` / `after_turns:N` / `on_first_relationship_memory`，
 * 后端把它转成卡上的 serde 写法（`"Manual"` / `{ "AfterTurns": n }`）。
 * 选「N 轮后」时多出来的数字框是**策略的一部分**，不是另一条设置 ——
 * 所以它跟策略在同一个控件里，不留一个「轮数」孤立字段。
 */
function ExpiryEditor({
  value,
  onChange,
}: {
  value: string;
  onChange: (next: string) => void;
}) {
  const isTurns = value.startsWith("after_turns:");
  const mode = isTurns ? "after_turns" : value;
  const turns = isTurns ? value.slice("after_turns:".length) : "5";
  return (
    <div className="flex items-center gap-1.5 flex-1">
      <select
        value={mode}
        onChange={(e) => {
          const next = e.target.value;
          onChange(next === "after_turns" ? `after_turns:${turns || "5"}` : next);
        }}
        className="cm-input cm-select flex-1"
        style={{ padding: "4px 8px", fontSize: 11 }}
      >
        <option value="manual">手动（不自动退役）</option>
        <option value="after_turns">N 轮后退役</option>
        <option value="on_first_relationship_memory">首次关系记忆后退役</option>
      </select>
      {mode === "after_turns" && (
        <input
          type="text"
          inputMode="numeric"
          pattern="[0-9]*"
          value={turns}
          onChange={(e) => onChange(`after_turns:${e.target.value.replace(/[^0-9]/g, "")}`)}
          onBlur={() => {
            // 清空时给个可用默认，别把 `after_turns:`（空数字）写进卡里。
            if (!turns) onChange("after_turns:5");
          }}
          className="cm-input"
          style={{ width: 64, padding: "4px 8px", fontSize: 11 }}
          title="多少轮之后退役（从会话开始算）"
        />
      )}
    </div>
  );
}
