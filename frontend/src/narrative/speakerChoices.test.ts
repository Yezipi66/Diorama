import { describe, expect, it } from "vitest";
import { speakerChoices } from "./speakerChoices";

const row = (character_id: string, name: string, scene: string) => ({
  character_id,
  name,
  health: "Normal",
  realm: scene ? "人间" : "",
  zone: scene ? "荒野" : "",
  scene,
  detail: "",
});

describe("编辑台词时可换的说话人", () => {
  it("不含玩家，和玩家同场景的排前面", () => {
    const out = speakerChoices([
      row("char_00000002", "加百列", "天界"),
      row("user_00000001", "墨隐", "古宅"),
      row("char_00000001", "米迦勒", "古宅"),
    ]);
    expect(out.map((c) => [c.name, c.present])).toEqual([
      ["米迦勒", true],
      ["加百列", false],
    ]);
  });

  it("玩家没有位置时全部算在场", () => {
    const out = speakerChoices([row("user_00000001", "墨隐", ""), row("char_00000001", "米迦勒", "古宅")]);
    expect(out.every((c) => c.present)).toBe(true);
  });
});
