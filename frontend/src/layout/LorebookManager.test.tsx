import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { LorebookManager } from "./LorebookManager";
import { getWorldLorebook, type WorldViewDto } from "../api";

/** 前端测试不碰后端：把 API 换成哑函数（这里只读 `getWorldLorebook`）。 */
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));
vi.mock("../api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api")>();
  return {
    ...actual,
    getWorldLorebook: vi.fn(),
  };
});

/** 两章三条：一条停用（运行时开关）、一条没有关键词。 */
const VIEW: WorldViewDto = {
  present: true,
  enabled: { entry_mountain: false },
  history: [],
  chapters: [
    {
      id: "ch_geography",
      title: "地理",
      entries: [
        {
          id: "entry_mountain",
          name: "苍山",
          content: "苍山终年积雪。",
          keys: ["苍山", "雪山"],
          enabled: false,
        },
        {
          id: "entry_river",
          name: "澜江",
          content: "澜江穿城而过。",
          keys: ["澜江"],
          enabled: true,
        },
      ],
    },
    {
      id: "ch_rules",
      title: "规矩",
      entries: [
        {
          id: "entry_night",
          name: "夜行禁",
          content: "入夜之后不得出行。",
          keys: [],
          enabled: true,
        },
      ],
    },
  ],
};

function mount() {
  render(<LorebookManager onClose={() => {}} />);
}

beforeEach(() => {
  vi.mocked(getWorldLorebook).mockResolvedValue(VIEW);
});

describe("世界设定管理页（只读骨架）", () => {
  it("渲染 Chapter → 条目 树（默认全展开）", async () => {
    mount();
    await waitFor(() => {
      expect(screen.getByText("地理")).toBeTruthy();
    });
    expect(screen.getByText("规矩")).toBeTruthy();
    expect(screen.getByText("苍山")).toBeTruthy();
    expect(screen.getByText("澜江")).toBeTruthy();
    expect(screen.getByText("夜行禁")).toBeTruthy();
    // 两章三条。
    expect(screen.getAllByTestId("lorebook-chapter")).toHaveLength(2);
    expect(screen.getAllByTestId("lorebook-entry")).toHaveLength(3);
    // 只读：没有任何输入框，也没有保存按钮。
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(screen.queryByText("保存")).toBeNull();
  });

  it("切换选中：条目 → 条目，右侧详情跟着换", async () => {
    mount();
    await waitFor(() => {
      expect(screen.getByText("苍山")).toBeTruthy();
    });

    // 选中「苍山」（树里默认展开，第一行就是它）：详情显示内容、关键词、停用状态。
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
    await waitFor(() => {
      expect(screen.getByText("苍山终年积雪。")).toBeTruthy();
    });
    expect(screen.getByText("已停用")).toBeTruthy();
    expect(screen.getByText("雪山")).toBeTruthy();

    // 选中「澜江」：详情换成它的内容，状态变成已启用。
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[1]);
    await waitFor(() => {
      expect(screen.getByText("澜江穿城而过。")).toBeTruthy();
    });
    expect(screen.getByText("已启用")).toBeTruthy();
    expect(screen.queryByText("苍山终年积雪。")).toBeNull();
  });

  it("章节可折叠/展开，折叠后条目从树上消失", async () => {
    mount();
    await waitFor(() => {
      expect(screen.getByText("苍山")).toBeTruthy();
    });

    // 折叠「地理」：它的两条从树上消失，另一章不受影响。
    fireEvent.click(screen.getByRole("button", { name: "折叠 地理" }));
    await waitFor(() => {
      expect(screen.queryByText("苍山")).toBeNull();
    });
    expect(screen.queryByText("澜江")).toBeNull();
    expect(screen.getByText("夜行禁")).toBeTruthy();

    // 再展开：两条都回来。
    fireEvent.click(screen.getByRole("button", { name: "展开 地理" }));
    await waitFor(() => {
      expect(screen.getByText("苍山")).toBeTruthy();
    });
    expect(screen.getByText("澜江")).toBeTruthy();
  });
});
