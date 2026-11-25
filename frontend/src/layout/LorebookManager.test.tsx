import { describe, it, expect, vi, beforeEach } from "vitest";
import { act, render, screen, fireEvent, waitFor, within } from "@testing-library/react";
import "@testing-library/jest-dom/vitest";
import { LorebookManager } from "./LorebookManager";
import { armWorldReplay, getWorldLorebook, listSessions, revertWorldLorebook, saveWorldLorebook, setWorldEntryEnabled, type WorldViewDto } from "../api";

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
    listSessions: vi.fn(),
    saveWorldLorebook: vi.fn(),
    setWorldEntryEnabled: vi.fn(),
    revertWorldLorebook: vi.fn(),
    armWorldReplay: vi.fn(),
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

const HISTORY_VIEW: WorldViewDto = structuredClone(VIEW);
HISTORY_VIEW.chapters[0].entries[0].enabled = true;
const originalChapters = structuredClone(HISTORY_VIEW.chapters);
originalChapters[0].title = "旧时地理";
originalChapters[0].entries[0].content = "苍山旧称白岭。\n古道仍在。";
originalChapters[0].entries[0].keys = ["白岭", " 旧\n词 ", ""];
originalChapters[1].entries[0].enabled = false;
HISTORY_VIEW.history = [
  { version: 1, parent: 0, chapters: structuredClone(HISTORY_VIEW.chapters), reason: "修订山川", recorded_at: 1700000000 },
  { version: 0, parent: null, chapters: originalChapters, reason: "", recorded_at: 1690000000 },
];
let stored: WorldViewDto;

function appendVersion(chapters: WorldViewDto["chapters"], reason: string) {
  const parent = stored.history[0]?.version ?? null;
  const version = (parent ?? 0) + 1;
  stored = { ...stored, present: true, chapters: structuredClone(chapters), history: [
    { version, parent, chapters: structuredClone(chapters), reason, recorded_at: 1700000000 + version },
    ...stored.history,
  ] };
  return version;
}

function mount(sessionId: string | null = "story_00000001") {
  render(<LorebookManager sessionId={sessionId} onClose={() => {}} />);
}

function browseVersionZero() {
  fireEvent.click(screen.getByRole("button", { name: "版本历史" }));
  fireEvent.click(screen.getByRole("button", { name: "版本 0" }));
}

function editDraft() {
  fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
  fireEvent.change(screen.getByLabelText("内容"), { target: { value: "尚未保存的草稿" } });
  fireEvent.change(screen.getByLabelText("版本说明（选填）"), { target: { value: "草稿修改说明" } });
}

