import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import "@testing-library/jest-dom/vitest";
import { LorebookManager } from "./LorebookManager";
import { getWorldLorebook, saveWorldLorebook, setWorldEntryEnabled, type WorldViewDto } from "../api";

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
    saveWorldLorebook: vi.fn(),
    setWorldEntryEnabled: vi.fn(),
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
  vi.resetAllMocks();
  let stored = structuredClone(VIEW);
  vi.mocked(getWorldLorebook).mockImplementation(async () => structuredClone(stored));
  vi.mocked(saveWorldLorebook).mockImplementation(async (chapters) => {
    stored = { ...stored, present: true, chapters: chapters.map((ch, i) => ({
      ...ch, id: ch.id || `saved_ch_${i}`,
      entries: ch.entries.map((entry, j) => ({ ...entry, id: entry.id || `saved_entry_${i}_${j}`, enabled: true })),
    })) };
    return 1;
  });
  vi.mocked(setWorldEntryEnabled).mockImplementation(async (id, enabled) => {
    stored.enabled[id] = enabled;
  });
});

describe("世界设定管理页", () => {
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
    expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "新增章节" })).toBeEnabled();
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
    expect(screen.getByLabelText("关键词（每行一个）")).toHaveValue("苍山\n雪山");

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

  it("编辑后跨条目保留草稿，保存整树且沿用已有 id", async () => {
    mount();
    await screen.findByText("苍山");
    fireEvent.click(screen.getAllByTestId("lorebook-chapter")[0]);
    fireEvent.change(screen.getByLabelText("章节标题"), { target: { value: "山川" } });
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
    fireEvent.change(screen.getByLabelText("条目名称"), { target: { value: "雪峰" } });
    fireEvent.change(screen.getByLabelText("内容"), { target: { value: "雪峰上有古寺。\n\n无人知晓来历。" } });
    fireEvent.change(screen.getByLabelText("关键词（每行一个）"), { target: { value: " 雪峰\n\n古寺 " } });
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[1]);
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
    expect(screen.getByLabelText("内容")).toHaveValue("雪峰上有古寺。\n\n无人知晓来历。");
    fireEvent.change(screen.getByLabelText("修改说明（选填）"), { target: { value: "补充地理" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await screen.findByText("已保存为版本 1");
    const [chapters, reason] = vi.mocked(saveWorldLorebook).mock.calls[0];
    expect(reason).toBe("补充地理");
    expect(chapters).toHaveLength(2);
    expect(chapters[0]).toMatchObject({ id: "ch_geography", title: "山川" });
    expect(chapters[0].entries[0]).toEqual({ id: "entry_mountain", name: "雪峰", content: "雪峰上有古寺。\n\n无人知晓来历。", keys: ["雪峰", "古寺"] });
    expect(chapters[1].entries[0].id).toBe("entry_night");
    await waitFor(() => expect(screen.getByRole("button", { name: "保存" })).toBeDisabled());
  });

  it("从未创建的世界新增多章多条目，空 id 交后端分配并读回", async () => {
    vi.mocked(getWorldLorebook).mockResolvedValueOnce({ present: false, chapters: [], enabled: {}, history: [] });
    mount();
    await screen.findByText(/这个世界还没有设定/);
    fireEvent.click(screen.getByRole("button", { name: "新增章节" }));
    fireEvent.change(screen.getByLabelText("章节标题"), { target: { value: "第一章" } });
    fireEvent.click(screen.getByRole("button", { name: "新增条目" }));
    fireEvent.change(screen.getByLabelText("条目名称"), { target: { value: "一" } });
    fireEvent.change(screen.getByLabelText("内容"), { target: { value: "正文一" } });
    expect(screen.getByRole("switch")).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "新增条目" }));
    fireEvent.change(screen.getByLabelText("条目名称"), { target: { value: "二" } });
    fireEvent.click(screen.getByRole("button", { name: "新增章节" }));
    fireEvent.change(screen.getByLabelText("章节标题"), { target: { value: "第二章" } });
    fireEvent.click(screen.getByRole("button", { name: "新增条目" }));
    fireEvent.change(screen.getByLabelText("条目名称"), { target: { value: "三" } });
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
    expect(screen.getByLabelText("内容")).toHaveValue("正文一");
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(saveWorldLorebook).toHaveBeenCalledOnce());
    const chapters = vi.mocked(saveWorldLorebook).mock.calls[0][0];
    expect(chapters.map((ch) => ch.id)).toEqual(["", ""]);
    expect(chapters.flatMap((ch) => ch.entries.map((e) => e.id))).toEqual(["", "", ""]);
    expect(chapters.flatMap((ch) => ch.entries.map((e) => e.name))).toEqual(["一", "二", "三"]);
    await waitFor(() => expect(screen.getByRole("switch")).toBeEnabled());
    expect(screen.getByLabelText("条目名称")).toHaveValue("一");
    expect(screen.getByLabelText("内容")).toHaveValue("正文一");
    expect(screen.getAllByTestId("lorebook-chapter")).toHaveLength(2);
    expect(screen.getAllByTestId("lorebook-entry")).toHaveLength(3);
    fireEvent.click(screen.getByRole("switch"));
    await waitFor(() => expect(setWorldEntryEnabled).toHaveBeenCalledWith("saved_entry_0_0", false));
  });

  it("开关即时保存，不产生内容版本，也不覆盖草稿；放弃只撤销内容", async () => {
    mount();
    await screen.findByText("苍山");
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
    fireEvent.change(screen.getByLabelText("内容"), { target: { value: "尚未保存的正文" } });
    fireEvent.click(screen.getByRole("switch"));
    await waitFor(() => expect(screen.getByRole("switch")).toHaveAttribute("aria-checked", "true"));
    expect(setWorldEntryEnabled).toHaveBeenCalledWith("entry_mountain", true);
    expect(saveWorldLorebook).not.toHaveBeenCalled();
    expect(screen.getByLabelText("内容")).toHaveValue("尚未保存的正文");
    fireEvent.click(screen.getByRole("button", { name: "放弃修改" }));
    fireEvent.click(screen.getByRole("button", { name: "确认" }));
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
    expect(screen.getByLabelText("内容")).toHaveValue("苍山终年积雪。");
    expect(screen.getByRole("switch")).toHaveAttribute("aria-checked", "true");
    expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
  });

  it("开关失败不伪装成功，成功开关本身不变脏", async () => {
    vi.mocked(setWorldEntryEnabled).mockRejectedValueOnce("写入失败");
    mount();
    await screen.findByText("苍山");
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
    fireEvent.click(screen.getByRole("switch"));
    await screen.findByRole("alert");
    expect(screen.getByRole("switch")).toHaveAttribute("aria-checked", "false");
    expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
    fireEvent.click(screen.getByRole("switch"));
    await waitFor(() => expect(screen.getByRole("switch")).toHaveAttribute("aria-checked", "true"));
    expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
  });

  it("删除支持取消与确认，未保存前不发写请求", async () => {
    mount();
    await screen.findByText("苍山");
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
    fireEvent.click(screen.getByRole("button", { name: "删除条目" }));
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(screen.getAllByTestId("lorebook-entry")).toHaveLength(3);
    fireEvent.click(screen.getByRole("button", { name: "删除条目" }));
    fireEvent.click(screen.getByRole("button", { name: "确认" }));
    expect(screen.getAllByTestId("lorebook-entry")).toHaveLength(2);
    fireEvent.click(screen.getByRole("button", { name: "删除章节" }));
    fireEvent.click(screen.getByRole("button", { name: "确认" }));
    expect(screen.getAllByTestId("lorebook-chapter")).toHaveLength(1);
    expect(saveWorldLorebook).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(saveWorldLorebook).toHaveBeenCalledOnce());
    expect(vi.mocked(saveWorldLorebook).mock.calls[0][0].map((ch) => ch.id)).toEqual(["ch_rules"]);
  });

  it("返回前确认未保存草稿，取消不关闭", async () => {
    const onClose = vi.fn();
    render(<LorebookManager onClose={onClose} />);
    await screen.findByText("苍山");
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
    fireEvent.change(screen.getByLabelText("内容"), { target: { value: "草稿" } });
    fireEvent.click(screen.getByRole("button", { name: "← 返回" }));
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(screen.getByLabelText("内容")).toHaveValue("草稿");
    fireEvent.click(screen.getByRole("button", { name: "← 返回" }));
    fireEvent.click(screen.getByRole("button", { name: "确认" }));
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("保存失败保留草稿和说明，等待中锁住写操作及返回", async () => {
    let reject!: (reason: string) => void;
    vi.mocked(saveWorldLorebook).mockImplementationOnce(() => new Promise((_, fail) => { reject = fail; }));
    mount();
    await screen.findByText("苍山");
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
    fireEvent.change(screen.getByLabelText("内容"), { target: { value: "草稿" } });
    fireEvent.change(screen.getByLabelText("修改说明（选填）"), { target: { value: "修改原因" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    expect(screen.getByLabelText("内容")).toBeDisabled();
    expect(screen.getByRole("button", { name: "新增章节" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "← 返回" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    expect(saveWorldLorebook).toHaveBeenCalledOnce();
    reject("磁盘写入失败");
    await screen.findByRole("alert");
    expect(screen.getByLabelText("内容")).toHaveValue("草稿");
    expect(screen.getByLabelText("修改说明（选填）")).toHaveValue("修改原因");
    expect(screen.getByRole("button", { name: "保存" })).toBeEnabled();
  });

  it("保存成功但读回失败时禁止重复提交，重新读取可恢复", async () => {
    vi.mocked(getWorldLorebook).mockResolvedValueOnce(VIEW).mockRejectedValueOnce("读回失败").mockResolvedValue(VIEW);
    mount();
    await screen.findByText("苍山");
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
    fireEvent.change(screen.getByLabelText("内容"), { target: { value: "新正文" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await screen.findByText(/保存已成功，但重新读取失败/);
    expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "新增章节" })).toBeDisabled();
    expect(screen.getByLabelText("内容")).toHaveValue("新正文");
    fireEvent.click(screen.getByRole("button", { name: "重新读取" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "新增章节" })).toBeEnabled());
    expect(saveWorldLorebook).toHaveBeenCalledOnce();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("只改章节标题时不改写未编辑关键词的空白、空串和内嵌换行", async () => {
    const view = structuredClone(VIEW);
    view.chapters[0].entries[0].keys = ["跨\n行", " 保留空格 ", ""];
    vi.mocked(getWorldLorebook).mockResolvedValueOnce(view);
    mount();
    await screen.findByText("苍山");
    fireEvent.click(screen.getAllByTestId("lorebook-chapter")[0]);
    fireEvent.change(screen.getByLabelText("章节标题"), { target: { value: "山川" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(saveWorldLorebook).toHaveBeenCalledOnce());
    expect(vi.mocked(saveWorldLorebook).mock.calls[0][0][0].entries[0].keys).toEqual(["跨\n行", " 保留空格 ", ""]);
    await waitFor(() => expect(screen.getByRole("button", { name: "保存" })).toBeDisabled());
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
    expect(screen.getByLabelText("关键词（每行一个）")).toHaveValue("跨\n行\n 保留空格 \n");
  });

  it("首次读取失败不显示成空世界，重试前禁止编辑", async () => {
    vi.mocked(getWorldLorebook).mockRejectedValueOnce("没有活跃会话");
    mount();
    await screen.findByRole("alert");
    expect(screen.getByRole("button", { name: "新增章节" })).toBeDisabled();
    expect(screen.queryByText(/这个世界还没有设定/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "重新读取" }));
    await screen.findByText("苍山");
    expect(screen.getByRole("button", { name: "新增章节" })).toBeEnabled();
  });
});
