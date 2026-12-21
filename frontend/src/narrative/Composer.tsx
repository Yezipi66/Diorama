import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ArrowRight, ChevronLeft, ChevronRight, ImagePlus, LoaderCircle, PenLine, RefreshCw, Square, X } from "lucide-react";
import { Button } from "../components/ui/button";
import { Textarea } from "../components/ui/textarea";
import { PendingLines } from "../components/wait/PendingLines";
import { listSlashCommands, type SlashCommandMeta, type StagedImageDto } from "../api";
import { slashState, replaceLastToken } from "./slash/slashState";
import { buildCandidates, previewToken, type Candidate } from "./slash/candidates";
import { useSlashData } from "./slash/useSlashData";
import { ArgPicker, CommandMenu } from "./slash/SlashPopover";
import { isAndroidPlatform } from "../layout/windowApi";

/**
 * 输入区：输入框 + 发送按钮。
 *
 * 不做快捷芯片 —— 后端只认斜杠命令，芯片插入的 *动作 / (OOC) / ⟨回忆⟩
 * 这些语法后端不认，插了等于骗用户。OOC 同理，等后端有输入侧语法再说。
 *
 * # 发送按钮的三个状态（#47）
 *
 * 所有者 2026-10-22 原话：「LLM 在回复的时候右边的 → 变成转圈的图标，但是
 * 一旦有输入就立马变成 →（需要和普通的情况换个颜色）」。
 *
 * 于是：
 *
 * | 模型 | 输入框 | 按钮 |
 * |---|---|---|
 * | 空闲 | 有字 | `→`，`text-primary` —— 普通状态 |
 * | 回答中 | 空 | 转圈（`LoaderCircle` + `animate-spin`），灰的；传了 `onStop` 时转圈里套一个方块，点它停止用户回合的回复（所有者 2026-12-21） |
 * | 回答中 | 有字 | `→`，`text-muted-foreground` —— **灰的**，这就是「换个颜色」 |
 *
 * 灰箭头那一格是这套设计的重点：它不是「普通状态的 →」，而是「模型还在忙，
 * 但你可以先把下一句排上」。转圈和灰箭头同色，是因为它们表示同一件事（模型
 * 在忙），一套规则两个形态，比三个互不相干的颜色好记。
 *
 * # 「排上」是排队，不是插队
 *
 * 回答中点下去，那句话会在**整轮结束后**才被回答。这不是前端的选择：后端的
 * `send_message` 只往子进程 stdin 写一行就返回（不等 ack），而 chat 循环一个
 * 回合读一行 —— 所以那句话必然排在这一轮之后。按钮的提示语按这个说法写，
 * 不写成「立即发送」。
 */

export interface ComposerProps {
  /** 发送：文本 + 这一轮要带上的图（已落盘，只有路径）。 */
  onSend: (text: string, images?: StagedImageDto[]) => Promise<void>;
  /**
   * 贴图落盘。返回路径与尺寸；失败抛出，由这里显示。
   *
   * 不传这个属性就不能贴图（没有会话时没有地方落盘）。
   */
  onStageImage?: (file: File) => Promise<StagedImageDto>;
  /** 未开局（后端没有对话在跑）时禁用，并说明原因。 */
  disabled?: boolean;
  /** 禁用原因，显示在输入框下方。 */
  disabledReason?: string | null;
  /** 这一回合正在被回答（`chat-busy` 事件，#47）。 */
  generating?: boolean;
  /**
   * 停止用户回合的回复（对话继续）。传了才能点转圈那个按钮；点完到 `generating`
   * 变回 false 之前按钮保持禁用，避免连点。
   */
  onStop?: () => Promise<void>;
  /**
   * 「帮我回复」：让对话模型写几句备选，摆成灵感卡片，点一张填进输入框。
   *
   * 返回空数组表示没拿到（失败已经由上层显示）。
   * 不传这个属性就不显示那颗灯泡 —— 没有对话在跑时它没有意义。
   */
  onDraft?: () => Promise<string[]>;
  /**
   * 对话推进的标记（最后一条消息的 id）。一变，攒下的灵感就过期了 ——
   * 它们接的是上一段话。
   */
  draftKey?: string | null;
  /** 当前会话：slash 参数候选按它读名册、场景树。 */
  sessionId?: string | null;
  /** 角色 id → 名字：候选与预览把 id 译回名字。 */
  roster?: Record<string, string>;
  /** 角色 id → 头像：候选行的头像。 */
  avatars?: Record<string, string>;
}