beforeEach(() => {
  vi.resetAllMocks();
  stored = structuredClone(VIEW);
  vi.mocked(listSessions).mockResolvedValue([
    { session_id: "story_00000001", title: "甲世界", turn_count: 3, last_user_message_at: null, last_reply_at: null },
  ]);
  vi.mocked(getWorldLorebook).mockImplementation(async () => structuredClone(stored));
  vi.mocked(saveWorldLorebook).mockImplementation(async (_sessionId, chapters, reason) => appendVersion(chapters.map((ch, i) => ({
    ...ch, id: ch.id || `saved_ch_${i}`,
    entries: ch.entries.map((entry, j) => ({ ...entry, id: entry.id || `saved_entry_${i}_${j}`, enabled: true })),
  })), reason));
  vi.mocked(setWorldEntryEnabled).mockImplementation(async (_sessionId, id, enabled) => {
    stored.enabled[id] = enabled;
  });
  vi.mocked(revertWorldLorebook).mockImplementation(async (_sessionId, to, reason) => {
    const target = stored.history.find((item) => item.version === to);
    if (!target) throw new Error(`版本 ${to} 不存在`);
    return appendVersion(target.chapters, reason || `回退到版本 ${to}`);
  });
  vi.mocked(armWorldReplay).mockResolvedValue(undefined);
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
    fireEvent.change(screen.getByLabelText("版本说明（选填）"), { target: { value: "补充地理" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await screen.findByText("已保存为版本 1");
    const [, chapters, reason] = vi.mocked(saveWorldLorebook).mock.calls[0];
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
    await screen.findByText(/还没有写过设定集/);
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
    const chapters = vi.mocked(saveWorldLorebook).mock.calls[0][1];
    expect(chapters.map((ch) => ch.id)).toEqual(["", ""]);
    expect(chapters.flatMap((ch) => ch.entries.map((e) => e.id))).toEqual(["", "", ""]);
    expect(chapters.flatMap((ch) => ch.entries.map((e) => e.name))).toEqual(["一", "二", "三"]);
    await waitFor(() => expect(screen.getByRole("switch")).toBeEnabled());
    expect(screen.getByLabelText("条目名称")).toHaveValue("一");
    expect(screen.getByLabelText("内容")).toHaveValue("正文一");
    expect(screen.getAllByTestId("lorebook-chapter")).toHaveLength(2);
    expect(screen.getAllByTestId("lorebook-entry")).toHaveLength(3);
    fireEvent.click(screen.getByRole("switch"));
    await waitFor(() => expect(setWorldEntryEnabled).toHaveBeenCalledWith("story_00000001", "saved_entry_0_0", false));
  });

  it("开关即时保存，不产生内容版本，也不覆盖草稿；放弃只撤销内容", async () => {
    mount();
    await screen.findByText("苍山");
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
    fireEvent.change(screen.getByLabelText("内容"), { target: { value: "尚未保存的正文" } });
    fireEvent.click(screen.getByRole("switch"));
    await waitFor(() => expect(screen.getByRole("switch")).toHaveAttribute("aria-checked", "true"));
    expect(setWorldEntryEnabled).toHaveBeenCalledWith("story_00000001", "entry_mountain", true);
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
    expect(vi.mocked(saveWorldLorebook).mock.calls[0][1].map((ch) => ch.id)).toEqual(["ch_rules"]);
  });

  it("确认框用共享按钮 token：危险动作实红、重播强调色、取消平底", async () => {
    mount();
    await screen.findByText("苍山");
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);

    fireEvent.click(screen.getByRole("button", { name: "删除条目" }));
    expect(screen.getByRole("button", { name: "取消" }).className).toContain("cm-btn");
    expect(screen.getByRole("button", { name: "取消" }).className).not.toContain("cm-btn-page");
    expect(screen.getByRole("button", { name: "确认" }).className).toContain("cm-btn-danger-solid");
    fireEvent.click(screen.getByRole("button", { name: "取消" }));

    fireEvent.click(screen.getByRole("button", { name: "重播世界设定" }));
    expect(screen.getByRole("button", { name: "确认" }).className).toContain("cm-btn-accent");
  });

  it("页面内按钮统一走共享的 cm-btn-page，字段与输入框走 cm-field / cm-form-input", async () => {
    mount();
    await screen.findByText("苍山");

    expect(screen.getByRole("button", { name: /返回/ }).className).toContain("cm-btn-page");
    expect(screen.getByRole("button", { name: "新增章节" }).className).toContain("cm-btn-page");
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
    expect(screen.getByRole("button", { name: "删除条目" }).className).toContain("cm-btn-page");

    // 页面私有的两套类名（lb-button / lb-input / lb-field）不再出现。
    expect(document.querySelector('[class*="lb-button"]')).toBeNull();
    expect(document.querySelector("input")!.className).toContain("cm-form-input");
    expect(document.querySelector("label")!.className).toContain("cm-field");
  });

  it("返回前确认未保存草稿，取消不关闭", async () => {
    const onClose = vi.fn();
    render(<LorebookManager sessionId="story_00000001" onClose={onClose} />);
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
    fireEvent.change(screen.getByLabelText("版本说明（选填）"), { target: { value: "修改原因" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    expect(screen.getByLabelText("内容")).toBeDisabled();
    expect(screen.getByRole("button", { name: "新增章节" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "← 返回" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    expect(saveWorldLorebook).toHaveBeenCalledOnce();
    reject("磁盘写入失败");
    await screen.findByRole("alert");
    expect(screen.getByLabelText("内容")).toHaveValue("草稿");
    expect(screen.getByLabelText("版本说明（选填）")).toHaveValue("修改原因");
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
    expect(vi.mocked(saveWorldLorebook).mock.calls[0][1][0].entries[0].keys).toEqual(["跨\n行", " 保留空格 ", ""]);
    await waitFor(() => expect(screen.getByRole("button", { name: "保存" })).toBeDisabled());
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
    expect(screen.getByLabelText("关键词（每行一个）")).toHaveValue("跨\n行\n 保留空格 \n");
  });

  it("首次读取失败不显示成空世界，重试前禁止编辑", async () => {
    vi.mocked(getWorldLorebook).mockRejectedValueOnce("没有活跃会话");
    mount();
    await screen.findByRole("alert");
    expect(screen.getByRole("button", { name: "新增章节" })).toBeDisabled();
    expect(screen.queryByText(/还没有写过设定集/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "重新读取" }));
    await screen.findByText("苍山");
    expect(screen.getByRole("button", { name: "新增章节" })).toBeEnabled();
  });
});

describe("世界设定版本历史与回退", () => {
  beforeEach(() => { stored = structuredClone(HISTORY_VIEW); });

  it("按最新在前展示含版本 0 的列表、父版本 0、Unix 秒时间及只读历史快照", async () => {
    mount();
    await screen.findByText("苍山");
    fireEvent.click(screen.getByRole("button", { name: "版本历史" }));
    const rows = screen.getAllByTestId("lorebook-version");
    expect(rows.map((row) => row.getAttribute("aria-label"))).toEqual(["版本 1（当前）", "版本 0"]);
    expect(rows[0]).toHaveAttribute("aria-pressed", "true");
    expect(within(rows[0]).getByText("父版本：0")).toBeInTheDocument();
    expect(within(rows[0]).getByText("说明：修订山川")).toBeInTheDocument();
    const timestamp = rows[0].querySelector("time")!;
    expect(timestamp).toHaveAttribute("datetime", new Date(1700000000 * 1000).toISOString());
    expect(timestamp.textContent).toBe(new Date(1700000000 * 1000).toLocaleString());
    expect(screen.queryByRole("button", { name: /回退到版本/ })).not.toBeInTheDocument();
    fireEvent.click(rows[1]);
    expect(rows[1]).toHaveAttribute("aria-pressed", "true");
    expect(within(rows[1]).getByText("父版本：无")).toBeInTheDocument();
    // 没有说明的版本不渲染「说明：」这个空冒号。
    expect(within(rows[1]).queryByText(/^说明：/)).toBeNull();
    const preview = within(screen.getByRole("region", { name: "历史版本预览" }));
    expect(preview.getByRole("heading", { name: "旧时地理" })).toBeInTheDocument();
    const mountain = within(preview.getByRole("article", { name: "苍山" }));
    expect(mountain.getByText(/苍山旧称白岭/).textContent).toBe("苍山旧称白岭。\n古道仍在。");
    expect(mountain.getAllByRole("listitem").map((key) => key.textContent)).toEqual(["白岭", " 旧\n词 ", ""]);
    expect(mountain.getByText("历史启用快照：已启用")).toBeInTheDocument();
    expect(mountain.getByText("当前运行时开关：已停用")).toBeInTheDocument();
    expect(mountain.queryByRole("textbox")).not.toBeInTheDocument();
    expect(mountain.queryByRole("switch")).not.toBeInTheDocument();
    const night = within(preview.getByRole("article", { name: "夜行禁" }));
    expect(night.getByText("历史启用快照：已停用")).toBeInTheDocument();
    expect(night.getByText("当前运行时开关：已启用")).toBeInTheDocument();
    expect(night.getByText("关键词：无关键词")).toBeInTheDocument();
    expect(getWorldLorebook).toHaveBeenCalledTimes(1);
    expect(saveWorldLorebook).not.toHaveBeenCalled();
    expect(revertWorldLorebook).not.toHaveBeenCalled();
    expect(setWorldEntryEnabled).not.toHaveBeenCalled();
    expect(armWorldReplay).not.toHaveBeenCalled();
  });

  it("浏览往返保留草稿、两种说明、编辑选择和折叠状态，历史模式禁用隐藏草稿操作", async () => {
    mount();
    await screen.findByText("苍山");
    editDraft();
    fireEvent.click(screen.getByRole("button", { name: "折叠 地理" }));
    browseVersionZero();
    fireEvent.change(screen.getByLabelText("版本说明（选填）"), { target: { value: "回退说明草稿" } });
    expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "放弃修改" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "当前设定" }));
    expect(screen.getByLabelText("内容")).toHaveValue("尚未保存的草稿");
    expect(screen.getByLabelText("版本说明（选填）")).toHaveValue("草稿修改说明");
    expect(screen.getByRole("button", { name: "展开 地理" })).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByRole("button", { name: "保存" })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "展开 地理" }));
    expect(screen.getAllByTestId("lorebook-entry")[0]).toHaveAttribute("data-active", "true");
    fireEvent.click(screen.getByRole("button", { name: "版本历史" }));
    expect(screen.getByRole("button", { name: "版本 0" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByLabelText("版本说明（选填）")).toHaveValue("回退说明草稿");
    expect(getWorldLorebook).toHaveBeenCalledOnce();
    expect(saveWorldLorebook).not.toHaveBeenCalled();
    expect(revertWorldLorebook).not.toHaveBeenCalled();
  });

  it("空历史不捏造版本或回退入口", async () => {
    stored.history = [];
    mount();
    await screen.findByText("苍山");
    fireEvent.click(screen.getByRole("button", { name: "版本历史" }));
    expect(screen.getByText("暂无版本历史。")).toBeInTheDocument();
    expect(screen.getByText("没有可预览的历史版本")).toBeInTheDocument();
    expect(screen.queryByTestId("lorebook-version")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /回退到版本/ })).not.toBeInTheDocument();
    // 已创建的空历史世界仍是 present；重播不依赖前端是否拿到版本列表。
    expect(screen.getByRole("button", { name: "重播世界设定" })).toBeEnabled();
  });

  it("版本 0 可作为最新版本，无条目的章节预览有真实空态", async () => {
    stored.history = [structuredClone(HISTORY_VIEW.history[1])];
    stored.history[0].chapters = [{ id: "empty", title: "空章", entries: [] }];
    stored.chapters = stored.history[0].chapters;
    mount();
    await screen.findByText("空章");
    fireEvent.click(screen.getByRole("button", { name: "版本历史" }));
    expect(screen.getByRole("button", { name: "版本 0（当前）" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("heading", { name: "版本 0 · 只读预览" })).toBeInTheDocument();
    expect(screen.getByText("这一章还没有条目。")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /回退到版本/ })).not.toBeInTheDocument();
  });

  it("回退数字 0 追加新版本而非删历史，读回替换草稿并保留停用开关和原始关键词", async () => {
    mount();
    await screen.findByText("苍山");
    editDraft();
    fireEvent.click(screen.getByRole("button", { name: "折叠 地理" }));
    browseVersionZero();
    fireEvent.click(screen.getByRole("button", { name: "回退到版本 0" }));
    fireEvent.click(screen.getByRole("button", { name: "确认" }));
    await screen.findByText("已回退到版本 0，并追加为版本 2");
    await waitFor(() => expect(screen.getByRole("button", { name: "当前设定" })).toHaveAttribute("aria-pressed", "true"));
    expect(revertWorldLorebook).toHaveBeenCalledExactlyOnceWith("story_00000001", 0, "");
    expect(stored.history.map((item) => item.version)).toEqual([2, 1, 0]);
    expect(stored.history[0].parent).toBe(1);
    expect(stored.history.slice(1)).toEqual(HISTORY_VIEW.history);
    expect(stored.enabled).toEqual(HISTORY_VIEW.enabled);
    expect(stored.chapters).toEqual(HISTORY_VIEW.history[1].chapters);
    expect(getWorldLorebook).toHaveBeenCalledTimes(2);
    expect(saveWorldLorebook).not.toHaveBeenCalled();
    expect(setWorldEntryEnabled).not.toHaveBeenCalled();
    expect(screen.getByText("选择一个章节或条目，或新增章节")).toBeInTheDocument();
    expect(screen.getAllByTestId("lorebook-entry")).toHaveLength(3);
    expect(screen.getByLabelText("版本说明（选填）")).toHaveValue("");
    expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
    expect(screen.getByLabelText("内容")).toHaveValue("苍山旧称白岭。\n古道仍在。");
    expect(screen.getByLabelText("关键词（每行一个）")).toHaveValue("白岭\n 旧\n词 \n");
    expect(screen.getByRole("switch")).toHaveAttribute("aria-checked", "false");
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[2]);
    expect(stored.chapters[1].entries[0].enabled).toBe(false);
    expect(stored.enabled.entry_night).toBeUndefined();
    expect(screen.getByRole("switch")).toHaveAttribute("aria-checked", "true");
    fireEvent.click(screen.getByRole("switch"));
    await waitFor(() => expect(setWorldEntryEnabled).toHaveBeenCalledExactlyOnceWith("story_00000001", "entry_night", false));
    expect(screen.getByRole("switch")).toHaveAttribute("aria-checked", "false");
    fireEvent.click(screen.getByRole("button", { name: "版本历史" }));
    expect(screen.getAllByTestId("lorebook-version").map((row) => row.getAttribute("aria-label"))).toEqual(["版本 2（当前）", "版本 1", "版本 0"]);
    expect(screen.queryByRole("button", { name: "回退到版本 2" })).not.toBeInTheDocument();
  });

  it("回退确认明示追加、保留历史开关及脏草稿后果，取消回退和历史中返回均保留草稿", async () => {
    const onClose = vi.fn();
    render(<LorebookManager sessionId="story_00000001" onClose={onClose} />);
    await screen.findByText("苍山");
    editDraft();
    browseVersionZero();
    fireEvent.change(screen.getByLabelText("版本说明（选填）"), { target: { value: "暂不回退" } });
    fireEvent.click(screen.getByRole("button", { name: "回退到版本 0" }));
    const dialog = screen.getByRole("alertdialog");
    expect(dialog).toHaveTextContent("追加为一个新版本");
    expect(dialog).toHaveTextContent("保留全部历史和当前运行时开关");
    expect(dialog).toHaveTextContent("回退成功后将替换未保存的草稿");
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(screen.getByLabelText("版本说明（选填）")).toHaveValue("暂不回退");
    fireEvent.click(screen.getByRole("button", { name: "← 返回" }));
    expect(screen.getByRole("alertdialog")).toHaveTextContent("放弃未保存的内容修改并返回");
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(onClose).not.toHaveBeenCalled();
    expect(revertWorldLorebook).not.toHaveBeenCalled();
    expect(getWorldLorebook).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", { name: "当前设定" }));
    expect(screen.getByLabelText("内容")).toHaveValue("尚未保存的草稿");
    expect(screen.getByLabelText("版本说明（选填）")).toHaveValue("草稿修改说明");
  });

  it("回退写入失败保留草稿、选择与回退说明，不读回也不显示成功", async () => {
    vi.mocked(revertWorldLorebook).mockRejectedValueOnce("版本不存在");
    mount();
    await screen.findByText("苍山");
    editDraft();
    browseVersionZero();
    fireEvent.change(screen.getByLabelText("版本说明（选填）"), { target: { value: "恢复旧称" } });
    fireEvent.click(screen.getByRole("button", { name: "回退到版本 0" }));
    fireEvent.click(screen.getByRole("button", { name: "确认" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("回退失败：版本不存在");
    expect(revertWorldLorebook).toHaveBeenCalledExactlyOnceWith("story_00000001", 0, "恢复旧称");
    expect(getWorldLorebook).toHaveBeenCalledOnce();
    expect(screen.queryByText(/已回退到版本/)).not.toBeInTheDocument();
    expect(screen.getByLabelText("版本说明（选填）")).toHaveValue("恢复旧称");
    expect(screen.getByRole("button", { name: "回退到版本 0" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "版本 0" })).toHaveAttribute("aria-pressed", "true");
    expect(stored).toEqual(HISTORY_VIEW);
    fireEvent.click(screen.getByRole("button", { name: "当前设定" }));
    expect(screen.getByLabelText("内容")).toHaveValue("尚未保存的草稿");
    expect(screen.getByLabelText("版本说明（选填）")).toHaveValue("草稿修改说明");
  });

  it("回退等待中同步防双击，锁定所有写入、模式、版本选择和返回", async () => {
    let release!: () => void;
    const commit = vi.mocked(revertWorldLorebook).getMockImplementation()!;
    vi.mocked(revertWorldLorebook).mockImplementationOnce(async (sessionId, to, reason) => {
      await new Promise<void>((resolve) => { release = resolve; });
      return commit(sessionId, to, reason);
    });
    mount();
    await screen.findByText("苍山");
    editDraft();
    browseVersionZero();
    fireEvent.click(screen.getByRole("button", { name: "回退到版本 0" }));
    const confirmButton = screen.getByRole("button", { name: "确认" });
    act(() => { fireEvent.click(confirmButton); fireEvent.click(confirmButton); });
    expect(revertWorldLorebook).toHaveBeenCalledOnce();
    for (const name of ["回退到版本 0", "重播世界设定", "保存", "放弃修改", "当前设定", "版本历史", "版本 1（当前）", "← 返回"]) {
      expect(screen.getByRole("button", { name })).toBeDisabled();
    }
    expect(screen.getByLabelText("版本说明（选填）")).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "回退到版本 0" }));
    fireEvent.click(screen.getByRole("button", { name: "重播世界设定" }));
    expect(revertWorldLorebook).toHaveBeenCalledOnce();
    expect(armWorldReplay).not.toHaveBeenCalled();
    expect(getWorldLorebook).toHaveBeenCalledOnce();
    await act(async () => release());
    await screen.findByText("已回退到版本 0，并追加为版本 2");
    expect(screen.getByRole("button", { name: "版本历史" })).toBeEnabled();
    expect(revertWorldLorebook).toHaveBeenCalledOnce();
  });

  it("回退提交后读失败禁止再回退、重播及保存，重复读取只读不重提，恢复后返回当前设定", async () => {
    mount();
    await screen.findByText("苍山");
    editDraft();
    browseVersionZero();
    vi.mocked(getWorldLorebook).mockRejectedValueOnce("读回失败");
    fireEvent.click(screen.getByRole("button", { name: "回退到版本 0" }));
    fireEvent.click(screen.getByRole("button", { name: "确认" }));
    await screen.findByText(/回退已成功，但重新读取失败/);
    expect(screen.getByText("已回退到版本 0，并追加为版本 2")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "回退到版本 0" })).toBeDisabled();
    expect(screen.getByLabelText("版本说明（选填）")).toBeDisabled();
    expect(screen.getByRole("button", { name: "重播世界设定" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "回退到版本 0" }));
    fireEvent.click(screen.getByRole("button", { name: "当前设定" }));
    expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "新增章节" })).toBeDisabled();
    expect(screen.getByRole("switch")).toBeDisabled();
    expect(screen.getByLabelText("内容")).toHaveValue("尚未保存的草稿");
    browseVersionZero();
    vi.mocked(getWorldLorebook).mockRejectedValueOnce("仍无法读取");
    fireEvent.click(screen.getByRole("button", { name: "重新读取" }));
    await screen.findByText(/读取世界设定失败：仍无法读取/);
    expect(screen.getByRole("button", { name: "回退到版本 0" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "重播世界设定" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "重新读取" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "当前设定" })).toHaveAttribute("aria-pressed", "true"));
    expect(screen.getByRole("button", { name: "新增章节" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "重播世界设定" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "重新读取" })).not.toBeInTheDocument();
    expect(revertWorldLorebook).toHaveBeenCalledExactlyOnceWith("story_00000001", 0, "");
    expect(saveWorldLorebook).not.toHaveBeenCalled();
    expect(armWorldReplay).not.toHaveBeenCalled();
    expect(stored.history.map((item) => item.version)).toEqual([2, 1, 0]);
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
    expect(screen.getByLabelText("内容")).toHaveValue("苍山旧称白岭。\n古道仍在。");
    expect(screen.getByRole("switch")).toHaveAttribute("aria-checked", "false");
  });
});

