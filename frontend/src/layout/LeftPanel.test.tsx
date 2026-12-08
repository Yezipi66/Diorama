import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { LeftPanel } from "./LeftPanel";
import { getCharacterAvatarSquare, getWorldLorebook, type SessionRosterEntryDto } from "../api";

vi.mock("../api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api")>();
  return { ...actual, getWorldLorebook: vi.fn(), getCharacterAvatarSquare: vi.fn() };
});

beforeEach(() => {
  vi.mocked(getCharacterAvatarSquare).mockResolvedValue("");
  vi.mocked(getWorldLorebook).mockResolvedValue({
    present: true,
    chapters: [
      {
        id: "ch_geo",
        title: "地理",
        entries: [{ id: "e1", name: "苍山", content: "苍山终年积雪。", keys: ["苍山"], enabled: true }],
      },
      { id: "ch_rules", title: "规矩", entries: [] },
    ],
    enabled: {},
    history: [],
  });
});

function row(
  character_id: string,
  realm: string,
  zone = "",
  scene = "",
  detail = "",
): SessionRosterEntryDto {
  return { character_id, name: character_id, health: "Normal", realm, zone, scene, detail };
}

describe("在场 strip 的归属", () => {
  it("渲染在角色库标题与搜索框之间，不挂在场景树下面", () => {
    const { container } = render(
      <LeftPanel
        placements={[
          row("user_1", "人间", "城镇", "客栈"),
          row("char_a", "人间", "城镇", "客栈"),
        ]}
      />,
    );
    const strip = container.querySelector('[data-slot="presence-strip"]');
    expect(strip).not.toBeNull();
    const search = screen.getByTestId("roster-search");
    const heading = screen.getByText("角色库");

    // strip 在角色库标题之后。
    expect(
      strip!.compareDocumentPosition(heading) & Node.DOCUMENT_POSITION_PRECEDING,
    ).toBeTruthy();
    // strip 在搜索框之前。
    expect(
      strip!.compareDocumentPosition(search) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
  });

  it("在场头像用截好的头像（圆形），没截过的回落首字", async () => {
    vi.mocked(getCharacterAvatarSquare).mockImplementation(async (id: string) =>
      id === "char_has_avatar" ? "data:image/png;base64,AAAA" : "",
    );
    const { container } = render(
      <LeftPanel
        placements={[
          row("user_1", "人间", "荒野", "荒废古宅"),
          { ...row("char_has_avatar", "人间", "荒野", "荒废古宅"), name: "米迦勒" },
          { ...row("char_no_avatar", "人间", "荒野", "荒废古宅"), name: "路西法" },
        ]}
      />,
    );
    const strip = container.querySelector('[data-slot="presence-strip"]')!;
    await waitFor(() => {
      const img = strip.querySelector('img[alt="米迦勒"]');
      expect(img).not.toBeNull();
      expect(img!.getAttribute("src")).toBe("data:image/png;base64,AAAA");
      expect(img!.className).toContain("rounded-full");
    });
    expect(strip.querySelector('img[alt="路西法"]')).toBeNull();
    expect(strip.textContent).toContain("路");
  });

  it("名册行两行：第一行名字（id），第二行所在场景", () => {
    render(
      <LeftPanel
        castLoaded
        placements={[
          row("user_1", "人间", "城镇", "客栈"),
          { ...row("char_a", "人间", "城镇", "客栈"), name: "甲" },
        ]}
      />,
    );
    const rosterRow = screen
      .getAllByTestId("roster-row")
      .find((el) => el.getAttribute("data-id") === "char_a")!;
    expect(rosterRow.textContent).toContain("甲（char_a）");
    expect(rosterRow.textContent).toContain("人间 › 城镇 › 客栈");
  });

  it("没有 placements 时不渲染 strip", () => {
    const { container } = render(<LeftPanel placements={[]} />);
    expect(container.querySelector('[data-slot="presence-strip"]')).toBeNull();
  });
});

describe("入口标题的展开折叠", () => {
  const PLACEMENTS = [
    row("user_1", "人间", "城外", "官道"),
    row("char_a", "人间", "长安", "西市"),
  ];

  it("场景：箭头折叠树，再点展开；标题仍只管打开页面", () => {
    const onOpenSceneManager = vi.fn();
    render(
      <LeftPanel placements={PLACEMENTS} onOpenSceneManager={onOpenSceneManager} />,
    );
    const toggle = screen.getByTestId("scene-toggle");
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(screen.queryAllByTestId("scene-tree-list").length).toBeGreaterThan(0);

    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryAllByTestId("scene-tree-list")).toEqual([]);
    // 折叠不是打开页面。
    expect(onOpenSceneManager).not.toHaveBeenCalled();

    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(screen.queryAllByTestId("scene-tree-list").length).toBeGreaterThan(0);

    // 标题本身仍然打开场景页。
    fireEvent.click(screen.getByTestId("scene-entry"));
    expect(onOpenSceneManager).toHaveBeenCalledTimes(1);
  });

  it("角色库：箭头折叠在场与搜索框，再点展开", () => {
    render(<LeftPanel placements={PLACEMENTS} />);
    const toggle = screen.getByTestId("roster-toggle");
    expect(screen.queryByTestId("roster-search")).not.toBeNull();

    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByTestId("roster-search")).toBeNull();
    expect(screen.queryByTestId("session-list-row")).toBeNull();

    fireEvent.click(toggle);
    expect(screen.queryByTestId("roster-search")).not.toBeNull();
  });

  it("世界设定：箭头折叠章节速览，章节名后跟条目数", async () => {
    render(<LeftPanel placements={PLACEMENTS} sessionId="story_00000001" />);
    // 章节速览是异步读的（`get_world_lorebook`），按这个世界读。
    await screen.findByTestId("world-lorebook-list");
    const items = screen.getAllByTestId("world-lorebook-chapter");
    expect(items.map((el) => el.textContent)).toEqual(["地理1", "规矩"]);

    const toggle = screen.getByTestId("lorebook-toggle");
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByTestId("world-lorebook-list")).toBeNull();
    fireEvent.click(toggle);
    // 展开会重新挂载并重读一次（列表是异步来的）。
    expect(await screen.findByTestId("world-lorebook-list")).toBeTruthy();
  });

  it("世界设定：该世界尚无设定时给出空态", async () => {
    vi.mocked(getWorldLorebook).mockResolvedValue({
      present: false,
      chapters: [],
      enabled: {},
      history: [],
    });
    render(<LeftPanel placements={[]} sessionId="story_00000001" />);
    expect(await screen.findByText("还没有写过设定集。")).toBeTruthy();
  });
});
