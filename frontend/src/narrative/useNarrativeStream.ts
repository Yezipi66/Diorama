import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  attachmentLine,
  draftUserReplies,
  getSessionHistoryPage,
  groupTurns,
  sendMessage,
  stageImage,
  NO_ACTIVE_SESSION,
  type StagedImageDto,
  versionPositions,
} from "../api";
import { buildStreamSections } from "./mergeSpeakerRuns";
import { joinTurnGroups, type TurnGroupData, type TurnGroupDto } from "./joinTurnGroups";
import type { Message } from "../types/Message";
import type { SpeakerPhaseEvent } from "../types/TauriEvents";
import { phaseView, type PhaseView } from "./phase";
import { isNoticeCommand } from "./slash/notice";

/**
 * 问题 3：结算落地的「结束」信号后缀。
 *
 * 与后端 `dio_app::chat::WORLD_CHANGING_DONE_SUFFIX` **同一字面值**（两边
 * 各自钉测试）：后端写 `@note …世界正在变化...（已结算）`，前端按此后缀
 * 认出结束信号、删掉同正文的进行中记录。用后缀而不是第二句中文 —— 后缀是
 * 结构，正文相同才对得上号，信号自己不显示。
 */
export const WORLD_CHANGING_DONE_SUFFIX = "（已结算）";

/**
 * 与后端 `dio_app::chat::WORLD_CHANGED_PREFIX` 同一字面值：结算落地且世界确实
 * 变了时的那一行（「⟡ 世界变化：林夏 受伤」）。
 */
export const WORLD_CHANGED_PREFIX = "⟡ 世界变化：";

/** 世界变化回执停留多久（毫秒）。 */
export const WORLD_CHANGED_LINGER_MS = 8000;

/** 与后端 `WORLD_CHANGING_NOTE` 同一字面值：结算进行中的那一行。 */
export const WORLD_CHANGING_NOTE = "…世界正在变化...";

/**
 * 「对话历史变了」的标记 —— 撤回 / 重发 / 改写之后后端发的那条 note。
 *
 * 与后端 `dio_app::chat::HISTORY_CHANGED_NOTE` **同一字面值**（两边各自
 * 钉测试）：后端写 `@note history-changed`，前端认出它就**重新读一次历史**。
 *
 * # 为什么重读一次历史，而不是「删掉指定的那几行」
 *
 * 因为后端已经知道哪些行作废了：`recent_turns` 过滤 `superseded_by` 非空的
 * 行（`crates/dio_store/src/sqlite/transcript.rs`）。重读一次，作废的旧行
 * 自然就不在结果里。
 *
 * **前端不再自己算「哪些行该删」** —— 那份清单会跟后端的过滤规则分叉，
 * 分叉的后果是「界面说删了、库里还在」或者反过来。真相只有一份。
 *
 * # 为什么必须有这个信号
 *
 * 所有者原话：「`/retry` 完你的前端还是显示了上一轮，OOC 就是 OOC 了，
 * 不能把问题藏起来」。
 *
 * 界面是「只往后加」的（`appendOutput` 只 append），而 `reload()` 只在
 * `sessionId` 变化时跑 —— 所以撤回之后没有任何路径会重读历史，旧行就一直
 * 挂在屏幕上。
 */
export const HISTORY_CHANGED_NOTE = "history-changed";

/** 历史一页的用户发言句数：进世界先给这么多，往上翻一次再加这么多。 */
export const HISTORY_PAGE_ROUNDS = 20;

/**
 * 叙事流的数据层：历史、分组、实时消息、正在输入。
 *
 * 窗口不一致的处理见 `joinTurnGroups`：分组为准，用 turn_id join 历史，
 * join 不上的消息按到达顺序进「未分组」尾组。
 */

export type { TurnGroupData };

/** 一条运行时状态行与它钉住的位置（到达时最后一条消息的 id；没有则为 null）。 */
interface RuntimeNoteEntry {
  text: string;
  afterId: string | null;
}

