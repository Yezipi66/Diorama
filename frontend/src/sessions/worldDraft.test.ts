import { describe, expect, it } from "vitest";
import {
  addChapter,
  addEntry,
  addSceneNode,
  castIds,
  characterSpec,
  childrenOf,
  createDraft,
  effectiveName,
  formatPosition,
  loreHasContent,
  loreStatus,
  nameError,
  nodeLevel,
  placeCharacter,
  placementOf,
  positionAt,
  sceneNodes,
  sceneStatus,
  specFor,
  toggleCast,
  unplacedCast,
  updateEntry,
} from "./worldDraft";

/**
 * 仙界 › 瑶池 › 蟠桃园 › 桃树下，外加 人界 › 长安。
 * 场景依附于世界，第一级就是界，跟世界标题无关。
 */
function withTwoRealms() {
  let draft = createDraft("u");
  draft = addSceneNode(draft, null, "仙界")!;
  draft = addSceneNode(draft, "仙界", "瑶池")!;
  draft = addSceneNode(draft, "仙界/瑶池", "蟠桃园")!;
  draft = addSceneNode(draft, "仙界/瑶池/蟠桃园", "桃树下")!;
  draft = addSceneNode(draft, null, "人界")!;
  draft = addSceneNode(draft, "人界", "长安")!;
  return draft;
}

describe("新建世界内存草稿", () => {
  it("新草稿不写任何设定与场景，停在第 1 步", () => {
    const draft = createDraft("user_00000001");
    expect(draft.step).toBe(1);
    expect(draft.name).toBe("");
    expect(draft.playerId).toBe("user_00000001");
    expect(draft.selectedCast).toEqual([]);
    expect(draft.lore.chapters).toEqual([]);
    expect(draft.lore.written).toBe(false);
    expect(draft.scene.nodes).toEqual([]);
    expect(draft.scene.skipped).toBe(false);
  });

  it("空名字交给后端分配，非空名字去掉首尾空白", () => {
    expect(effectiveName(createDraft("u"))).toBe("");
    expect(effectiveName({ ...createDraft("u"), name: "  雾港  " })).toBe("雾港");
  });

  it("重名与超长名字被拦截，空名字放行", () => {
    const existing = ["世界1", "雾港旧城"];
    expect(nameError("", existing)).toBe("");
    expect(nameError("   ", existing)).toBe("");
    expect(nameError("雾港", existing)).toBe("");
    expect(nameError("世界1", existing)).toBe("已有同名世界。");
    expect(nameError("一".repeat(21), existing)).toBe("名称不超过 20 个字符。");
  });

  it("选中角色只改角色选单，不产生落位；取消时清掉已落位", () => {
    const empty = createDraft("u");
    const picked = toggleCast(empty, "char_1");
    expect(castIds(picked)).toEqual(["char_1"]);
    expect(picked.scene.nodes).toEqual([]);

    const placed = placeCharacter(
      toggleCast(withTwoRealms(), "char_1"),
      "char_1",
      "仙界/瑶池/蟠桃园",
    );
    expect(sceneStatus(placed)).toBe("6 个地点，1 名角色已落位");

    const removed = toggleCast(placed, "char_1");
    expect(castIds(removed)).toEqual([]);
    expect(removed.scene.nodes.every((node) => node.characterIds.length === 0)).toBe(true);
  });

  it("位置全空时只交角色 id，四层都填时按界地场处拼接", () => {
    expect(formatPosition({ realm: "", zone: "", scene: "", detail: "" })).toBe("");
    expect(characterSpec("char_1", { realm: "", zone: "", scene: "", detail: "" })).toBe("char_1");
    expect(
      characterSpec("char_1", {
        realm: "仙界",
        zone: "瑶池",
        scene: "蟠桃园",
        detail: "桃树下",
      }),
    ).toBe("char_1@仙界:瑶池:蟠桃园:桃树下");
  });

  it("摘要按草稿状态给出确定文案", () => {
    const draft = createDraft("u");
    expect(loreStatus(draft)).toBe("尚未写设定");
    expect(sceneStatus(draft)).toBe("未安排位置");

    const skipped = {
      ...draft,
      lore: { ...draft.lore, skipped: true },
      scene: { ...draft.scene, skipped: true },
    };
    expect(loreStatus(skipped)).toBe("已跳过，使用默认");
    expect(sceneStatus(skipped)).toBe("已跳过，使用默认");
  });
});

