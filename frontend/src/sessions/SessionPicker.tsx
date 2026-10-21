import { useCallback, useEffect, useMemo, useState } from "react";
import { Loader2, Plus, Search } from "lucide-react";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { listSessions, type SessionSummaryDto } from "../api";
import {
  filterSessions,
  formatLastActive,
  lastActiveAt,
  sortSessions,
} from "./sessionList";

/**
 * 会话列表：从标题栏的世界名点开。
 *
 * 列的是**世界名 + 轮数 + 最后活跃时间**，按最后活跃倒序，没时间的排最后
 * （排序规则在 `sessionList.ts` 里，是纯函数，可以单独测）。
 *
 * 搜索框按世界名和会话 id 过滤。
 *
 * 「开新故事」走现有的 `StartChatDialog` —— 不在这里重写一个开局流程：
 * 开局要选玩家角色、要选出场角色、要给位置，那是 `StartChatDialog` 已经
 * 做过的事，两处做两份必然分叉。
 */

export interface SessionPickerProps {
  /**
   * 点「开新故事」时调用。
   *
   * 不在这里放 `StartChatDialog`：那个组件把 `open` 收在自己的 state 里
   * （没有 `open` prop 可控），而触发器一旦被弹层关掉就跟着卸载 ——
   * 对话框刚要开就没了。所以触发器留在外面，这里只管叫它。
   */
  onNewStory?: () => void;
  /** 选了一个会话（只读预览用）。 */
  onSelect?: (session: SessionSummaryDto) => void;
  /** 当前正在跑的会话 id（列表里标出来）。 */
  currentSessionId?: string | null;
}

