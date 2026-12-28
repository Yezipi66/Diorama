import { BookOpen, ChevronDown, ChevronRight, Layers, Map as MapIcon, Users, User } from "lucide-react";
import { useEffect, useState } from "react";
import {
  getCharacterAvatar,
  getCharacterRuntimeState,
  getWorldLorebook,
  type SessionRosterEntryDto,
  type WorldChapterInputDto,
  type WorldViewDto,
} from "../api";
import { judgePresence, type Placement } from "./presence";
import { projectSceneTree, SceneTreeList } from "./sceneTree";
import { CONTENT_TEXT } from "./textTokens";
import { resolveThemeColor } from "./themeColor";
import { useSquareAvatar, useExpressionAvatar } from "../character/useSquareAvatar";
import { useTauriEvent } from "../hooks/useTauriEvent";
import {
  filterRoster,
  healthLampClass,
  positionText,
  sortRoster,
  type RosterRow,
} from "./rosterLibrary";
import type { ReactNode } from "react";
import { SkeletonList } from "../components/skeleton/Skeleton";
import { rowButton } from "../components/rowButton";

/**
 * 左栏：角色（场景树 / 角色库）。
 *
 * 场景树默认从 `placements`（正在看的那个会话的位置列）投影出来
 * （`projectSceneTree`，投影规则与后端 `build_scene_tree` 对齐）；
 * `sceneTree` prop 是调用方覆盖用的，没给就用投影。树长不出来（这个
 * 世界还没有人落位）才显示空态。
 *
 * 在场 strip（`PresenceStrip`）在**角色库**的头部、搜索框之上：在场说的
 * 是人，不挂在场景树下面（挂树下会读成树的附属）。
 */

/**
 * 节标题下方内容的缩进：**与标题文字对齐**（px-2 的 8px + 图标 12px +
 * 间距 8px = 28px，即 `pl-7`）。标题有图标，正文就得缩进这一格 ——
 * 三节共用同一个量，不各写各的。
 */
const SECTION_BODY = "pl-7";

export interface LeftPanelProps {
  /**
   * 场景树覆盖。没给时从 `placements` 投影（`projectSceneTree`）——
   * 那是左栏树的默认来源：与下面的名册同一份行，预览与运行两条路径都对。
   */
  sceneTree?: ReactNode;
  /** 在场角色。 */
  present?: ReactNode;
  /** 角色库。点击「角色库」标题时打开角色管理页面。 */
  roster?: ReactNode;
  /** 点击「角色库」标题时打开角色管理页面。 */
  onOpenCharacterManager?: () => void;
  /** 点击「场景」标题时打开场景管理页面（改名与浏览，和角色库同一套入口）。 */
  onOpenSceneManager?: () => void;
  /**
   * 点击**最上面的「世界设定」**入口时打开世界设定管理页。
   *
   * 放在左栏最上面、独立于场景树/角色库：世界设定不属于「这一局」，
   * 没开局也该能改。没给调用方时仍显示入口（不可点），保持左栏结构稳定。
   */
  onOpenLorebook?: () => void;
  /**
   * 速览读取的世界 id（预览态用被预览的世界，否则用正在跑的那个）。
   *
   * 设定集按世界分开，左栏这一节也要跟着选中的世界走；没有世界时
   * 说明「还没进入世界」，而不是把别处的设定当成本世界的。
   */
  sessionId?: string | null;
  /**
   * 点击**具体角色行**时打开角色管理页并选中该角色。
   *
   * 裁决：标题点击 = 进来看不选人；角色行点击 = 进去就是这个人。
   * 两个入口都必须存在 —— 只给标题入口的话，用户点角色的第一反应会落空。
   */
  onSelectCharacter?: (id: string) => void;
  /**
   * 点击角色行上的「会话卡实例」小图标：打开这一局对该角色的卡实例弹窗。
   *
   * 和 `onSelectCharacter` 是两件事 —— 一个进角色管理页（改链上卡），一个看
   * 这一局持有的副本。只在给了它的时候渲染那颗图标，没给的调用方不受影响。
   */
  onOpenSessionInstance?: (id: string) => void;
  /**
   * **这个世界里的人**（名册）。
   *
   * 正在跑的那一局，名字来自 `get_chat_status` 的 `roster`；**只读预览**的
   * 那一局没在跑，状态里没有它 —— 所以左栏自己问那一个世界
   * （`get_session_roster` 读的是 `character_states`，也就是**名册**本身）。
   *
   * 没有卡的角色（卡被删了）在名册上但报不出名字 —— **不编一个**，不列。
   */
  cast?: { id: string; name: string }[];
  /**
   * 本世界的全部角色与四层位置（`get_session_roster`）。给了它，
   * 左栏就渲染**在场**（两档判定 + 说话者放大描边）和**角色库**；
   * 没给就退回旧的纯名册列表。
   */
  placements?: SessionRosterEntryDto[];
  /** 当前正在说话的角色 id（`speaker-change`）。null = 没有人在说。 */
  speakerId?: string | null;
  /**
   * 名册读到了吗。
   *
   * `false` = 还在读；`true` = 读到了（**可能是一个空名册**）。
   * 两者要分开 ——「还没读」与「这个世界真的没有人」不是一回事。
   */
  castLoaded?: boolean;
}

