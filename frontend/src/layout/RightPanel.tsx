import { Bell } from "lucide-react";
import type { ReactNode } from "react";

/**
 * 右栏：上半「待处理」，下半「后台状态」。
 *
 * 这一批**只放标题 + 空态** —— 收件箱接 `get_action_inbox`，地图审批接
 * `list_pending_changes` / `approve_map_change` / `reject_map_change`，
 * 后台状态接 `get_recent_outcomes`，那些是第 3 批的活。
 *
 * 空态按裁决的规矩写：**没开局时显示「未开局，没有待处理事项」，不报错**。
 * 后端的 `get_action_inbox` 在没有活跃会话时回 `NO_ACTIVE_SESSION` ——
 * 那是**正常状态**，不是错误，弹错误框会把「你还没开局」说成「程序坏了」。
 */

export interface RightPanelProps {
  /** 上半：待处理事项。 */
  inbox?: ReactNode;
  /** 下半：后台状态（用人话写；原始数字进开发者抽屉）。 */
  background?: ReactNode;
  /**
   * 底部：心跳区 —— 三个不直接出话的模型（记忆提取 / 导演 / 世界状态）
   * 此刻在干什么（#71）。
   *
   * 放最下面而不是上面：它回答的是「现在稳不稳」，不是「你要做什么」。
   * 需要人处理的事在上面。
   */
  heartbeat?: ReactNode;
  /** 有活跃会话吗？没有的话空态说「未开局」。 */
  hasSession?: boolean;
  /** 待处理条数（窄屏降级时右栏收成窄条，显示这个数）。 */
  pendingCount?: number;
  /**
   * 窄屏降级时右栏收成的窄条里放什么。
   *
   * 裁决说「窗口变窄时右栏先收成图标 + 待处理数」—— 所以窄条里至少有
   * 一个图标（收件箱）和一个数字。数字为 0 时仍然画图标：一条永远空的
   * 窄栏看起来像坏了。
   */
  rail?: ReactNode;
}

/** 窄条里的收件箱图标 + 待处理数。 */
export function RightRailIcon({ pendingCount = 0 }: { pendingCount?: number }) {
  return (
    <div className="flex flex-col items-center gap-1" title="待处理事项">
      <Bell className="size-4 text-muted-foreground" />
      <span className="text-[10px] tabular-nums text-muted-foreground">
        {pendingCount}
      </span>
    </div>
  );
}

export function RightPanel({
  inbox,
  background,
  heartbeat,
  hasSession = false,
}: RightPanelProps) {
  // The inbox is a **slot**, not a claim that something is in it: a panel
  // that has nothing to show returns null, and the panel must still be able
  // to say "there is nothing for you to do". So the empty state is decided
  // by whether the slot produced anything to show, not by whether a slot
  // was passed at all.
  const empty = !inbox && !background;

  return (
    <div data-slot="right-panel-content" className="flex h-full flex-col overflow-y-auto">
      <div className="px-3 py-3">
        <div className="mb-2 text-[10px] font-semibold uppercase tracking-[0.09em] text-muted-foreground/70">
          待处理
        </div>
        {empty ? (
          hasSession ? (
            <p className="text-[11px] leading-relaxed text-muted-foreground">
              当前没有待处理事项。
            </p>
          ) : (
            <p className="text-[11px] leading-relaxed text-muted-foreground">
              未进入世界，暂无待处理的事。
            </p>
          )
        ) : (
          // 每个审批面板空着时都会自己说一句「当前没有待处理事项」，
          // 两个都空就会重复两行。空态行带 data-inbox-empty：有任一面板
          // 有内容时全部隐藏，全空时只留第一句。
          <div className="[&>[data-inbox-empty]~[data-inbox-empty]]:hidden [&:has(>:not([data-inbox-empty]))>[data-inbox-empty]]:hidden">
            {inbox}
          </div>
        )}
      </div>

      {/* 心跳区钉在底部（`mt-auto`）：它是一条常驻的状态带，不该跟着上面的
          内容滚走。 */}
      {heartbeat ? <div className="mt-auto">{heartbeat}</div> : null}

      {background ? (
        <div className="border-t px-3 py-3">
          <div className="mb-2 text-[10px] font-semibold uppercase tracking-[0.09em] text-muted-foreground/70">
            后台状态
          </div>
          {background}
        </div>
      ) : null}
    </div>
  );
}