export function SessionPicker({
  onNewStory,
  onSelect,
  currentSessionId,
}: SessionPickerProps) {
  const [sessions, setSessions] = useState<SessionSummaryDto[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState("");

  /**
   * 整块的高度**只由这一个数说了算**（26rem = 416px @1x）。
   *
   * 之前这里有两个独立上限 —— 容器 `max-h-[26rem]`，滚动区
   * `max-h-[20rem]` —— 而两者**加起来**是 37（搜索）+ 27（分组标签）+
   * 320（滚动区）+ 70（footer）= 454px > 416px。滚动区那 320px 是它
   * 自己的上限，容器管不着它，于是多出来的 38px 把 footer 挤出了容器
   * 底边，footer 被祖先裁掉：真机上「开新故事」这个分组标签字形下缘被
   * 压平、最后一张卡片离白按钮只剩 12–15px。
   *
   * 现在**只有容器有 max-h**；滚动区不再自带上限，改成 `flex-1 min-h-0`
   * —— 它按「容器 − 搜索行 − 分组标签 − footer」**让出空间**。这样不管
   * 以后再往哪一块加一行，滚动区都会自己缩，footer 永远完整地待在容器
   * 里面，不可能再被挤出去。footer 本身 `shrink-0`（它不参与让）。
   */
  const PICKER_MAX_H = "max-h-[26rem]";

  const refresh = useCallback(() => {
    setLoading(true);
    void listSessions()
      .then((rows) => {
        setSessions(rows);
        setError(null);
      })
      .catch((e) => {
        // 读不到会话列表不是致命错误 —— 用户可能还没开局过任何世界。
        // 显示原因，但页面其余部分还能用。
        setError(String(e));
        setSessions([]);
      })
      .finally(() => setLoading(false));
  }, []);

  useEffect(() => {
    refresh();
  }, [refresh]);

  // 排序在显示时做，不在存的时候做：后端给的顺序是「最近说过话」，
  // 裁决要的是「按最后活跃倒序」—— 这两个不是一回事（墙钟列比 seq 更准）。
  const visible = useMemo(
    () => sortSessions(filterSessions(sessions, query)),
    [sessions, query],
  );

  return (
    <div
      data-slot="session-picker"
      className={`flex ${PICKER_MAX_H} flex-col overflow-hidden`}
    >
      {/* 固定块（搜索 + 分组标签）不让位：只有滚动区让。 */}
      <div className="flex shrink-0 items-center gap-2 border-b px-3 py-2">
        <div className="relative flex-1">
          <Search className="pointer-events-none absolute left-2 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="搜索世界…"
            aria-label="搜索世界"
            className="h-7 pl-7 text-xs"
          />
        </div>
      </div>

      {/*
        分组标签：上面这块是「已有对话」（储存下来的）。
        单独一行、贴在滚动区**外面** —— 放在里面会跟着列表滚，滚没了
        用户就不知道下面这块是什么了。
      */}
      <div
        data-slot="session-group-saved"
        className="flex shrink-0 items-center justify-between px-3 pb-1 pt-2"
      >
        <span className="text-[10px] font-medium tracking-wide text-muted-foreground">
          已有对话
        </span>
        {!loading && !error && visible.length > 0 ? (
          <span className="text-[10px] text-muted-foreground/70">
            {visible.length}
          </span>
        ) : null}
      </div>

      {/*
        滚动区：**唯一的让位者**。`flex-1 min-h-0` —— 高度 = 容器减掉上面
        两块和下面的 footer，自己不再设上限（原来那个 `max-h-[20rem]` 正是
        把 footer 挤出去的元凶，见 `PICKER_MAX_H` 的注释）。
        `min-h-0` 是必需的：flex 子项的 `min-height` 默认是 auto（按内容
        算），不给 0 它就缩不下去，容器的 max-h 会被内容顶穿。

        **不用 `ScrollArea`（Radix），用普通 div + `overflow-y-auto`。**

        理由是实测出来的：Radix 的 `Viewport` 用 `size-full`（`h-full w-full`），
        而**百分比高度在 flex item 上不成立** —— 父级（`ScrollArea.Root`）的
        高度是 flex 算出来的，`height: 100%` 参照的是父级的**内容高度**，
        那个高度是 `auto` → 百分比退化成 `auto` → viewport 跟着内容长高，
        **比它该待的框还高**，溢出的部分被外层 `overflow-hidden` 裁掉。

        实测（1600×960，7 条会话）：

          ScrollArea.Root  272px   ← flex 让位算对了
            └─ viewport   356px   ← ★ 比父多 84px，溢出

        症状就是「世界7」被白色按钮压住、「开新故事」那组与它重叠。

        普通 div 的 `overflow-y-auto` **不需要百分比高度** —— 它由 flex 给它
        的**确定高度**决定（`flex-1` + `min-h-0`），内容超出就在自己里面滚。
        滚动条是浏览器原生的（在这个列表里不是问题：七条会话，滚动条细而
        不挡内容）。

        （中栏那个 `ScrollArea` **不要动** —— 实测它的 Root 与 viewport
        都是 819px，没有溢出。那个地方的父级高度是确定的。）
      */}
      <div data-slot="session-scroller" className="min-h-0 flex-1 overflow-y-auto">
        {/* 底部留白：滚到底时最后一行不贴着 footer 的分隔线。 */}
        <div className="p-1 pb-3">
          {loading ? (
            <div className="flex items-center gap-2 px-2 py-3 text-xs text-muted-foreground">
              <Loader2 className="size-3.5 animate-spin" />
              正在读取会话…
            </div>
          ) : null}

          {!loading && error ? (
            <p className="px-2 py-3 text-xs text-muted-foreground">
              读不到会话列表：{error}
            </p>
          ) : null}

          {!loading && !error && visible.length === 0 ? (
            <p className="px-2 py-3 text-xs text-muted-foreground">
              {query.trim() === "" ? "还没有任何世界。" : "没有匹配的世界。"}
            </p>
          ) : null}

          {visible.map((session) => (
            <button
              key={session.session_id}
              type="button"
              data-slot="session-row"
              className="flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left transition-colors hover:bg-accent hover:text-accent-foreground"
              onClick={() => onSelect?.(session)}
            >
              <span className="min-w-0 flex-1">
                <span className="flex items-center gap-1.5">
                  <span className="truncate font-serif text-[13px]">
                    {session.title}
                  </span>
                  {session.session_id === currentSessionId ? (
                    <span className="shrink-0 rounded-full border px-1.5 text-[9px] text-muted-foreground">
                      当前
                    </span>
                  ) : null}
                </span>
                <span className="mt-0.5 block text-[10px] text-muted-foreground">
                  {session.turn_count} 轮 · {formatLastActive(lastActiveAt(session))}
                </span>
              </span>
            </button>
          ))}
        </div>
      </div>

      {/*
        底部这块是**动作**（开新故事），不是列表项 —— 所以跟上面的
        「已有对话」拆成两块：

        - 独立的分组标签（跟上面的「已有对话」成对，一眼看出是两组）；
        - 分隔线 + 一点底色差（`bg-muted/50`），不是光秃秃一条 `border-t`；
        - 按钮从 `outline` 改成 `default` —— `outline` 长得像列表里的
          次级行，`default` 是实心的，一眼是「按下去会发生点什么」。

        它在 `ScrollArea` **外面**、`shrink-0`：空列表（一个世界都没有）
        时上面那块塌了，这一条照样完整地待在底部，不会被当成滚动区里
        被裁掉的一截。
      */}
      <div
        data-slot="session-group-new"
        className="shrink-0 border-t bg-muted/50 px-3 pb-2.5 pt-2"
      >
        <div className="mb-1.5 text-[10px] font-medium tracking-wide text-muted-foreground">
          开新故事
        </div>
        <Button
          variant="default"
          size="sm"
          className="w-full gap-1.5"
          onClick={onNewStory}
        >
          <Plus className="size-3.5" />
          开新故事
        </Button>
      </div>
    </div>
  );
}