/**
 * 窄屏降级时左栏收成的头像列。
 *
 * 裁决说「再窄左栏收成头像列」—— 所以窄条里是**头像**，不是一个
 * 泛泛的图标。角色头像的来源（`get_character_avatar`）还没接，所以现在
 * 画一个占位的人形图标 + 首字。
 */
export function LeftRailAvatars({
  characters = [],
  avatars,
}: {
  /** 角色 id → 名字。 */
  characters?: { id: string; name: string }[];
  /** 角色 id → 取景好的方形头像 data URL；有就显示图，没有回落首字。 */
  avatars?: Record<string, string>;
}) {
  if (characters.length === 0) {
    return (
      <div className="flex flex-col items-center gap-1" title="在场角色">
        <Users className="size-4 text-muted-foreground" />
      </div>
    );
  }
  return (
    <div className="flex flex-col items-center gap-1.5">
      {characters.map((c) => {
        const src = avatars?.[c.id];
        return (
          <div
            key={c.id}
            title={c.name}
            className="flex size-6 items-center justify-center overflow-hidden rounded-full bg-muted text-micro text-muted-foreground"
          >
            {src ? (
              <img src={src} alt={c.name} className="size-6 rounded-full object-cover" />
            ) : (
              c.name.slice(0, 1)
            )}
          </div>
        );
      })}
    </div>
  );
}

