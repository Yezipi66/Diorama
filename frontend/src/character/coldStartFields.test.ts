import { describe, expect, it } from "vitest";
import { CARD_FIELDS, readExpiryPolicy, type CharacterCardData } from "./types";

/**
 * v2 的开场设定：字段表与策略的读写形状。
 *
 * 这两件事分开测，因为它们错在不同的地方：
 *
 * - **策略是两种写法之间的翻译**。卡上存的是 serde 的外部标记
 *   （`"Manual"` / `{ "AfterTurns": 5 }`），而 `edit_card_field` 收的是点号
 *   形式（`manual` / `after_turns:5`）。翻译错了不会报错，只会让「N 轮后退
 *   役」变成「永不退役」。
 * - **字段表是界面能改什么的唯一清单**。少一条就是这个字段在界面上不存在，
 *   而用户会觉得「编辑选项不全」—— 那正是这一轮要修的。
 */

function card(overrides: Partial<CharacterCardData> = {}): CharacterCardData {
  return {
    schema_version: "v2",
    character_id: "char_00000001",
    core: {
      name: "苏晚",
      species: "人类",
      core_identity: "灯塔镇的守夜人",
      core_personality: ["寡言"],
      core_principles: ["只记镇上的事"],
      role_anchors: ["守夜灯"],
      long_term_goals: [],
      gender: "female",
    },
    ...overrides,
  } as CharacterCardData;
}

function field(path: string) {
  const found = CARD_FIELDS.find((f) => f.path === path);
  if (!found) throw new Error(`字段表里没有 ${path}`);
  return found;
}

describe("readExpiryPolicy", () => {
  it("把卡上的 serde 写法翻成 edit_card_field 收的点号写法", () => {
    expect(readExpiryPolicy(card({ cold_start: { enabled: true, expiry_policy: "Manual" } }))).toBe(
      "manual",
    );
    expect(
      readExpiryPolicy(
        card({ cold_start: { enabled: true, expiry_policy: "OnFirstRelationshipMemory" } }),
      ),
    ).toBe("on_first_relationship_memory");
    expect(
      readExpiryPolicy(card({ cold_start: { enabled: true, expiry_policy: { AfterTurns: 5 } } })),
    ).toBe("after_turns:5");
  });

  it("没有这一节时按「手动」读 —— 也就是永不自动退役", () => {
    expect(readExpiryPolicy(card())).toBe("manual");
    expect(readExpiryPolicy(card({ cold_start: null }))).toBe("manual");
  });
});

describe("开场设定的字段表", () => {
  const paths = [
    "cold_start.enabled",
    "cold_start.expiry_policy",
    "cold_start.relationship_premise",
    "cold_start.first_meeting_context",
    "cold_start.initial_user_assumption",
    "adaptive.default_emotional_state",
  ];

  it("六个可编辑面都在表里（少一条 = 界面上不存在）", () => {
    for (const p of paths) {
      expect(() => field(p)).not.toThrow();
    }
  });

  it("没有这一节时读到的是空串 / false，而不是 undefined", () => {
    const c = card();
    expect(field("cold_start.enabled").read(c)).toBe("false");
    expect(field("cold_start.relationship_premise").read(c)).toBe("");
    expect(field("cold_start.first_meeting_context").read(c)).toBe("");
    expect(field("cold_start.initial_user_assumption").read(c)).toBe("");
    expect(field("adaptive.default_emotional_state").read(c)).toBe("");
  });

  it("三段散文读得到写在卡上的原文（v2 的三问）", () => {
    const c = card({
      cold_start: {
        enabled: true,
        relationship_premise: "你是常客。",
        first_meeting_context: "雨夜，酒馆打烊前。",
        initial_user_assumption: "你以为我是来送画的。",
        expiry_policy: "Manual",
      },
    });
    expect(field("cold_start.relationship_premise").read(c)).toBe("你是常客。");
    expect(field("cold_start.first_meeting_context").read(c)).toBe("雨夜，酒馆打烊前。");
    expect(field("cold_start.initial_user_assumption").read(c)).toBe("你以为我是来送画的。");
    expect(field("cold_start.enabled").read(c)).toBe("true");
  });

  it("「启用」写出去的是 true/false 字符串 —— 后端按这两个词解析", () => {
    expect(field("cold_start.enabled").write("true")).toBe("true");
    expect(field("cold_start.enabled").write("false")).toBe("false");
  });
});
