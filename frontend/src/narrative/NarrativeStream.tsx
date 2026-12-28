import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ArrowDown, ArrowUp, ChevronsRight, RotateCcw, Volume2, X } from "lucide-react";
import { idsBetween, rangeHint, type RangeHint } from "./selectRange";
import { selectedTurnsCopy } from "../uiCopy";
import { RetryPanel, type RetryTarget } from "./RetryPanel";
import { ScrollArea } from "../components/ui/scroll-area";
import { useTauriEvent } from "../hooks/useTauriEvent";
import { RuntimeNoteLine, TurnGroup } from "./TurnGroup";
import { Composer } from "./Composer";
import { TypingIndicator } from "./TypingIndicator";
import { DirectorIndicator } from "./DirectorIndicator";
import { useNarrativeStream, WORLD_CHANGING_NOTE } from "./useNarrativeStream";
import { formatElapsed, useElapsedSeconds } from "../components/wait/useElapsed";
import { useWorldNotes } from "./useWorldNotes";
import { useNarrativePerspective } from "./useNarrativePerspective";
import { useVisibilityMap } from "./useVisibilityMap";
import { exitNotice } from "./exitNotice";
import { copyText, MessageMenu, type MenuPoint } from "./MessageActions";
import type { MessageActionHooks } from "./TurnGroup";
import type { Message } from "../types/Message";
import {
  getWorldBackground,
  switchTurnVersion,
  turnVersions,
  WORLD_BACKGROUND_CHANGED,
} from "../api";
import { CreateChapterDialog, SummaryDialog } from "../world/ChapterDialogs";
import type { ChapterDto, SessionRosterEntryDto } from "../api";
import { deleteConfirmCopy, deleteToast } from "./deleteCopy";
import { cancelChatRound, deleteTurns, getSettings, ttsStatus } from "../api";
import { useTtsPlayer } from "./tts/useTtsPlayer";
import { speakerChoices } from "./speakerChoices";
import { rosterName } from "../utils/roster";
import { toast } from "sonner";
import { Button } from "../components/ui/button";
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
import type { CardProposalEvent, ChatBusyEvent, ChatExitEvent, ChatNoteEvent, ChatOutputEvent, ChatStreamEvent, SpeakerChangeEvent, SpeakerPhaseEvent, WorldStateEvent } from "../types/TauriEvents";

/**
 * 中间叙事流：分组消息 + 输入框。
 *
 * 不显示任何机器信息 —— 工具 JSON、检索归因、队列、心跳都不在这里。
 * 也不显示章节、轮次、下一位理由、可发言名单：要么后端没数据，要么不属于本切片。
 */

export interface NarrativeStreamProps {
  sessionId: string | null;
  /** 后端是否有对话在跑；null 表示还没查到。 */
  running?: boolean | null;
  /** 角色 id → 名字。来自 get_chat_status 的名册，思考点用。 */
  roster?: Record<string, string>;
  /** 角色 id → 头像 data URL。 */
  avatars?: Record<string, string>;
  /** 角色 id → 位置字符串。 */
  positions?: Record<string, string>;
  /** 后端说没有对话在跑时调用（send 被拒），让上层重新问一次状态。 */
  onSessionLost?: () => void;
  /** 打开角色卡提案面板。提案占住回合时，叙事流只给这个出口。 */
  onOpenProposals?: () => void;
  /** 点头像：打开这个角色（或用户）的角色页。 */
  onOpenCharacter?: (id: string) => void;
  /** 本世界的全部角色与位置。编辑台词时换说话人用（在场的排前面）。 */
  placements?: SessionRosterEntryDto[];
}

