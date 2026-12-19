import { describe, it, expect, beforeEach, vi } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { CharacterManager } from "./CharacterManager";
import type { CharacterCardData } from "../character/types";

/**
 * 「保存并继续」的时序不变量。
 *
 * 守卫的是这样一个过程：用户点下按钮之后、保存真正落盘之前，
 * 界面状态必须与点下之前一致 —— 不导航、不清空编辑区。
 * 一旦有一边提前发生，失败就会记到别人头上 / 用户的改动被静默丢掉。
 */

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock("../character/portrait", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../character/portrait")>();
  return {
    ...actual,
    loadPortraitFromCards: vi.fn(async () => null),
    loadPortrait: vi.fn(async () => null),
  };
});

const card: CharacterCardData = {
  version: 1,
  character_id: "char_001",
  schema_version: "2",
  core: {
    name: "苏晚",
    species: "human",
    core_identity: "苏晚",
    core_personality: [],
    core_principles: [],
    role_anchors: [],
    gender: "female",
  },
  adaptive_interface: {},
  extensions: {},
} as unknown as CharacterCardData;

const startupInfo = {
  cards_dir: "/tmp/cards",
  store: "/tmp/store",
  user_cards: [],
  characters: [{ character_id: "char_001", name: "苏晚", species: "human", active: true }],
  clubs: [],
  characters_set: [],
};

vi.mock("../api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api")>();
  return {
    ...actual,
    getStartupInfo: vi.fn(async () => startupInfo),
    getCharacterCard: vi.fn(async () => card),
    getPortraitHue: vi.fn(async () => ({ hue: null })),
    getCharacterAvatar: vi.fn(async () => null),
    getCharacterAvatarSquare: vi.fn(async () => ""),
    getCharacterRuntimeState: vi.fn(async () => null),
    editCardField: vi.fn(async () => ({})),
    updateCharacterHealth: vi.fn(async () => {}),
    updateCharacterPosition: vi.fn(async () => {}),
    retireColdStart: vi.fn(async () => {}),
    updateCharacterEmotionalState: vi.fn(async () => {}),
    updateCharacterRelationship: vi.fn(async () => {}),
    deleteCharacterRelationship: vi.fn(async () => {}),
    updateCharacterInterior: vi.fn(async () => {}),
    createCharacter: vi.fn(),
    addCharacterToSession: vi.fn(),
    saveCharacterPortrait: vi.fn(),
    listPortraitVersions: vi.fn(async () => []),
    deletePortraitVersion: vi.fn(async () => {}),
    getRoleWorld: vi.fn(async () => null),
    requestCardGeneration: vi.fn(),
  };
});

import { editCardField } from "../api";

beforeEach(() => {
  vi.clearAllMocks();
  window.HTMLElement.prototype.scrollIntoView = vi.fn();
});

/** 切到「角色卡」tab 并进入编辑态，改掉姓名——制造未保存改动。 */
async function editName(onClose: () => void) {
  render(
    <CharacterManager
      sessionId={null}
      selectedId="char_001"
      onSelect={() => {}}
      onClose={onClose}
    />,
  );

  await waitFor(() => {
    expect(screen.getAllByText("苏晚").length).toBeGreaterThanOrEqual(1);
  });

  // tab 是 role="tab" 的切换按钮，按文本点。
  const tab = Array.from(document.querySelectorAll('[role="tab"]')).find(
    (el) => el.textContent === "角色卡",
  ) as HTMLElement;
  fireEvent.click(tab);

  fireEvent.click(await screen.findByRole("button", { name: /编辑卡片/ }));

  // 姓名那一条是第一个受控 textarea（defaultValue = 原值）。
  const nameBox = Array.from(document.querySelectorAll("textarea")).find(
    (el) => el.value === "苏晚",
  ) as HTMLTextAreaElement;
  expect(nameBox).toBeTruthy();
  fireEvent.change(nameBox, { target: { value: "苏晚照" } });
  return nameBox;
}

/** 触发守卫：点顶栏「返回」。 */
async function clickBack() {
  fireEvent.click(screen.getByRole("button", { name: /返回/ }));
  expect(await screen.findByText("检测到有未保存的改动")).toBeTruthy();
}

describe(
  "「保存并继续」的时序",
  //  渲染整个角色管理页再触发保存：页重，5 秒默认余量贴线，放宽到 15 秒。
  { timeout: 15_000 },
  () => {
  it("保存未完成时不导航，编辑区内容也不被清空", async () => {
    const onClose = vi.fn();
    let resolveSave!: () => void;
    vi.mocked(editCardField).mockReturnValueOnce(
      new Promise<void>((resolve) => {
        resolveSave = () => resolve();
      }) as never,
    );

    await editName(onClose);
    await clickBack();
    fireEvent.click(screen.getByRole("button", { name: "保存并继续" }));

    // 保存已开始（后端被调用一次），但还没回来。
    await waitFor(() => {
      expect(vi.mocked(editCardField)).toHaveBeenCalledWith("char_001", "core.name", "苏晚照");
    });

    // 这一刻的状态必须与点下按钮之前一致：
    // 没有导航（onClose 未被调用），编辑区仍在、内容仍是用户敲的那个。
    expect(onClose).not.toHaveBeenCalled();
    const stillEditing = Array.from(document.querySelectorAll("textarea")).find(
      (el) => el.value === "苏晚照",
    );
    expect(stillEditing).toBeTruthy();

    // 保存完成后才允许导航。
    resolveSave();
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1), { timeout: 3000 });
  });

  it("保存失败时不导航，并说明失败原因", async () => {
    const onClose = vi.fn();
    vi.mocked(editCardField).mockRejectedValueOnce(new Error("磁盘只读"));

    await editName(onClose);
    await clickBack();
    fireEvent.click(screen.getByRole("button", { name: "保存并继续" }));

    await waitFor(() => {
      expect(screen.getByText(/保存失败/)).toBeTruthy();
    });
    expect(onClose).not.toHaveBeenCalled();

    // 人还留在编辑态，改过的内容没丢。
    const stillEditing = Array.from(document.querySelectorAll("textarea")).find(
      (el) => el.value === "苏晚照",
    );
    expect(stillEditing).toBeTruthy();
  });

  it("不保存继续才立刻导航（逃生口与保存路径分得开）", async () => {
    const onClose = vi.fn();
    await editName(onClose);
    await clickBack();
    fireEvent.click(screen.getByRole("button", { name: "不保存继续" }));

    expect(onClose).toHaveBeenCalledTimes(1);
    expect(vi.mocked(editCardField)).not.toHaveBeenCalled();
  });
});