export function LeftPanel({
  sceneTree,
  present,
  roster,
  onOpenCharacterManager,
  onOpenSceneManager,
  onOpenLorebook,
  sessionId,
  onSelectCharacter,
  onOpenSessionInstance,
  cast,
  castLoaded,
  placements,
  speakerId,
}: LeftPanelProps) {
  // 场景 / 世界设定两节收不收起来（默认展开；折叠只影响这一栏的内容，标题照常在）。
  const [sceneOpen, setSceneOpen] = useState(true);
  const [worldOpen, setWorldOpen] = useState(true);
  // 场景树：调用方没给就从名册的位置列投影（`projectSceneTree`）。
  // 树只表达结构（谁站在哪、路径几层），不做在场高亮。
  // 这个世界还没有人落位时投影为空 → 走空态。
  const projectedTree = sceneTree ?? (
    (() => {
      const nodes = projectSceneTree(placements ?? []);
      return nodes.length > 0 ? <SceneTreeList nodes={nodes} /> : null;
    })()
  );
  const empty = !projectedTree && !present && !roster;
  const castList = cast ?? [];

  return (
    <div data-slot="left-panel-content" className="flex h-full flex-col overflow-y-auto">
      {/*
        世界设定入口：**左栏最上面**，独立于下面的场景树 / 在场 / 角色库。

        模仿「角色库」那个可点 section label 的样式（图标 + 小标题），
        但它是这一栏的第一件事 —— 世界设定不属于「这一局」，没开局也该能改。
      */}
      <div className="px-3 pt-3 pb-3">
        <SectionHeading
          icon={<BookOpen className="size-3 text-muted-foreground" />}
          label="世界设定"
          onClick={onOpenLorebook}
          testId="lorebook-entry"
          collapsed={!worldOpen}
          onToggle={() => setWorldOpen((open) => !open)}
          toggleTestId="lorebook-toggle"
        />
        {worldOpen ? (
          <div className={SECTION_BODY}>
            <WorldLorebookList sessionId={sessionId} />
          </div>
        ) : null}
      </div>

      {projectedTree || empty ? (
        <div className="border-t px-3 py-3">
          <SectionHeading
            icon={<MapIcon className="size-3 text-muted-foreground" />}
            label="场景"
            onClick={onOpenSceneManager}
            testId="scene-entry"
            collapsed={!sceneOpen}
            onToggle={() => setSceneOpen((open) => !open)}
            toggleTestId="scene-toggle"
          />
          {sceneOpen ? (
            <div className={SECTION_BODY}>
              {projectedTree ?? (
                <p className="text-caption leading-relaxed text-muted-foreground">
                  开始对话后，此处显示场景树（界 › 域 › 场 › 处）。
                </p>
              )}
            </div>
          ) : null}
        </div>
      ) : null}

      {present ? (
        <div className="border-t px-3 py-3">
          <SubLabel>在场</SubLabel>
          {present}
        </div>
      ) : null}

      {roster ? (
        <div className="border-t px-3 py-3">
          <SectionHeading
            icon={<User className="size-3 text-muted-foreground" />}
            label="角色库"
            onClick={onOpenCharacterManager}
          />
          {roster}
        </div>
      ) : null}

      {/*
        这个世界里的**人**（名册）。

        放在最下面，且**独立于上面的空态** —— 「有没有位置可投影成树」与
        「这个世界有谁」是两件事：后者现在就能答（`get_session_roster` 读的
        是 `character_states`），不该等树。

        正在跑的那一局走的是 `get_chat_status` 的 `roster`；只读预览的
        那一局没在跑，状态里没有它 —— 所以 `App` 自己去问那一个世界。

        **没卡的角色不列**（卡被删了 → 报不出名字 → 不编一个）。
      */}
      <RosterLibrary
        placements={placements}
        presence={
          placements && placements.length > 0 ? (
            <PresenceStrip placements={placements} speakerId={speakerId} sessionId={sessionId} onSelect={onSelectCharacter} />
          ) : undefined
        }
        cast={castList}
        castLoaded={!!castLoaded}
        onOpenCharacterManager={onOpenCharacterManager}
        onSelectCharacter={onSelectCharacter}
        onOpenSessionInstance={onOpenSessionInstance}
      />
    </div>
  );
}

// ── 世界设定（章节速览）────────────────────────────────────────────────────

/**
 * 世界设定一节的正文：章节名 + 条目数，只读速览（`get_world_lorebook`）。
 *
 * 它和场景树是同一种读法：这一栏只回答「这个世界有哪些章节」，编辑在
 * 标题点开的那一页（`LorebookManager`）。章节行**不可点** —— 点行能做的
 * 事和点标题一样（打开设定页），多一个点击目标只会撞车。
 *
 * 设定集按世界分开：读的是 `sessionId` 那个世界的章节。没有世界就不读，
 * 否则会把上一次打开过的世界当成「这一局」的设定。
 */
