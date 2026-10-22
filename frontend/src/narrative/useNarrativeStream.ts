import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { getSessionHistory, groupTurns, sendMessage } from "../api";
import { buildStreamSections } from "./mergeSpeakerRuns";
import type { Message } from "../types/Message";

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

/**
 * 叙事流的数据层：历史、分组、实时消息、正在输入。
 *
 * 窗口不一致的处理：group_turns 的分组结构为准，用 turn_id join 历史。
 * join 不上的消息进「未分组」尾组，组头留空 —— 不丢也不编。
 */

export interface TurnGroupData {
  groupId: string;
  sceneAtStart: string;
  messages: Message[];
}

interface TurnGroupDto {
  group_id: string;
  user_turn_id: string | null;
  turn_ids: string[];
  scene_at_start: string;
  reply_count: number;
  round_index: number;
}

export function useNarrativeStream(
  sessionId: string | null,
  running: boolean | null = null,
  roster: Record<string, string> = {},
  onSessionLost?: () => void,
) {
  const [messages, setMessages] = useState<Message[]>([]);
  const [groups, setGroups] = useState<TurnGroupDto[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** 正在输入的角色 id。speaker-change 设，chat-output 或换人时清。 */
  const [typingCharacterId, setTypingCharacterId] = useState<string | null>(null);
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
  const [runtimeNoteMap, setRuntimeNoteMap] = useState<Map<string, string>>(new Map());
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
  const reload = useCallback(async () => {
    if (!sessionId) return;
    setLoading(true);
    setError(null);
    // 运行时行不进数据库，换会话/重载历史时必须清掉上一批。
    setRuntimeNoteMap(new Map());
    try {
      const [history, groupDtos] = await Promise.all([
        getSessionHistory(sessionId),
        groupTurns(sessionId, 50) as Promise<TurnGroupDto[]>,
      ]);
      setMessages(history);
      setGroups(groupDtos ?? []);
    } catch (e) {
      // 读历史失败**不影响发送**：会话是真的在跑，只是还没话说。
      // 把错误显示出来，别顺手把输入框也锁了 —— 那正是上一版的毛病。
      setError(`加载叙事失败：${String(e)}`);
    } finally {
      setLoading(false);
    }
  }, [sessionId]);

  useEffect(() => {
    void reload();
  }, [reload]);

  // ── 收到新消息（chat-output 事件）──
  const appendOutput = useCallback(
    (characterName: string, text: string, turnId: string | null, speakerId: string | null) => {
      nextIdRef.current += 1;
      const id = `live_${nextIdRef.current}`;
      setMessages((prev) => [
        ...prev,
        {
          id,
          turn_id: turnId ?? undefined,
          role: "character",
          text,
          character_id: speakerId,
          characterName,
          timestamp: Date.now(),
        },
      ]);
      // 该角色说完了，思考点清除。按 speaker_id 对齐 —— 名字不带 id 后缀，
      // 从名字解析 id 会落空，悬挂的思考点就永远不清。
      setTypingCharacterId((current) => {
        if (current == null) return null;
        return speakerId != null && speakerId === current ? null : current;
      });
    },
    [],
  );

  // ── 轮到谁说话（speaker-change 事件）──
  const setSpeaker = useCallback((characterId: string) => {
    // 换人时上一个思考点必然清除，不留悬挂。
    setTypingCharacterId(characterId);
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
      setRuntimeNoteMap((prev) => {
        const next = new Map(prev);
        next.set(text, text);
        return next;
      });
    },
    [reload],
  );

  // ── 发送 ──
  const send = useCallback(
    async (text: string) => {
      try {
        await sendMessage(text);
        nextIdRef.current += 1;
        setMessages((prev) => [
          ...prev,
          {
            id: `user_${nextIdRef.current}`,
            role: "user",
            text,
            character_id: null,
            characterName: undefined,
            timestamp: Date.now(),
          },
        ]);
      } catch (e) {
        const message = String(e);
        // 后端说没有对话在跑 —— 这是后端的判断，比前端的派生值更权威，
        // 让 App 去重新问一次状态，而不是在这一层再造一个会过期的标记。
        if (message.includes("No active chat session")) {
          setError("当前没有进行中的对话，先开始一个故事再发送。");
          onSessionLost?.();
          return;
        }
        setError(`发送失败：${message}`);
      }
    },
    [onSessionLost],
  );

  // ── 分组 join ──
  const grouped = useMemo<TurnGroupData[]>(() => {
    if (groups.length === 0) {
      // 没有分组数据时，整段作为一组渲染（组头留空）。
      return messages.length > 0
        ? [{ groupId: "__ungrouped__", sceneAtStart: "", messages }]
        : [];
    }

    const byTurnId = new Map<string, Message[]>();
    for (const m of messages) {
      const key = m.turn_id ?? "__no_turn__";
      const list = byTurnId.get(key);
      if (list) list.push(m);
      else byTurnId.set(key, [m]);
    }

    const consumed = new Set<string>();
    const result: TurnGroupData[] = groups.map((g) => {
      const ids = [g.user_turn_id, ...g.turn_ids].filter(
        (id): id is string => typeof id === "string" && id.length > 0,
      );
      const msgs: Message[] = [];
      for (const id of ids) {
        const found = byTurnId.get(id);
        if (found) {
          msgs.push(...found);
          consumed.add(id);
        }
      }
      return { groupId: g.group_id, sceneAtStart: g.scene_at_start ?? "", messages: msgs };
    });

    // join 不上的消息进未分组尾组，不丢也不编组头。
    const leftovers: Message[] = [];
    for (const [key, list] of byTurnId) {
      if (!consumed.has(key)) leftovers.push(...list);
    }
    if (leftovers.length > 0) {
      result.push({ groupId: "__ungrouped__", sceneAtStart: "", messages: leftovers });
    }

    return result;
  }, [groups, messages]);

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
    () => Array.from(runtimeNoteMap.values()).map((text) => ({ id: text, text })),
    [runtimeNoteMap],
  );

  return {
    messages,
    grouped,
    sections,
    loading,
    error,
    typingCharacterId,
    typingCharacterName,
    runtimeNotes,
    noSession,
    reload,
    appendOutput,
    appendNote,
    setSpeaker,
    send,
    setError,
  };
}
