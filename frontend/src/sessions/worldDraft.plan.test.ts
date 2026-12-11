import { describe, expect, it } from "vitest";
import {
  applyWorldPlan,
  cardSnapshot,
  createDraft,
  dismissAiCast,
  pendingAiCast,
  placementOf,
  reconcileCards,
  type CardLists,
  type WorldPlanInput,
} from "./worldDraft";

const CARDS: CardLists = {
  characters: [
    { character_id: "char_1", name: "巡夜人" },
    { character_id: "char_2", name: "船夫" },
  ],
  user_cards: [{ character_id: "user_1", name: "旅人" }],
};

const PLAN: WorldPlanInput = {
  world_name: "雾港",
  summary: "终年起雾",
  characters: [
    { name: "旅人", intent: "冒险者", importance: "protagonist", is_player: true, existing_id: "user_1" },
    { name: "巡夜人", intent: "守夜", importance: "minor", is_player: false, existing_id: "char_1", location: "人界/雾港/码头" },
    // 方案生成之后卡被删了：existing_id 对不上清单，当作待生成。
    { name: "幽灵", intent: "x", importance: "minor", is_player: false, existing_id: "char_404" },
    { name: "灯塔看守", intent: "老人", importance: "major", is_player: false, location: "不存在/的路径" },
  ],
  scenes: ["人界", "人界/雾港", "人界/雾港/码头"],
  lore: [
    { title: "地理", entries: [{ name: "雾", content: "港口终年起雾", keys: ["雾", "雾港"] }] },
    { title: "空章", entries: [{ name: "空", content: "  ", keys: [] }] },
  ],
};

function keys() {
  let n = 0;
  return () => `k${n++}`;
}

describe("applyWorldPlan", () => {
  it("回填名字、场景、设定与角色", () => {
    const base = { ...createDraft("user_9"), name: "旧名", selectedCast: ["char_2"] };
    const draft = applyWorldPlan(base, PLAN, CARDS, keys());

    expect(draft.name).toBe("雾港");
    expect(draft.aiSummary).toBe("终年起雾");
    expect(draft.playerId).toBe("user_1");
    // 整份换成方案：手动勾选的 char_2 不保留。
    expect(draft.selectedCast).toEqual(["char_1"]);
    expect(draft.scene.nodes.map((node) => node.path)).toEqual([
      "人界",
      "人界/雾港",
      "人界/雾港/码头",
    ]);
    expect(placementOf(draft, "char_1")).toBe("人界/雾港/码头");
    expect(draft.lore.written).toBe(true);
    expect(draft.lore.chapters).toHaveLength(1);
    expect(draft.lore.chapters[0].entries[0].keysText).toBe("雾\n雾港");

    expect(draft.aiCast.map((item) => item.cardId)).toEqual(["user_1", "char_1", null, null]);
    // 不在树上的地点不保留。
    expect(draft.aiCast[3].location).toBeNull();
    expect(pendingAiCast(draft).map((item) => item.name)).toEqual(["幽灵", "灯塔看守"]);
  });

  it("方案没对上玩家卡时沿用原来的玩家；名字截到 20 字", () => {
    const draft = applyWorldPlan(
      createDraft("user_1"),
      { ...PLAN, world_name: "一".repeat(30), characters: [] },
      CARDS,
      keys(),
    );
    expect(draft.playerId).toBe("user_1");
    expect(draft.name).toHaveLength(20);
  });

  it("没有设定内容时不算写过设定", () => {
    const draft = applyWorldPlan(createDraft(""), { ...PLAN, lore: [] }, CARDS, keys());
    expect(draft.lore.written).toBe(false);
  });
});

describe("reconcileCards", () => {
  it("没有快照时只按名字对上 AI 角色，不自动勾选新卡", () => {
    const draft = applyWorldPlan(createDraft(""), PLAN, CARDS, keys());
    const cards: CardLists = {
      ...CARDS,
      characters: [...CARDS.characters, { character_id: "char_5", name: "灯塔看守" }, { character_id: "char_6", name: "别人" }],
    };
    const next = reconcileCards(draft, cards, null);
    expect(next.aiCast[3].cardId).toBe("char_5");
    expect(next.selectedCast).toEqual(["char_1", "char_5"]);
  });

  it("有快照时新卡自动勾选，新玩家卡设为玩家", () => {
    const draft = createDraft("user_1");
    const before = cardSnapshot(CARDS);
    const cards: CardLists = {
      characters: [...CARDS.characters, { character_id: "char_3", name: "新人" }],
      user_cards: [...CARDS.user_cards, { character_id: "user_2", name: "新我" }],
    };
    const next = reconcileCards(draft, cards, before);
    expect(next.selectedCast).toEqual(["char_3"]);
    expect(next.playerId).toBe("user_2");
  });

  it("指定 AI 角色时，同类第一张新卡归它（即使名字不同）", () => {
    const draft = applyWorldPlan(createDraft(""), PLAN, CARDS, keys());
    const target = draft.aiCast[3];
    const before = cardSnapshot(CARDS);
    const cards: CardLists = {
      ...CARDS,
      characters: [...CARDS.characters, { character_id: "char_8", name: "守灯人" }],
    };
    const next = reconcileCards(draft, cards, before, target.key);
    expect(next.aiCast[3].cardId).toBe("char_8");
    expect(next.selectedCast).toEqual(["char_1", "char_8"]);
  });

  it("一张卡只对上一名 AI 角色", () => {
    const plan: WorldPlanInput = {
      ...PLAN,
      characters: [
        { name: "船夫", intent: "a", importance: "minor", is_player: false },
        { name: "船夫", intent: "b", importance: "minor", is_player: false },
      ],
    };
    const draft = applyWorldPlan(createDraft(""), plan, { characters: [], user_cards: [] }, keys());
    const next = reconcileCards(draft, CARDS, null);
    expect(next.aiCast.map((item) => item.cardId)).toEqual(["char_2", null]);
  });

  it("移除 AI 角色不影响已勾选的卡", () => {
    const draft = applyWorldPlan(createDraft(""), PLAN, CARDS, keys());
    const next = dismissAiCast(draft, draft.aiCast[1].key);
    expect(next.aiCast).toHaveLength(3);
    expect(next.selectedCast).toEqual(["char_1"]);
  });
});

import { FOLLOW_UP_STORAGE_KEY, loadFollowUpPrefs } from "./WorldPlanForm";

describe("追问设置存在本机", () => {
  it("读回存过的开关与次数，坏值回落到默认", () => {
    window.localStorage.setItem(FOLLOW_UP_STORAGE_KEY, JSON.stringify({ allow: true, rounds: 5 }));
    expect(loadFollowUpPrefs()).toEqual({ allow: true, rounds: 5 });
    window.localStorage.setItem(FOLLOW_UP_STORAGE_KEY, "{坏的");
    expect(loadFollowUpPrefs().allow).toBe(false);
    window.localStorage.setItem(FOLLOW_UP_STORAGE_KEY, JSON.stringify({ allow: true, rounds: 0 }));
    expect(loadFollowUpPrefs().rounds).toBeGreaterThanOrEqual(1);
    window.localStorage.removeItem(FOLLOW_UP_STORAGE_KEY);
  });
});
