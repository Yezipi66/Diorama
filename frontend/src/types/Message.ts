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
  /** 正在接收 SSE 增量，尚无落库 turn_id。 */
  streaming?: boolean;
  /** 该条已实时显示过增量，落库后的最终事件不再重播打字机。 */
  alreadyStreamed?: boolean;
  /**
   * 这条消息附带的图片。**只有路径**，内容按需读（`readImageDataUrl`）。
   *
   * 一屏十几张图不该在历史 JSON 里跟着十几份 base64；缩略图渲染时再读。
   * 实时消息没有这个字段 —— 那一帧后端还没查过库，重读历史后才有。
   */
  attachments?: MessageAttachment[];
}

/** 一条消息附带的一张图。 */
export interface MessageAttachment {
  /** 相对世界目录的路径，由后端 `stage_image` 给出。 */
  path: string;
  media_type: string;
  /** 像素宽；0 表示不知道（前端用占位比例）。 */
  width: number;
  height: number;
}
