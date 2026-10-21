import { describe, it, expect } from "vitest";
import {
  filterSessions,
  formatLastActive,
  lastActiveAt,
  sortSessions,
} from "./sessionList";
import type { SessionSummaryDto } from "../api";

/**
 * 会话列表的排序与过滤。
 *
 * 排序规则是这一页最容易悄悄改坏的地方：改错了列表还是有一堆，只是
 * 顺序不对 —— 截图上看不出来，用户却会点错世界。所以规则单独成文件、
 * 单独测。
 */

function s(
  session_id: string,
  overrides: Partial<SessionSummaryDto> = {},
): SessionSummaryDto {
  return {
    session_id,
    turn_count: 3,
    title: `世界${session_id}`,
    last_user_message_at: null,
    last_reply_at: null,
    ...overrides,
  };
}

describe("lastActiveAt", () => {
  it("优先用用户发言的时间", () => {
    const row = s("a", { last_user_message_at: 1000, last_reply_at: 2000 });
    expect(lastActiveAt(row)).toBe(1000);
  });

  it("没有用户发言时退回角色回复的时间", () => {
    const row = s("a", { last_user_message_at: null, last_reply_at: 2000 });
    expect(lastActiveAt(row)).toBe(2000);
  });

  it("两个都没有时是 null（不知道），不是 0", () => {
    // 0 是 1970 年 —— 拿它当「不知道」会让这个会话排到最前面。
    expect(lastActiveAt(s("a"))).toBeNull();
  });
});

describe("sortSessions", () => {
  it("有时间的按时间倒序", () => {
    const rows = [
      s("old", { last_user_message_at: 100 }),
      s("new", { last_user_message_at: 300 }),
      s("mid", { last_user_message_at: 200 }),
    ];
    expect(sortSessions(rows).map((r) => r.session_id)).toEqual([
      "new",
      "mid",
      "old",
    ]);
  });

  it("没时间的排最后", () => {
    const rows = [
      s("unknown"),
      s("new", { last_user_message_at: 300 }),
      s("old", { last_user_message_at: 100 }),
    ];
    expect(sortSessions(rows).map((r) => r.session_id)).toEqual([
      "new",
      "old",
      "unknown",
    ]);
  });

  it("几个都没时间的，排在有时间的后面，且顺序稳定", () => {
    const rows = [s("b_unknown"), s("a_unknown")];
    const once = sortSessions(rows).map((r) => r.session_id);
    const twice = sortSessions([...rows].reverse()).map((r) => r.session_id);
    expect(once).toEqual(["a_unknown", "b_unknown"]);
    expect(twice).toEqual(once);
  });

  it("时间相同时按 session_id 排，不随输入顺序抖", () => {
    const rows = [
      s("b", { last_user_message_at: 100 }),
      s("a", { last_user_message_at: 100 }),
    ];
    expect(sortSessions(rows).map((r) => r.session_id)).toEqual(["a", "b"]);
  });

  it("不修改原数组", () => {
    const rows = [
      s("old", { last_user_message_at: 100 }),
      s("new", { last_user_message_at: 300 }),
    ];
    const copy = [...rows];
    sortSessions(rows);
    expect(rows).toEqual(copy);
  });
});

describe("filterSessions", () => {
  const rows = [
    s("story_00000001", { title: "云隐剑冢" }),
    s("story_00000002", { title: "长安酒馆" }),
  ];

  it("按世界名过滤", () => {
    expect(filterSessions(rows, "云隐").map((r) => r.session_id)).toEqual([
      "story_00000001",
    ]);
  });

  it("按会话 id 过滤", () => {
    expect(filterSessions(rows, "story_00000002").map((r) => r.session_id)).toEqual([
      "story_00000002",
    ]);
  });

  it("忽略大小写", () => {
    expect(filterSessions(rows, "长安").length).toBe(1);
  });

  it("空关键词返回全部（不是空列表）", () => {
    expect(filterSessions(rows, "")).toHaveLength(2);
    expect(filterSessions(rows, "   ")).toHaveLength(2);
  });

  it("没有匹配时返回空列表", () => {
    expect(filterSessions(rows, "不存在")).toEqual([]);
  });
});

describe("formatLastActive", () => {
  const now = 1_700_000_000_000;

  it("null 时说「不知道什么时候」，不给一个假时间", () => {
    expect(formatLastActive(null, now)).toBe("不知道什么时候");
  });

  it("一分钟内是「刚刚」", () => {
    expect(formatLastActive(now - 30_000, now)).toBe("刚刚");
  });

  it("几分钟前", () => {
    expect(formatLastActive(now - 5 * 60_000, now)).toBe("5 分钟前");
  });

  it("几小时前", () => {
    expect(formatLastActive(now - 3 * 3_600_000, now)).toBe("3 小时前");
  });

  it("昨天", () => {
    expect(formatLastActive(now - 26 * 3_600_000, now)).toBe("昨天");
  });

  it("一周以上给日期", () => {
    const out = formatLastActive(now - 30 * 24 * 3_600_000, now);
    expect(out).toMatch(/^\d{4}-\d{2}-\d{2}$/);
  });

  it("时间在未来时也是「刚刚」，不显示负数", () => {
    expect(formatLastActive(now + 60_000, now)).toBe("刚刚");
  });
});
