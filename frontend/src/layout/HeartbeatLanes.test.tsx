import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, waitFor, fireEvent } from "@testing-library/react";
import { HeartbeatLanes, laneDotClass, lanePulse } from "./HeartbeatLanes";
import { getLlmLanes, getLaneDetail, type LlmLaneDto } from "@/api";

vi.mock("@/api", () => ({
  getLlmLanes: vi.fn(),
  getLaneDetail: vi.fn(),
}));

const mocked = vi.mocked(getLlmLanes);

function lane(overrides: Partial<LlmLaneDto> = {}): LlmLaneDto {
  return {
    id: "director",
    name: "导演",
    state: "idle",
    detail: "",
    ...overrides,
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  mocked.mockResolvedValue([
    lane({ id: "memory", name: "记忆提取", state: "idle" }),
    lane({ id: "director", name: "导演", state: "idle" }),
    lane({ id: "world", name: "状态", state: "idle" }),
  ]);
});

describe("HeartbeatLanes", () => {
  it("三条 lane 都在：记忆提取 / 导演 / 状态", async () => {
    render(<HeartbeatLanes />);
    await waitFor(() => expect(mocked).toHaveBeenCalled());
    expect(await screen.findByText("记忆提取")).toBeTruthy();
    expect(screen.getByText("导演")).toBeTruthy();
    //  「状态」管的是世界 + 角色两样，所以不叫「世界状态」。
    expect(screen.getByText("状态")).toBeTruthy();
    expect(screen.queryByText("世界状态")).toBeNull();
  });

  it("idle 不跳：没有事件就没有理由动", () => {
    const now = 1_000_000;
    expect(lanePulse("idle", now - 100, now)).toBeNull();
  });

  it("working 正常跳动（常脉）", () => {
    const now = 1_000_000;
    expect(lanePulse("working", now - 100, now)).toBe("animate-breathe");
  });

  it("ok 淡到几乎不显（息脉）—— 不需要关注的东西不该抢眼", () => {
    const now = 1_000_000;
    expect(lanePulse("ok", now - 100, now)).toBe("animate-breathe-rest");
  });

  it("parked 急脉 —— 只有需要人的东西才跳得急", () => {
    const now = 1_000_000;
    expect(lanePulse("parked", now - 100, now)).toBe("animate-breathe-urgent");
  });

  it("retrying 的转圈本身就是动，不叠脉", () => {
    const now = 1_000_000;
    expect(lanePulse("retrying", now - 100, now)).toBeNull();
  });

  it("脉跳 30 秒后淡出停住，不再晃眼", () => {
    const now = 1_000_000;
    //  刚变化：按状态跳。
    expect(lanePulse("parked", now - 5_000, now)).toBe("animate-breathe-urgent");
    //  半分钟后：收成一枚安静的灯，什么状态都一样。
    expect(lanePulse("parked", now - 31_000, now)).toBe("animate-settle");
    expect(lanePulse("working", now - 60_000, now)).toBe("animate-settle");
    expect(lanePulse("ok", now - 90_000, now)).toBe("animate-settle");
  });

  it("没有变化记录的 lane 不跳（首帧之前）", () => {
    expect(lanePulse("parked", 0, 1_000_000)).toBe("animate-settle");
  });

  it("未开局时不渲染 —— 空状态是右栏的事，不是脉象的", async () => {
    const { container } = render(<HeartbeatLanes active={false} />);
    await waitFor(() => expect(mocked).not.toHaveBeenCalled());
    expect(container.querySelector("[data-slot='heartbeat-lanes']")).toBeNull();
  });

  it("颜色映射仍是一份事实：五种状态都有灯色", () => {
    for (const s of ["idle", "working", "ok", "retrying", "parked"]) {
      expect(laneDotClass(s)).toBeTruthy();
    }
    expect(laneDotClass("parked")).toContain("bg-destructive");
  });

  it("渲染出来的点带着 settle 前的脉", async () => {
    mocked.mockResolvedValue([lane({ id: "world", name: "状态", state: "ok" })]);
    const { container } = render(<HeartbeatLanes />);
    await waitFor(() => expect(mocked).toHaveBeenCalled());
    const dot = container.querySelector<HTMLElement>('[data-testid="lane-dot"]');
    expect(dot?.className).toContain("animate-breathe-rest");
  });
});

describe("LaneDetailDialog", () => {
  it("点击「状态」lane 给：现在时 + 它读到的上下文", async () => {
    vi.mocked(getLaneDetail).mockResolvedValue({
      id: "world",
      transitions: [],
      jobs: [
        { at: 1_760_000_000, status: "done", retry_count: 0, max_retries: null },
      ],
      now: [{ name: "鬼差", health: "正常", position: "冥界/渡口/石阶" }],
      context: {
        participants: ["鬼差", "吟游诗人"],
        turns: [{ speaker: "user_00000002", body: "这是哪里啊？" }],
      },
    });
    mocked.mockResolvedValue([lane({ id: "world", name: "状态", state: "ok" })]);

    const { container } = render(<HeartbeatLanes />);
    await waitFor(() => expect(mocked).toHaveBeenCalled());
    fireEvent.click(container.querySelector('[data-lane="world"]')!);

    //  「状态」通道的现在时：谁、什么健康、站在哪。
    expect(await screen.findByText(/正常 · 冥界\/渡口\/石阶/)).toBeTruthy();
    //  上下文：它读了哪些对话、谁在场。
    expect(await screen.findByText("这是哪里啊？")).toBeTruthy();
    expect(screen.getByText(/经眼之事（在场者：鬼差、吟游诗人）/)).toBeTruthy();
    expect(vi.mocked(getLaneDetail)).toHaveBeenCalledWith("world");
  });

  it("点击「导演」lane 给迁移史", async () => {
    vi.mocked(getLaneDetail).mockResolvedValue({
      id: "director",
      transitions: [
        { state: "ok", detail: "鬼差", at: 1_760_000_100 },
        { state: "working", detail: "", at: 1_760_000_000 },
      ],
      jobs: [],
      now: [],
      context: null,
    });
    mocked.mockResolvedValue([lane({ id: "director", name: "导演", state: "ok", detail: "鬼差" })]);

    const { container } = render(<HeartbeatLanes />);
    await waitFor(() => expect(mocked).toHaveBeenCalled());
    fireEvent.click(container.querySelector('[data-lane="director"]')!);

    expect(await screen.findByText("点将录（新者居上）")).toBeTruthy();
    //  「鬼差」同时出现在 lane 行的 detail 里，数次数而不是找唯一。
    expect(screen.getAllByText("鬼差").length).toBeGreaterThanOrEqual(1);
    expect(vi.mocked(getLaneDetail)).toHaveBeenCalledWith("director");
  });

  it("这次会话里没被叫过就直说", async () => {
    vi.mocked(getLaneDetail).mockResolvedValue({
      id: "memory",
      transitions: [],
      jobs: [],
      now: [],
      context: null,
    });
    mocked.mockResolvedValue([lane({ id: "memory", name: "记忆提取", state: "idle" })]);

    const { container } = render(<HeartbeatLanes />);
    await waitFor(() => expect(mocked).toHaveBeenCalled());
    fireEvent.click(container.querySelector('[data-lane="memory"]')!);

    expect(
      await screen.findByText("此局未尝传唤，无事可录。"),
    ).toBeTruthy();
  });
});
