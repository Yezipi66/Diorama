import { Avatar, AvatarFallback, AvatarImage } from "../components/ui/avatar";
import { useTypewriter } from "./useTypewriter";
import { parseNarrative } from "../narrative/parseNarrative";
import { rosterName } from "../utils/roster";
import { AttachmentStrip } from "./AttachmentStrip";
import type { MessageAttachment } from "../types/Message";

/**
 * 叙事流里的一条消息。按 #6 的裁决渲染：
 *
 * - **说出来的话**：正常正文（衬线、15.5px）
 * - **听不到的**：同一种小字样式，**只用颜色区分** —— 星号标记的一色
 *   （`--unheard-star`）、括号标记的一色（`--unheard-paren`）
 * - 用户输入：sans + 左侧 accent 条；**括号与星号同样解析上色**（owner 裁决）
 *
 * 颜色名是中性的：模型经常拿括号写动作，用「内心」命名等于替模型说一句它
 * 没说的话。代码只声称标记，不声称语义。
 *
 * 括号标记的那一段只属于说话人：切到别的角色视角时整段不渲染（不是变暗）——
 * 这是既有可见性约定的显示侧，与后端「内心不进别人上下文」同源。星号标记的
 * 内容是旁人看得见的，不随视角隐藏。
 *
 * 心声（玩家发言里的 `#…#` / `＃…＃`）：斜体、弱化的前景色，井号不显示。
 * 不用「听不到的」那两种颜色 —— 那两种是模型写的标记，心声是玩家自己的
 * 一句没出口的话，旁人永远听不到（后端剥掉，见 `dio_core::memory::privacy`）。
 * 只在玩家发言里解析：角色台词里的井号后端不当心声，旁人照样听得见。
 *
 * 机器信息（工具 JSON、检索归因、队列、心跳）一律不在这里出现。
 */

export interface NarrativeMessageProps {
  text: string;
  /**
   * 打字机：刚到的角色台词按字吐出。只给本次运行中新到的消息开（历史重读不重播）；
   * `messageId` 是「打过没有」的记号。
   */
  typewriter?: boolean;
  messageId?: string;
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
  /** 名牌是否显示。合并同一角色的连续发言时，只有第一个容器显示。 */
  showHeader?: boolean;
  /** 这条消息附带的图；内容按需读。 */
  attachments?: MessageAttachment[];
  /** 读图用的会话 id；没有会话就不显示图（也读不到）。 */
  sessionId?: string | null;
  /** 用户发言：用户名与头像。有头像才画名牌（作者 2026-12-11）。 */
  userName?: string | null;
  userAvatarUrl?: string | null;
  /** 点头像：打开这个人的角色页。 */
  onAvatarClick?: () => void;
}

/** 「听不到的」那一种小字样式：两种颜色共用它，只有颜色不同。 */
const UNHEARD_CLASS =
  "border-l-2 border-border pl-2.5 my-1 font-serif text-prose-sm italic leading-relaxed";

/** 心声：斜体、弱化色，没有左边线（不是「听不到的」那一族标记）。 */
const INNER_CLASS = "my-1 italic text-muted-foreground whitespace-pre-wrap break-words";

/** 两种标记各自的颜色。 */
const UNHEARD_COLOR: Record<"star" | "paren", string> = {
  star: "text-unheard-star",
  paren: "text-unheard-paren",
};

