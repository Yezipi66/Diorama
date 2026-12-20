import { Avatar, AvatarFallback, AvatarImage } from "../components/ui/avatar";
import { rosterName } from "../utils/roster";
import type { PhaseView } from "./phase";

/**
 * 正在输入的占位行：头像 + 名字 + 三点。
 *
 * 只对 speaker-change 选中的那一个角色渲染。清除条件由调用方（数据层）负责：
 * 收到该角色的 chat-output（按 speaker_id 对齐）、下一个 speaker-change、
 * 或发送失败/对话停止。健康状态不在这里判断 —— 前端不重复实现发言资格规则。
 */

export interface TypingIndicatorProps {
  /** 说话角色的名字，形如「云锦 (char_001)」。 */
  characterName: string;
  /** 头像 data URL；没有就用名字首字回退。 */
  avatarUrl?: string | null;
  /** 位置，形如「酒馆 · 大厅 · 角落」。 */
  position?: string | null;
  /** 回答到哪一步（speaker-phase）。没有就只画三点。 */
  phase?: PhaseView | null;
}

export function TypingIndicator({ characterName, avatarUrl, position, phase }: TypingIndicatorProps) {
  const displayName = rosterName(characterName);
  return (
    <div className="w-full max-w-[680px] flex flex-wrap items-baseline gap-x-2 gap-y-0.5 mb-4">
      <Avatar className="h-5 w-5 shrink-0">
        {avatarUrl ? <AvatarImage src={avatarUrl} alt={displayName} /> : null}
        <AvatarFallback className="text-micro">{displayName[0]}</AvatarFallback>
      </Avatar>
      <span className="text-xs font-semibold">{displayName}</span>
      {position ? <span className="text-micro text-muted-foreground">{position}</span> : null}
      {phase ? (
        <span
          data-phase-tone={phase.tone}
          className={
            phase.tone === "error"
              ? "text-caption text-destructive"
              : phase.tone === "status"
                ? "text-caption text-amber-500"
                : "text-caption italic text-muted-foreground"
          }
        >
          {phase.text}
        </span>
      ) : null}
      {phase?.tone === "error" ? null : (
      <span className="flex gap-0.5 ml-0.5" aria-label={`${displayName} 正在输入`}>
        <span className="h-1 w-1 rounded-full bg-muted-foreground animate-pulse" />
        <span
          className="h-1 w-1 rounded-full bg-muted-foreground animate-pulse"
          style={{ animationDelay: "150ms" }}
        />
        <span
          className="h-1 w-1 rounded-full bg-muted-foreground animate-pulse"
          style={{ animationDelay: "300ms" }}
        />
      </span>
      )}
    </div>
  );
}
