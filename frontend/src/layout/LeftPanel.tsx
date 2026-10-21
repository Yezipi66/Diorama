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

export function LeftPanel({ sceneTree, present, roster }: LeftPanelProps) {
  const empty = !sceneTree && !present && !roster;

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
