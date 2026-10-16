import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { getSessionHistory, groupTurns, sendMessage } from "../api";
import type { Message } from "../types/Message";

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

export function useNarrativeStream(sessionId: string | null, running: boolean | null = null) {
  const [messages, setMessages] = useState<Message[]>([]);
  const [groups, setGroups] = useState<TurnGroupDto[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** 正在输入的角色 id。speaker-change 设，chat-output 或换人时清。 */
  const [typingCharacterId, setTypingCharacterId] = useState<string | null>(null);
  /** 后端没有对话在跑。 */
  const [noSession, setNoSession] = useState(false);
  const nextIdRef = useRef(0);

  // ── 加载历史 + 分组 ──
  const reload = useCallback(async () => {
    if (!sessionId) return;
    setLoading(true);
    setError(null);
    try {
      const [history, groupDtos] = await Promise.all([
        getSessionHistory(sessionId),
        groupTurns(sessionId, 50) as Promise<TurnGroupDto[]>,
      ]);
      setMessages(history);
      setGroups(groupDtos ?? []);
      setNoSession(false);
    } catch (e) {
      setError(`加载叙事失败：${String(e)}`);
    } finally {
      setLoading(false);
    }
  }, [sessionId]);

  useEffect(() => {
    void reload();
  }, [reload]);

  // 后端明确说没在跑 —— 输入框禁用，不等 send 失败才发现。
  useEffect(() => {
    if (running === false) setNoSession(true);
  }, [running]);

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

  // ── 发送 ──
  const send = useCallback(async (text: string) => {
    setNoSession(false);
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
      // 后端没有对话在跑 —— 切禁用并说明。
      if (message.includes("No active chat session")) {
        setNoSession(true);
        setError("当前没有进行中的对话，先开始一个故事再发送。");
        return;
      }
      setError(`发送失败：${message}`);
    }
  }, []);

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

  // 思考点要显示名字和头像，但 speaker-change 只给 id。
  // 名字从该角色最近的一条消息里取 —— 不在前端维护第二份名册。
  const typingCharacterName = useMemo(() => {
    if (typingCharacterId == null) return null;
    for (let i = messages.length - 1; i >= 0; i -= 1) {
      const m = messages[i];
      if (m.character_id === typingCharacterId && m.characterName) {
        return m.characterName;
      }
    }
    return null;
  }, [typingCharacterId, messages]);

  return {
    messages,
    grouped,
    loading,
    error,
    typingCharacterId,
    typingCharacterName,
    noSession,
    reload,
    appendOutput,
    setSpeaker,
    send,
    setError,
  };
}