function WorldLorebookList({ sessionId }: { sessionId?: string | null }) {
  const [chapters, setChapters] = useState<WorldChapterInputDto[] | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    if (!sessionId) {
      setChapters(null);
      setFailed(false);
      return;
    }
    let cancelled = false;
    setChapters(null);
    setFailed(false);
    void getWorldLorebook(sessionId)
      .then((raw) => {
        if (!cancelled) setChapters((raw as WorldViewDto).chapters ?? []);
      })
      .catch(() => {
        if (!cancelled) setFailed(true);
      });
    return () => {
      cancelled = true;
    };
  }, [sessionId]);

  if (!sessionId) {
    return (
      <p className="text-caption leading-relaxed text-muted-foreground">
        还没有进入世界。
      </p>
    );
  }
  if (failed) {
    return (
      <p className="text-caption leading-relaxed text-muted-foreground">
        无法读取世界设定。
      </p>
    );
  }
  if (!chapters) {
    return (
      <SkeletonList rows={3} testId="world-lorebook-skeleton" className="flex flex-col gap-1.5" />
    );
  }
  if (chapters.length === 0) {
    return (
      <p className="text-caption leading-relaxed text-muted-foreground">
        还没有写过设定集。
      </p>
    );
  }
  return (
    <ul className="flex flex-col gap-0.5" data-testid="world-lorebook-list">
      {chapters.map((chapter) => (
        <li
          key={chapter.id}
          data-testid="world-lorebook-chapter"
          className="flex items-baseline gap-1.5 py-0.5"
        >
          <span className={`${CONTENT_TEXT} leading-relaxed`}>{chapter.title}</span>
          {chapter.entries.length > 0 ? (
            <span className="text-micro leading-relaxed text-subtle-foreground">
              {chapter.entries.length}
            </span>
          ) : null}
        </li>
      ))}
    </ul>
  );
}

/**
 * 左栏**入口**标题：世界设定 / 场景 / 角色库 共用一份结构与字样式。
 *
 * 这三个是「点开一页」的入口（图标 + 12px 标签，可点的一行给 hover）。
 * 有内容的入口（场景 / 角色库）在**右边**带一个展开折叠箭头：标题仍是
 * 打开页面的入口，箭头只管这一节的内容收不收起来 —— 两个动作分开，
 * 免得「想折叠」却打开了页面。
 *
 * 与 [`SubLabel`] 是两种语义，不要互相套用：那个是区内的小标题
 * （10px、无图标、不可点），两者的字号与字距本来就是两套。
 */
function SectionHeading({
  icon,
  label,
  onClick,
  testId,
  collapsed,
  onToggle,
  toggleTestId,
}: {
  icon: ReactNode;
  label: string;
  onClick?: () => void;
  testId?: string;
  /** 折叠状态；给了 `onToggle` 才显示右侧箭头。 */
  collapsed?: boolean;
  onToggle?: () => void;
  toggleTestId?: string;
}) {
  return (
    <div className="flex items-center gap-1">
      <div
        {...(onClick ? rowButton(onClick) : {})}
        data-testid={testId}
        className={`flex flex-1 items-center gap-2 rounded-md px-2 py-1 ${
          onClick ? "cursor-pointer hover:bg-hover-surface" : "cursor-default"
        }`}
      >
        {icon}
        <span className="text-sm font-semibold uppercase tracking-wider text-subtle-foreground">
          {label}
        </span>
      </div>
      {onToggle ? (
        <button
          type="button"
          aria-expanded={!collapsed}
          aria-label={`${collapsed ? "展开" : "折叠"}${label}`}
          data-testid={toggleTestId}
          onClick={onToggle}
          className="rounded p-0.5 text-subtle-foreground transition-colors hover:bg-hover-surface hover:text-foreground"
        >
          {collapsed ? (
            <ChevronRight className="size-3.5" />
          ) : (
            <ChevronDown className="size-3.5" />
          )}
        </button>
      ) : null}
    </div>
  );
}

/**
 * 区内小标题（在场这类）：比入口标题小一档、不带图标、不响应点击。
 *
 * 它和 [`SectionHeading`] 是**两种语义**：入口是「点开一页」，小标题只是
 * 「这一段是什么」。字号与字距不同是有意的，不要并入入口那套。
 */
function SubLabel({ children }: { children: ReactNode }) {
  return (
    <div className="mb-2 text-micro font-semibold uppercase tracking-[0.09em] text-subtle-foreground">
      {children}
    </div>
  );
}

