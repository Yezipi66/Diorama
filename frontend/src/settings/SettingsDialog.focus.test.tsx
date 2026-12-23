import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import { SettingsDialog } from "./SettingsDialog";

const getSettings = vi.fn();
const listPromptTemplates = vi.fn();

vi.mock("../api", () => ({
  getSettings: () => getSettings(),
  listPromptTemplates: () => listPromptTemplates(),
  saveSettings: () => Promise.resolve(),
  clearApiKey: () => Promise.resolve(),
  // 「连接与模型」页读端点清单；这里给一条，让卡片上的标签也进文案自检。
  listEndpoints: () =>
    Promise.resolve([
      {
        id: "ep1",
        name: "A 网关",
        base_url: "https://a.example/v1",
        api_key: "••••••••",
        models: ["gpt-4.1", "gpt-4.1-mini"],
      },
    ]),
  saveLlmRouting: () => Promise.resolve(),
  probeEndpointModels: () => Promise.resolve([]),
  getStartupInfo: () =>
    Promise.resolve({
      cards_dir: "/cards",
      store: "/memory.db",
      config_dir: "/home/user/.config/diorama",
      user_cards: [],
      characters: [],
    }),
}));

beforeEach(() => {
  getSettings.mockReset();
  getSettings.mockResolvedValue({
    chat_api_key: "",
    write_api_key: "",
    director_api_key: "",
    state_api_key: "",
    card_api_key: "",
    history_window: 20,
    history_records_per_turn: 10,
    delete_memories_with_session: false,
  });
  listPromptTemplates.mockReset();
  listPromptTemplates.mockResolvedValue([]);
});

/**
 * 从删除确认弹窗跳进来时，设置页要滚到「删除世界」那一节。
 *
 * 定位按 `data-slot` 查，不按标题文字——标题改名不能让跳转失效。
 * 这一条锁住的就是这个选择：将来有人改成按文字找，这里会红。
 */
describe("设置页分区定位", () => {
  it("focusSection=session 时把该节滚入视野", async () => {
    const scrollIntoView = vi.fn();
    const original = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = scrollIntoView;
    try {
      render(<SettingsDialog open onOpenChange={() => {}} focusSection="session" />);
      await screen.findByText("删除世界");
      await waitFor(() => expect(scrollIntoView).toHaveBeenCalled());
      const target = document.querySelector('[data-slot="settings-session"]');
      expect(target).not.toBeNull();
    } finally {
      Element.prototype.scrollIntoView = original;
    }
  });

  it("顶栏入口不定位，默认落在连接与模型页", async () => {
    const scrollIntoView = vi.fn();
    const original = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = scrollIntoView;
    try {
      render(<SettingsDialog open onOpenChange={() => {}} />);
      await screen.findByRole("button", { name: "连接与模型" });
      await waitFor(() => expect(getSettings).toHaveBeenCalled());
      expect(
        document.querySelector('[data-settings-page="overview"]')?.getAttribute("aria-current"),
      ).toBe("page");
      expect(scrollIntoView).not.toHaveBeenCalled();
    } finally {
      Element.prototype.scrollIntoView = original;
    }
  });

  it("导航按系统分，五个系统页在连接与模型之下", async () => {
    render(<SettingsDialog open onOpenChange={() => {}} />);
    for (const label of ["连接与模型", "对话", "导演", "状态", "写入", "角色与立绘", "世界与数据"]) {
      expect(screen.getByRole("button", { name: label })).toBeTruthy();
    }
    expect(screen.queryByRole("button", { name: "UI 体验" })).toBeNull();
  });

  it("窄屏导航是两级：顶级分组按钮横排滚动，页按钮让位给正文里的子页签", async () => {
    render(<SettingsDialog open onOpenChange={() => {}} />);
    const nav = await screen.findByRole("navigation", { name: "设置导航" });
    expect(nav.className).toContain("overflow-x-auto");
    expect(nav.className).toContain("min-w-0");
    // grid-cols-1 即 minmax(auto,1fr)，会被页签撑宽而让横向滚动失效。
    const grid = nav.parentElement as HTMLElement;
    expect(grid.className.split(/\s+/)).toContain("grid-cols-[minmax(0,1fr)]");
    expect(grid.className.split(/\s+/)).not.toContain("grid-cols-1");
    // 顶级分组按钮横排：不换行、不被压缩。
    const groupTab = screen.getByRole("button", { name: "模型与通道" });
    expect(groupTab.className).toContain("shrink-0");
    expect(groupTab.className).toContain("whitespace-nowrap");
    // 页按钮不再上手机导航（那是十来页平铺的旧观感）；同名切换点在正文
    // 顶部，角色是 tab 而不是 button。
    const pageTab = screen.getByRole("button", { name: "角色与立绘" });
    expect(pageTab.className).toContain("hidden");
    expect(pageTab.className).toContain("sm:block");
    expect(screen.getByRole("tab", { name: "角色与立绘" })).toBeTruthy();
  });
});