export function useNarrativeStream(
  sessionId: string | null,
  running: boolean | null = null,
  roster: Record<string, string> = {},
  onSessionLost?: () => void,
) {
  const [messages, setMessages] = useState<Message[]>([]);
  useEffect(() => {
    messagesRef.current = messages;
  }, [messages]);
  const [groups, setGroups] = useState<TurnGroupDto[]>([]);
  /** 有不止一个版本的当前行：turn_id → [第几版, 共几版]。 */
  const [versions, setVersions] = useState<Map<string, [number, number]>>(new Map());
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** 正在输入的角色 id。speaker-change 设，chat-output 或换人时清。 */
  const [typingCharacterId, setTypingCharacterId] = useState<string | null>(null);
  /** 正在输入的那位回答到哪一步（speaker-phase）。换人或说完就清。 */
  const [typingPhase, setTypingPhase] = useState<PhaseView | null>(null);
  /**
   * 这一回合正在被回答（#47）。
   *
   * 来自后端的 `chat-busy`，不是从前端事件推的 —— 见
   * `types/TauriEvents.ts` 里 `ChatBusyEvent` 的说明。
   */
  const [generating, setGenerating] = useState(false);
  /**
   * 有一条命令（`/continue`、`/retry`）正在路上。
   *
   * 与 `generating` 分开：`@busy` 是后端说「这一轮在回答」，而命令从发出去到
   * 后端认领之间有一段空档 —— 那段时间里按钮还是可点的，连点两次就是两轮。
   */
  const [commanding, setCommanding] = useState(false);
  /**
   * 运行时状态行（`chat-note`）：`…世界正在变化...` 这类进程自己打印的行。
   *
   * **按 key 存（Map），不是数组** —— key 就是正文本身。结算**落地**时后端
   * 会发一条正文加了 [`WORLD_CHANGING_DONE_SUFFIX`] 后缀的结束信号，收到
   * 就把同正文的那条删掉、信号自己不显示（所有者：「变化完这条消息就应该
   * 完全不存在」）；同一正文的重复开始信号也只占一条，不会越积越多。
   *
   * 只存在于实时流里 —— 它们不进数据库，所以重新加载历史时清空，不能把上
   * 一个会话的行留在新会话的时间线上。
   */
  const [runtimeNoteMap, setRuntimeNoteMap] = useState<Map<string, RuntimeNoteEntry>>(new Map());
  /**
   * 状态行到达时最后一条（已说完的）消息：行就钉在这条之后显示。
   *
   * 以前状态行一律画在全部消息下面，于是「移动成功」这种回执排在随后几位
   * 角色的回复之后，看起来像是说完话才动的（所有者 2026-12-26）。钉住到达
   * 那一刻的位置，后来的回复就排在它下面，顺序和发生的顺序一致。
   */
  const messagesRef = useRef<Message[]>([]);
  const nextIdRef = useRef(0);

  /**
   * 输入框是否禁用。**派生，不是 state。**
   *
   * 之前这里是一个 `noSession` state：挂载时 `running === false` 就置 true，
   * 之后再没有任何代码把它改回 false —— 只有 `reload()` 成功才清，而
   * `reload()` 在 `!sessionId` 时直接 return、新会话读历史报错时也不清。
   * 于是一次「没有对话」就把输入框永久锁死，即使后来真的开了局。
   *
   * 现在它只是 `running` 和 `sessionId` 的函数：后端说在跑、且说得出是哪个
   * 会话，就能发。两者任一不成立就禁用，不存第二份会过期的状态。
   */
  const noSession = running !== true || !sessionId;

  // ── 加载历史 + 分组 ──
  //
  // 按**用户发言**分页：进世界取最近 HISTORY_PAGE_ROUNDS 句用户发言及其后的全部行，
  // 往上翻到顶再取更早的一页（`loadOlder`）。已经翻出来的页数记在 roundsRef，
  // 「对话变了」重读时照这个数取，不把用户翻到的地方收回去。
  const [hasOlder, setHasOlder] = useState(false);
  const [loadingOlder, setLoadingOlder] = useState(false);
  const roundsRef = useRef(HISTORY_PAGE_ROUNDS);
  const firstSeqRef = useRef<number | null>(null);
  const olderBusyRef = useRef(false);

  const refreshGroups = useCallback(async (sid: string) => {
    // 分组要盖住已经载入的每一轮：多取一组给开场白前后的边界。
    const dtos = (await groupTurns(sid, roundsRef.current + 1)) as TurnGroupDto[];
    setGroups(dtos ?? []);
  }, []);

  const reload = useCallback(async () => {
    if (!sessionId) return;
    setLoading(true);
    setError(null);
    // 运行时行不进数据库，换会话/重载历史时必须清掉上一批。
    setRuntimeNoteMap(new Map());
    try {
      const page = await getSessionHistoryPage(sessionId, null, roundsRef.current);
      setMessages(page.messages);
      setHasOlder(page.hasMore);
      firstSeqRef.current = page.firstSeq;
      await refreshGroups(sessionId);
      //  版本信息读不到不影响看对话：只是不画「‹ 2/3 ›」。
      setVersions(await versionPositions(sessionId).catch(() => new Map()));
    } catch (e) {
      // 读历史失败**不影响发送**：会话是真的在跑，只是还没话说。
      // 把错误显示出来，别顺手把输入框也锁了 —— 那正是上一版的毛病。
      setError(`加载叙事失败：${String(e)}`);
    } finally {
      setLoading(false);
    }
  }, [sessionId, refreshGroups]);

  // 换世界：页数回到默认。
  useEffect(() => {
    roundsRef.current = HISTORY_PAGE_ROUNDS;
    firstSeqRef.current = null;
    setHasOlder(false);
  }, [sessionId]);

  /** 往上翻到顶：再取更早的一页，拼在最前面。返回取到的行数。 */
  const loadOlder = useCallback(async (): Promise<number> => {
    if (!sessionId || olderBusyRef.current || !hasOlder || firstSeqRef.current == null) return 0;
    olderBusyRef.current = true;
    setLoadingOlder(true);
    try {
      const page = await getSessionHistoryPage(sessionId, firstSeqRef.current, HISTORY_PAGE_ROUNDS);
      if (page.messages.length > 0) {
        roundsRef.current += HISTORY_PAGE_ROUNDS;
        // 分组先取好，再与新行同一拍落下：分两拍会让视口补偿之后版面再跳一次。
        const dtos = ((await groupTurns(sessionId, roundsRef.current + 1)) as TurnGroupDto[]) ?? [];
        firstSeqRef.current = page.firstSeq;
        setGroups(dtos);
        setMessages((prev) => {
          const seen = new Set(prev.map((m) => m.id));
          return [...page.messages.filter((m) => !seen.has(m.id)), ...prev];
        });
      }
      setHasOlder(page.hasMore);
      return page.messages.length;
    } catch (e) {
      setError(`加载更早的对话失败：${String(e)}`);
      return 0;
    } finally {
      olderBusyRef.current = false;
      setLoadingOlder(false);
    }
  }, [sessionId, hasOlder]);

  useEffect(() => {
    void reload();
  }, [reload]);

  // ── 收到新消息（chat-output 事件）──
  const appendOutput = useCallback(
    (
      characterName: string,
      text: string,
      turnId: string | null,
      speakerId: string | null,
      scene?: string,
    ) => {
      nextIdRef.current += 1;
      const id = `live_${nextIdRef.current}`;
      setMessages((prev) => {
        const hadStreaming = speakerId != null && prev.some(
          (m) => m.streaming && m.character_id === speakerId,
        );
        //  只清**这个说话人**的流式气泡：完成事件到齐的顺序在正常串行下
        //  不会交叠，但重试/降级路径可能让另一条流式还挂着 —— 把它一并清掉
        //  就丢了别人说到一半的话，等它自己的完成事件来替换。
        return [
          ...prev.filter(
            (m) => !(m.streaming && (speakerId == null || m.character_id === speakerId)),
          ),
          {
            id,
            turn_id: turnId ?? undefined,
            role: "character" as const,
            text,
            character_id: speakerId,
            characterName,
            scene: scene ? scene : undefined,
            timestamp: Date.now(),
            alreadyStreamed: hadStreaming || undefined,
          },
        ];
      });
      // 该角色说完了，思考点清除。按 speaker_id 对齐 —— 名字不带 id 后缀，
      // 从名字解析 id 会落空，悬挂的思考点就永远不清。
      setTypingCharacterId((current) => {
        if (current == null) return null;
        if (speakerId != null && speakerId === current) {
          setTypingPhase(null);
          return null;
        }
        return current;
      });
    },
    [],
  );

  /** 收到一段 SSE 增量：同一角色追加到临时消息，reset 丢弃半句。 */
  const appendStream = useCallback(
    (characterId: string, characterName: string, text: string, reset: boolean) => {
      if (reset) {
        setMessages((prev) => prev.filter((m) => !m.streaming));
        return;
      }
      if (!characterId || !text) return;
      setTypingCharacterId((current) => current ?? characterId);
      setMessages((prev) => {
        const existing = prev.find((m) => m.streaming && m.character_id === characterId);
        if (existing) {
          return prev.map((m) => (m === existing ? { ...m, text: m.text + text } : m));
        }
        return [
          ...prev.filter((m) => !m.streaming),
          {
            id: `stream_${characterId}`,
            role: "character" as const,
            text,
            character_id: characterId,
            characterName,
            timestamp: Date.now(),
            streaming: true,
          },
        ];
      });
    },
    [],
  );

  // ── 轮到谁说话（speaker-change 事件）──
  const setSpeaker = useCallback((characterId: string) => {
    // 换人时上一个思考点必然清除，不留悬挂。
    setTypingCharacterId(characterId);
    setTypingPhase(null);
  }, []);

  // ── 回答到哪一步（speaker-phase 事件）──
  //
  // 进度行用「我」写，名字由占位行自己画。
  const setPhase = useCallback(
    (event: SpeakerPhaseEvent) => {
      const view = phaseView(event);
      if (view == null) return;
      setTypingCharacterId((current) => current ?? event.character_id);
      setTypingPhase(view);
    },
    [],
  );

  // ── 这一回合在不在被回答（chat-busy 事件）──
  //
  // 只有后端知道：一轮里可能先一个角色、再另一个角色，中间那段
  // `speaker-change` 是空的，从它推会闪；`chat-output` 也判不出轮末。
  const setBusy = useCallback((busy: boolean) => {
    setGenerating(busy);
    if (!busy) setMessages((prev) => prev.filter((m) => !m.streaming));
  }, []);

  // ── 运行时状态行（chat-note 事件）──
  //
  // 开始信号按正文进 Map（同正文只占一条）；正文以
  // `WORLD_CHANGING_DONE_SUFFIX` 结尾 = 结算落地的**结束信号**：删掉同正文
  // 的那条进行中记录，信号自己不显示 —— 「变化完这条消息就应该完全不存在」。
  const appendNote = useCallback(
    (text: string) => {
      if (text.length === 0) return;
      //  「对话变了」：重读一次历史。作废的旧行由后端过滤掉，前端不自己算
      //  「哪些行该删」—— 那份清单会跟后端的过滤规则分叉。
      if (text === HISTORY_CHANGED_NOTE) {
        void reload();
        return;
      }
      if (text.endsWith(WORLD_CHANGING_DONE_SUFFIX)) {
        const base = text.slice(0, -WORLD_CHANGING_DONE_SUFFIX.length);
        setRuntimeNoteMap((prev) => {
          if (!prev.has(base)) return prev;
          const next = new Map(prev);
          next.delete(base);
          return next;
        });
        return;
      }
      const anchor = [...messagesRef.current].reverse().find((m) => !m.streaming)?.id ?? null;
      setRuntimeNoteMap((prev) => {
        const next = new Map(prev);
        //  同正文重复到达（进行中信号再发一次）保留第一次的位置。
        next.set(text, prev.get(text) ?? { text, afterId: anchor });
        return next;
      });
      //  「世界变化：林夏 受伤」是一次落地的回执，不是持续状态：停留几秒后自己淡出。
      if (text.startsWith(WORLD_CHANGED_PREFIX)) {
        setTimeout(() => {
          setRuntimeNoteMap((prev) => {
            if (!prev.has(text)) return prev;
            const next = new Map(prev);
            next.delete(text);
            return next;
          });
        }, WORLD_CHANGED_LINGER_MS);
      }
    },
    [reload],
  );

  // ── 发送 ──
  const send = useCallback(
    async (text: string, images: StagedImageDto[] = []) => {
      try {
        // 声明先行：对话进程按行读，附件行必须在它要挂的那句话**之前**到达。
        // 两行之间不插入任何别的写入 —— 中间插一条命令，图就会挂到别处。
        for (const image of images) {
          await sendMessage(attachmentLine(image));
        }
        await sendMessage(text);
        //  `/as` 代演不是玩家的话：后端按角色台词的协议行回显，画成那个角色的
        //  发言。这里再画一条玩家气泡，屏幕上就会多出一行 `/as …` 原文。
        if (/^\/as(\s|$)/.test(text.trim())) return;
        //  通知类命令（`/move` `/heal` …）也不是玩家的话：回执由后端写成通知小字。
        if (isNoticeCommand(text)) return;
        nextIdRef.current += 1;
        setMessages((prev) => [
          ...prev,
          {
            id: `user_${nextIdRef.current}`,
            role: "user",
            text,
            character_id: null,
            characterName: undefined,
            // 本地先带上附件，缩略图立刻出现；重读历史后由后端给同一份路径。
            attachments: images.length
              ? images.map((image) => ({
                  path: image.path,
                  media_type: image.media_type,
                  width: image.width,
                  height: image.height,
                }))
              : undefined,
            timestamp: Date.now(),
          },
        ]);
      } catch (e) {
        const message = String(e);
        // 后端说没有对话在跑 —— 这是后端的判断，比前端的派生值更权威，
        // 让 App 去重新问一次状态，而不是在这一层再造一个会过期的标记。
        if (message.includes(NO_ACTIVE_SESSION)) {
          setError("还没有进入世界。新建或进入一个世界后再发送。");
          onSessionLost?.();
          return;
        }
        setError(`发送失败：${message}`);
      }
    },
    [onSessionLost],
  );

  // ── 命令（不是发言）──
  //
  // 「继续回复」与「重新回复」都是后端已有的命令，走同一条 stdin 通道。
  // **不在消息里留自己那行**：`/continue` 不是用户说的话，把它当成一条用户
  // 消息画出来，等于让记录说他打了这三个字 —— 而那一轮的上下文里根本没有它。
  const runCommand = useCallback(async (line: string) => {
    setCommanding(true);
    try {
      await sendMessage(line);
    } catch (e) {
      const message = String(e);
      if (message.includes(NO_ACTIVE_SESSION)) {
        setError("还没有进入世界。新建或进入一个世界后再发送。");
        onSessionLost?.();
        return;
      }
      setError(`命令没有送达：${message}`);
    } finally {
      setCommanding(false);
    }
  }, [onSessionLost]);

  /**
   * 「帮我回复」：拿到一句话交给输入框。
   *
   * 失败在这里变成 `error` 横幅，并返回空串 —— 输入框不该被塞进一句错误信息，
   * 也不该被清空。
   */
  const requestDraft = useCallback(async (): Promise<string[]> => {
    if (!sessionId) return [];
    try {
      return await draftUserReplies(sessionId);
    } catch (e) {
      setError(`帮我回复失败：${String(e)}`);
      return [];
    }
  }, [sessionId]);

  /**
   * 贴图：读文件 → 交给后端落盘 → 拿到路径与尺寸。
   *
   * 失败抛出，由 Composer 显示：图没存下来时**不能**假装它在那儿 —— 用户会以为
   * 模型看到了。尺寸在这里读（`createImageBitmap`），后端不解码图片。
   */
  const stagePicture = useCallback(
    async (file: File): Promise<StagedImageDto> => {
      if (!sessionId) throw new Error("还没有进入世界");
      const mediaType = file.type || "image/png";
      const buffer = await file.arrayBuffer();
      const base64 = await new Promise<string>((resolve, reject) => {
        const reader = new FileReader();
        reader.onerror = () => reject(new Error("读取文件失败"));
        reader.onload = () => {
          const result = String(reader.result ?? "");
          const comma = result.indexOf(",");
          resolve(comma >= 0 ? result.slice(comma + 1) : result);
        };
        reader.readAsDataURL(new Blob([buffer], { type: mediaType }));
      });
      // 尺寸读不出来不该拦着发送：0 只是「不知道」，后端字段本来也允许。
      const size = await new Promise<{ width: number; height: number }>((resolve) => {
        const image = new Image();
        image.onload = () => resolve({ width: image.naturalWidth, height: image.naturalHeight });
        image.onerror = () => resolve({ width: 0, height: 0 });
        image.src = `data:${mediaType};base64,${base64}`;
      });
      return stageImage(sessionId, base64, mediaType, size.width, size.height);
    },
    [sessionId],
  );

  // ── 分组 join ──（尾组按到达顺序，见 joinTurnGroups / #46）
  const grouped = useMemo<TurnGroupData[]>(
    () => joinTurnGroups(messages, groups),
    [groups, messages],
  );

  // 渲染节：一个角色的连续发言**跨节**也只画一个名牌。
  //
  // 分组（`grouped`）是组织信息：实时流里它可能是一份中途快照（开局时查一次，
  // 那时第一条回复已经落库），于是同一段连续发言被切成「有名分的节」和「未分组
  // 尾节」—— 界面上就是两个名牌。谁在连续说话只看说话人，见 `buildStreamSections`。
  const sections = useMemo(() => buildStreamSections(grouped), [grouped]);

  // 思考点要显示名字，但 speaker-change 只给 id。
  // 名字来自真实名册（get_chat_status 的 roster）—— 不是消息回溯：
  // 开局第一个发言者还没说过话，回溯不到，思考点会整个不显示。
  const typingCharacterName = useMemo(() => {
    if (typingCharacterId == null) return null;
    return roster[typingCharacterId] ?? null;
  }, [typingCharacterId, roster]);

  // 运行时状态行的渲染视图：从按 key 的 Map 派生，插入序即到达序，
  // id 用正文本身（稳定，React key 不会因重新计数而错位）。
  const runtimeNotes = useMemo(
    () => Array.from(runtimeNoteMap.values()).map((note) => ({ id: note.text, text: note.text, afterId: note.afterId })),
    [runtimeNoteMap],
  );

  return {
    versions,
    messages,
    grouped,
    sections,
    loading,
    hasOlder,
    loadingOlder,
    loadOlder,
    error,
    typingCharacterId,
    generating,
    commanding,
    typingCharacterName,
    typingPhase,
    runtimeNotes,
    noSession,
    reload,
    appendOutput,
    appendStream,
    appendNote,
    setSpeaker,
    setPhase,
    setBusy,
    send,
    stagePicture,
    runCommand,
    requestDraft,
    setError,
  };
}
