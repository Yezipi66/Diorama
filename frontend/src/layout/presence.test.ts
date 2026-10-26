import { describe, it, expect } from "vitest";
import { judgePresence, isDefinite, type Placement } from "./presence";

function p(
  id: string,
  realm: string,
  zone: string,
  scene: string,
  detail = "",
): Placement {
  return { id, realm, zone, scene, detail };
}

//  世界 4：用户在渡口·石阶，鬼差在渡口·石阶，吟游在渡口·渡口边，
//  苏晚是开局占位符（从没被结算过）。
const user = p("user_1", "冥界", "渡口", "石阶", "井边");
const guichai = p("char_3", "冥界", "渡口", "石阶", "井边");
const yinyou = p("char_4", "冥界", "渡口", "石阶", "簿子旁");
const su = p("char_2", "realm", "zone", "scene", "");

describe("judgePresence", () => {
  it("同场同处 = near，同场异处 = sameScene，锚点本人不在名单里", () => {
    const r = judgePresence(user, [user, guichai, yinyou]);
    expect(r.near.map((x) => x.id)).toEqual(["char_3"]);
    expect(r.sameScene.map((x) => x.id)).toEqual(["char_4"]);
    expect(r.skippedNoPosition).toBe(0);
  });

  it("占位符不参与判定 —— 「确定在场」的字面意思", () => {
    const r = judgePresence(user, [guichai, su]);
    expect(r.near.map((x) => x.id)).toEqual(["char_3"]);
    expect(r.sameScene).toEqual([]);
    expect(r.skippedNoPosition).toBe(1);
  });

  it("isDefinite：占位符与全空都不可信", () => {
    expect(isDefinite(su)).toBe(false);
    expect(isDefinite(p("x", "", "", ""))).toBe(false);
    expect(isDefinite(guichai)).toBe(true);
  });

  it("不同场就不在任何一档里", () => {
    const elsewhere = p("char_9", "冥界", "王城", "大殿");
    const r = judgePresence(user, [guichai, elsewhere]);
    expect(r.sameScene).toEqual([]);
    expect(r.near.map((x) => x.id)).toEqual(["char_3"]);
  });

  it("锚点自己位置不可信时，所有人都进不了档", () => {
    const unseededUser = p("user_1", "realm", "zone", "scene", "");
    const r = judgePresence(unseededUser, [guichai]);
    expect(r.near).toEqual([]);
    expect(r.sameScene).toEqual([]);
    expect(r.skippedNoPosition).toBe(1);
  });

  it("双方都没有 detail 时也算同处（都站在场的默认位置）", () => {
    const a = p("user_1", "冥界", "渡口", "石阶");
    const b = p("char_3", "冥界", "渡口", "石阶");
    const r = judgePresence(a, [b]);
    expect(r.near.map((x) => x.id)).toEqual(["char_3"]);
  });
});
