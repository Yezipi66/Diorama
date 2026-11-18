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
  /**
   * 这条消息落下时记录的地点，形如「冥界/渡口/石阶」。
   *
   * 空串在转换时变成 undefined：说不出地点不是「地点为空」，不该参与换场判断。
   */
  scene?: string;
  timestamp: number;
}
