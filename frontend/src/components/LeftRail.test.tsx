import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen } from "@testing-library/react";
import { LeftRail } from "./LeftRail";
import { invoke } from "@tauri-apps/api/core";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);

const chars = [
  { id: "char_yun", name: "云锦 (char_yun)", active: true, health: "正常", location: "长安:酒馆:大厅:角落" },
  { id: "char_jian", name: "剑修 (char_jian)", active: true, health: "受伤", location: "长安:酒馆:大厅:角落" },
  { id: "char_hu", name: "狐妖 (char_hu)", active: true, health: "沉睡", location: "长安:酒馆:后院" },
  { id: "char_su", name: "苏晚 (char_su)", active: false, health: "缺席", location: "" },
];

const loc = { realm: "长安", zone: "酒馆", scene: "大厅", detail: "角落" };

beforeEach(() => {
  mockedInvoke.mockReset();
  mockedInvoke.mockResolvedValue("");
});

describe("LeftRail", () => {
  it("renders the three rail sections", () => {
    render(
      <LeftRail
        characters={chars}
        worldLocation={loc}
        activeSpeaker={null}
        typingCharacters={new Set()}
        onOpenCharacters={() => {}}
      />,
    );
    expect(screen.getByText(/场景/)).toBeTruthy();
    expect(screen.getByText(/角色库/)).toBeTruthy();
  });

  it("shows the roster count including absent characters", () => {
    render(
      <LeftRail
        characters={chars}
        worldLocation={loc}
        activeSpeaker={null}
        typingCharacters={new Set()}
        onOpenCharacters={() => {}}
      />,
    );
    expect(screen.getByText("4")).toBeTruthy();
  });

  it("renders scene tree levels from the breadcrumb", () => {
    render(
      <LeftRail
        characters={chars}
        worldLocation={loc}
        activeSpeaker={null}
        typingCharacters={new Set()}
        onOpenCharacters={() => {}}
      />,
    );
    const tree = screen.getByText(/场景/).closest("div")!.parentElement!;
    for (const node of ["长安", "酒馆", "大厅", "角落"]) {
      expect(tree.textContent).toContain(node);
    }
  });

  it("marks the current scene, not the intermediate levels", () => {
    render(
      <LeftRail
        characters={chars}
        worldLocation={loc}
        activeSpeaker={null}
        typingCharacters={new Set()}
        onOpenCharacters={() => {}}
      />,
    );
    // exactly one current-scene mark: a 2px accent bar. The underline and the
    // typing dots also use accent, so the mark is picked out by its own
    // geometry (a 12px-tall bar) rather than by its colour.
    const treeBody = screen.getByText(/场景/).closest("div")!.parentElement!;
    expect(treeBody.querySelectorAll("[class*='w-0.5'][class*='h-3']").length).toBe(1);
  });

  it("hangs character avatars on the leaf they stand in", () => {
    render(
      <LeftRail
        characters={chars}
        worldLocation={loc}
        activeSpeaker={null}
        typingCharacters={new Set()}
        onOpenCharacters={() => {}}
      />,
    );
    // 长安 / 酒馆 / 大厅(2) / 角落(2) — both present leaves carry faces
    expect(screen.getAllByTitle("云锦").length).toBeGreaterThan(0);
    expect(screen.getAllByTitle("狐妖").length).toBeGreaterThan(0);
  });

  it("survives no world state without crashing", () => {
    render(
      <LeftRail
        characters={[]}
        worldLocation={null}
        activeSpeaker={null}
        typingCharacters={new Set()}
        onOpenCharacters={() => {}}
      />,
    );
    expect(screen.getByText("暂无场景信息")).toBeTruthy();
  });

  it("underlines only the active speaker's nameplate", () => {
    const { container } = render(
      <LeftRail
        characters={chars}
        worldLocation={loc}
        activeSpeaker="char_jian"
        typingCharacters={new Set()}
        onOpenCharacters={() => {}}
      />,
    );
    const drawn = container.querySelectorAll(".scale-x-100");
    expect(drawn.length).toBe(1);
  });

  it("distinguishes the speaker by size, not by colour", () => {
    const { container } = render(
      <LeftRail
        characters={chars}
        worldLocation={loc}
        activeSpeaker="char_yun"
        typingCharacters={new Set()}
        onOpenCharacters={() => {}}
      />,
    );
    const sizes = [...container.querySelectorAll("[style*='width']")]
      .map((el) => (el as HTMLElement).style.width);
    expect(sizes).toContain("88px");
    expect(sizes).toContain("56px");
    expect(sizes).toContain("40px");
  });

  it("shows typing dots for the speaking character", () => {
    const { container } = render(
      <LeftRail
        characters={chars}
        worldLocation={loc}
        activeSpeaker="char_yun"
        typingCharacters={new Set(["char_yun"])}
        onOpenCharacters={() => {}}
      />,
    );
    expect(container.querySelectorAll(".animate-bounce").length).toBe(3);
  });

  it("loads an avatar per character and puts it in the strip", async () => {
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "get_character_avatar") return "data:image/png;base64,AAA";
      return "";
    });
    render(
      <LeftRail
        characters={chars}
        worldLocation={loc}
        activeSpeaker={null}
        typingCharacters={new Set()}
        onOpenCharacters={() => {}}
      />,
    );
    const imgs = await screen.findAllByRole("img");
    expect(imgs.length).toBe(4);
    expect(mockedInvoke).toHaveBeenCalledTimes(4);
  });

  it("falls back to the surname when the avatar is missing", async () => {
    mockedInvoke.mockResolvedValue("");
    render(
      <LeftRail
        characters={chars}
        worldLocation={loc}
        activeSpeaker={null}
        typingCharacters={new Set()}
        onOpenCharacters={() => {}}
      />,
    );
    // 云锦 appears in the tree face, the cast label and the roster — the point
    // is that the name survives with no avatar at all, so check all of them.
    expect((await screen.findAllByText("云锦")).length).toBeGreaterThan(1);
    expect(screen.queryAllByRole("img").length).toBe(0);
  });

  it("opens the character manager from the roster header", () => {
    const onOpen = vi.fn();
    render(
      <LeftRail
        characters={chars}
        worldLocation={loc}
        activeSpeaker={null}
        typingCharacters={new Set()}
        onOpenCharacters={onOpen}
      />,
    );
    screen.getByText("管理").click();
    expect(onOpen).toHaveBeenCalled();
  });

  it("marks injured characters and leaves healthy ones unmarked", () => {
    const { container } = render(
      <LeftRail
        characters={chars}
        worldLocation={loc}
        activeSpeaker={null}
        typingCharacters={new Set()}
        onOpenCharacters={() => {}}
      />,
    );
    // hurt / sleeping / absent get a coloured dot; 正常 gets an outlined
    // empty dot — health is not a state that needs to be seen.
    const lifeDots = container.querySelectorAll(".bg-\\[var\\(--life-hurt\\)\\]");
    expect(lifeDots.length).toBe(1);
    const sleeping = container.querySelectorAll(".bg-\\[var\\(--life-sleeping\\)\\]");
    expect(sleeping.length).toBe(1);
  });
});
