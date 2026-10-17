import { Avatar, AvatarFallback, AvatarImage } from "../components/ui/avatar";
import { parseInnerThought } from "../narrative/parseInnerThought";
import { rosterName } from "../utils/roster";

/**
 * 叙事流里的一条消息。按 demo 的四种登记渲染：
 *
 * - 用户输入：sans + 左侧 accent 条，不解析括号
 * - 角色台词：衬线正文 + 名牌（名字 + 位置），括号内容渲染为内心想法
 * - 内心想法：只属于说话人；切到别的角色视角时整段不渲染（不是变暗）
 *
 * 机器信息（工具 JSON、检索归因、队列、心跳）一律不在这里出现。
 */

export interface NarrativeMessageProps {
  text: string;
  /** 角色名，形如「云锦 (char_001)」；用户消息为 null。 */
  characterName: string | null;
  /** 角色位置，形如「酒馆 · 大厅 · 角落」；没有就不显示。 */
  position?: string | null;
  /** 头像 data URL；没有就用名字首字回退。 */
  avatarUrl?: string | null;
  /** 当前视角选中的角色 id；null 表示全知视角。 */
  perspectiveCharacterId?: string | null;
  /** 这条消息的说话人 id；用户消息为 null。 */
  speakerId?: string | null;
  /** 视角变暗：当前视角看不到这条。 */
  dimmed?: boolean;
  /** 当前是否轮到这个人说话（下划线标记）。 */
  speaking?: boolean;
}

export function NarrativeMessage({
  text,
  characterName,
  position,
  avatarUrl,
  perspectiveCharacterId,
  speakerId,
  dimmed = false,
  speaking = false,
}: NarrativeMessageProps) {
  // 用户发言的判据是「没有 speaker id」，不是「没有名字」。
  // 角色卡查不到时 characterName 为 null 但 speakerId 有值 —— 那条仍是
  // 角色台词。用名字判定会把它画成用户输入，正是这一轮要修的 bug。
  const isUser = speakerId == null && characterName === null;

  if (isUser) {
    // 用户输入：不解析括号，用户自己写的括号就是括号。
    return (
      <div className="mb-4">
        <div className="border-l-2 border-primary bg-muted/40 px-3 py-2 text-sm leading-relaxed max-w-[90%] rounded-r-md whitespace-pre-wrap break-words">
          {text}
        </div>
      </div>
    );
  }

  // 名字缺失时显示「未知角色」，绝不把 char_xxx 这种 id 当名字给用户看。
  const displayName = characterName ? rosterName(characterName) : "未知角色";
  const segments = parseInnerThought(text);

  // 内心想法只属于说话人。切到别的角色视角时，整段不渲染。
  const isOmniscient = perspectiveCharacterId == null;
  const isSelf = perspectiveCharacterId === speakerId;
  const showThoughts = isOmniscient || isSelf;

  const visible = segments.filter((s) => s.kind === "spoken" || showThoughts);

  return (
    <div className={`mb-4 ${dimmed ? "opacity-30" : ""}`}>
      <div className="flex items-baseline gap-2 mb-1">
        <Avatar className="h-5 w-5 shrink-0">
          {avatarUrl ? <AvatarImage src={avatarUrl} alt={displayName} /> : null}
          <AvatarFallback className="text-[10px]">{displayName[0]}</AvatarFallback>
        </Avatar>
        <span
          className={`text-xs font-semibold relative ${
            speaking
              ? "after:absolute after:left-0 after:right-0 after:-bottom-0.5 after:h-px after:bg-primary"
              : ""
          }`}
        >
          {displayName}
        </span>
        {position ? (
          <span className="text-[10px] text-muted-foreground">{position}</span>
        ) : null}
      </div>

      {visible.map((segment, i) =>
        segment.kind === "thought" ? (
          <p
            key={i}
            className="border-l-2 border-border pl-2.5 my-1 font-serif text-[13.5px] italic leading-relaxed text-muted-foreground"
          >
            {segment.text}
          </p>
        ) : (
          <p
            key={i}
            className="font-serif text-[15.5px] leading-[1.85] whitespace-pre-wrap break-words"
          >
            {segment.text}
          </p>
        ),
      )}
    </div>
  );
}