describe("设定集：章 → 条目两层", () => {
  it("加章、加条目、改条目后摘要计数正确", () => {
    let draft = addChapter(createDraft("u"), "ch1", "地理");
    draft = addEntry(draft, "ch1", "e1", "雾港");
    draft = updateEntry(draft, "ch1", "e1", { content: "终年有雾。" });
    expect(draft.lore.chapters).toHaveLength(1);
    expect(loreHasContent(draft)).toBe(true);

    const written = { ...draft, lore: { ...draft.lore, written: true } };
    expect(loreStatus(written)).toBe("已写 1 章 1 条");
  });

  it("只有空条目时不算有内容（后端会拒写空设定集）", () => {
    let draft = addChapter(createDraft("u"), "u1", "地理");
    draft = addEntry(draft, "u1", "e1", "雾港");
    expect(loreHasContent(draft)).toBe(false);
  });
});

describe("场景树：界是第一级，跟世界名无关", () => {
  it("顶层就是界，可以有多个；世界标题不参与节点名", () => {
    const draft = { ...withTwoRealms(), name: "三界" };
    const roots = childrenOf(draft, null);
    expect(roots.map((node) => node.path)).toEqual(["仙界", "人界"]);
    expect(sceneNodes(draft)[0].level).toBe(1);
    // 改世界标题不动任何节点路径。
    const renamed = { ...draft, name: "别的名字" };
    expect(renamed.scene.nodes.map((node) => node.path)).toEqual(
      draft.scene.nodes.map((node) => node.path),
    );
  });

  it("四层封顶：界/域/场/处，第五层与同级重名都拒绝", () => {
    const draft = withTwoRealms();
    expect(nodeLevel("仙界/瑶池/蟠桃园/桃树下")).toBe(4);
    expect(addSceneNode(draft, "仙界/瑶池/蟠桃园/桃树下", "更深处")).toBeNull();
    expect(addSceneNode(draft, null, "仙界")).toBeNull();
    expect(addSceneNode(draft, null, "   ")).toBeNull();
  });

  it("一个角色只站一个地方：落到新节点会从旧节点摘掉", () => {
    let draft = toggleCast(withTwoRealms(), "char_1");
    draft = placeCharacter(draft, "char_1", "仙界/瑶池/蟠桃园");
    expect(placementOf(draft, "char_1")).toBe("仙界/瑶池/蟠桃园");

    draft = placeCharacter(draft, "char_1", "人界/长安");
    expect(placementOf(draft, "char_1")).toBe("人界/长安");
    expect(
      draft.scene.nodes.find((node) => node.path === "仙界/瑶池/蟠桃园")?.characterIds,
    ).toEqual([]);
  });

  it("界也能落位；不存在的节点不接受落位", () => {
    let draft = toggleCast(withTwoRealms(), "char_1");
    draft = placeCharacter(draft, "char_1", "仙界");
    expect(placementOf(draft, "char_1")).toBe("仙界");

    const untouched = placeCharacter(draft, "char_1", "不存在的界");
    expect(placementOf(untouched, "char_1")).toBe("仙界");

    draft = placeCharacter(draft, "char_1", null);
    expect(unplacedCast(draft)).toEqual(["char_1"]);
  });

  it("落位转换成开局参数：四段就是界/域/场/处", () => {
    let draft = toggleCast(withTwoRealms(), "char_1");
    draft = placeCharacter(draft, "char_1", "仙界/瑶池/蟠桃园/桃树下");
    expect(positionAt("仙界/瑶池/蟠桃园/桃树下")).toEqual({
      realm: "仙界",
      zone: "瑶池",
      scene: "蟠桃园",
      detail: "桃树下",
    });
    expect(specFor(draft, "char_1")).toBe("char_1@仙界:瑶池:蟠桃园:桃树下");

    // 站在界的角色只有第一级，后三级为空。
    draft = placeCharacter(draft, "char_1", "仙界");
    expect(positionAt("仙界")).toEqual({ realm: "仙界", zone: "", scene: "", detail: "" });
    expect(specFor(draft, "char_1")).toBe("char_1@仙界:::");
  });

  it("没有落位的角色只交 id，不带位置", () => {
    const draft = toggleCast(createDraft("u"), "char_1");
    expect(specFor(draft, "char_1")).toBe("char_1");
  });
});
