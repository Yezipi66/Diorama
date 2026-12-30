import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";

/**
 * 会话的只读预览。
 *
 * 前端测试**不碰后端**：mock 掉 api 模块。
 */

const getSessionHistoryPageMock = vi.fn();
const groupTurnsMock = vi.fn();

vi.mock("../api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api")>();
  return {
    ...actual,
    getSessionHistoryPage: (id: string, beforeSeq: number | null, rounds: number) =>
      getSessionHistoryPageMock(id, beforeSeq, rounds),
    groupTurns: (id: string, limit: number) => groupTurnsMock(id, limit),
  };
});

import { SessionView } from "./SessionView";
import type { SessionSummaryDto } from "../api";

const SESSION: SessionSummaryDto = {
  session_id: "story_00000042",
  turn_count: 2,
  title: "云隐剑冢",
  last_user_message_at: 1_700_000_000_000,
  last_reply_at: 1_700_000_001_000,
};

describe("SessionView", () => {
  beforeEach(() => {
    getSessionHistoryPageMock.mockReset();
    groupTurnsMock.mockReset();
    // `getSessionHistoryPage` 返回的**已经是** HistoryPage（api 层把后端的
    // ChatOutput 转换过了），不是后端的原始 DTO —— mock 要照着真实
    // 契约给，否则渲染层拿到的字段全是 undefined。
    getSessionHistoryPageMock.mockResolvedValue({
      messages: [
        {
          id: "t1",
          turn_id: "t1",
          role: "user",
          text: "这雨停得急。",
          character_id: null,
          timestamp: 0,
        },
        {
          id: "t2",
          turn_id: "t2",
          role: "character",
          text: "无妨。",
          character_id: "char_001",
          characterName: "剑修",
          timestamp: 0,
        },
      ],
      hasMore: false,
      firstSeq: null,
    });
    groupTurnsMock.mockResolvedValue([
      {
        group_id: "g_1",
        user_turn_id: "t1",
        turn_ids: ["t2"],
        scene_at_start: "酒馆 › 大厅",
        reply_count: 1,
        round_index: 1,
      },
    ]);
  });

  it("显示世界名与「只读预览」", async () => {
    render(<SessionView session={SESSION} />);
    await waitFor(() => expect(screen.getByText("云隐剑冢")).toBeTruthy());
    expect(screen.getByText(/只读预览/)).toBeTruthy();
  });

  it("渲染历史（复用叙事流的渲染）", async () => {
    render(<SessionView session={SESSION} />);
    await waitFor(() => expect(screen.getByText("这雨停得急。")).toBeTruthy());
    expect(screen.getByText("无妨。")).toBeTruthy();
    expect(screen.getByText("剑修")).toBeTruthy();
  });

  it("没有输入框（只读）", async () => {
    render(<SessionView session={SESSION} />);
    await waitFor(() => expect(screen.getByText("这雨停得急。")).toBeTruthy());
    expect(screen.queryByRole("textbox")).toBeNull();
  });

  it("场景行显示在分组头上", async () => {
    render(<SessionView session={SESSION} />);
    await waitFor(() => expect(screen.getByText("酒馆 › 大厅")).toBeTruthy());
  });

  it("有「进入世界」按钮，回调带那个会话", async () => {
    const onEnter = vi.fn();
    render(<SessionView session={SESSION} onEnter={onEnter} />);

    const button = await screen.findByText("进入世界");
    button.click();
    expect(onEnter).toHaveBeenCalledTimes(1);
    expect(onEnter.mock.calls[0][0].session_id).toBe("story_00000042");
  });

  it("有返回按钮时回调", async () => {
    const onBack = vi.fn();
    render(<SessionView session={SESSION} onBack={onBack} />);
    screen.getByLabelText("返回世界列表").click();
    expect(onBack).toHaveBeenCalledTimes(1);
  });

  it("历史与分组用同一把尺子：回合数给到发言记录数，靠前的组不再只剩场景行", async () => {
    render(<SessionView session={SESSION} />);
    await waitFor(() => expect(screen.getByText("这雨停得急。")).toBeTruthy());
    expect(getSessionHistoryPageMock).toHaveBeenCalledWith("story_00000042", null, 2);
    expect(groupTurnsMock).toHaveBeenCalledWith("story_00000042", 3);
  });

  it("空会话给出空态，不是空白", async () => {
    getSessionHistoryPageMock.mockResolvedValue({ messages: [], hasMore: false, firstSeq: null });
    groupTurnsMock.mockResolvedValue([]);
    render(<SessionView session={SESSION} />);
    await waitFor(() =>
      expect(screen.getByText("该世界尚无发言记录。")).toBeTruthy(),
    );
  });

  it("读失败时说明原因", async () => {
    getSessionHistoryPageMock.mockRejectedValue(new Error("no such table"));
    render(<SessionView session={SESSION} />);
    await waitFor(() => expect(screen.getByText(/读取失败/)).toBeTruthy());
  });
});