/**
 * 灯泡里嵌一颗四角星：灯泡是「给你一个主意」，四角星是「这个主意是模型给的」。
 *
 * 自绘而不是叠两个 lucide 图标：16px 的按钮里叠两个图案，对不齐就是一团糊，
 * 而对齐的比例每换一次图标库都要重调。一条 path 一个 viewBox 最稳。
 */
function AiBulbIcon({ className }: { className?: string }) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.5}
      strokeLinecap="round"
      strokeLinejoin="round"
      className={className}
      aria-hidden="true"
      data-testid="draft-icon"
    >
      {/* 灯泡：玻璃泡 + 灯座两道横线 */}
      <path d="M12 3a6 6 0 0 0-3.4 10.9c.4.3.7.9.7 1.4v.2h5.4v-.2c0-.5.3-1.1.7-1.4A6 6 0 0 0 12 3Z" />
      <path d="M9.9 18.5h4.2M10.6 21h2.8" />
      {/* 中间的四角星 = 模型 */}
      {/* 四角星用凹边（C 曲线把腰往里收）：直线菱形在 18px 下读成一个点的。 */}
      <path
        d="M12 5.6C12.5 8.3 13.7 9.5 16.4 10C13.7 10.5 12.5 11.7 12 14.4C11.5 11.7 10.3 10.5 7.6 10C10.3 9.5 11.5 8.3 12 5.6Z"
        fill="currentColor"
        stroke="none"
      />
    </svg>
  );
}

/** 「帮我回复」一批几句；与后端 `draft_reply::SUGGESTIONS_PER_PAGE` 同一个数。 */
const IDEAS_PER_PAGE = 3;

