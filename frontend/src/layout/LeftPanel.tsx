import { BookOpen, Layers, Users, User } from "lucide-react";
import { useEffect, useState } from "react";
import { getCharacterAvatar, type SessionRosterEntryDto } from "../api";
import { judgePresence, type Placement } from "./presence";
import { resolveThemeColor } from "./themeColor";
import {
  filterRoster,
  healthLampClass,
  positionText,
  sortRoster,
  type RosterRow,
} from "./rosterLibrary";
import type { ReactNode } from "react";

/**
 * 左栏：角色（场景树 / 在场 / 角色库）。
 *
 * 这一批**只放标题 + 空态** —— 场景树与角色库属于「角色管理」那一页
 * （裁决的顺序：会话浏览 → 角色管理 → 设置），硬塞进来会让这一批太胖，
 * 而且场景树要接 `get_scene_tree`，那是下一轮的活。
 *
 * 空态写清楚「这里会有什么」而不是「这里什么都没有」：用户看到空栏会以为
 * 程序坏了。
 */

export interface LeftPanelProps {
  /** 场景树（下一批接 `get_scene_tree`）。 */
  sceneTree?: ReactNode;
  /** 在场角色。 */
  present?: ReactNode;
  /** 角色库。点击「角色库」标题时打开角色管理页面。 */
  roster?: ReactNode;
  /** 点击「角色库」标题时打开角色管理页面。 */
  onOpenCharacterManager?: () => void;
  /**
   * 点击**最上面的「世界设定」**入口时打开世界设定管理页。
   *
   * 放在左栏最上面、独立于场景树/角色库：世界设定不属于「这一局」，
   * 没开局也该能改。没给调用方时仍显示入口（不可点），保持左栏结构稳定。
   */
  onOpenLorebook?: () => void;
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
            className="flex size-6 items-center justify-center overflow-hidden rounded-full bg-muted text-[10px] text-muted-foreground"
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
  onOpenLorebook,
  onSelectCharacter,
  onOpenSessionInstance,
  cast,
  castLoaded,
  placements,
  speakerId,
}: LeftPanelProps) {
  const empty = !sceneTree && !present && !roster;
  const castList = cast ?? [];

  return (
    <div data-slot="left-panel-content" className="flex h-full flex-col overflow-y-auto">
      {/*
        世界设定入口：**左栏最上面**，独立于下面的场景树 / 在场 / 角色库。

        模仿「角色库」那个可点 section label 的样式（图标 + 小标题），
        但它是这一栏的第一件事 —— 世界设定不属于「这一局」，没开局也该能改。
      */}
      <div className="px-3 pt-3">
        <div
          onClick={onOpenLorebook}
          className={`flex items-center gap-2 rounded-md px-2 py-1 ${
            onOpenLorebook
              ? "cursor-pointer hover:bg-muted/30"
              : "cursor-default"
          }`}
          data-testid="lorebook-entry"
        >
          <BookOpen className="size-3 text-muted-foreground" />
          <span className="text-xs font-semibold uppercase tracking-wider text-muted-foreground/70">
            世界设定
          </span>
        </div>
      </div>

      {empty ? (
        <div className="px-3 py-4">
          <SectionLabel>场景</SectionLabel>
          <p className="text-[11px] leading-relaxed text-muted-foreground">
            开一局之后，这里是场景树（界 › 地 › 场 › 处）与在场角色。
          </p>
        </div>
      ) : (
        <>
          {sceneTree ? (
            <div className="px-3 py-3">
              <SectionLabel>场景</SectionLabel>
              {sceneTree}
            </div>
          ) : null}
          {present ? (
            <div className="px-3 py-3">
              <SectionLabel>在场</SectionLabel>
              {present}
            </div>
          ) : null}
          {roster ? (
            <div className="px-3 py-3">
              <div
                onClick={onOpenCharacterManager}
                className={`flex items-center gap-2 cursor-pointer hover:bg-muted/30 rounded-md px-2 py-1 ${
                  onOpenCharacterManager ? "" : "cursor-default"
                }`}
              >
                <User className="size-3 text-muted-foreground" />
                <span className="text-xs font-semibold uppercase tracking-wider text-muted-foreground/70">
                  角色库
                </span>
              </div>
              {roster}
            </div>
          ) : null}
        </>
      )}

      {/*
        这个世界里的**人**（名册）。

        放在最下面，且**独立于上面的空态** —— 「场景树还没接」与「这个
        世界有谁」是两件事：后者现在就能答（`get_session_roster` 读的是
        `character_states`），不该等场景树。

        正在跑的那一局走的是 `get_chat_status` 的 `roster`；只读预览的
        那一局没在跑，状态里没有它 —— 所以 `App` 自己去问那一个世界。

        **没卡的角色不列**（卡被删了 → 报不出名字 → 不编一个）。
      */}
      {placements && placements.length > 0 ? (
        <PresenceStrip placements={placements} speakerId={speakerId} />
      ) : null}

      <RosterLibrary
        placements={placements}
        cast={castList}
        castLoaded={!!castLoaded}
        onOpenCharacterManager={onOpenCharacterManager}
        onSelectCharacter={onSelectCharacter}
        onOpenSessionInstance={onOpenSessionInstance}
      />
    </div>
  );
}