// ── 在场（#72）──────────────────────────────────────────────────────────────

function toPlacement(entry: SessionRosterEntryDto): Placement {
  return {
    id: entry.character_id,
    realm: entry.realm,
    zone: entry.zone,
    scene: entry.scene,
    detail: entry.detail,
  };
}

/**
 * 在场 cast strip：三档尺寸 + 说话者主题色描边。
 *
 * - `speaking`（谁在说话）最大、不透明、2px 主题色描边 —— 描边色从该角色
 *   立绘提取（`resolveThemeColor`），没有立绘就退化为默认描边。
 * - `near`（与用户四层一致）次大，实色。
 * - `sameScene`（与用户前三层一致）再次，半透明。
 *
 * 不在场的**不出现在这里** —— 它们在下面的名册列表里（整份名单都在）。
 * strip 渲染在角色库标题与搜索框之间：在场说的是**人**，归人不归地 ——
 * 挂在场景树下面会被读成树的附属。
 */
function PresenceStrip({
  placements,
  speakerId = null,
  sessionId,
  onSelect,
}: {
  placements: SessionRosterEntryDto[];
  speakerId?: string | null;
  sessionId?: string | null;
  /** 点头像进这个角色的管理页（与角色库行同一个入口）。 */
  onSelect?: (id: string) => void;
}) {
  const user = placements.find((p) => p.character_id.startsWith("user_"));
  const others = placements.filter((p) => p.character_id !== user?.character_id);
  const tiers = user
    ? judgePresence(toPlacement(user), others.map(toPlacement))
    : null;

  const near = tiers?.near ?? [];
  const sameScene = tiers?.sameScene ?? [];
  const speaking = speakerId
    ? placements.find((p) => p.character_id === speakerId)
    : undefined;

  //  说话者的主题色：立绘 → Vibrant → hex。没有就 null（默认描边）。
  const [outline, setOutline] = useState<string | null>(null);
  useEffect(() => {
    if (!speaking) {
      setOutline(null);
      return;
    }
    let cancelled = false;
    getCharacterAvatar(speaking.character_id)
      .then((url) => resolveThemeColor(speaking.character_id, url))
      .then((color) => {
        if (!cancelled) setOutline(color);
      })
      .catch(() => {
        if (!cancelled) setOutline(null);
      });
    return () => {
      cancelled = true;
    };
  }, [speaking]);

  const rows: { entry: SessionRosterEntryDto; size: number; dim: boolean; ring: boolean }[] = [];
  if (speaking) rows.push({ entry: speaking, size: 64, dim: false, ring: true });
  const byId = new Map(placements.map((p) => [p.character_id, p]));
  for (const pl of near) {
    const entry = byId.get(pl.id);
    if (!entry) continue;
    if (speaking && entry.character_id === speaking.character_id) continue;
    rows.push({ entry, size: 44, dim: false, ring: false });
  }
  for (const pl of sameScene) {
    const entry = byId.get(pl.id);
    if (!entry) continue;
    if (speaking && entry.character_id === speaking.character_id) continue;
    rows.push({ entry, size: 36, dim: true, ring: false });
  }

  if (rows.length === 0) {
    return (
      <p className="text-caption leading-relaxed text-muted-foreground">
        还没有确定在场的人。
      </p>
    );
  }

  return (
    <div className="flex items-end gap-2" data-slot="presence-strip">
      {rows.map(({ entry, size, dim, ring }) => (
        <button
          type="button"
          key={entry.character_id}
          onClick={() => onSelect?.(entry.character_id)}
          aria-label={`打开${entry.name ?? entry.character_id}的角色页`}
          className="dio-press flex flex-col items-center gap-1 rounded-md"
        >
          <div
            className={`flex items-center justify-center overflow-hidden rounded-full bg-muted font-medium ${
              dim ? "opacity-50" : ""
            }`}
            style={{
              width: size,
              height: size,
              fontSize: Math.round(size * 0.32),
              boxShadow: ring && outline ? `0 0 0 2px ${outline}` : undefined,
            }}
            title={entry.name ?? entry.character_id}
          >
            <PresenceAvatar
              characterId={entry.character_id}
              name={entry.name ?? entry.character_id}
              size={size}
              sessionId={sessionId}
            />
          </div>
          {entry.name ? (
            <span className={`max-w-[72px] truncate ${CONTENT_TEXT} text-muted-foreground`}>
              {entry.name}
            </span>
          ) : null}
        </button>
      ))}
    </div>
  );
}

