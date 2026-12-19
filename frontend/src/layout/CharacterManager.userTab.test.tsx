import { describe, it, expect, beforeEach, vi } from "vitest";
import { render, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import type { Mock } from "vitest";
import { CharacterManager } from "./CharacterManager";

/**
 * 用户卡的状态栏保留哪几块。
 *
 * 用户与角色同构（#72 裁决）：开局为用户写一行 `character_states`（健康 + 种子
 * 位置），`/move` 也会移动它，所以**健康与位置是真实数据**，不能连栏一起藏。
 * 情绪、关系、内在、角色立场、开场设定是回合结算的产物，而结算的候选表来自已
 * 绑定的角色，用户不在其中 —— 这五项对用户卡没有写入方，才是不该画的。
 *
 * 旧版本整栏隐藏，把用户真正的位置一并藏掉了；这两条用例把边界钉在「块」上，
 * 不钉在「栏」上。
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

/** 名册：用户有一行真实位置（开局种子 + `/move` 都写这张表）。 */
const rosterRows = [
  {
    character_id: "user_00000002",
    name: "旅人",
    health: "Normal",
    realm: "人间",
    zone: "长安",
    scene: "杂货铺",
    detail: "后院",
  },
  {
    character_id: "char_001",
    name: "苏晚",
    health: "Normal",
    realm: "人间",
    zone: "长安",
    scene: "杂货铺",
    detail: null,
  },
];

beforeEach(() => {
  window.HTMLElement.prototype.scrollIntoView = vi.fn();
  window.localStorage.clear();
  (invoke as Mock).mockImplementation(async (cmd: string) =>
    cmd === "get_session_roster" ? rosterRows : null,
  );
});

function mountManager(selectedId: string) {
  render(
    <CharacterManager
      sessionId="sess_001"
      selectedId={selectedId}
      onSelect={() => {}}
      onClose={() => {}}
    />,
  );
}

/** 详情区顶部的分栏标签是不是在。 */
function hasTab(label: string): boolean {
  return Array.from(document.querySelectorAll('[role="tab"]')).some((el) => el.textContent === label);
}

/** 某个分区标题是不是画出来了。 */
function hasSection(label: string): boolean {
  return Array.from(document.querySelectorAll("div")).some((el) => el.textContent === label);
}

describe("用户卡的状态栏", () => {
  it("保留健康与位置 —— 这两项在库里有真实的行", async () => {
    mountManager("user_00000002");

    await waitFor(() => expect(hasSection("健康状态")).toBe(true));
    expect(hasSection("四层位置")).toBe(true);
    // 名册那一行的位置被读出来了，不是空值。
    await waitFor(() => expect(document.body.textContent).toContain("人间 › 长安 › 杂货铺 › 后院"));
  });

  it("不画结算产物 —— 情绪、关系、内在、立场、开场设定没有写入方", async () => {
    mountManager("user_00000002");

    await waitFor(() => expect(hasSection("健康状态")).toBe(true));
    expect(hasSection("情绪状态")).toBe(false);
    expect(hasSection("关系")).toBe(false);
    expect(hasSection("内在当前值")).toBe(false);
    expect(hasSection("角色立场")).toBe(false);
    expect(hasSection("开场设定")).toBe(false);
  });

  it("角色卡六块齐全 —— 这是用户卡的特例，不是把那些块删了", async () => {
    mountManager("char_001");

    await waitFor(() => expect(hasSection("健康状态")).toBe(true));
    expect(hasSection("四层位置")).toBe(true);
    expect(hasSection("情绪状态")).toBe(true);
    expect(hasSection("关系")).toBe(true);
    expect(hasSection("内在当前值")).toBe(true);
    expect(hasSection("角色立场")).toBe(true);
  });

  it("两栏都在 —— 用户卡也有「角色状态」", async () => {
    mountManager("user_00000002");

    await waitFor(() => expect(hasTab("角色卡")).toBe(true));
    expect(hasTab("角色状态")).toBe(true);
  });
});
