/**
 * 角色管理页面 — 对照 `~/character-page-demo-v6.html`。
 *
 * 角色状态 tab：身份 / 性格内核（只读）+ 健康、位置（显式保存）
 * 角色卡 tab：立绘 + 主题色 + 身份 / 性格内核字段（可编辑，带 diff）
 *
 * 字段卡片带半透明底（立绘在后面看得见）。
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { MANAGER_TOKENS_CSS } from "./managerTokens";
import { Edit2, ImagePlus, Palette, Save, Settings, Sparkles, Upload, User, Download } from "lucide-react";
import { CharExchange } from "./CharExchange";
import { invoke } from "@tauri-apps/api/core";
import {
  getCharacterCard,
  getStartupInfo,
  editCardField,
  updateCharacterHealth,
  updateCharacterPosition,
  updateCharacterCompanion,
  type CompanionAction,
  getPortraitHue,
  retireColdStart,
  getCharacterRuntimeState,
  updateCharacterEmotionalState,
  addCharacterToSession,
  updateCharacterRelationship,
  deleteCharacterRelationship,
  updateCharacterInterior,
  createCharacter,
  fillCardDraft,
  generateUserCard,
  requestCardGeneration,
  saveCharacterPortrait,
  getRoleWorld,
  type CardProposalDto,
  type RuntimeStateDto,
  addMemory,
  deleteMemory,
  getMemories,
  updateMemory,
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
import type { CharacterCardData } from "../character/types";
import type { CharacterSummaryDto, SessionRosterEntryDto } from "../api";
import { CARD_FIELDS, DASH } from "../character/types";
import { AutoTextarea, CardFieldRow } from "../character/CardFieldRow";
import { explainGenerationError, GeneratingProgress } from "../character/generationFeedback";
import {
  bakePortraitCrop,
  DEFAULT_AVATAR_CROP,
  loadPortrait,
  loadPortraitFromCards,
  renderAvatarSquare,
  clearPortrait,
  normalizeRectCrop,
  type AvatarCrop,
} from "../character/portrait";
import { AvatarBadge } from "../character/AvatarBadge";
import { PortraitManagerModal } from "../character/PortraitManagerModal";
import { CardProposalPanel } from "../character/CardProposalPanel";
import { useSquareAvatar, invalidateSquareAvatar } from "../character/useSquareAvatar";
import { getThemeOverride, setThemeOverride } from "./themeColor";
import { healthLampClass, positionText } from "./rosterLibrary";
import { useBackGuard } from "./useBackGuard";
import { ManagerListChrome, ManagerListToggle, usePhoneListDrawer } from "./phoneListDrawer";
import { detailPortraitMask, useAppearancePrefs } from "./appearancePrefs";
import { toast } from "sonner";

/** 列表行的圆头像：读卡目录里取景好的方形头像，没有就画首字。 */
function RowAvatar({ id, name, size = 32 }: { id: string; name: string; size?: number }) {
  const src = useSquareAvatar(id);
  return <AvatarBadge src={src} name={name} size={size} />;
}

/// 健康档的中文名：下拉选项与列表里的悬浮提示共用这一份，不各写一套。
const HEALTH_LABEL: Record<string, string> = {
  Normal: "正常",
  Injured: "受伤",
  Unconscious: "昏迷",
  Sleeping: "睡着",
  Dead: "死亡",
};

/// 开场设定到期策略的中文名。后端把枚举序列化成 `AfterTurns(n)` 这类字符串，
/// 直接渲染就是英文标识，这里做唯一一次翻译。
function policyLabel(policy: string): string {
  const after = /^AfterTurns\((\d+)\)$/.exec(policy);
  if (after) return `在 ${after[1]} 个角色回合后停用`;
  if (policy === "OnFirstRelationshipMemory") return "在首次写下关系记忆后停用";
  if (policy === "Manual") return "手动停用";
  return policy;
}

/**
 * 打开页面时立即要做的一件事（从新建世界向导进来时用）。
 *
 * `manual`：开一张空白新卡，与左栏「+ 新建角色」相同。
 * `generate`：打开「生成角色」对话框，按给定值预填；生成仍要作者点。
 */
export type CharacterManagerInitialAction =
  | { mode: "manual" }
  | {
      mode: "generate";
      kind: "character" | "user";
      intent?: string;
      nameHint?: string;
      speciesHint?: string;
      importance?: (typeof GEN_IMPORTANCE_OPTIONS)[number]["value"];
    };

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
  /** 从叙事流的提案横幅进来时直接打开提案面板。 */
  initialProposalsOpen?: boolean;
  /** 打开时立即开新卡或打开「生成角色」对话框。只在挂载（及动作对象变化）时执行。 */
  initialAction?: CharacterManagerInitialAction | null;
}

