import { useCallback, useEffect, useMemo, useState } from "react";
import { BookOpen, Loader2, Plus, Search, Trash2 } from "lucide-react";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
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
import {
  deleteSession,
  getSettings,
  listSessions,
  type SessionSummaryDto,
} from "../api";
import {
  DELETE_MEMORIES_LABEL,
  SESSION_SECTION_TITLE,
} from "../settings/sessionLabels";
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
  /**
   * 一个世界刚被删掉时调用。
   *
   * 删的如果正是当前这一局，后端已经把对话进程停掉了（配置也清空了）——
   * 界面必须知道，否则用户眼前的输入框会连着一个已经不存在的世界。
   */
  onDeleted?: (sessionId: string) => void;
  /**
   * 打开设置页的「删除对话」一节。
   *
   * 读不到记忆删除开关时，弹窗告诉用户去哪里改——给一个按钮直接跳过去，
   * 不写死路径文字。设置页那一节改名时，按钮和跳转都不受影响。
   */
  onOpenMemorySetting?: () => void;
  /** 打开那个世界的世界管理页（故事书、角色记忆、背景、设定集、场景）。 */
  onManage?: (session: SessionSummaryDto) => void;
}

export function SessionPicker({
  onNewStory,
  onSelect,
  currentSessionId,
  onDeleted,
  onOpenMemorySetting,
  onManage,
}: SessionPickerProps) {
  const [sessions, setSessions] = useState<SessionSummaryDto[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState("");

  /// 正在确认删除的世界。`null` = 弹窗关着。
  const [pendingDelete, setPendingDelete] =
    useState<SessionSummaryDto | null>(null);
  /// 设置页那个开关的当前值 —— **弹窗里要显示它**，用户得知道自己会删到什么。
  const [deleteMemories, setDeleteMemories] = useState<boolean | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);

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

  /**
   * 打开确认弹窗，并读一次设置里的开关。
   *
   * **每次打开都重读**，不缓存：用户可能刚在设置里改过。弹窗里显示的是
   * 「这一次真的会怎么删」，不是「上次看到的值」。
   *
   * 读失败时按 `null` 处理并在弹窗里说「读不到开关状态」——不假装成 true，
   * 因为那会让用户在不知情的情况下连记忆一起删掉。
   */
  const askToDelete = useCallback((session: SessionSummaryDto) => {
    setDeleteError(null);
    setPendingDelete(session);
    setDeleteMemories(null);
    void getSettings()
      .then((s) => setDeleteMemories(s.delete_memories_with_session))
      .catch(() => setDeleteMemories(null));
  }, []);

  const confirmDelete = useCallback(() => {
    if (!pendingDelete || deleteMemories === null) return;
    const session = pendingDelete;
    setDeleting(true);
    void deleteSession(session.session_id, deleteMemories)
      .then(() => {
        setPendingDelete(null);
        onDeleted?.(session.session_id);
        refresh();
      })
      .catch((e) => setDeleteError(String(e)))
      .finally(() => setDeleting(false));
  }, [pendingDelete, deleteMemories, onDeleted, refresh]);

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
          已有世界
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
              正在读取世界列表…
            </div>
          ) : null}

          {!loading && error ? (
            <p className="px-2 py-3 text-xs text-muted-foreground">
              读取世界列表失败：{error}
            </p>
          ) : null}

          {!loading && !error && visible.length === 0 ? (
            <p className="px-2 py-3 text-xs text-muted-foreground">
              {query.trim() === "" ? "还没有任何世界。" : "没有匹配的世界。"}
            </p>
          ) : null}

          {visible.map((session) => (
            /*
              行本身是 `div` 而不是 `button`：里面还要放一个删除按钮，而
              HTML 不允许 `button` 套 `button`（浏览器会把内层挤出去，
              点击行为也变得不可预测）。所以外层 `div` + `group`，
              内层一个占满的 `button`（说话/进世界）和一个删除按钮。
            */
            <div
              key={session.session_id}
              data-slot="session-row"
              className="group flex w-full items-center gap-1 rounded-sm transition-colors hover:bg-accent hover:text-accent-foreground"
            >
              <button
                type="button"
                data-slot="session-open"
                className="flex min-w-0 flex-1 items-center gap-2 px-2 py-1.5 text-left"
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
                    {session.turn_count} 条发言记录 ·{" "}
                    {formatLastActive(lastActiveAt(session))}
                  </span>
                </span>
              </button>
              {/*
                删除按钮：默认不可见，悬停行或键盘聚焦时才出现。

                「能找到、不误触」是这个入口的要求，而这两条互相拉扯 ——
                一直可见就容易被顺手点到（删除是终态动作），
                藏起来又要找得到。做法是**在行里、悬停可见、且带
                aria-label**：鼠标扫过就看见，键盘 Tab 到就看见，
                但不会在列表里形成一排诱人的红色图标。

                它和「进世界」是同一个网格里的两个按钮，不是嵌套的
                —— `button` 套 `button` 不合法，删起来会点到外层。
              */}
              {onManage ? (
                <button
                  type="button"
                  data-slot="session-manage"
                  aria-label={`管理世界 ${session.title}`}
                  title={`管理世界 ${session.title}`}
                  className="shrink-0 rounded-sm p-1 text-muted-foreground opacity-60 transition-opacity hover:bg-accent hover:text-foreground focus-visible:opacity-100 group-hover:opacity-100"
                  onClick={(e) => {
                    e.stopPropagation();
                    onManage(session);
                  }}
                >
                  <BookOpen className="size-3.5" />
                </button>
              ) : null}
              <button
                type="button"
                data-slot="session-delete"
                aria-label={`删除世界 ${session.title}`}
                title={`删除世界 ${session.title}`}
                className="mr-1 shrink-0 rounded-sm p-1 text-muted-foreground opacity-0 transition-opacity hover:bg-destructive/10 hover:text-destructive focus-visible:opacity-100 group-hover:opacity-100"
                onClick={(e) => {
                  e.stopPropagation();
                  askToDelete(session);
                }}
              >
                <Trash2 className="size-3.5" />
              </button>
            </div>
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
      {/*
        确认弹窗。issue 要求「必须明说『这会删除该世界的会话和记忆，角色卡
        不动』，并且开关的当前状态要显示在弹窗里」。

        # 为什么文案里把开关状态写成一句话而不是一个小标签

        用户点删除时唯一想知道的是「我按下这个按钮会发生什么」。一个
        `[x] 同时删除记忆` 的勾选框会让他在弹窗里再做一个决定；这个开关属于
        设置页，弹窗只报告它现在是什么样。所以答案写成一句完整的话：
        「会连这个世界记得的一切一起删掉」／「只删掉这个名字，记忆和台词都
        留着」——读完就知道删完剩下什么。

        # 读不到开关时

        `deleteMemories === null` 时**不显示确认按钮**。猜一个值等于在用户
        不知情的情况下删掉（或留下）他的记忆，而这两件事都不能靠猜。
      */}
      <AlertDialog
        open={pendingDelete !== null}
        onOpenChange={(open) => {
          if (!open) {
            setPendingDelete(null);
            setDeleteError(null);
          }
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              删除世界「{pendingDelete?.title ?? ""}」
            </AlertDialogTitle>
            <AlertDialogDescription asChild>
              <div className="space-y-2 text-sm">
                {deleteMemories === null ? (
                  <>
                    <p className="text-destructive">
                      {`「${DELETE_MEMORIES_LABEL}」的设置状态读取失败，因此删除操作暂不可用。`}
                    </p>
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      onClick={() => {
                        setPendingDelete(null);
                        onOpenMemorySetting?.();
                      }}
                    >
                      打开删除设置
                    </Button>
                  </>
                ) : deleteMemories ? (
                  <p>
                    本次删除将移除该世界在列表中的条目及其发言记录、角色状态、记忆、修订与待写提案。
                  </p>
                ) : (
                  <p>
                    本次删除<b>仅移除该世界的名称</b>；发言记录、角色状态、记忆、修订与待写提案保留，已有发言的世界会继续出现在列表中。设置页「{SESSION_SECTION_TITLE}」一节的「{DELETE_MEMORIES_LABEL}」未启用；启用后，删除世界将一并删除记忆。
                  </p>
                )}
                <p className="text-muted-foreground">
                  角色卡与世界设定不受影响。
                </p>
                {deleteMemories === true ? (
                  <p className="text-muted-foreground">删除后无法撤销。</p>
                ) : null}
                {deleteError ? (
                  <p className="text-destructive">{deleteError}</p>
                ) : null}
              </div>
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={deleting}>取消</AlertDialogCancel>
            <AlertDialogAction
              disabled={deleting || deleteMemories === null}
              onClick={(e) => {
                // Radix 默认点 Action 就关弹窗 —— 失败时不能让它是关着的，
                // 否则用户看不到错误。关不关由 `confirmDelete` 决定。
                e.preventDefault();
                confirmDelete();
              }}
            >
              {deleting ? "正在删除…" : "删除"}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      <div
        data-slot="session-group-new"
        className="shrink-0 border-t bg-muted/50 px-3 pb-2.5 pt-2"
      >
        <Button
          variant="default"
          size="sm"
          className="w-full gap-1.5"
          onClick={onNewStory}
        >
          <Plus className="size-3.5" />
          新建世界
        </Button>
      </div>
    </div>
  );
}