/** 分区小标题。 */
function SectionLabel({ children }: { children: ReactNode }) {
  return (
    <div className="mb-2 text-[10px] font-semibold uppercase tracking-[0.09em] text-muted-foreground/70">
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
 * 不在场的**不出现在这里** —— 它们在下面的角色库里。
 */
function PresenceStrip({
  placements,
  speakerId = null,
}: {
  placements: SessionRosterEntryDto[];
  speakerId?: string | null;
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
      <p className="text-[11px] leading-relaxed text-muted-foreground">
        还没有确定在场的人。
      </p>
    );
  }

  return (
    <div className="flex items-end gap-2" data-slot="presence-strip">
      {rows.map(({ entry, size, dim, ring }) => (
        <div key={entry.character_id} className="flex flex-col items-center gap-1">
          <div
            className={`flex items-center justify-center rounded-full bg-muted font-medium ${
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
            {(entry.name ?? entry.character_id).slice(0, 1)}
          </div>
          {entry.name ? (
            <span className="max-w-[64px] truncate text-[10px] text-muted-foreground">
              {entry.name}
            </span>
          ) : null}
        </div>
      ))}
    </div>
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
  cast,
  castLoaded,
  onOpenCharacterManager,
  onSelectCharacter,
  onOpenSessionInstance,
}: {
  placements?: SessionRosterEntryDto[];
  cast: { id: string; name: string }[];
  castLoaded: boolean;
  onOpenCharacterManager?: () => void;
  onSelectCharacter?: (id: string) => void;
  onOpenSessionInstance?: (id: string) => void;
}) {
  const [query, setQuery] = useState("");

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
    <div className="px-3 pb-4 pt-3">
      <div
        onClick={onOpenCharacterManager}
        className={`mb-2 flex items-center gap-1.5 rounded-md px-1 py-0.5 text-[10px] font-semibold uppercase tracking-[0.09em] text-muted-foreground/70 ${
          onOpenCharacterManager ? "cursor-pointer hover:bg-muted/30 hover:text-muted-foreground" : ""
        }`}
      >
        <User className="size-3" />
        角色库
      </div>
      <input
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        placeholder="搜索名字或 id"
        className="mb-2 w-full rounded-md border bg-muted/30 px-2 py-1 text-[11px] outline-none placeholder:text-muted-foreground/60 focus-visible:ring-1 focus-visible:ring-ring"
        data-testid="roster-search"
      />
      {!castLoaded ? (
        <p className="text-[11px] leading-relaxed text-muted-foreground">
          正在读这个世界的人…
        </p>
      ) : visible.length === 0 ? (
        <p className="text-[11px] leading-relaxed text-muted-foreground">
          {query ? "没有匹配的角色。" : "这个世界里还没有人。"}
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
                onClick={() => onSelectCharacter?.(r.id)}
                className={`flex items-center gap-2 rounded-md px-1.5 py-0.5 -mx-1.5 text-[12px] transition-colors ${
                  dimmed ? "opacity-45" : "text-foreground/90"
                } ${onSelectCharacter ? "cursor-pointer hover:bg-muted/60" : ""}`}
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
                  <div className="truncate">{r.name ?? r.id}</div>
                  {r.id !== (r.name ?? "") ? (
                    <div className="truncate text-[10px] text-muted-foreground/60">
                      {r.id}
                    </div>
                  ) : null}
                </div>
                {positionText(r) ? (
                  <span className="shrink-0 text-right text-[10px] tabular-nums text-muted-foreground/70">
                    {positionText(r)}
                  </span>
                ) : null}
                {onOpenSessionInstance ? (
                  <button
                    onClick={(e) => {
                      // 行本身是「进角色管理页」；这颗图标是另一件事，别顺手带过去。
                      e.stopPropagation();
                      onOpenSessionInstance(r.id);
                    }}
                    className={`shrink-0 cursor-pointer rounded p-0.5 text-muted-foreground/60 transition-colors hover:bg-muted/60 hover:text-foreground ${
                      dimmed ? "opacity-45" : ""
                    }`}
                    title="会话卡实例"
                    aria-label={`会话卡实例：${r.name ?? r.id}`}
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
  );
}
