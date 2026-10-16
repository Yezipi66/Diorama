/**
 * 一条叙事消息。历史（get_session_history）和实时（chat-output 事件）
 * 都用这一个类型，不再有第二份拷贝。
 */
export interface Message {
  id: string;
  /** 所属轮次；实时消息在 @turn 到达前可能还没有。 */
  turn_id?: string;
  role: "user" | "character" | "system";
  text: string;
  /** 说话角色 id（char_xxx）；用户消息为 null。 */
  character_id?: string | null;
  /** 说话角色名，形如「云锦 (char_001)」；用户消息为 null。 */
  characterName?: string;
  timestamp: number;
}