/**
 * 在场 strip 里的一个头像：用截好的 1:1 头像（与聊天同源），圆形裁切；
 * 还没截过头像的角色回落首字。
 */
function PresenceAvatar({
  characterId,
  name,
  size,
  sessionId,
}: {
  characterId: string;
  name: string;
  size: number;
  sessionId?: string | null;
}) {
  const [emotion, setEmotion] = useState<string | null>(null);
  useEffect(() => {
    let alive = true;
    if (!sessionId) { setEmotion(null); return; }
    void getCharacterRuntimeState(sessionId, characterId).then((s) => { if (alive) setEmotion(s.emotional_state); }).catch(() => {});
    return () => { alive = false; };
  }, [characterId, sessionId]);
  // 一条回复落地后重读情绪：工具写的情绪在回复落库时才生效。
  useTauriEvent("chat-output", () => {
    if (!sessionId) return;
    void getCharacterRuntimeState(sessionId, characterId)
      .then((state) => setEmotion(state.emotional_state))
      .catch(() => {});
  });
  const base = useSquareAvatar(characterId);
  const expressive = useExpressionAvatar(characterId, emotion);
  const src = expressive ?? base;
  if (!src) return <>{name.slice(0, 1)}</>;
  return (
    <img
      src={src}
      alt={name}
      className="rounded-full object-cover"
      style={{ width: size, height: size }}
    />
  );
}

// ── 角色库（#72）────────────────────────────────────────────────────────────

/**
 * 角色库：本世界的全部角色（含用户），带搜索、状态灯、四层位置。
 *
 * - **同场置顶**：与用户同处的排最前（四层一致最前，其次同场），其余按名
 *   —— 排序和在场判定读同一条规则（`sortRoster` / `judgePresence`）。
 * - **不在场的变暗**：视觉上的「不在场」，代替一个「缺席」状态类型。
 * - **搜索**：名字和 id 同时匹配（大小写不敏感子串）。
 */
