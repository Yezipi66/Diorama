import { describe, it, expect, beforeEach, vi } from "vitest";
import { render, screen, waitFor, fireEvent, within } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import type { Mock } from "vitest";
import { CharacterManager } from "./CharacterManager";
import { fillCardDraft, listCardProposals } from "../api";

/**
 * 草稿的审阅走「生成角色」那个对话框，不另画一份四行输入。
 *
 * 这条链是 owner 画的流程里 C 那一段：提案（预填好的请求表单）→ 用户批准 →
 * 生成。批准的动作在对话框里点「生成」，四行可以改，改完随 `fill_draft` 存回
 * 草稿再生成。
 *
 * 只钉接线，不钉外观：面板点「审阅」→ 对话框预填 → 点「生成」→ 调用带改动。
 */

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));
vi.mock("../character/portrait", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../character/portrait")>();
  return {
    ...actual,
    loadPortraitFromCards: vi.fn(async () => null),
    loadPortrait: vi.fn(async () => null),
  };
});

vi.mock("../api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api")>();
  return {
    ...actual,
    getStartupInfo: vi.fn(async () => ({
      cards_dir: "/cards",
      store: "/store.db",
      config_dir: "/config",
      user_cards: [],
      characters: [],
      clubs: [],
      characters_set: [],
    })),
    getCharacterRuntimeState: vi.fn(async () => null),
    listPortraitVersions: vi.fn(async () => []),
    getChatStatus: vi.fn(async () => ({ running: false, session_id: null, roster: [] })),
    listCardProposals: vi.fn(),
    fillCardDraft: vi.fn(async () => ({ proposal_id: "prop_1", status: "generated" })),
    // 面板展开时会读原图；草稿不给。
    getCardProposalRaw: vi.fn(async () => ""),
  };
});

const draft = {
  proposal_id: "prop_draft",
  status: "draft" as const,
  session_id: null,
  caller: "chat" as const,
  importance: "minor" as const,
  intent: "一个在渡口等人的信使",
  name_hint: null,
  species_hint: null,
  created_at: 0,
  source_turn_ids: [],
  card: {} as never,
  portrait_prompt: null,
  portrait_crop: null,
  avatar_crop: null,
  raw: null,
};

beforeEach(() => {
  window.HTMLElement.prototype.scrollIntoView = vi.fn();
  window.localStorage.clear();
  (invoke as Mock).mockResolvedValue(null);
  vi.mocked(listCardProposals).mockResolvedValue([draft]);
  vi.mocked(fillCardDraft).mockClear();
});

function mount() {
  render(<CharacterManager sessionId={null} selectedId={null} onSelect={() => {}} onClose={() => {}} />);
}

describe("审阅一张草稿", () => {
  it("点「审阅」打开「生成角色」对话框，四行按提案预填", async () => {
    mount();
    fireEvent.click(await screen.findByText("角色卡提案"));

    fireEvent.click(await screen.findByRole("button", { name: "审阅" }));

    // 标题与生成对象都换了：这是审阅，不是新提一个请求。
    expect(await screen.findByText("审阅角色卡提案")).toBeTruthy();
    expect(screen.queryByTestId("gen-kind")).toBeNull();
    expect(await screen.findByDisplayValue("一个在渡口等人的信使")).toBeTruthy();
  });

  it("在对话框里改了设想再点「生成」，改动随本次生成交出去", async () => {
    mount();
    fireEvent.click(await screen.findByText("角色卡提案"));
    fireEvent.click(await screen.findByRole("button", { name: "审阅" }));

    const intentBox = await screen.findByDisplayValue("一个在渡口等人的信使");
    fireEvent.change(intentBox, { target: { value: "一个在渡口等了三天的信使" } });
    // 面板上也有一个「生成」，被对话框盖在下面；只点对话框里那个。
    const dialog = screen.getByText("审阅角色卡提案").closest(".cm-panel") as HTMLElement;
    fireEvent.click(within(dialog).getByRole("button", { name: "生成" }));

    await waitFor(() =>
      expect(fillCardDraft).toHaveBeenCalledWith(
        "/cards",
        "prop_draft",
        expect.objectContaining({ intent: "一个在渡口等了三天的信使" }),
        expect.any(String),
      ),
    );
  });

  // 生成不是瞬时的；失败也不能只写进被模态盖住的管理器错误条。
  it("生成中显示进度，失败原因留在对话框里", async () => {
    let rejectGeneration: (reason: unknown) => void = () => {};
    vi.mocked(fillCardDraft).mockImplementationOnce(
      () =>
        new Promise<never>((_resolve, reject) => {
          rejectGeneration = reject;
        }),
    );
    mount();
    fireEvent.click(await screen.findByText("角色卡提案"));
    fireEvent.click(await screen.findByRole("button", { name: "审阅" }));

    const dialog = (await screen.findByText("审阅角色卡提案")).closest(".cm-panel") as HTMLElement;
    fireEvent.click(within(dialog).getByRole("button", { name: "生成" }));

    await waitFor(() =>
      // 等待弹窗盖在对话框上：名称、转圈、计时、取消。
      expect(screen.getByTestId("wait-dialog").textContent).toContain("正在生成角色卡"),
    );
    expect(within(dialog).getByRole("button", { name: "生成中…" })).toBeTruthy();

    rejectGeneration("generated card failed validation: 必填字段缺失或为空：core.gender");
    await waitFor(() =>
      expect(within(dialog).getByRole("alert").textContent).toBe(
        "角色卡未通过校验：必填字段缺失或为空：core.gender",
      ),
    );
  });
});
