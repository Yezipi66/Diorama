import { describe, it, expect, beforeEach, vi } from "vitest";
import { render, waitFor, fireEvent, screen } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import type { Mock } from "vitest";
import { CharacterManager } from "./CharacterManager";
import { getCharacterRuntimeState, updateCharacterCompanion, type CompanionDto } from "../api";

/**
 * 角色状态页的随身关系：按钮把对的动作交给 `update_character_companion`，
 * 现身在不寄宿时禁用，玩家卡上不画（对象就是玩家自己）。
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
    getCharacterRuntimeState: vi.fn(),
    updateCharacterCompanion: vi.fn(async () => undefined),
    listPortraitVersions: vi.fn(async () => []),
    getChatStatus: vi.fn(async () => ({ running: false, session_id: null, roster: [] })),
    getRoleWorld: vi.fn(async () => null),
  };
});

const rosterRows = [
  { character_id: "user_00000002", name: "旅人", health: "Normal", realm: "人间", zone: "长安", scene: "杂货铺", detail: "" },
  { character_id: "char_001", name: "苏晚", health: "Normal", realm: "人间", zone: "长安", scene: "杂货铺", detail: "" },
];

function runtimeWith(companion: Partial<CompanionDto>) {
  return {
    health: "Normal",
    companion: {
      follow: null,
      reside: null,
      manifested: false,
      may_leave: false,
      may_manifest: false,
      ...companion,
    },
    realm: "人间",
    zone: "长安",
    scene: "杂货铺",
    detail: "",
    emotional_state: null,
    relationships: [],
    interior: { personality: [], principles: [], long_term_goals: [], role_anchors: [] },
    cold_start: null,
  };
}

beforeEach(() => {
  window.HTMLElement.prototype.scrollIntoView = vi.fn();
  window.localStorage.clear();
  (invoke as Mock).mockImplementation(async (cmd: string) =>
    cmd === "get_session_roster" ? rosterRows : null,
  );
  (updateCharacterCompanion as Mock).mockClear();
});

function mount(selectedId: string, companion: Partial<CompanionDto>) {
  (getCharacterRuntimeState as Mock).mockResolvedValue(runtimeWith(companion));
  render(
    <CharacterManager sessionId="sess_001" selectedId={selectedId} onSelect={() => {}} onClose={() => {}} />,
  );
}

function row(key: string): HTMLElement {
  return screen.getByTestId("companion-" + key);
}

function buttonIn(el: HTMLElement): HTMLButtonElement {
  return el.querySelector("button") as HTMLButtonElement;
}

describe("角色状态页：随身关系", () => {
  it("未追随时点「追随玩家」发 follow", async () => {
    mount("char_001", {});
    await waitFor(() => expect(screen.getByTestId("companion-section")).toBeTruthy());
    expect(row("follow").textContent).toContain("未追随");
    fireEvent.click(buttonIn(row("follow")));
    await waitFor(() => expect(updateCharacterCompanion).toHaveBeenCalledWith("char_001", "follow", undefined));
  });

  it("追随中显示被追随者的名字，点按钮发 unfollow", async () => {
    mount("char_001", { follow: "user_00000002" });
    await waitFor(() => expect(row("follow").textContent).toContain("正在追随 旅人"));
    expect(buttonIn(row("follow")).textContent).toBe("取消追随");
    fireEvent.click(buttonIn(row("follow")));
    await waitFor(() => expect(updateCharacterCompanion).toHaveBeenCalledWith("char_001", "unfollow", undefined));
  });

  it("不寄宿时现身按钮禁用，寄宿按钮发 reside", async () => {
    mount("char_001", {});
    await waitFor(() => expect(screen.getByTestId("companion-section")).toBeTruthy());
    const manifest = buttonIn(row("manifest"));
    expect(manifest.disabled).toBe(true);
    fireEvent.click(manifest);
    expect(updateCharacterCompanion).not.toHaveBeenCalled();
    fireEvent.click(buttonIn(row("reside")));
    await waitFor(() => expect(updateCharacterCompanion).toHaveBeenCalledWith("char_001", "reside", undefined));
  });

  it("寄宿中可现身；已现身时按钮发 hide", async () => {
    mount("char_001", { reside: "user_00000002", manifested: true });
    await waitFor(() => expect(row("reside").textContent).toContain("寄宿于 旅人"));
    const manifest = buttonIn(row("manifest"));
    expect(manifest.disabled).toBe(false);
    expect(manifest.textContent).toBe("隐去");
    fireEvent.click(manifest);
    await waitFor(() => expect(updateCharacterCompanion).toHaveBeenCalledWith("char_001", "hide", undefined));
  });

  it("两个「可自行」开关发 allow_* 与取反后的值", async () => {
    mount("char_001", { may_leave: true, may_manifest: false });
    await waitFor(() => expect(screen.getByTestId("companion-section")).toBeTruthy());
    const leave = screen.getByRole("switch", { name: "可自行离开" });
    const manifest = screen.getByRole("switch", { name: "可自行现身" });
    expect(leave.getAttribute("aria-checked")).toBe("true");
    expect(manifest.getAttribute("aria-checked")).toBe("false");
    fireEvent.click(leave);
    await waitFor(() => expect(updateCharacterCompanion).toHaveBeenCalledWith("char_001", "allow_leave", false));
    await waitFor(() => expect(leave.hasAttribute("disabled")).toBe(false));
    fireEvent.click(manifest);
    await waitFor(() => expect(updateCharacterCompanion).toHaveBeenCalledWith("char_001", "allow_manifest", true));
  });

  it("玩家卡上不画随身关系", async () => {
    mount("user_00000002", {});
    await waitFor(() => expect(document.body.textContent).toContain("四层位置"));
    expect(screen.queryByTestId("companion-section")).toBeNull();
  });
});