describe("世界设定重播", () => {
  beforeEach(() => { stored = structuredClone(HISTORY_VIEW); });

  it("没有正在运行的世界：说明的是「没有在跑」，不是「选错了世界」", async () => {
    mount(null);
    await screen.findByText("地理");
    expect(screen.getByRole("button", { name: "重播世界设定" })).toBeDisabled();
    expect(screen.getByText("当前没有正在运行的世界。")).toBeInTheDocument();
    expect(screen.queryByText("重播只对正在运行的世界生效。")).toBeNull();
  });

  it("首次读取等待中禁止重播，读取成功后可用", async () => {
    let resolve!: (view: WorldViewDto) => void;
    vi.mocked(getWorldLorebook).mockImplementationOnce(() => new Promise((done) => { resolve = done; }));
    mount();
    expect(screen.getByRole("button", { name: "重播世界设定" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "重播世界设定" }));
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    await act(async () => resolve(HISTORY_VIEW));
    expect(screen.getByRole("button", { name: "重播世界设定" })).toBeEnabled();
    expect(armWorldReplay).not.toHaveBeenCalled();
  });

  it("未创建世界的空态禁用重播，未保存的新章节也不使其可用", async () => {
    stored = { present: false, chapters: [], history: [], enabled: {} };
    mount();
    await screen.findByText(/还没有写过设定集/);
    expect(screen.getByRole("button", { name: "重播世界设定" })).toBeDisabled();
    // 不可用不是沉默的：工具条在按钮旁说明是「没有设定集」，不是「不在跑」。
    expect(screen.getByText("所选世界还没有设定集。")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "新增章节" }));
    fireEvent.change(screen.getByLabelText("章节标题"), { target: { value: "尚未创建" } });
    expect(screen.getByRole("button", { name: "重播世界设定" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "版本历史" }));
    expect(screen.getByText("暂无版本历史。")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "重播世界设定" })).toBeDisabled();
    expect(armWorldReplay).not.toHaveBeenCalled();
  });

  it("读取失败不冒充空历史，重新读取后才允许重播", async () => {
    vi.mocked(getWorldLorebook).mockRejectedValueOnce("无活跃会话");
    mount();
    await screen.findByRole("alert");
    expect(screen.getByRole("button", { name: "重播世界设定" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "版本历史" }));
    expect(screen.getByText("无法读取版本历史。")).toBeInTheDocument();
    expect(screen.queryByText("暂无版本历史。")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "重新读取" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "重播世界设定" })).toBeEnabled());
    expect(armWorldReplay).not.toHaveBeenCalled();
  });

  it("历史预览中确认重播只安排已保存当前内容，只作用于选中的世界、不读回、不保存草稿", async () => {
    mount();
    await screen.findByText("苍山");
    editDraft();
    browseVersionZero();
    fireEvent.change(screen.getByLabelText("版本说明（选填）"), { target: { value: "保留回退原因" } });
    fireEvent.click(screen.getByRole("button", { name: "重播世界设定" }));
    const dialog = screen.getByRole("alertdialog");
    expect(dialog).toHaveTextContent("将在下一个角色回合生效");
    expect(dialog).toHaveTextContent("按届时已保存的内容和开关状态读取");
    expect(dialog).toHaveTextContent("不包含未保存草稿或预览中的历史版本");
    expect(dialog).toHaveTextContent("当前有未保存修改");
    expect(armWorldReplay).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(armWorldReplay).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "重播世界设定" }));
    fireEvent.click(screen.getByRole("button", { name: "确认" }));
    await screen.findByText(/已安排重播设定集/);
    expect(armWorldReplay).toHaveBeenCalledExactlyOnceWith("story_00000001");
    expect(getWorldLorebook).toHaveBeenCalledOnce();
    expect(saveWorldLorebook).not.toHaveBeenCalled();
    expect(setWorldEntryEnabled).not.toHaveBeenCalled();
    expect(revertWorldLorebook).not.toHaveBeenCalled();
    expect(stored).toEqual(HISTORY_VIEW);
    expect(screen.queryByText(/模型已读取|重播完成/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "版本 0" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByLabelText("版本说明（选填）")).toHaveValue("保留回退原因");
    fireEvent.click(screen.getByRole("button", { name: "当前设定" }));
    expect(screen.getByLabelText("内容")).toHaveValue("尚未保存的草稿");
    expect(screen.getByLabelText("版本说明（选填）")).toHaveValue("草稿修改说明");
    expect(screen.getByRole("button", { name: "保存" })).toBeEnabled();
  });

  it.each(["current", "history"])("重播在 %s 等待时防双击并锁定操作，失败可重试且草稿与说明不变", async (mode) => {
    let reject!: (reason: string) => void;
    vi.mocked(armWorldReplay).mockImplementationOnce(() => new Promise((_, fail) => { reject = fail; }));
    mount();
    await screen.findByText("苍山");
    editDraft();
    if (mode === "history") {
      browseVersionZero();
      fireEvent.change(screen.getByLabelText("版本说明（选填）"), { target: { value: "保留回退说明" } });
    }
    fireEvent.click(screen.getByRole("button", { name: "重播世界设定" }));
    const confirmButton = screen.getByRole("button", { name: "确认" });
    act(() => { fireEvent.click(confirmButton); fireEvent.click(confirmButton); });
    expect(armWorldReplay).toHaveBeenCalledExactlyOnceWith("story_00000001");
    for (const name of ["重播世界设定", "保存", "放弃修改", "当前设定", "版本历史", "← 返回"]) {
      expect(screen.getByRole("button", { name })).toBeDisabled();
    }
    if (mode === "history") {
      expect(screen.getByRole("button", { name: "回退到版本 0" })).toBeDisabled();
      expect(screen.getByRole("button", { name: "版本 1（当前）" })).toBeDisabled();
      expect(screen.getByLabelText("版本说明（选填）")).toBeDisabled();
    } else {
      expect(screen.getByRole("switch")).toBeDisabled();
      expect(screen.getByRole("button", { name: "新增章节" })).toBeDisabled();
      expect(screen.getByLabelText("内容")).toBeDisabled();
      expect(screen.getByLabelText("版本说明（选填）")).toBeDisabled();
    }
    fireEvent.click(screen.getByRole("button", { name: "重播世界设定" }));
    expect(armWorldReplay).toHaveBeenCalledOnce();
    await act(async () => reject("安排失败"));
    expect(screen.getByRole("alert")).toHaveTextContent("安排重播失败：安排失败");
    expect(screen.queryByText(/已安排当前世界|模型已读取|重播完成/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "重播世界设定" })).toBeEnabled();
    if (mode === "history") expect(screen.getByLabelText("版本说明（选填）")).toHaveValue("保留回退说明");
    fireEvent.click(screen.getByRole("button", { name: "当前设定" }));
    expect(screen.getByLabelText("内容")).toHaveValue("尚未保存的草稿");
    expect(screen.getByLabelText("版本说明（选填）")).toHaveValue("草稿修改说明");
    fireEvent.click(screen.getByRole("button", { name: "重播世界设定" }));
    fireEvent.click(screen.getByRole("button", { name: "确认" }));
    await screen.findByText(/已安排重播设定集/);
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.getByLabelText("内容")).toHaveValue("尚未保存的草稿");
    expect(vi.mocked(armWorldReplay).mock.calls).toEqual([["story_00000001"], ["story_00000001"]]);
    expect(getWorldLorebook).toHaveBeenCalledOnce();
    expect(saveWorldLorebook).not.toHaveBeenCalled();
    expect(revertWorldLorebook).not.toHaveBeenCalled();
    expect(setWorldEntryEnabled).not.toHaveBeenCalled();
  });
});