function RosterLibrary({
  placements,
  presence,
  cast,
  castLoaded,
  onOpenCharacterManager,
  onSelectCharacter,
  onOpenSessionInstance,
}: {
  placements?: SessionRosterEntryDto[];
  /**
   * 在场 strip（`PresenceStrip`），渲染在**角色库标题与搜索框之间**。
   *
   * 它是「谁此刻在场/说话」，属人不属地 —— 放进角色库的头部而不是挂在
   * 场景树下面：挂在树下会读成树的附属（在场的人是场景的内容），实际它
   * 说的是人。下面的名册是这个世界的全部人，在场的是其中被放大的几个。
   */
  presence?: ReactNode;
  cast: { id: string; name: string }[];
  castLoaded: boolean;
  onOpenCharacterManager?: () => void;
  onSelectCharacter?: (id: string) => void;
  onOpenSessionInstance?: (id: string) => void;
}) {
  const [query, setQuery] = useState("");
  // 角色库这一节收不收起来（默认展开）。
  const [open, setOpen] = useState(true);

  //  placements 有位置与健康，是首选；没有就退回旧名册（无灯无位置）。
  const rows: (RosterRow & { health?: string })[] = placements
    ? placements.map((p) => ({
        id: p.character_id,
        name: p.name,
        realm: p.realm,
        zone: p.zone,
        scene: p.scene,
        detail: p.detail,
        health: p.health,
      }))
    : cast.map((c) => ({
        id: c.id,
        name: c.name,
        realm: "",
        zone: "",
        scene: "",
        detail: "",
      }));

  const anchor =
    placements?.find((p) => p.character_id.startsWith("user_")) ?? null;
  const anchorRow = anchor
    ? {
        id: anchor.character_id,
        name: anchor.name,
        realm: anchor.realm,
        zone: anchor.zone,
        scene: anchor.scene,
        detail: anchor.detail,
      }
    : null;

  const visible = sortRoster(filterRoster(rows, query), anchorRow);

  return (
    <div className="border-t px-3 pb-4 pt-3">
      <div className="mb-2">
        <SectionHeading
          icon={<User className="size-3 text-muted-foreground" />}
          label="角色库"
          onClick={onOpenCharacterManager}
          collapsed={!open}
          onToggle={() => setOpen((value) => !value)}
          toggleTestId="roster-toggle"
        />
      </div>
      {open ? (
        <div className={SECTION_BODY}>
      {presence ? <div className="mb-2">{presence}</div> : null}
      <input
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        placeholder="搜索名字或 id"
        className={`mb-2 w-full rounded-md border bg-muted/30 px-2 py-1 ${CONTENT_TEXT} outline-none placeholder:text-subtle-foreground focus-visible:ring-1 focus-visible:ring-ring`}
        data-testid="roster-search"
      />
      {!castLoaded ? (
        <SkeletonList rows={3} lines={2} testId="roster-skeleton" className="flex flex-col gap-2.5" />
      ) : visible.length === 0 ? (
        <p className="text-caption leading-relaxed text-muted-foreground">
          {query ? "没有匹配的角色。" : "该世界尚无角色。"}
        </p>
      ) : (
        <ul className="flex flex-col gap-1">
          {visible.map((r) => {
            const present = anchor
              ? r.realm === anchor.realm &&
                r.zone === anchor.zone &&
                r.scene === anchor.scene
              : false;
            const dimmed = anchor ? !present && r.id !== anchor.character_id : false;
            return (
              <li
                key={r.id}
                {...(onSelectCharacter ? rowButton(() => onSelectCharacter(r.id)) : {})}
                className={`flex items-center gap-2 rounded-md px-1.5 py-0.5 -mx-1.5 ${CONTENT_TEXT} transition-colors ${
                  dimmed ? "opacity-45" : "text-foreground/90"
                } ${onSelectCharacter ? "cursor-pointer hover:bg-hover-surface" : ""}`}
                data-testid="roster-row"
                data-id={r.id}
              >
                <span
                  className={`size-2 shrink-0 rounded-full ${healthLampClass(
                    (r as { health?: string }).health ?? "",
                  )}`}
                  data-testid="roster-lamp"
                  title={(r as { health?: string }).health}
                />
                <div className="min-w-0 flex-1">
                  {/* 第一行：名字（id 在括号里，次要色）—— id 是精确引用，跟名字同行。 */}
                  <div className="truncate">
                    {r.name ?? r.id}
                    {r.id !== (r.name ?? "") ? (
                      <span className="text-subtle-foreground">（{r.id}）</span>
                    ) : null}
                  </div>
                  {/* 第二行：所在场景（与在场条目同一个 positionText）。 */}
                  {positionText(r) ? (
                    <div className="truncate text-caption text-subtle-foreground">
                      {positionText(r)}
                    </div>
                  ) : null}
                </div>
                {onOpenSessionInstance ? (
                  <button
                    onClick={(e) => {
                      // 行本身是「进角色管理页」；这颗图标是另一件事，别顺手带过去。
                      e.stopPropagation();
                      onOpenSessionInstance(r.id);
                    }}
                    className={`shrink-0 cursor-pointer rounded p-0.5 text-subtle-foreground transition-colors hover:bg-hover-surface hover:text-foreground ${
                      dimmed ? "opacity-45" : ""
                    }`}
                    title="本世界的角色卡"
                    aria-label={`本世界的角色卡：${r.name ?? r.id}`}
                  >
                    <Layers className="size-3" />
                  </button>
                ) : null}
              </li>
            );
          })}
        </ul>
      )}
        </div>
      ) : null}
    </div>
  );
}
