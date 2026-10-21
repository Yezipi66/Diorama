import { Users } from "lucide-react";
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
      <div className="px-3 pb-4 pt-3">
        <SectionLabel>这个世界里的人</SectionLabel>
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