describe("世界设定按世界分开", () => {
  /** 乙世界只有一章一条，内容与甲世界不重叠 —— 换来换去一眼看得出换没换。 */
  const OTHER_VIEW: WorldViewDto = {
    present: true,
    enabled: {},
    history: [],
    chapters: [
      {
        id: "ch_other",
        title: "乙章",
        entries: [{ id: "e_other", name: "乙条", content: "只属于乙世界。", keys: [], enabled: true }],
      },
    ],
  };

  const TWO_WORLDS = [
    { session_id: "story_00000001", title: "甲世界", turn_count: 3, last_user_message_at: null, last_reply_at: null },
    { session_id: "story_00000002", title: "乙世界", turn_count: 1, last_user_message_at: null, last_reply_at: null },
  ];

  function pick(worlds: { session_id: string; title: string }[]) {
    vi.mocked(listSessions).mockResolvedValue(worlds as never);
    vi.mocked(getWorldLorebook).mockImplementation(async (sessionId) =>
      sessionId === "story_00000002" ? structuredClone(OTHER_VIEW) : structuredClone(VIEW),
    );
  }

  it("左列点另一个世界：右栏换成那个世界的设定集，保存写到那个世界", async () => {
    pick(TWO_WORLDS);
    mount();
    await waitFor(() => {
      expect(screen.getByText("地理")).toBeTruthy();
    });

    fireEvent.click(await screen.findByRole("button", { name: /乙世界/ }));
    await waitFor(() => {
      expect(screen.getByText("乙章")).toBeTruthy();
    });
    expect(screen.queryByText("地理")).toBeNull();
    expect(getWorldLorebook).toHaveBeenLastCalledWith("story_00000002");
    // 乙世界不在跑：重播不可用，原因写在按钮旁，不让人对着一颗灰按钮猜。
    expect(screen.getByRole("button", { name: "重播世界设定" })).toBeDisabled();
    expect(screen.getByText("重播只对正在运行的世界生效。")).toBeInTheDocument();

    // 改动落在选中的那个世界，不是打开页面时在跑的那个。
    fireEvent.click(screen.getAllByTestId("lorebook-entry")[0]);
    fireEvent.change(screen.getByLabelText("内容"), { target: { value: "乙世界的改动" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await screen.findByText(/已保存为版本/);
    expect(vi.mocked(saveWorldLorebook).mock.calls[0][0]).toBe("story_00000002");
  });

  it("有未保存草稿时切世界先确认：取消留在原世界且草稿还在，确认才换", async () => {
    pick(TWO_WORLDS);
    mount();
    await waitFor(() => {
      expect(screen.getByText("苍山")).toBeTruthy();
    });
    editDraft();

    fireEvent.click(screen.getByRole("button", { name: /乙世界/ }));
    expect(screen.getByText("放弃未保存的内容修改并切换到该世界？即时开关不受影响。")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(getWorldLorebook).toHaveBeenCalledOnce();
    // 留在原世界：树还是甲世界的两章，草稿也没被丢。
    expect(screen.getAllByTestId("lorebook-chapter")).toHaveLength(2);
    expect(screen.getByLabelText("内容")).toHaveValue("尚未保存的草稿");

    fireEvent.click(screen.getByRole("button", { name: /乙世界/ }));
    fireEvent.click(screen.getByRole("button", { name: "确认" }));
    await waitFor(() => {
      expect(screen.getByText("乙章")).toBeTruthy();
    });
    expect(getWorldLorebook).toHaveBeenLastCalledWith("story_00000002");
  });
});
