import { describe, it, expect, beforeEach, vi } from "vitest";
import { render, screen, waitFor, fireEvent } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import type { Mock } from "vitest";
import { CharacterManager } from "./CharacterManager";
import { listCardProposals, requestCardGeneration } from "../api";

/**
 * 从新建世界向导进来：`initialAction` 让页面一打开就开新卡，或打开预填好的
 * 「生成角色」对话框。生成仍要作者点，页面不会自己花一次模型调用。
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
    requestCardGeneration: vi.fn(async () => ({ proposal_id: "prop_1", status: "generated", card: { core: { name: "灯塔看守" } } })),
    // 面板展开时会读原图；草稿不给。
    getCardProposalRaw: vi.fn(async () => ""),
  };
});

beforeEach(() => {
  window.HTMLElement.prototype.scrollIntoView = vi.fn();
  window.localStorage.clear();
  (invoke as Mock).mockResolvedValue(null);
  vi.mocked(listCardProposals).mockResolvedValue([]);
  vi.mocked(requestCardGeneration).mockClear();
});

describe("从向导进来的初始动作", () => {
  it("manual：一打开就是一张空白新卡", async () => {
    render(
      <CharacterManager
        sessionId={null}
        selectedId={null}
        onSelect={() => {}}
        onClose={() => {}}
        initialAction={{ mode: "manual" }}
      />,
    );
    expect(await screen.findByDisplayValue("未命名")).toBeTruthy();
  });

  it("generate：打开预填的「生成角色」对话框，点「生成」才调用", async () => {
    render(
      <CharacterManager
        sessionId={null}
        selectedId={null}
        onSelect={() => {}}
        onClose={() => {}}
        initialAction={{
          mode: "generate",
          kind: "character",
          intent: "沉默的老人",
          nameHint: "灯塔看守",
          importance: "major",
        }}
      />,
    );
    expect(await screen.findByDisplayValue("沉默的老人")).toBeTruthy();
    expect(screen.getByDisplayValue("灯塔看守")).toBeTruthy();
    expect((screen.getByTestId("gen-kind") as HTMLSelectElement).value).toBe("character");
    expect(requestCardGeneration).not.toHaveBeenCalled();

    const submit = screen.getByRole("button", { name: "提交" }) as HTMLButtonElement;
    await waitFor(() => expect(submit.disabled).toBe(false));
    fireEvent.click(submit);
    await waitFor(() =>
      expect(requestCardGeneration).toHaveBeenCalledWith("/cards", "沉默的老人", "major", "灯塔看守", undefined, expect.any(String)),
    );
  });

  it("generate 玩家卡：生成对象预选为用户，重要程度默认主角", async () => {
    render(
      <CharacterManager
        sessionId={null}
        selectedId={null}
        onSelect={() => {}}
        onClose={() => {}}
        initialAction={{ mode: "generate", kind: "user" }}
      />,
    );
    const kind = (await screen.findByTestId("gen-kind")) as HTMLSelectElement;
    expect(kind.value).toBe("user");
    expect(screen.getByDisplayValue(/主角/)).toBeTruthy();
  });
});
