import { describe, it, expect } from "vitest";
import { render, screen } from "@testing-library/react";
import { parseNarrative } from "./parseNarrative";
import { NarrativeMessage } from "./NarrativeMessage";

/**
 * 心声（`#…#` / `＃…＃`）：配对规则与后端 `inner_voice_parts` 一致，只在玩家
 * 发言里解析，井号不显示。
 */
const voice = { innerVoice: true };

describe("parseNarrative · 心声", () => {
  it("半角井号成对：中间一段是心声，井号不留", () => {
    expect(parseNarrative("你好 #好紧张# 请坐", voice)).toEqual([
      { kind: "spoken", text: "你好 " },
      { kind: "inner", text: "好紧张" },
      { kind: "spoken", text: " 请坐" },
    ]);
  });

  it("全角井号成对，半角全角也互相配对", () => {
    expect(parseNarrative("＃别回头＃走吧", voice)).toEqual([
      { kind: "inner", text: "别回头" },
      { kind: "spoken", text: "走吧" },
    ]);
    expect(parseNarrative("嗯#混着写＃好", voice)).toEqual([
      { kind: "spoken", text: "嗯" },
      { kind: "inner", text: "混着写" },
      { kind: "spoken", text: "好" },
    ]);
  });

  it("落单的井号原样留作文字", () => {
    expect(parseNarrative("第 #3 号房", voice)).toEqual([{ kind: "spoken", text: "第 #3 号房" }]);
    expect(parseNarrative("#一# 还剩 #", voice)).toEqual([
      { kind: "inner", text: "一" },
      { kind: "spoken", text: " 还剩 #" },
    ]);
  });

  it("心声里的括号与星号不再解析；心声外的照常", () => {
    expect(parseNarrative("（点头）#其实（不想）*去*#", voice)).toEqual([
      { kind: "paren", text: "点头" },
      { kind: "inner", text: "其实（不想）*去*" },
    ]);
  });

  it("括号不跨过心声配对（与后端先剥心声一致）", () => {
    expect(parseNarrative("（a#b）c#d", voice)).toEqual([
      { kind: "spoken", text: "（a" },
      { kind: "inner", text: "b）c" },
      { kind: "spoken", text: "d" },
    ]);
  });

  it("空心声不产出段，前后的话接成一段", () => {
    expect(parseNarrative("好##的", voice)).toEqual([{ kind: "spoken", text: "好的" }]);
  });

  it("不开 innerVoice 时井号是普通文字（角色台词）", () => {
    expect(parseNarrative("你好 #好紧张# 请坐")).toEqual([
      { kind: "spoken", text: "你好 #好紧张# 请坐" },
    ]);
  });
});

describe("NarrativeMessage · 心声", () => {
  it("玩家发言的心声画成斜体弱化，井号不显示", () => {
    render(<NarrativeMessage text="你好 #好紧张# 请坐" characterName={null} speakerId={null} />);
    const inner = screen.getByText("好紧张");
    expect(inner.getAttribute("data-segment")).toBe("inner");
    expect(inner.className).toContain("italic");
    expect(inner.className).toContain("text-muted-foreground");
    expect(document.body.textContent).not.toContain("#");
  });

  it("角色台词里的井号原样显示，不当心声", () => {
    render(<NarrativeMessage text="门牌 #好紧张# 写着" characterName="剑修 (char_001)" speakerId="char_001" />);
    expect(document.querySelector("[data-segment='inner']")).toBeNull();
    expect(screen.getByText("门牌 #好紧张# 写着")).toBeTruthy();
  });
});