export function NarrativeStream({
  sessionId,
  running = null,
  roster = {},
  avatars,
  positions,
  onSessionLost,
  onOpenProposals,
  onOpenCharacter,
  placements,
}: NarrativeStreamProps) {
  // 名册里的用户：用户头像和角色头像没有本质区别，有就画（作者 2026-12-11）。
  const userEntry = Object.entries(roster).find(([id]) => id.startsWith("user_")) ?? null;
  const stream = useNarrativeStream(sessionId, running, roster, onSessionLost);
  //  台词朗读。错误只弹一条提示，不打断对话。
  const tts = useTtsPlayer(
    (message) => toast.error(message),
    (message) => toast.message(message),
  );
  //  自动朗读按 turn 记，同一句的流式气泡与落库事件只读一次。
  const autoReadRef = useRef<Set<string>>(new Set());
  //  状态行分两类：钉得住的（到达时那条消息还在当前的分节里）交给所在的
  //  TurnGroup 画在那条消息之后；钉不住的和进行中提示留在流的最下面。
  const anchoredNotes = useMemo(() => {
    const shown = new Set<string>();
    for (const section of stream.sections) for (const run of section.runs) for (const m of run.messages) shown.add(m.id);
    const byMessage = new Map<string, string[]>();
    const floating: typeof stream.runtimeNotes = [];
    for (const note of stream.runtimeNotes) {
      if (note.text !== WORLD_CHANGING_NOTE && note.afterId && shown.has(note.afterId)) {
        byMessage.set(note.afterId, [...(byMessage.get(note.afterId) ?? []), note.text]);
      } else {
        floating.push(note);
      }
    }
    return { byMessage, floating };
  }, [stream.sections, stream.runtimeNotes]);

  const worldNotes = useWorldNotes();
  const perspective = useNarrativePerspective();
  const visibility = useVisibilityMap(stream.messages);
  const bottomRef = useRef<HTMLDivElement>(null);
  // 提案出现时这一回合停在半空；只有引擎重新报告回合开始才解除暂停。
  // 事件里的 id 只用于定位，面板始终从 `.pending/` 读正本。
  const [heldProposal, setHeldProposal] = useState<CardProposalEvent | null>(null);
  // 世界背景（世界管理里设的），也是聊天区的背景。
  const [background, setBackground] = useState("");
  // 多选后「建章节」：所选发言 → 建章节对话框 → 建好后直接预填摘要。
  const [chapterTurns, setChapterTurns] = useState<string[] | null>(null);
  const [summaryChapter, setSummaryChapter] = useState<ChapterDto | null>(null);
  // 多选后「删除」：先确认（说明会撤回哪些变化），再删。
  const [confirmDelete, setConfirmDelete] = useState(false);
  // 「撤回到此句」：选中此句之后的全部发言，走同一个删除确认（二次确认）。
  const [rewinding, setRewinding] = useState(false);
  // 删除时撤不撤状态（高级设置）；打开确认框时读一次，缺键按开。
  const [retractMode, setRetractMode] = useState<"all" | "keep-place" | "off">("all");
  useEffect(() => {
    if (!confirmDelete) return;
    let cancelled = false;
    void Promise.resolve()
      .then(() => getSettings())
      .then((s) => {
        if (cancelled) return;
        if (s.retract_on_delete === false) setRetractMode("off");
        else if (s.retract_positions === false) setRetractMode("keep-place");
        else setRetractMode("all");
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [confirmDelete]);
  const [deleting, setDeleting] = useState(false);
  useEffect(() => {
    if (!sessionId) {
      setBackground("");
      return;
    }
    let cancelled = false;
    const load = () => {
      void Promise.resolve()
        .then(() => getWorldBackground(sessionId))
        .then((url) => !cancelled && setBackground(url ?? ""))
        .catch(() => !cancelled && setBackground(""));
    };
    load();
    const onChange = (e: Event) => {
      const detail = (e as CustomEvent<{ sessionId?: string }>).detail;
      if (!detail?.sessionId || detail.sessionId === sessionId) load();
    };
    window.addEventListener(WORLD_BACKGROUND_CHANGED, onChange);
    return () => {
      cancelled = true;
      window.removeEventListener(WORLD_BACKGROUND_CHANGED, onChange);
    };
  }, [sessionId]);

  // 事件接线：新消息、轮到谁、世界状态。
  useTauriEvent<ChatOutputEvent>("chat-output", (event) => {
    stream.appendOutput(
      event.character_name ?? "",
      event.text,
      event.turn_id ?? null,
      event.speaker_id ?? null,
      event.scene,
    );
    //  自动朗读：只读实时落下的角色台词（有 turn 和说话人），不读重载的历史。
    //  开关每次现读，设置页改了不用重进世界。
    const turnId = event.turn_id ?? null;
    const speakerId = event.speaker_id ?? null;
    if (turnId && speakerId && !autoReadRef.current.has(turnId)) {
      autoReadRef.current.add(turnId);
      void ttsStatus()
        .then((status) => {
          if (!status.enabled || !status.autoplay) return;
          tts.enqueue(
            {
              id: turnId,
              turn_id: turnId,
              role: "character",
              text: event.text,
              character_id: speakerId,
              timestamp: Date.now(),
            },
            event.character_name ? rosterName(event.character_name) : "角色",
          );
        })
        .catch(() => undefined);
    }
  });
  useTauriEvent<ChatStreamEvent>("chat-stream", (event) => {
    stream.appendStream(event.character_id, event.character_name, event.text, event.reset);
  });
  useTauriEvent<SpeakerChangeEvent>("speaker-change", (event) => {
    stream.setSpeaker(event.character_id);
  });
  // 回答进度：开场、回想、环顾、限流重试、失败。
  useTauriEvent<SpeakerPhaseEvent>("speaker-phase", (event) => {
    stream.setPhase(event);
  });
  // 这一回合在不在被回答（#47）。后端的 `@busy` 行，不是从前端事件推的。
  useTauriEvent<ChatBusyEvent>("chat-busy", (event) => {
    stream.setBusy(event.busy);
    // 引擎重新报忙，说明提案已解决、这一回合重新开始；此时恢复输入。
    if (event.busy) setHeldProposal(null);
  });
  useTauriEvent<CardProposalEvent>("card-proposal", (event) => {
    setHeldProposal(event);
  });
  useTauriEvent<WorldStateEvent>("world-state", (event) => {
    worldNotes.observe(event as unknown as { characters?: { name: string; health?: string; location?: string }[] });
  });
  // 子进程死了：退出码 + stderr 尾巴当场显示。
  //
  // 这条事件是「为什么停了」唯一的载体 —— `chat-status` 只会说「没在跑」，
  // 而且它随时可查；退出码和 stderr 只存在这一瞬间。不显示它，用户看到的
  // 就是界面突然不动了。
  useTauriEvent<ChatExitEvent>("chat-exit", (event) => {
    stream.setError(exitNotice(event));
  });
  // 运行时状态行：不是任何角色说的话，渲染成独立的一行小字。
  useTauriEvent<ChatNoteEvent>("chat-note", (event) => {
    stream.appendNote(event.text);
  });


  const [retryTarget, setRetryTarget] = useState<RetryTarget | null>(null);

  // 修改面板只针对**角色说过的最后一句**：那是用户刚看完、最想改的那句。
  // 一轮里可能有两个角色说过话，指向哪一句是用户点那颗按钮时看到的那一句。
  const lastReply = useMemo(() => {
    for (let i = stream.messages.length - 1; i >= 0; i -= 1) {
      const message = stream.messages[i];
      if (message.role === "character" && message.turn_id) return message;
    }
    return null;
  }, [stream.messages]);

  // 最近一轮没拿到台词（429、超时、模型报错）：用户那句话之后没有任何角色发言。
  // 这时「重新生成」指的是**这一轮**，不能落到上一轮那句已经说完的台词上
  // （作者 2026-12-11：「是上一句而不是这一句，我是无法接受的」）。
  const lastRoundUnanswered = useMemo(() => {
    for (let i = stream.messages.length - 1; i >= 0; i -= 1) {
      const role = stream.messages[i].role;
      if (role === "character") return false;
      if (role === "user") return true;
    }
    return false;
  }, [stream.messages]);

  // ── 长按菜单、多选、版本 ──
  const [menu, setMenu] = useState<{ message: Message; point: MenuPoint } | null>(null);
  const [selected, setSelected] = useState<Set<string> | null>(null);
  const [switching, setSwitching] = useState<string | null>(null);
  // 「选择到这里」：锚点 = 最近一次点选的那条。
  const [anchor, setAnchor] = useState<string | null>(null);
  const [hint, setHint] = useState<RangeHint | null>(null);
  const scrollBoxRef = useRef<HTMLDivElement>(null);

  // ── 滚动：进世界直接落到底；新消息只在已经贴底时跟随；往上翻到顶取更早的一页 ──
  const viewportOf = () =>
    scrollBoxRef.current?.querySelector<HTMLElement>("[data-slot=scroll-area-viewport]") ?? null;
  const nearBottomRef = useRef(true);
  const landedRef = useRef(false);
  // 往上翻取页前的滚动高度：新页拼到最前面后，按高度差把视口留在原处。
  const prependFromRef = useRef<{ height: number; top: number } | null>(null);
  const loadOlder = stream.loadOlder;
  const hasOlder = stream.hasOlder;

  // 换世界 / 重读历史：下一次加载完成后重新落底。
  useEffect(() => {
    if (stream.loading) landedRef.current = false;
  }, [stream.loading]);

  useLayoutEffect(() => {
    const viewport = viewportOf();
    if (!viewport) return;
    const from = prependFromRef.current;
    if (from) {
      prependFromRef.current = null;
      viewport.scrollTop = viewport.scrollHeight - from.height + from.top;
      return;
    }
    if (stream.loading) return;
    if (!landedRef.current) {
      // 首次落底不做平滑：长对话的平滑滚动会停在半路。
      if (stream.messages.length > 0) {
        viewport.scrollTop = viewport.scrollHeight;
        landedRef.current = true;
        nearBottomRef.current = true;
      }
      return;
    }
    if (nearBottomRef.current) {
      bottomRef.current?.scrollIntoView({ behavior: "smooth", block: "end" });
    }
  }, [stream.messages, stream.loading, worldNotes.notes.length]);

  useEffect(() => {
    const viewport = viewportOf();
    if (!viewport) return;
    const onScroll = () => {
      nearBottomRef.current = viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight < 120;
      if (viewport.scrollTop < 80 && hasOlder && landedRef.current && !prependFromRef.current) {
        const before = { height: viewport.scrollHeight, top: viewport.scrollTop };
        prependFromRef.current = before;
        void loadOlder().then((n) => {
          // 没取到新行：高度没变，不需要补偿。
          if (n === 0 && prependFromRef.current === before) prependFromRef.current = null;
        });
      }
    };
    viewport.addEventListener("scroll", onScroll, { passive: true });
    return () => viewport.removeEventListener("scroll", onScroll);
  }, [hasOlder, loadOlder]);

  const speakerLabel = (m: Message) =>
    m.role === "user" ? (userEntry ? rosterName(userEntry[1]) : "用户") : m.characterName ? rosterName(m.characterName) : "角色";

  const copyMessages = async (list: Message[]) => {
    const text =
      list.length === 1 ? list[0].text : list.map((m) => `${speakerLabel(m)}：${m.text}`).join("\n\n");
    try {
      await copyText(text);
      toast.success(list.length === 1 ? "已复制" : `已复制 ${list.length} 条`);
    } catch (e) {
      toast.error(`复制失败：${String(e)}`);
    }
  };

  const switchVersion = async (m: Message, step: -1 | 1) => {
    if (!sessionId || !m.turn_id || switching) return;
    setSwitching(m.turn_id);
    try {
      const list = await turnVersions(sessionId, m.turn_id);
      const at = list.findIndex((v) => v.current);
      const target = list[at + step];
      if (at < 0 || !target) return;
      await switchTurnVersion(sessionId, target.turn_id);
      await stream.reload();
    } catch (e) {
      toast.error(`切换失败：${String(e)}`);
    } finally {
      setSwitching(null);
    }
  };

  const selectedMessages = selected
    ? stream.messages.filter((m) => m.turn_id && selected.has(m.turn_id))
    : [];
  const runDelete = async () => {
    if (!sessionId || selectedMessages.length === 0) return;
    setDeleting(true);
    try {
      const ids = selectedMessages.map((m) => m.turn_id).filter((id): id is string => Boolean(id));
      const report = await deleteTurns(sessionId, ids);
      setSelected(null);
      toast.success(deleteToast(report));
      void stream.reload();
    } catch (e) {
      toast.error(`删除失败：${String(e)}`);
    } finally {
      setDeleting(false);
      setConfirmDelete(false);
      setRewinding(false);
    }
  };

  const actions: MessageActionHooks | undefined = sessionId
    ? {
        onOpenMenu: (message, point) => {
          tts.refreshStatus();
          setMenu({ message, point });
        },
        selecting: selected !== null,
        selected: selected ?? new Set(),
        onToggleSelect: (m) => {
          if (!m.turn_id) return;
          const id = m.turn_id;
          setAnchor(id);
          setSelected((prev) => {
            const next = new Set(prev ?? []);
            if (next.has(id)) next.delete(id);
            else next.add(id);
            return next;
          });
        },
        versions: stream.versions,
        onSwitchVersion: (m, step) => void switchVersion(m, step),
        switching,
      }
    : undefined;

  useEffect(() => {
    if (!selected) {
      setHint(null);
      return;
    }
    const viewport = scrollBoxRef.current?.querySelector<HTMLElement>("[data-slot=scroll-area-viewport]");
    if (!viewport) return;
    const update = () => {
      const view = viewport.getBoundingClientRect();
      const boxes = Array.from(viewport.querySelectorAll<HTMLElement>("[data-turn-id]")).map((el) => {
        const r = el.getBoundingClientRect();
        return { id: el.dataset.turnId as string, top: r.top, bottom: r.bottom };
      });
      setHint(rangeHint(boxes, anchor, view.top, view.bottom));
    };
    update();
    viewport.addEventListener("scroll", update, { passive: true });
    return () => viewport.removeEventListener("scroll", update);
  }, [selected, anchor, stream.messages]);

  const selectToHere = () => {
    if (!hint || !anchor) return;
    const order = stream.messages.map((m) => m.turn_id).filter((id): id is string => Boolean(id));
    const range = idsBetween(order, anchor, hint.targetId);
    setSelected((prev) => new Set([...(prev ?? []), ...range]));
    setAnchor(hint.targetId);
  };

  const disabled = stream.noSession || heldProposal !== null;
  const disabledReason = stream.noSession
    ? "还没有进入世界。新建或进入一个世界后再发送。"
    : heldProposal !== null
      ? "角色卡提案待处理，保存或拒绝提案后恢复对话。"
      : null;
  // 两个「再说一次」的入口：**说完整轮之后**才有意义。回答中不显示 ——
  // 轮次还没结束，`/retry` 会去重发一个正在进行中的回合。
  const canReplay =
    !disabled && !stream.generating && !stream.commanding && stream.messages.length > 0;
  // 没有角色台词时那颗按钮没有对象可改 —— 藏起来，而不是点下去什么都不发生。
  const canRewrite = canReplay && (lastRoundUnanswered || lastReply !== null);

  return (
    <div
      className="relative isolate flex-1 flex flex-col overflow-hidden"
      data-slot="narrative-stream"
      data-has-background={background ? "true" : undefined}
    >
      {background ? (
        <div
          aria-hidden
          data-slot="world-background"
          className="pointer-events-none absolute inset-0 -z-10"
          style={{
            backgroundImage: `linear-gradient(var(--surface-veil), var(--surface-veil-strong)), url(${background})`,
            backgroundSize: "cover",
            backgroundPosition: "center",
          }}
        />
      ) : null}
      {stream.error ? (
        <div
          role="alert"
          className="mx-6 mt-3 flex items-start gap-3 rounded-md border border-destructive bg-destructive/15 px-3 py-2 text-sm text-destructive"
        >
          <span className="min-w-0 flex-1 break-words">{stream.error}</span>
          {/*
            报错必须给出口。此前这条横幅只能等下一次发送成功才消失 ——
            真机上的表现是「报错了，没地方点掉」，用户只能退出应用。
          */}
          <button
            type="button"
            aria-label="关闭错误提示"
            onClick={() => stream.setError(null)}
            className="shrink-0 rounded-md border border-destructive/40 px-2 py-0.5 text-xs"
          >
            关闭
          </button>
        </div>
      ) : null}

      {/* min-h-0：flex 子项默认 min-height: auto，滚动区不肯收缩 ——
          内容一高就把中栏撑开，Composer 被顶出屏幕（真机验收 2026-10-21
          查出的「中栏不能滚、输入框消失」是同一个根因）。 */}
      <div ref={scrollBoxRef} className="relative flex min-h-0 flex-1 flex-col">
      <ScrollArea className="flex-1 min-h-0">
        <div className="flex flex-col items-center gap-6 px-6 py-4">
          {stream.loading ? (
            <p className="text-xs text-muted-foreground italic py-2">加载叙事…</p>
          ) : null}

          {!stream.loading && stream.loadingOlder ? (
            <p className="text-xs text-muted-foreground italic py-2">加载更早的对话…</p>
          ) : null}
          {!stream.loading && !stream.loadingOlder && stream.hasOlder ? (
            <button
              type="button"
              className="text-xs text-muted-foreground underline-offset-2 hover:underline py-1"
              onClick={() => {
                const viewport = viewportOf();
                if (viewport && !prependFromRef.current) {
                  const before = { height: viewport.scrollHeight, top: viewport.scrollTop };
                  prependFromRef.current = before;
                  void loadOlder().then((n) => {
                    if (n === 0 && prependFromRef.current === before) prependFromRef.current = null;
                  });
                }
              }}
            >
              更早的对话已折叠，上拉或点此展开
            </button>
          ) : null}

          {!stream.loading && stream.sections.length === 0 ? (
            <p className="text-xs text-muted-foreground italic py-2">暂无消息</p>
          ) : null}

          {stream.sections.map((section) => (
            <TurnGroup
              key={section.key}
              sceneAtStart={section.sceneAtStart}
              sceneShiftAtStart={section.sceneShiftAtStart}
              runs={section.runs}
              perspectiveCharacterId={perspective.selected}
              visibilityMap={visibility.map}
              activeSpeakerId={stream.typingCharacterId}
              avatars={avatars}
              positions={positions}
              sessionId={sessionId}
              userId={userEntry?.[0] ?? null}
              userName={userEntry?.[1] ?? null}
              onAvatarClick={onOpenCharacter}
              actions={actions}
              notesAfter={anchoredNotes.byMessage}
            />
          ))}

          {/* 运行时状态行：进程自己打印的，不是任何角色说的话。
              独立成行、居中、小字 —— 混进角色正文里会被读成台词。
              回执类（移动成功、跟到了、世界变化：…）钉在到达时的那条消息之后，
              由 TurnGroup 画；这里只剩没地方钉的，和「世界正在变化」这条
              进行中提示 —— 它说的是此刻，留在最下面。 */}
          {anchoredNotes.floating.map((note) =>
            note.text === WORLD_CHANGING_NOTE ? (
              //  结算进行中：一行带微光的字加计时，说明世界在动、没卡住。
              <SettlingNote key={note.id} text={note.text} />
            ) : (
              <RuntimeNoteLine key={note.id} text={note.text} />
            ),
          )}

          {worldNotes.notes.map((note) => (
            <div
              key={note.id}
              className="w-full max-w-[680px] flex items-center gap-2 py-1 font-serif text-xs italic text-muted-foreground"
            >
              <span className="not-italic">⟡</span>
              <span>
                {note.characterName} · {note.description}
              </span>
              <span className="ml-auto not-italic text-micro">
                {new Date(note.at).toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit" })}
              </span>
            </div>
          ))}

          {/* 导演 LLM 在决定下一位发言：与待处理栏同一盏呼吸灯。 */}
          <DirectorIndicator hidden={Boolean(stream.typingCharacterName)} />

          {/* 正在输入：只对 speaker-change 选中的那一个角色。 */}
          {stream.typingCharacterName ? (
            <TypingIndicator
              characterName={stream.typingCharacterName}
              avatarUrl={
                stream.typingCharacterId ? avatars?.[stream.typingCharacterId] ?? null : null
              }
              position={
                stream.typingCharacterId ? positions?.[stream.typingCharacterId] ?? null : null
              }
              phase={stream.typingPhase}
            />
          ) : null}

          {canReplay ? (
            <ReplayActions
              onContinue={() => void stream.runCommand("/continue")}
              unanswered={lastRoundUnanswered}
              onRewrite={() => {
                if (lastRoundUnanswered) {
                  // 原样重跑这一轮：用户那句话已经在库里，后端 /retry 拿它重新要回答。
                  void stream.runCommand("/retry");
                  return;
                }
                if (!lastReply?.turn_id) return;
                setRetryTarget({
                  turnId: lastReply.turn_id,
                  speaker: lastReply.characterName ?? "角色",
                  text: lastReply.text,
                });
              }}
              rewriteEnabled={canRewrite}
            />
          ) : null}

          <div ref={bottomRef} />
        </div>
      </ScrollArea>
      {tts.playing ? (
        <button
          type="button"
          data-slot="tts-playing"
          onClick={tts.stop}
          className="dio-enter absolute bottom-3 right-3 flex items-center gap-1.5 rounded-full border border-border bg-popover/95 px-3.5 py-2 text-sm shadow-md"
          aria-label="停止朗读"
        >
          <Volume2 className={`size-4 text-primary ${tts.playing.loading ? "animate-pulse" : ""}`} />
          <span className="max-w-40 truncate">
            {tts.playing.loading ? `正在合成 · ${tts.playing.speaker}` : `朗读中 · ${tts.playing.speaker}`}
          </span>
          <X className="size-4 text-muted-foreground" />
        </button>
      ) : null}
      {hint ? (
        <button
          type="button"
          data-slot="select-to-here"
          onClick={selectToHere}
          className="dio-enter absolute bottom-3 left-3 flex items-center gap-1.5 rounded-full border border-border bg-popover/95 px-3.5 py-2 text-sm text-primary shadow-md"
        >
          {hint.direction === "up" ? <ArrowUp className="size-4" /> : <ArrowDown className="size-4" />}
          选择到这里
        </button>
      ) : null}
      </div>

      {retryTarget && sessionId ? (
        <RetryPanel
          sessionId={sessionId}
          target={retryTarget}
          speakers={speakerChoices(placements ?? [])}
          onClose={() => setRetryTarget(null)}
          onReplaced={() => {
            // 历史变了：旧的那一行不再是当前版本，界面必须重读，否则屏幕上还是
            // 那句已经被换掉的话。
            void stream.reload();
          }}
        />
      ) : null}

      {menu ? (
        <MessageMenu
          point={menu.point}
          canEdit={!stream.generating && (menu.message.role === "user" || menu.message.role === "character")}
          onCopy={() => void copyMessages([menu.message])}
          onEdit={() => {
            const m = menu.message;
            if (!m.turn_id) return;
            //  编辑与重新生成合成一个入口，复用「重写最后一句」那个面板。
            setRetryTarget({
              turnId: m.turn_id,
              speaker: speakerLabel(m),
              speakerId: m.character_id ?? undefined,
              text: m.text,
              role: m.role === "user" ? "user" : "character",
            });
          }}
          onSelect={() => {
            setSelected(new Set(menu.message.turn_id ? [menu.message.turn_id] : []));
            setAnchor(menu.message.turn_id ?? null);
          }}
          onRewind={(() => {
            const after = messagesAfter(stream.messages, menu.message);
            if (stream.generating || after.length === 0) return undefined;
            return () => {
              setSelected(new Set(after));
              setAnchor(null);
              setRewinding(true);
              setConfirmDelete(true);
            };
          })()}
          onSpeak={
            tts.status?.enabled && menu.message.role === "character" && menu.message.character_id
              ? () => {
                  if (tts.playing?.messageId === menu.message.id) tts.stop();
                  else tts.play(menu.message, speakerLabel(menu.message));
                }
              : undefined
          }
          speaking={tts.playing?.messageId === menu.message.id}
          onClose={() => setMenu(null)}
        />
      ) : null}


      {selected ? (
        <div
          data-slot="selection-bar"
          className="dio-enter flex items-center gap-2 overflow-x-auto border-t border-border px-6 py-2 text-sm"
        >
          {/* 计数不收缩不换行：中文 min-content 是单字宽，被按钮一挤就竖排。 */}
          <span className="shrink-0 whitespace-nowrap text-muted-foreground">
            {selectedTurnsCopy(selected.size)}
          </span>
          <Button
            size="sm"
            variant="outline"
            className="shrink-0"
            disabled={selectedMessages.length === 0}
            onClick={() => void copyMessages(selectedMessages)}
          >
            复制所选
          </Button>
          {sessionId ? (
            <Button
              size="sm"
              variant="outline"
              className="shrink-0"
              disabled={selectedMessages.length === 0}
              onClick={() =>
                setChapterTurns(
                  selectedMessages.map((m) => m.turn_id).filter((id): id is string => Boolean(id)),
                )
              }
            >
              建章节
            </Button>
          ) : null}
          {sessionId ? (
            <Button
              size="sm"
              variant="outline"
              className="shrink-0"
              disabled={selectedMessages.length === 0 || stream.generating || deleting}
              onClick={() => setConfirmDelete(true)}
            >
              删除
            </Button>
          ) : null}
          {/* 退出多选：红色叉，不占文字宽——四个文字按钮在手机上一行放不下，
              它排最后总是先被挤出去。语义是「关闭」，红叉足够，读屏看 aria-label。 */}
          <Button
            size="sm"
            variant="ghost"
            className="shrink-0 text-destructive hover:text-destructive"
            aria-label="退出多选"
            title="退出多选"
            onClick={() => setSelected(null)}
          >
            <X className="size-4" />
          </Button>
        </div>
      ) : null}

      {confirmDelete && selected && sessionId ? (
        <AlertDialog
          open
          onOpenChange={(open) => {
            if (open) return;
            setConfirmDelete(false);
            if (rewinding) {
              setRewinding(false);
              setSelected(null);
            }
          }}
        >
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>
                {rewinding
                  ? "撤回到此句：删除其后的 " + selectedMessages.length + " 条消息"
                  : "删除所选的 " + selectedMessages.length + " 条消息"}
              </AlertDialogTitle>
              <AlertDialogDescription>{deleteConfirmCopy(retractMode)}</AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel>取消</AlertDialogCancel>
              <AlertDialogAction onClick={() => void runDelete()}>删除</AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      ) : null}

      {chapterTurns && sessionId ? (
        <CreateChapterDialog
          sessionId={sessionId}
          turnIds={chapterTurns}
          onClose={() => setChapterTurns(null)}
          onCreated={(made) => {
            setChapterTurns(null);
            setSelected(null);
            toast.success(`已建「${made.title}」，收进世界管理的故事书`);
            setSummaryChapter(made);
          }}
        />
      ) : null}
      {summaryChapter ? (
        <SummaryDialog
          chapter={summaryChapter}
          prefill
          onClose={() => setSummaryChapter(null)}
          onSaved={() => setSummaryChapter(null)}
        />
      ) : null}

      {heldProposal && onOpenProposals ? (
        <div
          data-slot="card-proposal-pause"
          className="flex items-center justify-end border-t border-border px-6 py-2"
        >
          {/* 原因写在输入框下方，这里只给出口：同一句不出现两遍。 */}
          <button
            type="button"
            className="rounded-md border border-border px-2 py-1 text-xs"
            onClick={onOpenProposals}
          >
            查看提案
          </button>
        </div>
      ) : null}

      <Composer
        onSend={stream.send}
        disabled={disabled}
        disabledReason={disabledReason}
        generating={stream.generating}
        onStop={disabled ? undefined : cancelChatRound}
        onDraft={disabled ? undefined : stream.requestDraft}
        draftKey={stream.messages[stream.messages.length - 1]?.id ?? null}
        onStageImage={disabled ? undefined : stream.stagePicture}
        sessionId={sessionId}
        roster={roster}
        avatars={avatars}
      />
    </div>
  );
}

/**
 * 整轮说完之后的两个动作。
 *
 * 单独一个组件而不是内联两段 JSX：它要能被单独渲染出来看（这台机器上截图核对
 * 图标形状与间距就是这么做的），而叙事流整块挂上去需要会话、事件、历史三样都齐。
 *
 * 两个都是**图标按钮**，不放文字：它们出现在每一轮回复的正下方，带字会让叙事流
 * 末尾长出两个按钮条；名字在 `aria-label` 与 `title` 里。
 */
export function ReplayActions({
  onContinue,
  onRewrite,
  rewriteEnabled = true,
  unanswered = false,
}: {
  onContinue: () => void;
  onRewrite: () => void;
  /** 最近一轮没有台词：按钮改为重新生成这一轮。 */
  unanswered?: boolean;
  /** 没有可改的台词时那颗按钮只是摆着，点下去不会有反应 —— 那时置灰。 */
  rewriteEnabled?: boolean;
}) {
  // 与正文同一列：叙事流那列的每一项都是 `max-w-[680px] w-full`，这里跟上才
  // 靠左对齐到正文。父容器是 `items-center`，少了 w-full 就会缩成内容宽度、
  // 被居中 —— 居左是 owner 明确要求的（2026-12-02）。
  return (
    <div
      data-slot="replay-actions"
      className="flex w-full max-w-[680px] items-center gap-0.5 text-foreground/70"
    >
      <button
        type="button"
        aria-label="继续回复"
        title="继续回复：不新增发言，让角色接着往下说"
        onClick={onContinue}
        className="rounded-md p-2 transition-colors hover:bg-accent hover:text-foreground"
      >
        <ChevronsRight className="h-4 w-4" data-testid="continue-icon" />
      </button>
      <button
        type="button"
        aria-label={unanswered ? "重新生成回复" : "修改这句台词"}
        title={
          unanswered
            ? "重新生成回复：最近一次没有拿到回复，用同一句话再要一次"
            : "修改这句台词：手改文字，或挑一句模型候选重新生成（用户回合不变）"
        }
        onClick={onRewrite}
        disabled={!rewriteEnabled}
        className="rounded-md p-2 transition-colors hover:bg-accent hover:text-foreground disabled:pointer-events-none disabled:opacity-40"
      >
        <RotateCcw className="h-4 w-4" data-testid="retry-icon" />
      </button>
    </div>
  );
}

/** 「世界正在变化」：文字上扫过一道光，后面跟已用秒数。 */
function SettlingNote({ text }: { text: string }) {
  const seconds = useElapsedSeconds(true);
  return (
    <div
      role="status"
      data-testid="settling-note"
      className="w-full max-w-[680px] flex items-center justify-center gap-2 py-1 font-serif text-caption italic text-muted-foreground select-none"
    >
      <span className="dio-shimmer-text">{text}</span>
      <span className="not-italic tabular-nums text-micro opacity-70">{formatElapsed(seconds)}</span>
    </div>
  );
}

/** 「撤回到此句」：此句之后的全部发言（只认有 id 的用户与角色发言）。 */
function messagesAfter(messages: Message[], from: Message): string[] {
  const at = messages.findIndex((m) => m.id === from.id);
  if (at < 0) return [];
  return messages
    .slice(at + 1)
    .filter((m) => Boolean(m.turn_id) && (m.role === "user" || m.role === "character"))
    .map((m) => m.turn_id as string);
}
