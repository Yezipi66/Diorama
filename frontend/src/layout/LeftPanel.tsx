import { Users } from "lucide-react";
import { useEffect, useState } from "react";
import { getCharacterAvatar, type SessionRosterEntryDto } from "../api";
import { judgePresence, type Placement } from "./presence";
import { resolveThemeColor } from "./themeColor";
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
  /** 角色库。 */
  roster?: ReactNode;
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
}: {
  /** 角色 id → 名字。 */
  characters?: { id: string; name: string }[];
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
      {characters.map((c) => (
        <div
          key={c.id}
          title={c.name}
          className="flex size-6 items-center justify-center rounded-full bg-muted text-[10px] text-muted-foreground"
        >
          {c.name.slice(0, 1)}
        </div>
      ))}
    </div>
  );
}

export function LeftPanel({
  sceneTree,
  present,
  roster,
  cast,
  castLoaded,
  placements,
  speakerId,
}: LeftPanelProps) {
  const empty = !sceneTree && !present && !roster;
  const castList = cast ?? [];

  return (
    <div data-slot="left-panel-content" className="flex h-full flex-col overflow-y-auto">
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
              <SectionLabel>角色库</SectionLabel>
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

      <div className="px-3 pb-4 pt-3">
        <SectionLabel>角色库</SectionLabel>
        {castLoaded ? (
          castList.length > 0 ? (
            <ul className="flex flex-col gap-1">
              {castList.map((c) => (
                <li
                  key={c.id}
                  className="flex items-center gap-2 text-[12px] text-foreground/90"
                >
                  <span className="flex size-5 shrink-0 items-center justify-center rounded-full bg-muted text-[10px] text-muted-foreground">
                    {c.name.slice(0, 1)}
                  </span>
                  <span className="truncate">{c.name}</span>
                </li>
              ))}
            </ul>
          ) : (
            <p className="text-[11px] leading-relaxed text-muted-foreground">
              这个世界里还没有人。
            </p>
          )
        ) : (
          <p className="text-[11px] leading-relaxed text-muted-foreground">
            正在读这个世界的人…
          </p>
        )}
      </div>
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
