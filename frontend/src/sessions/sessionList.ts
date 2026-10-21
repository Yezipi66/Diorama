import type { SessionSummaryDto } from "../api";

/**
 * 会话列表的排序与过滤 —— 纯函数，不碰后端。
 *
 * 抽出来是为了能测：排序规则（有时间倒序、没时间的排最后）是这一页
 * 最容易被改坏的地方，而它在 React 组件里改坏时**看不出来**（列表还是
 * 有一堆，只是顺序不对）。
 */

/**
 * 一个会话的「最后活跃时间」。
 *
 * 用 `last_user_message_at`（用户最后一次说话的墙钟），没有就退到
 * `last_reply_at`（角色最后一次回复）。
 *
 * 为什么用户发言优先：裁决说「按最后活跃倒序」，而**用户**才是一个故事
 * 真正往前走的那一刻 —— 角色可能自己在收尾时又应了一声，那不代表用户
 * 还在这个故事里。反过来，用户刚说完话、角色还没回，这个世界显然是
 * 刚被碰过的，不能因为「没有回复」就把它排到最底下。
 *
 * 两个都没有 → null → 排最后（见 `sortSessions`）。
 */
export function lastActiveAt(session: SessionSummaryDto): number | null {
  if (typeof session.last_user_message_at === "number") {
    return session.last_user_message_at;
  }
  if (typeof session.last_reply_at === "number") {
    return session.last_reply_at;
  }
  return null;
}

/**
 * 按最后活跃倒序排；**没有时间的排最后**。
 *
 * 没有时间的会话不是「很久以前」—— 是「不知道」。把它排在最前会让
 * 「刚开的会话」被压在后面；排在最后则只是沉底，不撒谎。
 *
 * 同一时刻的会话按 `session_id` 排 —— 结果稳定，不随渲染顺序抖动。
 */
export function sortSessions(sessions: SessionSummaryDto[]): SessionSummaryDto[] {
  return [...sessions].sort((a, b) => {
    const ta = lastActiveAt(a);
    const tb = lastActiveAt(b);
    if (ta === null && tb === null) return a.session_id.localeCompare(b.session_id);
    if (ta === null) return 1;
    if (tb === null) return -1;
    if (tb !== ta) return tb - ta;
    return a.session_id.localeCompare(b.session_id);
  });
}

/**
 * 按关键词过滤会话。
 *
 * 搜的是**世界名和会话 id**：世界名是用户记得的东西（「云隐剑冢」），
 * 会话 id 是用户从别处抄来的（`story_00000042`）。轮数不搜 ——
 * 没有人会用「搜 12」来找一个十二轮的故事。
 *
 * 空关键词返回原样（不是空列表）—— 空搜索框不该把整个列表清掉。
 */
export function filterSessions(
  sessions: SessionSummaryDto[],
  query: string,
): SessionSummaryDto[] {
  const q = query.trim().toLowerCase();
  if (q === "") return sessions;
  return sessions.filter(
    (s) =>
      s.title.toLowerCase().includes(q) ||
      s.session_id.toLowerCase().includes(q),
  );
}

/**
 * 相对时间：刚刚 / 5 分钟前 / 3 小时前 / 昨天 / 2026-10-19。
 *
 * 用人话，不给人看毫秒 epoch（「退避毫秒、心跳等原始数字进开发者抽屉」
 * 是裁决的原话）。超过一周才给日期 —— 再近的日期没人算得出来。
 */
export function formatLastActive(at: number | null, now: number = Date.now()): string {
  if (at === null) return "不知道什么时候";
  const diff = now - at;
  if (diff < 0) return "刚刚";
  const minute = 60_000;
  const hour = 60 * minute;
  const day = 24 * hour;

  if (diff < minute) return "刚刚";
  if (diff < hour) return `${Math.floor(diff / minute)} 分钟前`;
  if (diff < day) return `${Math.floor(diff / hour)} 小时前`;
  if (diff < 2 * day) return "昨天";
  if (diff < 7 * day) return `${Math.floor(diff / day)} 天前`;
  const d = new Date(at);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(
    d.getDate(),
  ).padStart(2, "0")}`;
}