export function Composer({
  onSend,
  disabled = false,
  disabledReason = null,
  generating = false,
  onStop,
  onDraft,
  draftKey = null,
  onStageImage,
  sessionId = null,
  roster,
  avatars,
}: ComposerProps) {
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  /** 点了停止、还在等这一轮收尾。`generating` 变回 false 时清掉。 */
  const [stopping, setStopping] = useState(false);
  useEffect(() => {
    if (!generating) setStopping(false);
  }, [generating]);
  /** 「帮我回复」正在等模型 —— 那一刻灯泡转圈，避免连点发两次请求。 */
  const [drafting, setDrafting] = useState(false);
  /**
   * 已经落盘、等着随下一句发出去的图。
   *
   * `preview` 是本地 object URL：缩略图立刻能看，不必再向后端读一次。
   * 发送或撤销时要 `revokeObjectURL`，否则这些 blob 会一直留在内存里。
   */
  const [pending, setPending] = useState<{ image: StagedImageDto; preview: string }[]>([]);
  const [staging, setStaging] = useState(false);
  const [attachError, setAttachError] = useState<string | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const fileRef = useRef<HTMLInputElement>(null);
  /**
   * IME 组字标志（fcitx5 / ibus 等，Linux + Tauri 走 WebKit2GTK）。
   * 中文输入法确认候选词的那颗 Enter 也会到达 onKeyDown；若不拦住，拼音
   * 半成品会被当成消息发出去，输入框还会被清空。详见 onKeyDown 处的守卫。
   */
  const composingRef = useRef(false);

  // ── slash 命令补全菜单 ────────────────────────────────────────────
  // 读后端单一事实源（dio_app::slash::all()），加新命令前端自动跟上。
  const [commands, setCommands] = useState<SlashCommandMeta[]>([]);
  const [menuOpen, setMenuOpen] = useState(false);
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let cancelled = false;
    listSlashCommands()
      .then((rows) => {
        if (!cancelled) setCommands(rows ?? []);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  // 菜单点开时，点外 / Esc 关闭。
  useEffect(() => {
    if (!menuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        setMenuOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setMenuOpen(false);
    };
    document.addEventListener("mousedown", onDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [menuOpen]);

  // 输入行停在 slash 命令的哪一步：敲命令词 / 填某个参数位 / 都不是。
  const slash = useMemo(() => slashState(text, commands), [text, commands]);

  // 命令词阶段：只输 `/` 列全部（按段，表序即段序）；再往下敲按前缀或说明过滤。
  const slashMatches = useMemo(() => {
    if (slash.mode !== "commands") return [];
    if (slash.query === "/") return commands;
    const prefix = slash.query.toLowerCase();
    return commands.filter(
      (c) => c.command.toLowerCase().startsWith(prefix) || c.summary.includes(slash.query.slice(1)),
    );
  }, [slash, commands]);

  const argKind = slash.mode === "arg" ? slash.spec.kind : null;
  const argKey = slash.mode === "arg" ? `${slash.command.command}#${slash.index}` : null;
  const slashData = useSlashData(sessionId, menuOpen ? argKind : null, argKey);
  const names = useMemo(() => {
    const map: Record<string, string> = { ...(roster ?? {}) };
    for (const r of slashData.roster) if (r.name) map[r.character_id] = r.name;
    return map;
  }, [roster, slashData.roster]);
  const candidates: Candidate[] = useMemo(
    () => (slash.mode === "arg" ? buildCandidates(slash.spec, slash.query, slashData, names) : []),
    [slash, slashData, names],
  );

  // 键盘高亮：文字一变就回到第一条；上下键挪过之后 Enter 才算「选这条」。
  const [highlight, setHighlight] = useState(0);
  const [navigated, setNavigated] = useState(false);
  useEffect(() => {
    setHighlight(0);
    setNavigated(false);
  }, [text]);

  const popoverItems = slash.mode === "commands" ? slashMatches.length : candidates.length;
  const showCommands = menuOpen && slash.mode === "commands" && slashMatches.length > 0;
  const showArgs = menuOpen && slash.mode === "arg";

  // 预览：已填的角色 / 位置 / 变更译回名字，发送前一眼确认整句。
  const preview = useMemo(() => {
    if (slash.mode !== "arg" && slash.mode !== "done") return null;
    const filled = slash.filled;
    if (!filled.some((f) => ["character", "player", "location", "map_change"].includes(f.spec.kind))) return null;
    return [slash.command.command, ...filled.map((f) => previewToken(f.spec, f.token, names))].join(" ");
  }, [slash, names]);

  const openMenu = useCallback(() => {
    setMenuOpen(true);
  }, []);

  const applyCommand = useCallback((cmd: SlashCommandMeta) => {
    // 命令词补全 + 一个空格，浮层随即换成第一个参数位的候选。
    setText(`${cmd.command} `);
    setMenuOpen(true);
    textareaRef.current?.focus();
  }, []);

  const applyCandidate = useCallback(
    (c: Candidate) => {
      setText((prev) => replaceLastToken(prev, c.value, c.close));
      setMenuOpen(true);
      textareaRef.current?.focus();
    },
    [],
  );

  const pickHighlighted = useCallback(() => {
    if (slash.mode === "commands") {
      const c = slashMatches[highlight] ?? slashMatches[0];
      if (c) applyCommand(c);
    } else if (slash.mode === "arg") {
      const c = candidates[highlight] ?? candidates[0];
      if (c) applyCandidate(c);
    }
  }, [slash, slashMatches, candidates, highlight, applyCommand, applyCandidate]);

  /** Enter 是「选候选」还是「发送」：挪过高亮、命令词没敲全、参数位敲了字，才算选。 */
  const enterPicks = (): boolean => {
    if (!menuOpen || popoverItems === 0) return false;
    if (navigated) return true;
    if (slash.mode === "commands") return !commands.some((c) => c.command === slash.query);
    if (slash.mode === "arg") return slash.query.length > 0;
    return false;
  };

  const hasText = text.trim().length > 0;
  // 输入框只在「发送中」那一刻锁住，等 ack 回来就解锁 —— 模型回答期间**不
  // 锁**：所有者要的就是「一旦有输入就立马变回 →」，锁住就没有「有输入」
  // 这回事了。
  // 有图没字也算一句话（贴张图递过去）。
  const canSend = !disabled && !sending && (hasText || pending.length > 0);

  // 模型在忙、输入框是空的 —— 「没东西可发，正在等它写完」。一旦有字就回到
  // 箭头（灰色），因为用户确实有东西要发。
  const showSpinner = generating && !hasText && !sending;
  // 转圈时这个按钮就是「停止」：传了 onStop 才可点。
  const canStop = showSpinner && !!onStop && !stopping;
  const stop = async () => {
    if (!onStop || stopping) return;
    setStopping(true);
    try {
      await onStop();
    } catch {
      setStopping(false);
    }
  };
  const busyTint = generating || sending;

  /**
   * 贴图：粘贴、拖放、选择文件都走这里。
   *
   * 一张失败不影响其余：能贴几张贴几张，失败的逐条说出来 —— 静默丢掉会让用户以为
   * 图已经附在那句话上了。
   */
  const acceptFiles = async (files: File[]) => {
    if (!onStageImage || files.length === 0) return;
    setStaging(true);
    setAttachError(null);
    for (const file of files) {
      if (!file.type.startsWith("image/")) {
        setAttachError(`${file.name} 不是图片`);
        continue;
      }
      try {
        const image = await onStageImage(file);
        const preview = URL.createObjectURL(file);
        setPending((prev) => [...prev, { image, preview }]);
      } catch (e) {
        setAttachError(`贴图失败：${String(e)}`);
      }
    }
    setStaging(false);
  };

  const removePending = (path: string) => {
    setPending((prev) => {
      const target = prev.find((item) => item.image.path === path);
      if (target) URL.revokeObjectURL(target.preview);
      return prev.filter((item) => item.image.path !== path);
    });
  };

  // 输入框里有字时不提供草稿：那是「补完」，不是「帮我回复」——
  // 而悄悄覆盖用户已经写下的半句话，比不给这个按钮更糟。
  const canDraft = Boolean(onDraft) && !disabled && !sending && !drafting && !hasText;

  // 灵感卡片：每拿一批算一页，翻页看回之前的；对话往前走了就全部作废。
  const [ideaPages, setIdeaPages] = useState<string[][]>([]);
  const [ideaPage, setIdeaPage] = useState(0);
  const [ideasOpen, setIdeasOpen] = useState(false);
  useEffect(() => {
    setIdeaPages([]);
    setIdeaPage(0);
    setIdeasOpen(false);
  }, [draftKey]);

  const fetchIdeas = async () => {
    if (!onDraft || drafting) return;
    setDrafting(true);
    setIdeasOpen(true);
    try {
      const next = (await onDraft()).filter((line) => line.trim().length > 0);
      if (next.length > 0) {
        setIdeaPages((prev) => {
          setIdeaPage(prev.length);
          return [...prev, next];
        });
      } else if (ideaPages.length === 0) {
        setIdeasOpen(false);
      }
    } finally {
      setDrafting(false);
    }
  };

  const askDraft = async () => {
    if (!onDraft || !canDraft) return;
    if (ideaPages.length > 0) {
      setIdeasOpen((open) => !open);
      return;
    }
    await fetchIdeas();
  };

  const useIdea = (line: string) => {
    setText(line);
    setIdeasOpen(false);
    textareaRef.current?.focus();
  };

  const submit = async () => {
    if (!canSend && pending.length === 0) return;
    const body = text;
    const images = pending.map((item) => item.image);
    setText("");
    setPending([]);
    for (const item of pending) URL.revokeObjectURL(item.preview);
    setSending(true);
    try {
      await onSend(body, images);
    } finally {
      setSending(false);
      textareaRef.current?.focus();
    }
  };

  const ideas = ideaPages[ideaPage] ?? [];

  return (
    <div className="border-t px-3 py-2.5 sm:px-6 sm:py-3.5">
      <div className="max-w-[680px] mx-auto relative">
        {ideasOpen && onDraft ? (
          <div data-testid="idea-panel" className="dio-enter mb-2 rounded-lg border bg-muted/30 p-2">
            <div className="flex items-center gap-2 px-1 pb-1.5 text-xs text-muted-foreground">
              <span className="flex-1">灵感</span>
              <Button
                type="button"
                size="sm"
                variant="ghost"
                className="h-7 px-2 text-xs"
                disabled={drafting || disabled}
                onClick={() => void fetchIdeas()}
              >
                <RefreshCw className={`size-3.5 ${drafting ? "animate-spin" : ""}`} />
                换一批
              </Button>
              <button
                type="button"
                aria-label="收起灵感"
                className="rounded p-1 hover:text-foreground"
                onClick={() => setIdeasOpen(false)}
              >
                <X className="size-3.5" />
              </button>
            </div>
            {drafting ? (
              // 三句还没到：先摆三张转圈的占位，句子到了原位替换。
              <PendingLines count={IDEAS_PER_PAGE} testId="idea-pending" />
            ) : ideas.length === 0 ? (
              <p className="px-1 py-3 text-center text-xs text-muted-foreground">没有拿到可用的句子</p>
            ) : (
              <ul className="grid gap-1.5">
                {ideas.map((line, i) => (
                  <li key={`${ideaPage}-${i}`}>
                    <button
                      type="button"
                      data-testid="idea-card"
                      onClick={() => useIdea(line)}
                      className="dio-press-surface flex w-full items-center gap-2.5 rounded-md border border-border-hairline bg-background/60 px-3 py-2.5 text-left text-sm"
                    >
                      <PenLine className="size-4 shrink-0 text-muted-foreground" />
                      <span className="min-w-0 flex-1 break-words">{line}</span>
                    </button>
                  </li>
                ))}
              </ul>
            )}
            {ideaPages.length > 1 ? (
              <div className="flex items-center justify-end gap-1 pt-1.5 text-xs text-muted-foreground">
                <button
                  type="button"
                  aria-label="上一批"
                  className="rounded p-1 disabled:opacity-40"
                  disabled={ideaPage === 0}
                  onClick={() => setIdeaPage((n) => Math.max(0, n - 1))}
                >
                  <ChevronLeft className="size-4" />
                </button>
                <span data-testid="idea-pager">
                  {ideaPage + 1} / {ideaPages.length}
                </span>
                <button
                  type="button"
                  aria-label="下一批"
                  className="rounded p-1 disabled:opacity-40"
                  disabled={ideaPage >= ideaPages.length - 1}
                  onClick={() => setIdeaPage((n) => Math.min(ideaPages.length - 1, n + 1))}
                >
                  <ChevronRight className="size-4" />
                </button>
              </div>
            ) : null}
          </div>
        ) : null}
        {/* slash 浮层：absolute 盖在聊天历史上、不占文档流 —— 输入框行黑框纹丝不动 */}
        {showCommands || showArgs || (menuOpen && preview) ? (
          <div ref={menuRef} className="absolute left-0 right-0 bottom-full mb-1.5 flex flex-col gap-1.5">
            {preview ? (
              <div
                data-testid="slash-preview"
                className="rounded-lg border border-dashed border-border bg-background/95 px-3 py-1.5 text-xs text-muted-foreground"
              >
                将执行：<span className="text-foreground">{preview}</span>
              </div>
            ) : null}
            {showCommands || showArgs ? (
              <div className="overflow-hidden rounded-lg border border-border bg-popover shadow-lg">
                {showCommands && slash.mode === "commands" ? (
                  <CommandMenu
                    query={slash.query}
                    commands={slashMatches}
                    highlight={highlight}
                    onPick={applyCommand}
                  />
                ) : null}
                {showArgs && slash.mode === "arg" ? (
                  <ArgPicker
                    command={slash.command}
                    index={slash.index}
                    candidates={candidates}
                    highlight={highlight}
                    avatars={avatars}
                    onPick={applyCandidate}
                  />
                ) : null}
              </div>
            ) : null}
          </div>
        ) : null}
        {/* 待发的图：放在输入行上方，缩略图最直观 —— 用户要能确认「贴的是这张」。 */}
        {pending.length > 0 ? (
          <div className="mb-2 flex flex-wrap gap-2" data-testid="pending-images">
            {pending.map((item) => (
              <div key={item.image.path} className="relative">
                <img
                  src={item.preview}
                  alt="待发送的图片"
                  className="h-16 w-16 rounded-md border border-border-hairline object-cover"
                />
                <button
                  type="button"
                  aria-label="移除这张图"
                  onClick={() => removePending(item.image.path)}
                  className="absolute -right-1.5 -top-1.5 rounded-full border border-border bg-background p-0.5 text-muted-foreground hover:text-foreground"
                >
                  <X className="h-3 w-3" />
                </button>
              </div>
            ))}
          </div>
        ) : null}

        <div
          className="flex items-end gap-1 rounded-lg border bg-muted/30 p-1.5 pl-3 sm:gap-2.5 sm:p-2 sm:pl-3"
          onDragOver={(e) => {
            if (!onStageImage) return;
            e.preventDefault();
          }}
          onDrop={(e) => {
            if (!onStageImage) return;
            e.preventDefault();
            void acceptFiles(Array.from(e.dataTransfer.files));
          }}
        >
          <Textarea
            ref={textareaRef}
            value={text}
            onChange={(e) => {
              const v = e.target.value;
              setText(v);
              // 输入以 / 开头时自动弹命令菜单；删到不带 / 就收起。
              if (v.split(/\s+/)[0]?.startsWith("/")) openMenu();
              else setMenuOpen(false);
            }}
            onKeyDown={(e) => {
              // ── IME 组字守卫 ──────────────────────────────────────────
              // 中/日/韩输入法在 composition 期间按 Enter 是「确认候选词」，
              // 不是「发送消息」。三个信号都要看，缺一不可：
              //  1. isComposing —— Chromium 上确认候选的那颗 Enter 仍带 true；
              //  2. keyCode === 229 —— WebKit（Tauri Linux 的 WebKit2GTK）会在
              //     React 能观察到 isComposing 之前就发出 229 的 Enter keydown；
              //  3. composingRef —— WebKit/Safari 的事件顺序相反：compositionend
              //     先到，随后的 Enter 已经 isComposing=false。标志延后到下一个
              //     宏任务再清，才能把这颗 Enter 也拦住。
              // 只靠 229 会在部分移动端键盘上误伤普通 Enter，只靠 isComposing
              // 会在 WebKit 上漏；三者组合在两端都安全。
              if (
                e.nativeEvent.isComposing ||
                composingRef.current ||
                e.nativeEvent.keyCode === 229
              ) {
                return;
              }
              if (menuOpen && popoverItems > 0 && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
                e.preventDefault();
                setNavigated(true);
                setHighlight((h) =>
                  e.key === "ArrowDown" ? (h + 1) % popoverItems : (h - 1 + popoverItems) % popoverItems,
                );
                return;
              }
              if (menuOpen && e.key === "Tab") {
                // Tab 选中高亮那条（默认第一条）
                e.preventDefault();
                pickHighlighted();
                return;
              }
              if (e.key === "Enter" && !e.shiftKey && enterPicks()) {
                e.preventDefault();
                pickHighlighted();
                return;
              }
              if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                void submit();
              }
            }}
            onCompositionStart={() => {
              composingRef.current = true;
            }}
            onCompositionEnd={() => {
              // compositionend 与「确认候选的 Enter」常排在同一轮事件里；
              // 立刻清标志会让那颗 Enter 漏出去，推迟到下一轮再清。
              window.setTimeout(() => {
                composingRef.current = false;
              }, 0);
            }}
            onPaste={(e) => {
              if (!onStageImage) return;
              const files = Array.from(e.clipboardData.files).filter((f) =>
                f.type.startsWith("image/"),
              );
              if (files.length === 0) return;
              // 粘贴图片时不把文件名之类的文本也塞进输入框。
              e.preventDefault();
              void acceptFiles(files);
            }}
            onBlur={() => {
              // 组字中途失焦（切输入法 / 切窗口）可能收不到 compositionend，
              // 不复位会让之后的 Enter 一直发不出去。
              composingRef.current = false;
            }}
            disabled={disabled || sending}
            placeholder={
              disabled
                ? "还没有进入世界"
                : isAndroidPlatform()
                  ? // 手机键盘没有 Shift，「Shift+Enter 换行」在这里是句假话。
                    "输入消息"
                  : "输入消息，Enter 发送 · Shift+Enter 换行"
            }
            /*
              手机软键盘的回车键画成什么：`send` 让系统把右下角那颗键画成
              发送。不写这一条时安卓给的是「换行」，用户在键盘上找不到发送 ——
              得先收起键盘再去点输入框右边那颗箭头。
            */
            enterKeyHint="send"
            rows={1}
            className="flex-1 resize-none border-0 bg-transparent shadow-none focus-visible:ring-0 min-h-6"
          />
          {onStageImage ? (
            <>
              <input
                ref={fileRef}
                type="file"
                accept="image/png,image/jpeg,image/webp,image/gif"
                multiple
                className="hidden"
                data-testid="image-input"
                onChange={(e) => {
                  const files = Array.from(e.target.files ?? []);
                  // 清空，否则同一个文件选第二次不触发 change。
                  e.target.value = "";
                  void acceptFiles(files);
                }}
              />
              <Button
                type="button"
                size="icon"
                className="size-8 shrink-0 sm:size-9"
                variant="ghost"
                aria-label="添加图片"
                title="添加图片：也可以直接粘贴"
                onClick={() => fileRef.current?.click()}
                disabled={disabled || sending || staging}
              >
                {staging ? (
                  <LoaderCircle className="h-4 w-4 animate-spin text-muted-foreground" />
                ) : (
                  <ImagePlus className="h-4 w-4 text-muted-foreground" />
                )}
              </Button>
            </>
          ) : null}
          {/* 有字时灯泡不出场（它只在输入框为空时可用），把位置让给输入框。 */}
          {onDraft && !hasText ? (
            <Button
              type="button"
              size="icon"
                className="size-8 shrink-0 sm:size-9"
              variant="ghost"
              onClick={() => void askDraft()}
              disabled={!canDraft}
              data-testid="draft-button"
              aria-label="帮我回复"
              aria-expanded={ideasOpen}
              title="帮我回复：由对话模型写几句备选，点一句填进输入框"
            >
              {drafting ? (
                <LoaderCircle
                  className="h-4 w-4 animate-spin text-muted-foreground"
                  data-testid="draft-spinner"
                />
              ) : (
                <AiBulbIcon className="size-5 text-foreground/70" />
              )}
            </Button>
          ) : null}
          <Button
            size="icon"
                className="size-8 shrink-0 sm:size-9"
            // 停止时不用主色：它和发送是同一个位置，但不是同一件事。
            variant={showSpinner ? "secondary" : "default"}
            onClick={() => void (showSpinner ? stop() : submit())}
            disabled={showSpinner ? !canStop : !canSend}
            aria-label={showSpinner ? (onStop ? (stopping ? "正在停止" : "停止回复") : "等待回复") : "发送"}
            // 回答中按下是排队，不是插队 —— 提示语按这个说法写。
            title={
              showSpinner && onStop
                ? "停止用户回合的回复，对话不会结束"
                : generating && hasText
                  ? "当前回复结束后发送"
                  : undefined
            }
          >
            {showSpinner ? (
              <span className="relative inline-flex size-4 items-center justify-center">
                <LoaderCircle
                  className="absolute inset-0 size-4 animate-spin text-muted-foreground"
                  data-testid="send-spinner"
                />
                {onStop ? (
                  <Square className="size-2 fill-current text-foreground" data-testid="stop-icon" />
                ) : null}
              </span>
            ) : (
              <ArrowRight
                className={`h-4 w-4 ${busyTint ? "text-muted-foreground" : "text-primary-foreground"}`}
                data-testid="send-arrow"
              />
            )}
          </Button>
        </div>
        {attachError ? (
          <p role="alert" className="text-xs text-destructive mt-1.5">
            {attachError}
          </p>
        ) : null}
        {disabled && disabledReason ? (
          <p className="text-xs text-destructive mt-1.5">{disabledReason}</p>
        ) : null}
      </div>
    </div>
  );
}