// ── CSS 变量（shadcn token + 本页局部 class）─────────────────────────────
const CSS_VARS = `
${MANAGER_TOKENS_CSS}
/* 一块面板装一组字段；面板本身透明，编辑时加一点底色让输入框看得清。
   字段区有立绘时另有一条规则补底（见下方 [data-has-portrait="true"] 那条），
   面板自己的默认值保持透明，没有立绘的角色不用多铺一层颜色。 */
.cm-panel {
  background: transparent;
  border: 1px solid color-mix(in srgb, var(--border) 50%, transparent);
  border-radius: 10px;
  /* overflow:hidden 也会破坏 webkit2gtk IME 候选词窗口，改为 visible */
  overflow: visible;
}
/* 编辑态：稍实一点，输入框才看得清 */
.cm-panel.is-editing {
  background: color-mix(in srgb, var(--background) 50%, transparent);
}
/* 详情区有立绘时，面板补一层薄底：字压在图上，靠纯色把对比度拉回来。
   编辑态那条更实，不覆盖它。 */
[data-has-portrait="true"] .cm-panel:not(.is-editing) {
  background: color-mix(in srgb, var(--background) 72%, transparent);
}
/* 面板里的一行：没有自己的底色，只有一条极淡的分隔线 */
.cm-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 10px 14px;
  border-bottom: 1px solid color-mix(in srgb, var(--border) 50%, transparent);
  transition: background .15s;
}
.cm-row:last-child {
  border-bottom: none;
}
.cm-row:hover {
  background: color-mix(in srgb, var(--muted) 45%, transparent);
}
.cm-row {
  background: transparent;
}
.cm-input {
  /* 全透明，和「角色卡」tab 的透明行同一套观感：立绘直接透出来。
     边框默认不可见，只在 focus（强调色）/ 改过（未保存色）时才出现。 */
  background: transparent;
  border: 1px solid transparent;
  color: var(--foreground);
  border-radius: 6px;
  outline: none;
}
.cm-input:focus { border-color: var(--primary); }
/* 改过、但没聚焦：用边框提示，而不是旁边挂一个「改」字 */
.cm-input.is-changed { border-color: var(--info); }
.cm-input.is-changed:focus { border-color: var(--primary); }
.cm-input::placeholder { color: color-mix(in srgb, var(--muted-foreground) 60%, transparent); }
/* 原生 select 的箭头在暗色下几乎是黑的，自己画一个 */
.cm-select {
  appearance: none;
  -webkit-appearance: none;
  background-image: linear-gradient(45deg, transparent 50%, var(--muted-foreground) 50%),
    linear-gradient(135deg, var(--muted-foreground) 50%, transparent 50%);
  background-position: calc(100% - 14px) 50%, calc(100% - 9px) 50%;
  background-size: 5px 5px, 5px 5px;
  background-repeat: no-repeat;
  padding-right: 26px;
}
.cm-select option {
  background: var(--muted);
  color: var(--foreground);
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
  { path: "cold_start.relationship_premise", sub: "关系前提", hint: "开场时的双方关系" },
  { path: "cold_start.first_meeting_context", sub: "相遇情境", hint: "相遇的时间与地点" },
  { path: "cold_start.initial_user_assumption", sub: "玩家预设", hint: "角色对玩家的身份假设" },
];

/** 主题色预设（冷色 → 暖色，覆盖常见立绘色）。 */
const THEME_PRESETS = [
  "#64ffda", "#7dd3fc", "#a78bfa", "#f472b6",
  "#fbbf24", "#fb923c", "#f87171", "#4ade80",
];

/** 自动车卡的重要性档位（wire 值，与后端 Importance 一致）。 */
const GEN_IMPORTANCE_OPTIONS = [
  { value: "one_shot", label: "一次性" },
  { value: "minor", label: "次要" },
  { value: "major", label: "重要" },
  { value: "protagonist", label: "主角" },
] as const;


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

export function CharacterManager({ sessionId, onClose, selectedId, onSelect, initialProposalsOpen = false, initialAction = null }: CharacterManagerProps) {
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
  /**
   * 当前选中的是用户卡。
   *
   * 判据是 id 前缀：角色与用户卡共用一个计数器、两套命名空间（`char_` / `user_`），
   * 前缀就是身份，不需要再查一次库。
   */
  const selectedIsUser = selectedId?.startsWith("user_") ?? false;
  const [cardData, setCardData] = useState<CharacterCardData | null>(null);
  const [portraitDataUrl, setPortraitDataUrl] = useState<string | null>(null);
  const [roster, setRoster] = useState<SessionRosterEntryDto[]>([]);
  const [rosterError, setRosterError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  // 自动车卡（阶段 1 纯文本）：内联生成表单 + 提案审批面板。
  const [genFormOpen, setGenFormOpen] = useState(false);
  const [genForm, setGenForm] = useState<{
    intent: string;
    importance: (typeof GEN_IMPORTANCE_OPTIONS)[number]["value"];
    nameHint: string;
    speciesHint: string;
    /**
     * 生成的是角色还是用户卡。
     *
     * 同一套表单、同一条生成链：字段完全一样，差别只有发号（`char_` / `user_`）
     * 与去向（角色进提案、用户卡直接落盘）。所以它是一个选择，不是第二张表单。
     */
    kind: "character" | "user";
    /**
     * 非空时这个对话框是在**审阅一张草稿**，不是新提一个请求。
     *
     * 同一个对话框承担两件事，因为它们要填的是同一套四行输入：从面板点「审阅」
     * 进来时预填提案里的值、提交调 `fillCardDraft`（批准 = 花钱）；从「生成角色」
     * 按钮进来时字段是空的、提交调 `requestCardGeneration` 或 `generateUserCard`。
     */
    proposalId?: string;
  }>({ intent: "", importance: "minor", nameHint: "", speciesHint: "", kind: "character" });
  const [genBusy, setGenBusy] = useState(false);
  /** 生成失败的原因贴在对话框里；写进全局 `error` 会被模态挡在背后。 */
  const [genError, setGenError] = useState<string | null>(null);
  const [proposalPanelOpen, setProposalPanelOpen] = useState(initialProposalsOpen);
  // 面板挂载时读一次清单。改了清单的入口（审阅草稿点了生成）改这个数让它重挂。
  const [proposalKey, setProposalKey] = useState(0);
  const [fieldValues, setFieldValues] = useState<Record<string, string>>({});
  const [diff, setDiff] = useState<Array<{ field: string; label: string; before: string; after: string }>>([]);
  const [editing, setEditing] = useState(false);
  const [isDraft, setIsDraft] = useState(false);
  // 立绘编辑的暂存态在齿轮弹窗里；这里只收「有没有未保存的暂存」和它的保存函数。
  const [portraitManagerOpen, setPortraitManagerOpen] = useState(false);
  const [portraitDirty, setPortraitDirty] = useState(false);
  // 「保存并继续」要在导航之前把暂存落盘，保存函数由弹窗注册进来。
  const portraitSaveRef = useRef<(() => Promise<boolean>) | null>(null);

  // 计算值：直接比 fieldValues 和 cardData，改回原值自动归零——不用布尔 state。
  // 草稿的 cardData 是 draft 对象，fieldValues 从 draft 初始化，所以同一套比较即可。
  const hasUnsavedChanges = useMemo(() => {
    if (!editing || !cardData) return false;
    return CARD_FIELDS.some(
      (f) => (fieldValues[f.path] ?? readFieldValue(cardData, f)) !== readFieldValue(cardData, f),
    );
  }, [editing, cardData, fieldValues]);
  // 未保存的东西有两处：卡片字段编辑，和立绘弹窗里的内存暂存。守卫看两者之和。
  const hasUnsavedWork = hasUnsavedChanges || portraitDirty;
  const [showConfirmDialog, setShowConfirmDialog] = useState(false);
  const saveEditRef = useRef<() => Promise<boolean>>(async () => false);
  const pendingNavRef = useRef<(() => void) | null>(null);

  // 离开（切换角色 / 返回 / 换页）前，若有未保存的东西（卡字段或立绘暂存），先问用户。
  const requestSelect = useCallback((id: string | null) => {
    if (hasUnsavedWork) {
      pendingNavRef.current = () => onSelect(id);
      setShowConfirmDialog(true);
      return;
    }
    onSelect(id);
  }, [hasUnsavedWork, onSelect]);

  const requestClose = useCallback(() => {
    if (hasUnsavedWork) {
      pendingNavRef.current = () => onClose();
      setShowConfirmDialog(true);
      return;
    }
    onClose();
  }, [hasUnsavedWork, onClose]);

  // 进入角色包管理页同样要过"未保存改动"守卫（否则卡编辑区的内容会被静默丢掉）。
  const requestView = useCallback(
    (v: "library" | "exchange", targetTab?: "import" | "export") => {
      if (v === view && !targetTab) return;
      if (hasUnsavedWork) {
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
    [hasUnsavedWork, view],
  );

  /*
   * 返回键：和顶栏那颗「← 返回」走同一条路，但手机上的列表抽屉在最上层。
   *
   * 顺序就是屏幕上的层序：抽屉开着先收抽屉，角色包视图退回角色列表，最后
   * 才关整页。走 `requestView` / `requestClose` 而不是直接 setState：那两处
   * 带着「未保存改动」的守卫，直接改状态会把正在编辑的卡静默丢掉。
   */
  const listDrawer = usePhoneListDrawer();
  useBackGuard(() => {
    if (listDrawer.open) {
      listDrawer.hide();
      return;
    }
    if (view === "exchange") {
      requestView("library");
      return;
    }
    requestClose();
  });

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

  // 自动车卡：提交意图 → 后端生成提案（只暂存不落盘），审批在「车卡提案」面板里做。
  const submitCardGeneration = useCallback(async () => {
    if (!cardsDir) {
      setError("角色库目录未就绪，无法生成");
      return;
    }
    const intent = genForm.intent.trim();
    if (!intent) {
      setError("生成意图不可为空");
      return;
    }
    setGenBusy(true);
    setGenError(null);
    setError(null);
    try {
      if (genForm.proposalId) {
        // 审阅草稿的出口：批准 = 生成 = 花钱。改过的四行随 `fill_draft` 存回草稿再生成。
        await fillCardDraft(cardsDir, genForm.proposalId, {
          intent,
          importance: genForm.importance,
          nameHint: genForm.nameHint.trim() || undefined,
          speciesHint: genForm.speciesHint.trim() || undefined,
        });
        setNotice("角色卡已生成，可以在「角色卡提案」里查看后保存");
        toast.success("角色卡已生成，可在「角色卡提案」里查看后保存。");
        setGenFormOpen(false);
        // 面板挂载时读一次清单；用 key 重挂让它看到新生成的那一条。
        setProposalKey((k) => k + 1);
        setProposalPanelOpen(true);
        return;
      }
      if (genForm.kind === "user") {
        // 用户卡直接落盘：它不进世界名册、没有谁需要批准。生成即入库，不合意再改。
        const id = await generateUserCard(
          cardsDir,
          intent,
          genForm.importance,
          genForm.nameHint.trim() || undefined,
          genForm.speciesHint.trim() || undefined,
        );
        setNotice(`已创建用户卡：${id}`);
        toast.success(`已创建用户卡：${id}`);
        setGenFormOpen(false);
        refreshCast();
      } else {
        const proposal = await requestCardGeneration(
          cardsDir,
          intent,
          genForm.importance,
          genForm.nameHint.trim() || undefined,
          genForm.speciesHint.trim() || undefined,
        );
        const name = proposal.card?.core?.name;
        setNotice(
          name
            ? `已生成提案：${name}，可在「角色卡提案」中审批`
            : "已提交生成请求，在「角色卡提案」中点「生成」后开始",
        );
        toast.success(
          name
            ? `已生成角色卡提案：${name}，可在「角色卡提案」里审批。`
            : "已提交生成请求，在「角色卡提案」里点「生成」后开始。",
        );
        setGenFormOpen(false);
        setProposalPanelOpen(true);
      }
    } catch (e) {
      // 错误贴在当前对话框里。以前写进管理器顶部的 `error`，模态盖在上面，
      // 用户只看到按钮停住、然后什么都没有。
      setGenError(explainGenerationError(String(e)));
    } finally {
      setGenBusy(false);
    }
  }, [cardsDir, genForm]);

  /**
   * 审阅一张草稿：把四行输入预填进「生成角色」对话框。
   *
   * 面板不自己画那四行，所以这里是草稿唯一的审阅入口。生成对象固定为「角色」：
   * 草稿是角色或导演提的，用户卡那条路没有草稿（自己花钱、自己决定，不用批准）。
   */
  const reviewDraft = useCallback((p: CardProposalDto) => {
    setGenForm({
      intent: p.intent,
      importance: p.importance,
      nameHint: p.name_hint ?? "",
      speciesHint: p.species_hint ?? "",
      kind: "character",
      proposalId: p.proposal_id,
    });
    setError(null);
    setGenError(null);
    setNotice(null);
    setGenFormOpen(true);
  }, []);

  // 立绘 / 主题色
  // 立绘读 `portraitDataUrl` —— 它永远是**已落盘**的那一张。上传 / 裁剪攒在齿轮
  // 弹窗的内存里，没保存就放弃，所以左栏不反映暂存。
  // 取景好的方形头像（卡目录）：头部圆框用它，和列表 / 聊天读的是同一张。
  const squareAvatar = useSquareAvatar(selectedId ?? null);
  const { prefs: appearance } = useAppearancePrefs();
  const [themeColor, setThemeColor] = useState<string | null>(null);
  // [废案] 白底抠图（阈值算法误伤率高，浅色人物 50%+ 像素被误抠）。
  // 后续改用 flood-fill 版本，写新代码时去掉这些注释。
  // const [stripWhiteBg, setStripWhiteBg] = useState(true);

  // 卡上现存的取景框：弹窗以它为暂存起点（保存写全量状态，不是补丁）。
  const loadedPortraitCrop = useMemo(
    () => normalizeRectCrop(cardData?.extensions?.portrait_crop) ?? null,
    [cardData],
  );
  const loadedAvatarCrop = useMemo<AvatarCrop>(() => {
    const raw = cardData?.extensions?.avatar_crop as Partial<AvatarCrop> | undefined;
    return raw && typeof raw.size === "number"
      ? { x: raw.x ?? 0, y: raw.y ?? 0, size: raw.size }
      : DEFAULT_AVATAR_CROP;
  }, [cardData]);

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
  const loadLibrary = useCallback(() => {
    setError(null);
    void getStartupInfo()
      .then((info) => {
        setCardsDir(info.cards_dir);
        setCharacters(info.characters);
        setUserCards(info.user_cards);
      })
      .catch((e) => setError(`读取角色列表失败：${e}`));
  }, []);

  useEffect(() => {
    loadLibrary();
    void reloadRoster();
  }, [loadLibrary, reloadRoster]);

  // 换人：把上一人的卡片/立绘/编辑状态清掉，加载效果会接着把新的拉进来。
  // 弹窗一起关掉 —— 上一个角色的内存暂存不该跟着人走（没保存就是放弃）。
  useEffect(() => {
    setIsDraft(false);
    setCardData(null);
    setPortraitDataUrl(null);
    setEditing(false);
    setDiff([]);
    setError(null);
    setNotice(null);
    setActiveTab("state");
    setPortraitManagerOpen(false);
    setPortraitDirty(false);
    portraitSaveRef.current = null;
  }, [selectedId]);

  // 新建空白卡：左栏「+ 新建角色」与向导的 `initialAction: manual` 共用。
  const startNewCharacter = () => {
    // 手机上列表抽屉盖住详情区：先收起抽屉，用户才看得到刚建的空卡。
    if (listDrawer.phone) {
      listDrawer.hide();
      toast.success("已新建角色，填写后点保存。");
    }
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
  };
  const startNewRef = useRef(startNewCharacter);
  startNewRef.current = startNewCharacter;

  // 从向导进来：开新卡或打开「生成角色」对话框。放在「换人」清空之后，
  // 挂载时同一批 effect 里先清空、再开新卡，草稿不会被清掉。
  // 依赖只有动作对象本身：开新卡的函数走 ref，避免每次渲染重开一张。
  useEffect(() => {
    if (!initialAction) return;
    if (initialAction.mode === "manual") {
      startNewRef.current();
      return;
    }
    setGenForm({
      intent: initialAction.intent ?? "",
      importance: initialAction.importance ?? (initialAction.kind === "user" ? "protagonist" : "minor"),
      nameHint: initialAction.nameHint ?? "",
      speciesHint: initialAction.speciesHint ?? "",
      kind: initialAction.kind,
    });
    setGenError(null);
    setGenFormOpen(true);
  }, [initialAction]);

  // 加载选中角色的卡片 + 已落盘的立绘（卡目录为主，localStorage 旧副本一次性搬进来）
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
        // 迁移也是一次「改角色」，所以走同一条保存链路（会记一条 revision）。
        const fromCards = await loadPortraitFromCards(selectedId);
        if (cancelled) return;
        if (fromCards) {
          setPortraitDataUrl(fromCards.dataUrl);
          clearPortrait(selectedId);
          invalidateSquareAvatar(selectedId);
        } else {
          const local = loadPortrait(selectedId);
          if (local) {
            const baked = await bakePortraitCrop(local, local.crop);
            if (cancelled) return;
            try {
              await saveCharacterPortrait(
                selectedId,
                local.dataUrl,
                baked ?? local.dataUrl,
                await renderAvatarSquare(local, 512),
                local.crop ?? null,
                local.avatar,
                "portrait: 迁移本机立绘",
              );
              clearPortrait(selectedId);
              invalidateSquareAvatar(selectedId);
              setPortraitDataUrl(baked ?? local.dataUrl);
            } catch {
              // 迁移失败就保留本机副本，下次打开角色再试，不丢图。
              setPortraitDataUrl(local.dataUrl);
            }
          } else {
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

  const saveEdit = useCallback(async (): Promise<boolean> => {
    if (!cardData) return false;
    // 草稿：先落盘再初始化版本链
    if (isDraft) {
      if (!cardsDir) return false;
      let created = false;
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
        created = true;
      } catch (e) {
        setError(`创建失败：${e}`);
      } finally {
        setSaving(false);
      }
      return created;
    }
    if (!selectedId) return false;
    setSaving(true);
    setError(null);
    setNotice(null);
    let ok = false;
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
      setNotice(`已保存 ${changed.length} 项（历史可回溯）`);
      ok = true;
    } catch (e) {
      setError(`保存失败：${e}`);
    } finally {
      setSaving(false);
    }
    return ok;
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

  /** 随身关系（追随 / 寄宿 / 现身 / 两个「可自行」开关）。规矩在后端，违反时报错、库不动。 */
  const saveCompanion = useCallback(async (action: CompanionAction, on?: boolean) => {
    if (!selectedId) return;
    setError(null);
    setNotice(null);
    try {
      await updateCharacterCompanion(selectedId, action, on);
      //  追随 / 寄宿会把角色挪到玩家身边：名册里的位置一起刷新。
      await reloadRoster();
      if (sessionId) await loadRuntime(selectedId, sessionId);
      setNotice(COMPANION_NOTICE[action]);
    } catch (e) {
      setError(`更新随身关系失败：${e}`);
    }
  }, [selectedId, reloadRoster, sessionId, loadRuntime]);

  /** 把一张未导入的整库卡加进当前世界 —— 登场是显式动作，不是写了卡就自动发生。 */
  const importToWorld = useCallback(async (id: string) => {
    if (!cardsDir) return;
    setError(null);
    setNotice(null);
    try {
      const result = await addCharacterToSession(cardsDir, id);
      await reloadRoster();
      if (sessionId) await loadRuntime(id, sessionId);
      // 后端只回状态码：文案在前端，后端不拼给用户看的句子。
      setNotice(result === "already" ? "该角色已在本世界中" : "已加入本世界，对话已重启");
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
        setNotice("内在当前值已保存，角色卡未改动");
      } catch (e) {
        setError(`更新内在失败：${e}`);
      }
    },
    [selectedId, sessionId, loadRuntime],
  );

  // ── 立绘：编辑都在齿轮弹窗的内存里，这里只管「读盘 + 保存后刷新」─────────
  // 弹窗落盘 / 回滚 / 删档之后调它：重读卡（取景框就写在 extensions 里）、重读已
  // 保存的立绘（背景层），并失效方形头像缓存（列表 / 聊天 / 头部下次读到新图）。
  const reloadPortrait = useCallback(async () => {
    if (!selectedId) return;
    invalidateSquareAvatar(selectedId);
    try {
      const [card, fromCards] = await Promise.all([
        getCharacterCard(selectedId, cardsDir ?? undefined),
        loadPortraitFromCards(selectedId),
      ]);
      setCardData(card);
      setPortraitDataUrl(fromCards?.dataUrl ?? null);
    } catch (e) {
      setError(`刷新立绘失败：${e instanceof Error ? e.message : String(e)}`);
    }
  }, [selectedId, cardsDir]);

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
      setNotice("开场设定已停用");
    } catch (e) {
      setError(`停用失败：${e}`);
    }
  }, [selectedId, sessionId, cardsDir, loadRuntime]);

  // ── 详情区立绘 ────────────────────────────────────────────────────────
  // 立绘属于角色，不属于列表：选中谁是画谁，没有立绘的人什么都不画。
  // 它铺在详情区最底层（见 `data-slot="detail-portrait"`），字段面板压在上面，
  // 靠一层横向遮罩让右边看得到人、左边读得清字。
  //
  // 显示与否、浓度、渐隐起点读设置页「外观」那一节（`useAppearancePrefs`）。
  // 没有立绘的角色、或偏好关掉时，这一层压根不渲染 —— 不留一块空底色。
  const detailPortraitUrl = appearance.detailPortrait ? portraitDataUrl : null;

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
    //  读不到就把错误摆出来：这里以前只写「正在读取角色库…」，后端失败时
    //  面板永远停在加载态，看不出是坏了还是在等。
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3">
        {error ? (
          <>
            <p className="max-w-md px-6 text-center text-sm text-destructive">{error}</p>
            <button
              className="rounded-md border px-3 py-1.5 text-sm text-muted-foreground hover:text-foreground"
              onClick={loadLibrary}
            >
              重新读取
            </button>
          </>
        ) : (
          <p className="text-sm text-muted-foreground">正在读取角色库…</p>
        )}
      </div>
    );
  }

  return (
    <>
      <style>{CSS_VARS}</style>
      <div
        className="cm-root flex h-full flex-col overflow-hidden"
        style={{ background: "var(--background)", color: "var(--foreground)" }}
      >
        {/* ── 顶栏 ── */}
        <header className="flex items-center gap-2 px-4 border-b sm:gap-3" style={{ height: 44, borderColor: "color-mix(in srgb, var(--border) 60%, transparent)" }}>
          <button
            onClick={() => (view === "exchange" ? requestView("library") : requestClose())}
            className="rounded-md transition-colors"
            style={{ padding: "4px 10px", border: "1px solid var(--border)", background: "var(--secondary)", color: "var(--muted-foreground)", fontSize: 11 }}
          >
            ← {view === "exchange" ? "角色管理" : "返回"}
          </button>
          <span className="cm-page-title">
            {view === "exchange" ? "角色包管理" : "角色管理"}
          </span>
          {listDrawer.phone && view === "library" && (
            <ManagerListToggle
              label="角色栏"
              expanded={listDrawer.open}
              onClick={listDrawer.toggle}
            />
          )}
          {notice && <span className="truncate" style={{ marginLeft: "auto", fontSize: 11, color: "var(--muted-foreground)" }}>{notice}</span>}
        </header>

        {/* 全局错误条：状态编辑失败（比如没有活跃会话）必须看得见 */}
        {error && (
          <div className="flex items-center gap-2 px-4 py-1.5" style={{ background: "color-mix(in srgb, var(--destructive) 12%, transparent)", color: "var(--destructive)", fontSize: 12, borderBottom: "1px solid color-mix(in srgb, var(--border) 50%, transparent)" }}>
            <span className="flex-1">{error}</span>
            <button onClick={() => setError(null)} style={{ color: "var(--muted-foreground)", fontSize: 11 }}>✕</button>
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
        <div className="mgr-split flex-1 min-h-0 overflow-hidden" style={{ "--mgr-list-w": "220px" } as React.CSSProperties}>
          {/* 左栏：角色列表。宽度与场景、世界设定共用同一个 token。
              手机上它变成滑出的抽屉（见 `.mgr-split`），所以带 `data-open`。 */}
          <aside
            data-slot="manager-list"
            data-open={listDrawer.open}
            className="flex flex-col overflow-hidden border-r"
            style={{ borderColor: "color-mix(in srgb, var(--border) 60%, transparent)", flexShrink: 0 }}
          >
            <div style={{ fontSize: 10, fontWeight: 600, letterSpacing: "0.09em", textTransform: "uppercase", color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", padding: "12px 14px 8px" }}>
              角色
            </div>
            <div className="flex-1 overflow-y-auto">
              {characters.length === 0 ? (
                <p style={{ padding: "16px 14px", fontSize: 11, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", textAlign: "center" }}>暂无角色卡</p>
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
                            borderLeft: `2px solid ${active ? "var(--primary)" : "transparent"}`,
                            background: active ? "var(--accent)" : "transparent",
                            opacity: dim && !active ? 0.45 : 1,
                          }}
                          onMouseEnter={(e) => { if (!active) e.currentTarget.style.background = "var(--accent)"; }}
                          onMouseLeave={(e) => { if (!active) e.currentTarget.style.background = "transparent"; }}
                        >
                          <RowAvatar id={c.character_id} name={c.name ?? c.character_id} />
                          <div className="min-w-0 flex-1">
                            <div style={{ color: "var(--foreground)", fontSize: 13, fontWeight: 500 }} className="truncate">
                              {c.name ?? c.character_id}
                            </div>
                            {c.species && (
                              <div style={{ fontSize: 10, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }} className="truncate">
                                {c.species}
                              </div>
                            )}
                          </div>
                          {entry && (
                            <span className={`size-2 shrink-0 rounded-full ${healthLampClass(entry.health)}`} title={HEALTH_LABEL[entry.health] ?? entry.health} />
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
                            <div className="my-1 border-t" style={{ borderColor: "color-mix(in srgb, var(--border) 50%, transparent)" }} />
                            <div style={{ fontSize: 9, fontWeight: 600, letterSpacing: "0.09em", textTransform: "uppercase", color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", padding: "4px 14px 2px" }}>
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
            <div className="border-t" style={{ borderColor: "color-mix(in srgb, var(--border) 50%, transparent)" }}>
              <div style={{ fontSize: 9, fontWeight: 600, letterSpacing: "0.09em", textTransform: "uppercase", color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", padding: "8px 14px 2px" }}>
                用户
              </div>
              <div className="overflow-y-auto" style={{ maxHeight: "38%", minHeight: "150px" }}>
                {userCards.length === 0 ? (
                  <div style={{ padding: "4px 14px 10px", fontSize: 11, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>暂无用户卡</div>
                ) : (
                  userCards.map((u) => (
                    <div
                      key={u.character_id}
                      onClick={() => requestSelect(u.character_id)}
                      className="flex items-center gap-2.5 cursor-pointer transition-all"
                      style={{
                        padding: "8px 14px",
                        borderLeft: `2px solid ${selectedId === u.character_id ? "var(--primary)" : "transparent"}`,
                        background: selectedId === u.character_id ? "var(--accent)" : "transparent",
                      }}
                      onMouseEnter={(e) => { if (selectedId !== u.character_id) e.currentTarget.style.background = "var(--accent)"; }}
                      onMouseLeave={(e) => { if (selectedId !== u.character_id) e.currentTarget.style.background = "transparent"; }}
                    >
                      <RowAvatar id={u.character_id} name={u.name ?? u.character_id} />
                      <div className="min-w-0 flex-1">
                        <div style={{ color: "var(--foreground)", fontSize: 13, fontWeight: 500 }} className="truncate">
                          {u.name ?? u.character_id}
                        </div>
                        {u.species && (
                          <div style={{ fontSize: 10, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }} className="truncate">
                            {u.species}
                          </div>
                        )}
                      </div>
                    </div>
                  ))
                )}
              </div>
            </div>

            <div className="mt-auto border-t" style={{ padding: "10px 14px", borderColor: "color-mix(in srgb, var(--border) 50%, transparent)" }}>
              {/* 导入角色：点进去进入「角色包管理」的统一导入页，而不是直接弹文件框 */}
              <button
                className="w-full rounded-lg transition-colors mb-2 flex items-center justify-center gap-1.5"
                style={{ padding: 8, border: "1px dashed var(--border)", background: "transparent", color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", fontSize: 12 }}
                onMouseEnter={(e) => { e.currentTarget.style.borderColor = "color-mix(in srgb, var(--muted-foreground) 30%, transparent)"; e.currentTarget.style.color = "var(--muted-foreground)"; }}
                onMouseLeave={(e) => { e.currentTarget.style.borderColor = "var(--border)"; e.currentTarget.style.color = "color-mix(in srgb, var(--muted-foreground) 60%, transparent)"; }}
                onClick={() => requestView("exchange", "import")}
                title="导入 .char 角色卡（永不覆盖，同名自动新号并存）"
              >
                <Upload style={{ width: 12, height: 12 }} /> 导入角色
              </button>
              <button
                className="w-full rounded-lg transition-colors"
                style={{ padding: 8, border: "1px dashed var(--border)", background: "transparent", color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", fontSize: 12 }}
                onMouseEnter={(e) => { e.currentTarget.style.borderColor = "color-mix(in srgb, var(--muted-foreground) 30%, transparent)"; e.currentTarget.style.color = "var(--muted-foreground)"; }}
                onMouseLeave={(e) => { e.currentTarget.style.borderColor = "var(--border)"; e.currentTarget.style.color = "color-mix(in srgb, var(--muted-foreground) 60%, transparent)"; }}
                onClick={startNewCharacter}
              >
                + 新建角色
              </button>
              {/* 自动车卡：和「新建角色」并排的两步 —— 填意图生成提案，提案进审批面板。 */}
              <button
                className="w-full rounded-lg transition-colors mt-2 flex items-center justify-center gap-1.5"
                style={{ padding: 8, border: "1px dashed var(--border)", background: "transparent", color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", fontSize: 12 }}
                onMouseEnter={(e) => { e.currentTarget.style.borderColor = "color-mix(in srgb, var(--muted-foreground) 30%, transparent)"; e.currentTarget.style.color = "var(--muted-foreground)"; }}
                onMouseLeave={(e) => { e.currentTarget.style.borderColor = "var(--border)"; e.currentTarget.style.color = "color-mix(in srgb, var(--muted-foreground) 60%, transparent)"; }}
                onClick={() => {
                  setGenError(null);
                  setGenFormOpen(true);
                }}
                title="按意图自动生成一张角色卡提案（先暂存，批准后写入角色卡）"
              >
                <Sparkles style={{ width: 12, height: 12 }} /> 生成角色
              </button>
              <button
                className="w-full rounded-lg transition-colors mt-2 flex items-center justify-center gap-1.5"
                style={{ padding: 8, border: "1px dashed var(--border)", background: "transparent", color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", fontSize: 12 }}
                onMouseEnter={(e) => { e.currentTarget.style.borderColor = "color-mix(in srgb, var(--muted-foreground) 30%, transparent)"; e.currentTarget.style.color = "var(--muted-foreground)"; }}
                onMouseLeave={(e) => { e.currentTarget.style.borderColor = "var(--border)"; e.currentTarget.style.color = "color-mix(in srgb, var(--muted-foreground) 60%, transparent)"; }}
                onClick={() => setProposalPanelOpen(true)}
                title="查看待审批的角色卡提案（保存后写入角色卡，拒绝后退出审批）"
              >
                角色卡提案
              </button>
            </div>
          </aside>

          {/* 右栏：详情。顶上是头像 / 名字 / 导出按钮那一行，接着是 tab，再往下
              是字段区 —— 立绘铺在字段区的最底层（见 `data-slot="detail-portrait"`），
              不压按钮和 tab。没有立绘的角色什么都不铺，不留空底色。 */}
          <div
            data-slot="manager-detail"
            data-has-portrait={detailPortraitUrl ? "true" : undefined}
            className="relative flex flex-col overflow-hidden h-full"
            style={{ backgroundColor: "var(--background)" }}
          >
            <div className="flex flex-col h-full">
            {(!selectedId && !isDraft) ? (
              <div className="flex h-full flex-col items-center justify-center">
                <User className="mb-3 size-16" style={{ color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", opacity: 0.3 }} />
                <p style={{ color: "var(--muted-foreground)", fontSize: 14 }}>选择一个角色</p>
              </div>
            ) : (
              <>
                {/* 头部：头像 | 信息区(草稿提示) | 导出角色(右侧，上下居中) */}
                <div className="flex items-center gap-4 border-b" style={{ padding: "14px 24px", borderColor: "color-mix(in srgb, var(--border) 50%, transparent)", background: "transparent" }}>
                  <AvatarBadge
                    src={isDraft ? null : squareAvatar}
                    name={isDraft ? "草" : (selectedSummary?.name ?? selectedId ?? "")}
                    size={48}
                    border={`2px solid ${themeColor ?? "var(--primary)"}`}
                  />
                  <div className="min-w-0 flex-1">
                    <div style={{ fontSize: 16, fontWeight: 600, color: "var(--foreground)" }} className="truncate">
                      {isDraft ? "未命名（草稿）" : (selectedSummary?.name ?? selectedId)}
                    </div>
                    <div style={{ fontSize: 11, color: "var(--muted-foreground)", marginTop: 2 }} className="truncate">
                      {detailMeta() || "—"}
                    </div>
                  </div>
                  {/* 导出角色：仅非草稿、已选中时显示；右侧贴边、上下居中 → 点进去进入「角色包管理」的统一导出页 */}
                  {selectedId && !isDraft && (
                    <button
                      onClick={() => requestView("exchange", "export")}
                      className="flex items-center gap-1.5 rounded-md transition-colors"
                      style={{
                        padding: "5px 12px",
                        fontSize: 12,
                        border: "1px solid var(--border)",
                        background: "transparent",
                        color: "var(--muted-foreground)",
                      }}
                      onMouseEnter={(e) => { e.currentTarget.style.borderColor = "color-mix(in srgb, var(--muted-foreground) 30%, transparent)"; e.currentTarget.style.color = "var(--foreground)"; }}
                      onMouseLeave={(e) => { e.currentTarget.style.borderColor = "var(--border)"; e.currentTarget.style.color = "var(--muted-foreground)"; }}
                      title="导出为 .char（含全部历史版本与立绘，可分享）。角色包管理需从角色列表进入"
                    >
                      <Download style={{ width: 12, height: 12 }} /> 导出角色
                    </button>
                  )}
                </div>

                {/* Tab */}
                <div className="flex border-b" style={{ padding: "0 20px", borderColor: "color-mix(in srgb, var(--border) 50%, transparent)", background: "transparent" }}>
                  {(["state", "card"] as const).map((tab) => (
                    <div
                      key={tab}
                      onClick={() => setActiveTab(tab)}
                      className="cursor-pointer transition-colors"
                      style={{
                        padding: "10px 16px",
                        fontSize: 12,
                        color: activeTab === tab ? "var(--foreground)" : "color-mix(in srgb, var(--muted-foreground) 60%, transparent)",
                        borderBottom: `2px solid ${activeTab === tab ? (themeColor ?? "var(--primary)") : "transparent"}`,
                      }}
                    >
                      {tab === "state" ? "角色状态" : "角色卡"}
                    </div>
                  ))}
                </div>

                {/* 字段区：立绘铺在这一块的底层，字段面板压在上面。
                    贴右下角、整幅显示；横向遮罩让右边看得到人、左边读得清字。
                    立绘层内容为空、`aria-hidden`，它只是一张背景图。 */}
                <div className="relative flex-1 min-h-0">
                  {detailPortraitUrl ? (
                    <div
                      data-slot="detail-portrait"
                      aria-hidden="true"
                      className="pointer-events-none absolute inset-0"
                      style={{
                        backgroundImage: `url("${detailPortraitUrl}")`,
                        backgroundSize: "contain",
                        backgroundPosition: "right bottom",
                        backgroundRepeat: "no-repeat",
                        opacity: appearance.detailPortraitOpacity / 100,
                        maskImage: detailPortraitMask(appearance.detailPortraitFade),
                        WebkitMaskImage: detailPortraitMask(appearance.detailPortraitFade),
                      }}
                    />
                  ) : null}
                  <div
                    className="absolute inset-0 overflow-y-auto"
                    style={{ padding: "20px 24px", display: "flex", flexDirection: "column", gap: 16 }}
                  >
                    {activeTab === "state" ? (
                      <StateTab
                        entry={rosterEntry}
                        hasSession={!!sessionId}
                        isUser={selectedIsUser}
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
                        onCompanion={saveCompanion}
                      />
                    ) : null}
                    {activeTab === "state" && sessionId && selectedId && !isDraft ? (
                      <MemoryPanel sessionId={sessionId} characterId={selectedId} />
                    ) : null}
                    {activeTab === "state" ? null : (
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
                        portraitUrl={portraitDataUrl}
                        portraitDirty={portraitDirty}
                        onOpenPortrait={() => setPortraitManagerOpen(true)}
                        themeColor={themeColor}
                        onChooseTheme={chooseTheme}
                      />
                    )}
                  </div>
                </div>
              </>
            )}
            </div>
          </div>
        </div>
        )}
      {/* 立绘管理弹窗（齿轮入口）：上传 / 裁剪 / 保存 / 版本审计都收敛在这里 */}
      {view === "library" && portraitManagerOpen && (
        <PortraitManagerModal
          characterId={selectedId ?? ""}
          name={cardData?.core.name ?? selectedSummary?.name ?? ""}
          isDraft={isDraft}
          loadedPortraitCrop={loadedPortraitCrop}
          loadedAvatarCrop={loadedAvatarCrop}
          onClose={() => setPortraitManagerOpen(false)}
          onChanged={() => void reloadPortrait()}
          onDirtyChange={setPortraitDirty}
          saveRef={portraitSaveRef}
        />
      )}

      {/* 未保存改动确认对话框 —— 复用 .cm-btn 系列样式（自带 hover） */}
      {showConfirmDialog && (
        <div
          style={{
            position: "fixed",
            inset: 0,
            /* 要盖在立绘管理弹窗（1500）之上 —— 弹窗开着时切人才会问到这个确认框 */
            zIndex: 1800,
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            background: "rgb(0 0 0 / 0.5)",
          }}
        >
          <div
            style={{
              background: "var(--background)",
              border: "1px solid var(--border)",
              borderRadius: 12,
              padding: "20px 24px",
              maxWidth: 380,
              color: "var(--foreground)",
              boxShadow: "0 12px 40px rgb(0 0 0 / 0.5)",
            }}
          >
            <p style={{ fontSize: 14, marginBottom: 4 }}>检测到有未保存的改动</p>
            <p style={{ fontSize: 12, color: "var(--muted-foreground)", marginBottom: 18 }}>
              {portraitDirty ? "立绘管理里还有没保存的暂存（不保存就等于放弃这次操作）。" : ""}
              是否保存后再继续？
            </p>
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
                  // 立绘暂存按定义就是「没保存 = 放弃」，这里把弹窗连同内存一起关掉。
                  setShowConfirmDialog(false);
                  const pending = pendingNavRef.current;
                  pendingNavRef.current = null;
                  setIsDraft(false);
                  setCardData(null);
                  setFieldValues({});
                  setDiff([]);
                  setEditing(false);
                  setPortraitManagerOpen(false);
                  setPortraitDirty(false);
                  portraitSaveRef.current = null;
                  if (pending) pending();
                }}
              >
                不保存继续
              </button>
              <button
                className="cm-btn-accent"
                style={{ padding: "6px 14px", fontSize: 12 }}
                onClick={() => {
                  // 保存并继续：两次保存都成功才导航。失败还切人，错误提示
                  // 会落到新选中的角色身上，看起来像别人保存失败了。
                  setShowConfirmDialog(false);
                  const pending = pendingNavRef.current;
                  pendingNavRef.current = null;
                  void (async () => {
                    const cardSaved = await saveEditRef.current();
                    const portraitSaved = (await portraitSaveRef.current?.()) ?? true;
                    if (!cardSaved || !portraitSaved) return;
                    pending?.();
                  })();
                }}
              >
                保存并继续
              </button>
            </div>
          </div>
        </div>
      )}

      {/* 自动车卡：意图表单（固定浮层，不改现有布局） */}
      {genFormOpen && (
        <div
          style={{
            position: "fixed",
            inset: 0,
            zIndex: 1900,
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            background: "rgb(0 0 0 / 0.5)",
            padding: "12px",
            paddingBottom: "calc(12px + var(--ime-bottom))",
            boxSizing: "border-box",
          }}
        >
          <div
            className="cm-panel"
            aria-busy={genBusy}
            style={{
              background: "var(--accent)",
              border: "1px solid var(--border)",
              borderRadius: 12,
              padding: "18px 20px",
              width: 420,
              maxWidth: "100%",
              maxHeight: "calc(100dvh - var(--safe-top) - var(--safe-bottom) - var(--ime-bottom) - 24px)",
              overflowY: "auto",
              color: "var(--foreground)",
              boxShadow: "0 12px 40px rgb(0 0 0 / 0.5)",
              display: "flex",
              flexDirection: "column",
              gap: 10,
            }}
          >
            <div style={{ fontSize: 14, fontWeight: 600 }}>
              {genForm.proposalId ? "审阅角色卡提案" : genForm.kind === "user" ? "生成用户" : "生成角色"}
            </div>
            {genForm.proposalId ? (
              /* 审阅一张草稿：生成对象由提案决定（角色或导演提的），不在这里选。 */
              <p style={{ fontSize: 10, color: "color-mix(in srgb, var(--muted-foreground) 70%, transparent)" }}>
                这是一张待批准的提案。下面的四行可以在生成前改；点「生成」才真的花这笔钱，
                生成后还要在提案里看过再保存。
              </p>
            ) : (
            /* 一个选择，不是两张表单：字段、生成链、预览完全共用，差别只有发号与
                去向（角色进提案、用户卡直接落盘）。 */
            <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <label style={{ fontSize: 11, color: "var(--muted-foreground)" }}>生成对象</label>
              <select
                data-testid="gen-kind"
                value={genForm.kind}
                disabled={genBusy}
                onChange={(e) =>
                  setGenForm((prev) => ({ ...prev, kind: e.target.value as "character" | "user" }))
                }
                className="cm-input cm-select"
                style={{ padding: "6px 10px", fontSize: 12 }}
              >
                <option value="character">角色</option>
                <option value="user">用户</option>
              </select>
              <p style={{ fontSize: 10, color: "var(--muted-foreground)" }}>
                用户卡不进世界名册，生成后直接入角色库；角色卡先生成提案，看过之后再决定保存。
              </p>
            </div>
            )}
            <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <label style={{ fontSize: 11, color: "var(--muted-foreground)" }}>意图（必填）</label>
              <textarea
                value={genForm.intent}
                disabled={genBusy}
                onChange={(e) => setGenForm((prev) => ({ ...prev, intent: e.target.value }))}
                rows={3}
                placeholder="例：一个沉默的女人，守着一座没人来的驿站"
                className="cm-input"
                style={{ padding: "6px 10px", fontSize: 12, resize: "vertical", fontFamily: "var(--font-serif)" }}
              />
            </div>
            <div style={{ display: "grid", gap: 8 }}>
              <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
                <label style={{ fontSize: 11, color: "var(--muted-foreground)" }}>重要程度</label>
                <select
                  value={genForm.importance}
                  disabled={genBusy}
                  onChange={(e) =>
                    setGenForm((prev) => ({
                      ...prev,
                      importance: e.target.value as typeof prev.importance,
                    }))
                  }
                  className="cm-input cm-select"
                  style={{ width: "100%", padding: "6px 10px", fontSize: 12, boxSizing: "border-box" }}
                >
                  {GEN_IMPORTANCE_OPTIONS.map((o) => (
                    <option key={o.value} value={o.value}>{o.label}</option>
                  ))}
                </select>
              </div>
              <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
                <label style={{ fontSize: 11, color: "var(--muted-foreground)" }}>名字（可选）</label>
                <input
                  value={genForm.nameHint}
                  disabled={genBusy}
                  onChange={(e) => setGenForm((prev) => ({ ...prev, nameHint: e.target.value }))}
                  placeholder="不填则自动生成"
                  className="cm-input"
                  style={{ width: "100%", padding: "6px 10px", fontSize: 12, boxSizing: "border-box" }}
                />
              </div>
              <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
                <label style={{ fontSize: 11, color: "var(--muted-foreground)" }}>物种（可选）</label>
                <input
                  value={genForm.speciesHint}
                  disabled={genBusy}
                  onChange={(e) => setGenForm((prev) => ({ ...prev, speciesHint: e.target.value }))}
                  placeholder="例：人类 / 狐妖"
                  className="cm-input"
                  style={{ width: "100%", padding: "6px 10px", fontSize: 12, boxSizing: "border-box" }}
                />
              </div>
            </div>
            {/* 生成可能等几十秒到几分钟：进度与失败原因都留在这张对话框里。 */}
            {genBusy ? (
              <GeneratingProgress
                label={genForm.proposalId ? "正在生成角色卡" : "正在提交"}
              />
            ) : null}
            {genError ? (
              <p role="alert" style={{ fontSize: 11, color: "var(--destructive)", lineHeight: 1.5 }}>
                {genError}
              </p>
            ) : null}
            <div style={{ display: "flex", gap: 8, justifyContent: "flex-end", marginTop: 4 }}>
              <button
                className="cm-btn"
                style={{ padding: "6px 14px", fontSize: 12 }}
                disabled={genBusy}
                onClick={() => setGenFormOpen(false)}
              >
                取消
              </button>
              <button
                className="cm-btn-accent"
                style={{ padding: "6px 14px", fontSize: 12 }}
                disabled={genBusy || !cardsDir}
                onClick={() => void submitCardGeneration()}
              >
                {genBusy
                  ? genForm.proposalId
                    ? "生成中…"
                    : "提交中…"
                  : genForm.proposalId
                    ? "生成"
                    : "提交"}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* 车卡提案审批面板（固定浮层；提案不落盘，同意才发号） */}
      {proposalPanelOpen && cardsDir && (
        <div
          style={{
            position: "fixed",
            inset: 0,
            zIndex: 1700,
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            background: "rgb(0 0 0 / 0.5)",
            padding: "12px",
            paddingBottom: "calc(12px + var(--ime-bottom))",
            boxSizing: "border-box",
          }}
        >
          <div
            className="cm-panel"
            style={{
              background: "var(--accent)",
              border: "1px solid var(--border)",
              borderRadius: 12,
              width: 560,
              maxWidth: "100%",
              maxHeight: "calc(100dvh - var(--safe-top) - var(--safe-bottom) - var(--ime-bottom) - 24px)",
              overflowY: "auto",
              boxShadow: "0 12px 40px rgb(0 0 0 / 0.5)",
            }}
          >
            <CardProposalPanel
              key={proposalKey}
              cardsDir={cardsDir}
              sessionId={sessionId}
              onApproved={(id) => onSelect(id)}
              onClose={() => setProposalPanelOpen(false)}
              onReviewDraft={reviewDraft}
            />
          </div>
        </div>
      )}

      {/* 列表抽屉的遮罩与「收起」：只在手机上、且抽屉开着时存在。 */}
      <ManagerListChrome
        phone={listDrawer.phone}
        open={listDrawer.open}
        onClose={listDrawer.hide}
      />
      </div>
    </>
  );

}

// ── 角色状态 tab ────────────────────────────────────────────────────────
/**
 * 健康与位置、情绪、关系、内在、角色立场、开场设定。
 *
 * `isUser` 为真时只画**健康状态**与**四层位置**：用户与角色同构（#72 裁决），
 * 这两项在库里有真实的行 —— 开局为用户写一行 `character_states`（健康 + 种子
 * 位置），`/move` 也会移动它。其余五项是回合结算的产物，而结算的候选表来自
 * 已绑定的角色（`state_settlement_payload` 的 characters），用户不在其中，
 * 所以它们对用户卡没有写入方。留着就是一套永远不动的空值。
 */
function StateTab({
  entry,
  hasSession,
  isUser,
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
  onCompanion,
}: {
  entry?: SessionRosterEntryDto;
  hasSession: boolean;
  isUser: boolean;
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
  onCompanion: (action: CompanionAction, on?: boolean) => Promise<void>;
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
  const healthOptions = Object.entries(HEALTH_LABEL).map(([value, label]) => ({ value, label }));

  //  状态属于某个世界（character_states 按会话存储）。没有会话就没有
  //  状态行 —— 这时候不是「禁用」，是**根本不存在**，所以整块不给控件。
  if (!hasSession) {
    return (
      <div
        className="cm-panel flex flex-col items-center justify-center"
        style={{ padding: "40px 24px", textAlign: "center", gap: 6 }}
      >
        <User className="size-8" style={{ color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", opacity: 0.4 }} />
        <p style={{ fontSize: 13, color: "var(--muted-foreground)" }}>角色状态属于某个世界</p>
        <p style={{ fontSize: 11, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", lineHeight: 1.7 }}>
          健康、位置、情绪、关系、内在的当前值
          <br />
          全部存在某个世界的名册里。先进入一个世界，再回来看。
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
            <span style={{ fontSize: 12, color: "var(--muted-foreground)", minWidth: 72 }}>健康</span>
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
        <p style={{ marginTop: 6, fontSize: 10, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>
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
                <label style={{ fontSize: 10, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", display: "block", marginBottom: 2 }}>{label}</label>
                <input
                  value={val}
                  onChange={(e) => setVal(e.target.value)}
                  className="cm-input w-full"
                  style={{ padding: "6px 8px", fontSize: 12, border: "1px solid color-mix(in srgb, var(--border) 50%, transparent)" }}
                />
              </div>
            ))}
          </div>
          <div className="flex items-center gap-2" style={{ marginTop: 8 }}>
            <span style={{ fontSize: 11, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", flex: 1 }}>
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
          <p style={{ marginTop: 6, fontSize: 10, color: "var(--destructive)" }}>读名册失败：{rosterError}</p>
        )}
      </div>

      {/* 以下五项是回合结算的产物：结算的候选表来自已绑定角色，用户不在其中。
          用户卡上没有写入方，所以不画。 */}
      {!isUser && (
        <>
      {/* 情绪状态：角色自己写自己的心情；主人可以改道（空串 = 清掉） */}
      <div>
        <SectionTitle>情绪状态</SectionTitle>
        {runtimeError && (
          <p style={{ fontSize: 11, color: "var(--destructive)", marginBottom: 6 }}>读运行状态失败：{runtimeError}</p>
        )}
        <div className="flex items-center gap-2">
          <input
            value={emotional}
            onChange={(e) => setEmotional(e.target.value)}
            placeholder="例：隐忍、悲恸、如释重负（角色原话）"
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
        <p style={{ marginTop: 4, fontSize: 10, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>
          此项通常由角色在发言时自动更新；此处可手动改写。清空表示角色尚未形成相关记录。
        </p>
      </div>

      {/* 随身关系：追随 / 寄宿 / 现身。对象是当前世界的玩家，所以玩家卡上不画。 */}
      <CompanionSection runtime={runtime} roster={roster} onAction={onCompanion} />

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

      {/* 角色立场：他对这个世界的理解。角色自己形成，主人只读 —— 与情绪、关系
          同一性质，但既不在这里改，也不在卡上：它属于这个故事，不属于卡。 */}
      {entry?.character_id && (
        <RoleWorldSection characterId={entry.character_id} />
      )}

      {/* 开场设定的「运行状态」—— 本世界专属。作者配置/全局默认在「角色卡」tab。 */}
      {runtime?.cold_start && (
        <div>
          <SectionTitle>开场设定</SectionTitle>
          <FieldGroup>
            <FieldCard
              label="状态"
              value={`${runtime.cold_start.is_active ? "生效中" : "已停用"}${
                runtime.cold_start.is_active && runtime.cold_start.rounds_remaining !== null
                  ? ` · 剩余 ${runtime.cold_start.rounds_remaining} 个角色回合`
                  : ""
              } · ${policyLabel(runtime.cold_start.policy)}`}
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
                  ? "停止把这段开场放进提示词（作者原文保留）"
                  : "开场设定不在生效中，无需停用"
              }
            >
              停用开场设定
            </button>
          </div>
        </div>
      )}
        </>
      )}
    </>
  );
}

// ── 随身关系（追随 / 寄宿 / 现身）──────────────────────────────────────

/** 每个动作成功后的提示。 */
const COMPANION_NOTICE: Record<CompanionAction, string> = {
  follow: "已开始追随玩家",
  unfollow: "已取消追随",
  reside: "已寄宿于玩家",
  unreside: "已解除寄宿",
  manifest: "已现身",
  hide: "已隐去",
  allow_leave: "「可自行离开」已更新",
  allow_manifest: "「可自行现身」已更新",
};

/** 名册里的名字；名册没有时按 id 前缀给一个称呼，绝不把 id 给人看。 */
function companionName(id: string, roster: SessionRosterEntryDto[]): string {
  const hit = roster.find((r) => r.character_id === id);
  if (hit?.name) return hit.name;
  return id.startsWith("user_") ? "玩家" : "未知角色";
}

const COMPANION_HINT_STYLE: React.CSSProperties = {
  fontSize: 10,
  color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)",
  lineHeight: 1.7,
};

/**
 * 角色状态页的随身关系。
 *
 * 每行一项：名称、现状、动作按钮。窄屏（手机竖屏）纵排，`sm` 以上横排 ——
 * 与四层位置、模型路由行同一个断点。现身从属于寄宿：不寄宿时按钮禁用，
 * 而不是点了再报错。两个「可自行」开关即时生效。
 */
function CompanionSection({
  runtime,
  roster,
  onAction,
}: {
  runtime: RuntimeStateDto | null;
  roster: SessionRosterEntryDto[];
  onAction: (action: CompanionAction, on?: boolean) => Promise<void>;
}) {
  const [busy, setBusy] = useState(false);
  const c = runtime?.companion;
  if (!c) return null;

  const run = (action: CompanionAction, on?: boolean) => {
    setBusy(true);
    void onAction(action, on).finally(() => setBusy(false));
  };

  const rows: Array<{
    key: string;
    label: string;
    status: string;
    button: string;
    action: CompanionAction;
    disabled?: boolean;
    title?: string;
  }> = [
    {
      key: "follow",
      label: "追随",
      status: c.follow ? "正在追随 " + companionName(c.follow, roster) : "未追随",
      button: c.follow ? "取消追随" : "追随玩家",
      action: c.follow ? "unfollow" : "follow",
    },
    {
      key: "reside",
      label: "寄宿",
      status: c.reside ? "寄宿于 " + companionName(c.reside, roster) : "未寄宿",
      button: c.reside ? "解除寄宿" : "寄宿于玩家",
      action: c.reside ? "unreside" : "reside",
    },
    {
      key: "manifest",
      label: "现身",
      status: !c.reside ? "寄宿后才可现身" : c.manifested ? "已现身" : "隐身中",
      button: c.manifested ? "隐去" : "现身",
      action: c.manifested ? "hide" : "manifest",
      disabled: !c.reside,
      title: c.reside ? undefined : "现身从属于寄宿",
    },
  ];

  const switches: Array<{ key: CompanionAction; label: string; on: boolean }> = [
    { key: "allow_leave", label: "可自行离开", on: c.may_leave },
    { key: "allow_manifest", label: "可自行现身", on: c.may_manifest },
  ];

  return (
    <div data-testid="companion-section">
      <SectionTitle>随身关系</SectionTitle>
      <div className="cm-panel" style={{ padding: "8px 14px" }}>
        {rows.map((row) => (
          <div
            key={row.key}
            data-testid={"companion-" + row.key}
            className="flex flex-col gap-1.5 py-1.5 sm:flex-row sm:items-center sm:gap-3"
          >
            <span style={{ fontSize: 12, color: "var(--muted-foreground)", minWidth: 72 }}>{row.label}</span>
            <span className="flex-1 min-w-0 break-words" style={{ fontSize: 12 }}>{row.status}</span>
            <button
              onClick={() => run(row.action)}
              disabled={busy || row.disabled}
              title={row.title}
              className="cm-btn self-start shrink-0 sm:self-auto"
              style={{ padding: "6px 12px", fontSize: 12 }}
            >
              {row.button}
            </button>
          </div>
        ))}
        <div className="flex flex-col gap-2 pt-2 sm:flex-row sm:flex-wrap sm:gap-4">
          {switches.map((sw) => (
            <div key={sw.key} className="flex items-center gap-2">
              <span style={{ fontSize: 12, color: "var(--muted-foreground)", minWidth: 72 }}>{sw.label}</span>
              <button
                role="switch"
                aria-label={sw.label}
                aria-checked={sw.on}
                disabled={busy}
                onClick={() => run(sw.key, !sw.on)}
                className={sw.on ? "cm-btn-accent" : "cm-btn"}
                style={{ padding: "4px 12px", fontSize: 12, minWidth: 64 }}
              >
                {sw.on ? "已允许" : "未允许"}
              </button>
            </div>
          ))}
        </div>
      </div>
      <p style={{ ...COMPANION_HINT_STYLE, marginTop: 6 }}>
        随身关系只有当事双方知道：追随者与被追随者、寄宿者与宿主。玩家的心声只有寄宿在玩家身上的角色听得到。
      </p>
      <p style={COMPANION_HINT_STYLE}>
        可自行离开：角色可自己结束追随。可自行现身：寄宿时角色可自己现身或隐去。
      </p>
    </div>
  );
}

// ── 角色立场（他怎么看这个世界）──────────────────────────────────────────
/**
 * ⭐ This character's own reading of the world's rules.
 *
 * A block of prose rather than a row, because it is a paragraph and not a value:
 * a reading runs to a few sentences, and a grid cell would show a fragment of an
 * opinion and present it as the whole of it.
 *
 * Its own section, below the interior, for the reason the page already draws
 * elsewhere — everything above is facts an observer in the room would agree on,
 * and this is one character's conclusion, which may be wrong and may differ from
 * a second character's in the same room. The heading says which.
 *
 * Three states, all distinguished: formed, not yet, and unreadable. "Not yet" is
 * the ordinary case for roughly the first five rounds and is not a defect, so it
 * is not styled as one. Unreadable is separate because it is a different fact —
 * a character with no reading and a store that would not answer are not the same,
 * and the second is the difference between a character being new and this panel
 * being broken.
 *
 * Read once per character, not on a timer: a reading changes every fifty rounds,
 * so polling would poll far faster than it can change, and this panel has no
 * notification when one lands. The honest shape is a fetch when the character
 * changes; if a later pass wants it live, that wants an event from the write
 * lane, not a tighter interval.
 */
function RoleWorldSection({ characterId }: { characterId: string }) {
  const [reading, setReading] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    // Reset before fetching, so switching from a character who has a reading to
    // one who does not shows "not yet" immediately rather than the previous
    // character's opinion for as long as the fetch takes — the stale value would
    // otherwise be on screen under a different name.
    setReading(null);
    setFailed(false);
    let cancelled = false;
    void (async () => {
      try {
        const value = await getRoleWorld(characterId);
        if (!cancelled) setReading(value);
      } catch {
        if (!cancelled) setFailed(true);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [characterId]);

  return (
    <div>
      <SectionTitle>角色立场</SectionTitle>
      <div className="cm-panel" style={{ padding: "12px 14px" }}>
        {failed ? (
          <p style={{ fontSize: 11, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", lineHeight: 1.7 }}>
            读取失败 — 存储没有回答。这与「尚未形成」不同。
          </p>
        ) : reading === null ? (
          <p style={{ fontSize: 11, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", lineHeight: 1.7 }}>
            尚未形成 · 约五个用户回合后由后台生成，也可在对话中由角色要求重新考虑。
          </p>
        ) : (
          <p
            style={{
              fontSize: 12,
              color: "var(--foreground)",
              lineHeight: 1.8,
              wordBreak: "break-word",
              whiteSpace: "pre-wrap",
            }}
          >
            {reading}
          </p>
        )}
      </div>
    </div>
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
  portraitUrl,
  portraitDirty,
  onOpenPortrait,
  themeColor,
  onChooseTheme,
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
  /** 已落盘的那张立绘（缩略图用）；null = 没有立绘。 */
  portraitUrl: string | null;
  /** 齿轮弹窗里有未保存的暂存（这一行只做个提示，编辑全在弹窗里）。 */
  portraitDirty: boolean;
  onOpenPortrait: () => void;
  themeColor: string | null;
  onChooseTheme: (hex: string | null) => void;
}) {
  // IME 合成期间绝不触发 React 重渲染（用 ref，不用 state）——
  // webkit2gtk 会在重渲染/受控 value 回写时打断中文输入法合成。
  const composingRef = useRef(false);

  if (!card) return null;

  const renderField = (f: (typeof CARD_FIELDS)[number]) => (
    <CardFieldRow
      key={f.path}
      spec={f}
      card={card}
      value={fieldValues[f.path]}
      editing={editing}
      onChange={onFieldChange}
      keyPrefix={characterId}
      accentColor={themeColor}
      // 「启用开场设定」那一行右侧挂一句边界说明，和按钮同一行、不换行。
      rightHint={f.path === "cold_start.enabled" ? "改某个世界的状态，入口是该世界的「角色状态」" : null}
    />
  );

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
      {/* 立绘：入口收敛成一颗齿轮 —— 上传 / 裁剪 / 保存 / 版本审计都在弹窗里 */}
      <div>
        <SectionTitle>立绘</SectionTitle>
        <div className="cm-panel" style={{ padding: "10px 14px" }}>
          <div className="flex items-center gap-3" style={{ flexWrap: "nowrap" }}>
            {portraitUrl ? (
              <img
                src={portraitUrl}
                alt=""
                style={{ width: 36, height: 36, borderRadius: 6, objectFit: "cover", flexShrink: 0 }}
              />
            ) : (
              <ImagePlus className="size-4 shrink-0" style={{ color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }} />
            )}
            <span className="flex-1 min-w-0" style={{ fontSize: 12, color: portraitUrl ? "var(--muted-foreground)" : "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>
              {portraitUrl ? "已有立绘（卡片目录）" : "无立绘 — 上传 png / jpg / webp"}
              {portraitDirty && (
                <span style={{ color: "var(--info)" }}> · 有未保存的暂存</span>
              )}
            </span>
            <button
              onClick={onOpenPortrait}
              className="cm-btn shrink-0"
              style={{ padding: "4px 10px", fontSize: 11, display: "inline-flex", alignItems: "center", gap: 4 }}
              title="立绘管理：上传、裁剪、保存与版本审计"
            >
              <Settings className="size-3" /> 立绘管理
            </button>
          </div>
        </div>
        <p style={{ marginTop: 4, fontSize: 10, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>
          上传与裁剪仅暂存，保存后生成一条版本记录（与角色卡共用历史）。未保存即关闭将放弃本次修改。
        </p>
      </div>

      {/* 主题色 */}
      <div>
        <SectionTitle>主题色</SectionTitle>
        <div className="cm-panel flex items-center gap-2" style={{ padding: "10px 14px", flexWrap: "wrap" }}>
          <Palette className="size-4" style={{ color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }} />
          <span style={{ fontSize: 12, color: "var(--muted-foreground)", marginRight: 4 }}>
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
                border: themeColor === hex ? "2px solid var(--foreground)" : "1px solid var(--border)",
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
          <span style={{ fontSize: 10, fontWeight: 600, letterSpacing: "0.09em", textTransform: "uppercase", color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>
            开场设定
          </span>
        </div>
        <FieldGroup editing={editing}>{coldSwitchFields.map(renderField)}</FieldGroup>
        {/* 三问是一件事的三个角度 —— 一行装下，里面三个子项（所有者裁决）。
            和上面的开关行一样套一块面板：有立绘时文字压在图上，没有底色读不清。 */}
        <div
          className={editing ? "cm-panel is-editing" : "cm-panel"}
          style={{ marginTop: 8 }}
        >
          <div className="cm-row" style={{ alignItems: "flex-start" }}>
            <span style={{ fontSize: 12, color: "var(--muted-foreground)", minWidth: 72, paddingTop: 4 }}>开场设定</span>
            <div className="flex flex-1 flex-col gap-1.5">
            {COLD_PROSE.map(({ path, sub, hint }) => {
              const f = CARD_FIELDS.find((x) => x.path === path)!;
              const current = editing ? (fieldValues[path] ?? readFieldValue(card, f)) : readFieldValue(card, f);
              return (
                <div key={path} className="flex items-start gap-2">
                  <span
                    title={hint}
                    style={{ fontSize: 11, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", width: 56, flexShrink: 0, paddingTop: 5 }}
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
                      style={{ padding: "5px 8px", fontSize: 12, fontFamily: "var(--font-serif)" }}
                    />
                  ) : (
                    <span className="flex-1" style={{ fontSize: 13, color: "var(--foreground)", fontFamily: "var(--font-serif)" }}>
                      {current || DASH}
                    </span>
                  )}
                </div>
              );
            })}
            <p style={{ marginTop: 2, fontSize: 10, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>
              系统按「关系前提 → 相遇情境 → 玩家预设」顺序拼成一段完整提示词。
            </p>
            </div>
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
      <p style={{ fontSize: 10, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", textAlign: "center" }}>
        {characterId} · 每次编辑生成一条版本记录，可在历史中回溯
      </p>
    </>
  );
}

// ── 通用小组件 ──────────────────────────────────────────────────────────

function SectionTitle({ children }: { children: React.ReactNode }) {
  return (
    <div style={{ fontSize: 10, fontWeight: 600, letterSpacing: "0.09em", textTransform: "uppercase", color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", marginBottom: 8 }}>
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
      <span style={{ fontSize: 12, color: "var(--muted-foreground)", minWidth: 72 }}>{label}</span>
      <span className="flex-1" style={{ fontSize: 13, color: "var(--foreground)", fontFamily: "var(--font-serif)" }}>{value}</span>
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
          <div className="cm-row" style={{ color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", fontSize: 12 }}>
            还没有写下对谁的感觉。
          </div>
        ) : (
          relationships.map((r) => {
            const editing = editingTarget === r.target_id;
            return (
              <div key={r.target_id} className="cm-row" style={{ alignItems: "flex-start" }}>
                <span style={{ fontSize: 12, color: "var(--foreground)", minWidth: 96, paddingTop: 4 }} className="truncate">
                  {r.target_name ?? r.target_id}
                </span>
                {editing ? (
                  <textarea
                    value={draft}
                    onChange={(e) => setDraft(e.target.value)}
                    rows={2}
                    className="cm-input flex-1 resize-none"
                    style={{ padding: "5px 8px", fontSize: 12, fontFamily: "var(--font-serif)" }}
                  />
                ) : (
                  <span className="flex-1" style={{ fontSize: 13, color: "var(--muted-foreground)", fontFamily: "var(--font-serif)" }}>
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
                      title="从名册中删除关系"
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
          <span style={{ fontSize: 12, color: "var(--muted-foreground)", minWidth: 96 }}>添加</span>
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
            placeholder="角色对该对象的关系描述"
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
      <p style={{ marginTop: 6, fontSize: 10, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>
        此项通常由角色在发言时自动更新；此处可手动改写。每条关系按方向分别记录，A 对 B 与 B 对 A 为两条。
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
            <span style={{ fontSize: 12, color: "var(--muted-foreground)", minWidth: 72 }}>{label}</span>
            <AutoTextarea
              value={value}
              onChange={(e) => set(e.target.value)}
              rows={1}
              className="cm-input flex-1"
              style={{ padding: "5px 8px", fontSize: 12, fontFamily: "var(--font-serif)" }}
            />
          </div>
        ))}
      </FieldGroup>
      <div className="flex items-center gap-2" style={{ marginTop: 6 }}>
        <p style={{ fontSize: 10, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", flex: 1 }}>
          多项用「; 」分隔。保存后立即作为角色的当前状态生效，角色卡不变；
          要同时修改角色卡，点「角色卡」标签。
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


// ── 记忆（角色状态 tab 末尾）────────────────────────────────────────────
/**
 * 这个角色在**当前世界**里的记忆：看、改、删、手动加。
 *
 * 记忆依赖世界（同一个角色换一个世界就是另一套记忆），所以入口放在角色状态
 * 里而不是角色卡里（作者 2026-12-11）。改是追加修订，删是软删 —— 两者都
 * 留在审计里，只是召回不再用旧的那版 / 删掉的那条。
 */
function MemoryPanel({ sessionId, characterId }: { sessionId: string; characterId: string }) {
  const [items, setItems] = useState<MemoryDto[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const [adding, setAdding] = useState("");
  const [busy, setBusy] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState<MemoryDto | null>(null);

  const load = useCallback(async () => {
    try {
      setItems(await getMemories(characterId, sessionId));
      setError(null);
    } catch (e) {
      setItems([]);
      setError(String(e));
    }
  }, [characterId, sessionId]);

  useEffect(() => {
    setItems(null);
    setEditingId(null);
    void load();
  }, [load]);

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

  return (
    <div data-slot="memory-panel">
      <SectionTitle>记忆{items ? `（${items.length}）` : ""}</SectionTitle>
      <div className="cm-panel" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        {error ? <p style={{ fontSize: 12, color: "var(--destructive)" }}>读取记忆失败：{error}</p> : null}
        {items === null ? (
          <p style={{ fontSize: 12, color: "var(--muted-foreground)" }}>正在读取记忆…</p>
        ) : items.length === 0 && !error ? (
          <p style={{ fontSize: 12, color: "var(--muted-foreground)" }}>这个世界里还没有TA的记忆。</p>
        ) : (
          <ul style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            {items.map((m) => (
              <li key={m.id} data-testid="memory-item" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                {editingId === m.id ? (
                  <>
                    <textarea
                      aria-label="编辑记忆"
                      className="cm-input"
                      value={draft}
                      onChange={(e) => setDraft(e.target.value)}
                      rows={3}
                      style={{ fontSize: 13, padding: "6px 10px", resize: "vertical" }}
                    />
                    <div style={{ display: "flex", gap: 6, justifyContent: "flex-end" }}>
                      <button className="cm-btn" style={{ padding: "4px 10px", fontSize: 12 }} onClick={() => setEditingId(null)}>
                        取消
                      </button>
                      <button
                        className="cm-btn-accent"
                        style={{ padding: "4px 10px", fontSize: 12 }}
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
                  <div style={{ display: "flex", alignItems: "flex-start", gap: 8 }}>
                    <p style={{ flex: 1, fontSize: 13, lineHeight: 1.6, whiteSpace: "pre-wrap", wordBreak: "break-word" }}>
                      {m.content}
                      {m.category ? (
                        <span style={{ marginLeft: 6, fontSize: 11, color: "var(--muted-foreground)" }}>· {m.category}</span>
                      ) : null}
                    </p>
                    <button
                      aria-label="修改这条记忆"
                      className="cm-btn shrink-0"
                      style={{ padding: "4px 8px", fontSize: 12 }}
                      onClick={() => {
                        setEditingId(m.id);
                        setDraft(m.content);
                      }}
                    >
                      修改
                    </button>
                    <button
                      aria-label="删除这条记忆"
                      className="cm-btn shrink-0"
                      style={{ padding: "4px 8px", fontSize: 12 }}
                      onClick={() => setConfirmDelete(m)}
                    >
                      删除
                    </button>
                  </div>
                )}
              </li>
            ))}
          </ul>
        )}
        <div style={{ display: "flex", gap: 6, alignItems: "flex-end" }}>
          <textarea
            aria-label="新记忆"
            className="cm-input"
            placeholder="手动加一条记忆"
            value={adding}
            onChange={(e) => setAdding(e.target.value)}
            rows={2}
            style={{ flex: 1, fontSize: 13, padding: "6px 10px", resize: "vertical" }}
          />
          <button
            className="cm-btn-accent shrink-0"
            style={{ padding: "6px 12px", fontSize: 12 }}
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
      </div>
      <AlertDialog open={confirmDelete !== null} onOpenChange={(open) => !open && setConfirmDelete(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>删除这条记忆？</AlertDialogTitle>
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
    </div>
  );
}
