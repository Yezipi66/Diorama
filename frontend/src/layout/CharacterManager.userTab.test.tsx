import { describe, it, expect, beforeEach, vi } from "vitest";
import { render, waitFor } from "@testing-library/react";
import { CharacterManager } from "./CharacterManager";

/**
 * 用户卡没有「角色状态」栏。
 *
 * owner 定过：情绪、关系、内在、冷启动都是角色参与回合结算的产物，玩家不参与
 * 结算。留着那一栏，界面上就是一套永远不动的状态。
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

const castCard = {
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
    long_term_goals: [],
    gender: "unspecified",
  },
};

const personaCard = { ...castCard, character_id: "user_00000002", core: { ...castCard.core, name: "旅人" } };

vi.mock("../api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api")>();
  return {
    ...actual,
    getStartupInfo: vi.fn(async () => ({
      cards_dir: "/cards",
      store: "/store.db",
      config_dir: "/config",
      user_cards: [{ character_id: "user_00000002", name: "旅人", species: "human", active: true }],
      characters: [{ character_id: "char_001", name: "苏晚", species: "human", active: true }],
      clubs: [],
      characters_set: [],
    })),
    getCharacterCard: vi.fn(async (id: string) =>
      id.startsWith("user_") ? personaCard : castCard,
    ),
    getPortraitHue: vi.fn(async () => ({ hue: null })),
    getCharacterAvatar: vi.fn(async () => null),
    getCharacterAvatarSquare: vi.fn(async () => ""),
    getCharacterRuntimeState: vi.fn(async () => null),
    listPortraitVersions: vi.fn(async () => []),
    getChatStatus: vi.fn(async () => ({ running: false, session_id: null, roster: [] })),
  };
});

beforeEach(() => {
  window.HTMLElement.prototype.scrollIntoView = vi.fn();
  window.localStorage.clear();
});

function mountManager(selectedId: string) {
  render(
    <CharacterManager
      sessionId={null}
      selectedId={selectedId}
      onSelect={() => {}}
      onClose={() => {}}
    />,
  );
}

/** 详情区顶部的分栏标签是不是在。 */
function hasTab(label: string): boolean {
  return Array.from(document.querySelectorAll("div")).some((el) => el.textContent === label);
}

describe("用户卡的栏位", () => {
  it("选中用户卡时不显示「角色状态」，只留「角色卡」", async () => {
    mountManager("user_00000002");

    await waitFor(() => expect(hasTab("角色卡")).toBe(true));
    expect(hasTab("角色状态")).toBe(false);
  });

  it("选中角色时两栏都在 —— 这只是用户卡的特例，不是把那一栏删了", async () => {
    mountManager("char_001");

    await waitFor(() => expect(hasTab("角色卡")).toBe(true));
    expect(hasTab("角色状态")).toBe(true);
  });
});