export function NarrativeMessage({
  text,
  characterName,
  position,
  avatarUrl,
  perspectiveCharacterId,
  speakerId,
  dimmed = false,
  speaking = false,
  showHeader = true,
  attachments,
  sessionId = null,
  userName = null,
  userAvatarUrl = null,
  onAvatarClick,
  typewriter = false,
  messageId,
}: NarrativeMessageProps) {
  // 用户发言的判据是「没有 speaker id」，不是「没有名字」。
  // 角色卡查不到时 characterName 为 null 但 speakerId 有值 —— 那条仍是
  // 角色台词。用名字判定会把它画成用户输入，正是这一轮要修的 bug。
  const isUser = speakerId == null && characterName === null;
  //  用户自己打的字不需要再打一遍。
  const tw = useTypewriter(text, messageId, typewriter && !isUser);

  // 两条路径共用同一套解析 —— 用户输入不留特殊分支（owner 裁决）。
  //  心声只在玩家发言里解析（见文件头）。
  const segments = parseNarrative(tw.shown, { innerVoice: isUser });

  if (isUser) {
    return (
      //  间距**不在这里** —— 间距由容器（`TurnGroup` 的 runs 之间）给。
      //  消息自己带边距的话，间距就成了「谁紧跟谁，谁就没有上边距」：
      //  第一个气泡有下边距、第二个没有上边距，看起来就是挤在一起。
      <div>
        {showHeader && userAvatarUrl ? (
          <div className="flex items-baseline gap-2 mb-1">
            <AvatarButton
              url={userAvatarUrl}
              name={userName ?? "我"}
              onClick={onAvatarClick}
            />
            {userName ? <span className="text-xs font-semibold">{rosterName(userName)}</span> : null}
          </div>
        ) : null}
        <div className="bg-muted/40 px-3 py-2 text-sm leading-relaxed max-w-[90%] rounded-md">
          {/* UI 第二守则 #1：不加彩色左边框——底色已足够区分玩家输入。 */}
          {segments.map((segment, i) =>
            segment.kind === "spoken" ? (
              <p key={i} className="whitespace-pre-wrap break-words">
                {segment.text}
              </p>
            ) : segment.kind === "inner" ? (
              <p key={i} data-segment="inner" className={INNER_CLASS}>
                {segment.text}
              </p>
            ) : (
              <p key={i} className={`${UNHEARD_CLASS} ${UNHEARD_COLOR[segment.kind]}`}>
                {segment.text}
              </p>
            ),
          )}
        </div>
        <AttachmentStrip sessionId={sessionId} attachments={attachments} />
      </div>
    );
  }

  // 名字缺失时显示「未知角色」，绝不把 char_xxx 这种 id 当名字给用户看。
  const displayName = characterName ? rosterName(characterName) : "未知角色";

  // 括号标记的内容只属于说话人。切到别的角色视角时，整段不渲染。
  const isOmniscient = perspectiveCharacterId == null;
  const isSelf = perspectiveCharacterId === speakerId;
  const showParen = isOmniscient || isSelf;

  const visible = segments.filter((s) => s.kind !== "paren" || showParen);
  //  光标跟在最后一段的末尾，不单独占一行。
  const caretAt = (i: number) =>
    tw.typing && i === visible.length - 1 ? <span className="dio-caret" aria-hidden="true" /> : null;

  return (
    //  间距同样由容器给（见上面用户消息那条的说明）。`showHeader` 只管
    //  名牌画不画，不该顺带管间距 —— 那是两件事。
    <div
      className={`${dimmed ? "opacity-30" : ""}`}
      data-typing={tw.typing ? "true" : undefined}
      onClick={tw.typing ? tw.skip : undefined}
    >
      {showHeader ? (
        <div className="flex items-baseline gap-2 mb-1">
          <AvatarButton url={avatarUrl ?? null} name={displayName} onClick={onAvatarClick} />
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
            <span className="text-micro text-muted-foreground">{position}</span>
          ) : null}
        </div>
      ) : null}

      {visible.map((segment, i) =>
        segment.kind === "spoken" ? (
          <p
            key={i}
            className="font-serif text-prose leading-[1.85] whitespace-pre-wrap break-words"
          >
            {segment.text}
            {caretAt(i)}
          </p>
        ) : segment.kind === "inner" ? (
          //  角色台词不解析心声，这一支只为类型完整。
          <p key={i} data-segment="inner" className={INNER_CLASS}>
            {segment.text}
            {caretAt(i)}
          </p>
        ) : (
          <p key={i} className={`${UNHEARD_CLASS} ${UNHEARD_COLOR[segment.kind]}`}>
            {segment.text}
            {caretAt(i)}
          </p>
        ),
      )}
      <AttachmentStrip sessionId={sessionId} attachments={attachments} />
    </div>
  );
}

/**
 * 名牌上的小头像。能点就是按钮（打开这个人的角色页），不能点就只是图。
 * 点击区比 20px 的图大一圈：手指点 20px 太难中。
 */
function AvatarButton({
  url,
  name,
  onClick,
}: {
  url: string | null;
  name: string;
  onClick?: () => void;
}) {
  const face = (
    <Avatar className="h-5 w-5 shrink-0">
      {url ? <AvatarImage src={url} alt={name} /> : null}
      <AvatarFallback className="text-micro">{name[0]}</AvatarFallback>
    </Avatar>
  );
  if (!onClick) return face;
  return (
    <button
      type="button"
      onClick={onClick}
      aria-label={`打开${name}的角色页`}
      className="dio-press -m-1.5 shrink-0 self-center rounded-full p-1.5"
    >
      {face}
    </button>
  );
}
