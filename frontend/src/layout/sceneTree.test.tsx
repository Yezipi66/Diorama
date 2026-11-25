import { describe, expect, it } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import { projectSceneTree, SceneTreeList } from "./sceneTree";
import { LeftPanel } from "./LeftPanel";
import type { SessionRosterEntryDto } from "../api";

function row(
  character_id: string,
  realm: string,
  zone = "",
  scene = "",
  detail = "",
): SessionRosterEntryDto {
  return { character_id, name: character_id, health: "Normal", realm, zone, scene, detail };
}

describe("projectSceneTree（位置列 → 场景树，与后端 build_scene_tree 对齐）", () => {
  it("四层路径长出四层节点，每层都计在场数", () => {
    const nodes = projectSceneTree([
      row("char_a", "人间", "城镇", "西市", "驿站旁"),
      row("char_b", "人间", "城镇", "西市", "夜市口"),
    ]);
    expect(nodes).toHaveLength(1);
    const realm = nodes[0];
    expect(realm).toMatchObject({ id: "人间", level: 1, name: "人间", count: 2 });
    const zone = realm.children[0];
    expect(zone).toMatchObject({ id: "人间/城镇", level: 2, count: 2 });
    const scene = zone.children[0];
    expect(scene).toMatchObject({ id: "人间/城镇/西市", level: 3, count: 2 });
    expect(scene.children.map((c) => [c.name, c.count])).toEqual([
      ["夜市口", 1],
      ["驿站旁", 1],
    ]);
  });

  it("最后一个非空段之后截断 —— 位置记到哪层，树就长到哪层", () => {
    const nodes = projectSceneTree([row("char_a", "人间", "城镇")]);
    expect(nodes[0].children[0]).toMatchObject({ id: "人间/城镇", level: 2, children: [] });
  });

  it("四段全空 = 没有位置，不进树", () => {
    expect(projectSceneTree([row("char_a", "", " ", "", "")])).toEqual([]);
  });

  it("同一角色的重复行在一个节点上只计一次", () => {
    const nodes = projectSceneTree([
      row("char_a", "人间", "城镇"),
      row("char_a", "人间", "城镇"),
    ]);
    expect(nodes[0].count).toBe(1);
    expect(nodes[0].children[0].count).toBe(1);
  });

  it("兄弟按名字排", () => {
    const nodes = projectSceneTree([
      row("char_b", "人间", "西市"),
      row("char_a", "人间", "东市"),
    ]);
    expect(nodes[0].children.map((c) => c.name)).toEqual(["东市", "西市"]);
  });
});

describe("场景树只表达结构（不做在场高亮）", () => {
  it("四档同字号 12px，靠字重与明暗分档；树里没有高亮/变暗标记", () => {
    render(
      <SceneTreeList
        nodes={projectSceneTree([row("char_a", "人间", "城镇", "西市", "驿站旁")])}
      />,
    );
    const item = (id: string) =>
      screen
        .getAllByTestId("scene-tree-item")
        .find((el) => el.getAttribute("data-id") === id)!;
    const nameOf = (id: string) =>
      item(id).querySelector('[data-testid="scene-tree-name"]')!.className;

    for (const id of ["人间", "人间/城镇", "人间/城镇/西市", "人间/城镇/西市/驿站旁"]) {
      expect(nameOf(id)).toContain("text-[12px]");
      expect(item(id).getAttribute("data-current")).toBeNull();
      expect(item(id).getAttribute("data-dimmed")).toBeNull();
    }
    expect(nameOf("人间")).toContain("font-semibold");
    expect(nameOf("人间")).toContain("text-foreground");
    expect(nameOf("人间/城镇")).toContain("text-foreground/75");
    expect(nameOf("人间/城镇/西市")).not.toContain("font-semibold");
    expect(nameOf("人间/城镇/西市")).toContain("text-foreground/65");
    expect(nameOf("人间/城镇/西市/驿站旁")).toContain("text-muted-foreground");
  });
});

describe("场景树的折叠", () => {
  it("有子节点的行带箭头、叶子没有；收起后整枝消失，再点展开", () => {
    render(
      <SceneTreeList
        nodes={projectSceneTree([row("char_a", "人间", "城镇", "西市", "驿站旁")])}
      />,
    );
    const rowOf = (id: string) =>
      screen
        .getAllByTestId("scene-tree-item")
        .find((el) => el.getAttribute("data-id") === id)!;

    // 本行自己的箭头（li 里还嵌着子枝的行，不能整棵子树去找）。
    const ownToggle = (id: string) =>
      rowOf(id).querySelector(
        ':scope > div > [data-testid="scene-tree-toggle"]',
      ) as HTMLElement | null;

    // 叶子（处）没有箭头。
    expect(ownToggle("人间/城镇/西市/驿站旁")).toBeNull();
    // 有子枝的行有箭头，默认展开。
    const toggle = ownToggle("人间")!;
    expect(toggle.getAttribute("aria-expanded")).toBe("true");

    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(screen.getAllByTestId("scene-tree-item").map((el) => el.getAttribute("data-id"))).toEqual([
      "人间",
    ]);

    fireEvent.click(toggle);
    expect(screen.getAllByTestId("scene-tree-item").length).toBe(4);
  });
});

describe("左栏场景树", () => {
  it("从名册的位置投影出树，名字后面跟在场数", () => {
    render(
      <LeftPanel
        placements={[
          row("user_1", "人间", "城镇", "西市", "驿站旁"),
          row("char_b", "人间", "城镇", "西市", "驿站旁"),
        ]}
      />,
    );
    const items = screen.getAllByTestId("scene-tree-item");
    expect(items.map((el) => el.getAttribute("data-id"))).toEqual([
      "人间",
      "人间/城镇",
      "人间/城镇/西市",
      "人间/城镇/西市/驿站旁",
    ]);
    // 在场数是状态：人间 2 个人。
    expect(items[0].textContent).toContain("2人");
  });

  it("没有位置行时显示空态，不显示树", () => {
    render(<LeftPanel placements={[]} />);
    expect(screen.queryByTestId("scene-tree-list")).toBeNull();
    expect(screen.getByText(/开始对话后/)).toBeTruthy();
  });

  it("调用方给了 sceneTree 时用调用方的，不再投影", () => {
    render(
      <LeftPanel
        sceneTree={<div data-testid="override-tree" />}
        placements={[row("char_a", "人间")]}
      />,
    );
    expect(screen.getByTestId("override-tree")).toBeTruthy();
    expect(screen.queryByTestId("scene-tree-list")).toBeNull();
  });
});
