import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import { HeartbeatLanes, laneDotClass, lanePulseClass } from "./HeartbeatLanes";
import { getLlmLanes, type LlmLaneDto } from "@/api";

vi.mock("@/api", () => ({
  getLlmLanes: vi.fn(),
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
    lane({ id: "world", name: "世界状态", state: "idle" }),
  ]);
});

describe("HeartbeatLanes", () => {
  it("三条 lane 都在，名字是「记忆提取 / 导演 / 世界状态」", async () => {
    render(<HeartbeatLanes />);
    await waitFor(() => expect(mocked).toHaveBeenCalled());
    expect(await screen.findByText("记忆提取")).toBeTruthy();
    expect(screen.getByText("导演")).toBeTruthy();
    expect(screen.getByText("世界状态")).toBeTruthy();
  });

  it("空闲是灰点（data-state 是断言的抓手，颜色类和渲染读同一份）", async () => {
    const { container } = render(<HeartbeatLanes />);
    await waitFor(() => expect(mocked).toHaveBeenCalled());
    const el = container.querySelector<HTMLElement>('[data-lane="director"]');
    expect(el?.getAttribute("data-state")).toBe("idle");
    expect(laneDotClass("idle")).toContain("bg-muted-foreground");
  });

  it("处理请求中是黄的", async () => {
    mocked.mockResolvedValue([lane({ state: "working", detail: "处理中" })]);
    render(<HeartbeatLanes />);
    const el = await screen.findByTestId("heartbeat-lane");
    expect(el.getAttribute("data-state")).toBe("working");
    expect(laneDotClass("working")).toContain("bg-amber-500");
  });

  it("上次成功是绿的", async () => {
    mocked.mockResolvedValue([lane({ state: "ok" })]);
    render(<HeartbeatLanes />);
    const el = await screen.findByTestId("heartbeat-lane");
    expect(el.getAttribute("data-state")).toBe("ok");
    expect(laneDotClass("ok")).toContain("bg-emerald-500");
  });

  it("重试中是黄底 + 转圈，不是一枚点", async () => {
    //  所有者原话：「重试中就是黄色底色转圈圈的样子（可能是一次的请求
    //  失败了，正在指数退避重试）」。转圈和「处理中」的黄点必须分得开。
    mocked.mockResolvedValue([lane({ state: "retrying", detail: "第 1 次 · 退避 4s" })]);
    render(<HeartbeatLanes />);
    const el = await screen.findByTestId("heartbeat-lane");
    expect(el.getAttribute("data-state")).toBe("retrying");
    expect(screen.getByTestId("lane-spinner")).toBeTruthy();
    expect(screen.queryByTestId("lane-dot")).toBeNull();
    //  细节照抄后端：退避中的那格要能看出它在等什么。
    expect(await screen.findByText(/第 1 次 · 退避 4s/)).toBeTruthy();
  });

  it("失败（搁置）是红的，而且页脚会说有几项搁置", async () => {
    mocked.mockResolvedValue([
      lane({ id: "memory", name: "记忆提取", state: "parked", detail: "重试 3 次后搁置" }),
      lane({ id: "director", name: "导演", state: "idle" }),
      lane({ id: "world", name: "世界状态", state: "idle" }),
    ]);
    render(<HeartbeatLanes />);
    expect(laneDotClass("parked")).toContain("bg-destructive");
    expect(await screen.findByText(/1 项搁置/)).toBeTruthy();
  });

  it("未开局时不渲染 —— 空状态是右栏的事，不是心跳的", async () => {
    const { container } = render(<HeartbeatLanes active={false} />);
    await waitFor(() => expect(mocked).not.toHaveBeenCalled());
    expect(container.querySelector("[data-slot='heartbeat-lanes']")).toBeNull();
  });

  it("五种状态都映射到了长相，没有漏网的", () => {
    for (const s of ["idle", "working", "ok", "retrying", "parked"]) {
      expect(laneDotClass(s)).toBeTruthy();
    }
  });

  it("活着的三种在呼吸，而且节奏不同（快脉/常脉/息脉）", () => {
    expect(lanePulseClass("working")).toBe("animate-breathe-fast");
    expect(lanePulseClass("ok")).toBe("animate-breathe");
    expect(lanePulseClass("idle")).toBe("animate-breathe-rest");
  });

  it("搁置的那枚不呼吸 —— 一片脉冲里的静止就是问题本身", () => {
    expect(lanePulseClass("parked")).toBeNull();
    //  重试中的转圈已经是动，不再叠脉。
    expect(lanePulseClass("retrying")).toBeNull();
  });

  it("渲染出来的点带着自己的脉类", async () => {
    mocked.mockResolvedValue([lane({ state: "ok" })]);
    const { container } = render(<HeartbeatLanes />);
    await waitFor(() => expect(mocked).toHaveBeenCalled());
    const dot = container.querySelector<HTMLElement>('[data-testid="lane-dot"]');
    expect(dot?.className).toContain("animate-breathe");
  });
});
