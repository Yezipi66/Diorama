import { describe, it, expect } from "vitest";
import type { SlashCommandMeta } from "../../api";
import { slashState, replaceLastToken, groupCommands } from "./slashState";
import { buildCandidates, previewToken } from "./candidates";
import type { SlashData } from "./useSlashData";

const C = (kind: SlashCommandMeta["args"][number]["kind"], name: string, extra: Partial<SlashCommandMeta["args"][number]> = {}) => ({
  name,
  kind,
  optional: false,
  choices: [],
  rest: false,
  ...extra,
});

const commands: SlashCommandMeta[] = [
  { command: "/retry", summary: "重发", usage: "/retry", group: "对话", args: [] },
  { command: "/as", summary: "代演", usage: "", group: "对话", args: [C("character", "角色"), C("text", "台词", { rest: true })] },
  { command: "/move", summary: "移动", usage: "", group: "角色", args: [C("character", "角色"), C("location", "位置")] },
  { command: "/follow", summary: "追随", usage: "", group: "羁绊", args: [C("player", "玩家"), C("character", "角色", { optional: true })] },
  {
    command: "/map",
    summary: "地图",
    usage: "",
    group: "地图",
    args: [
      C("choice", "子命令", { optional: true, choices: ["pending", "edit", "approve", "reject"] }),
      C("map_change", "变更", { optional: true }),
      C("text", "路径", { optional: true, rest: true }),
    ],
  },
];

const data: SlashData = {
  roster: [
    { character_id: "user_1", name: "阿周", health: "Normal", realm: "人间", zone: "青石镇", scene: "酒馆", detail: "" },
    { character_id: "char_1", name: "林雪", health: "Normal", realm: "人间", zone: "青石镇", scene: "酒馆", detail: "" },
    { character_id: "char_2", name: "乐师", health: "Normal", realm: "人间", zone: "青石镇", scene: "集市", detail: "" },
  ],
  scenes: {
    current_path: ["人间", "青石镇", "酒馆"],
    nodes: [
      { node_id: "人间", level: 1, name: "人间", parent_id: null, character_ids: [], pending_long_term: [] },
      { node_id: "人间/青石镇", level: 2, name: "青石镇", parent_id: "人间", character_ids: [], pending_long_term: [] },
      { node_id: "人间/青石镇/酒馆", level: 3, name: "酒馆", parent_id: "人间/青石镇", character_ids: [], pending_long_term: [] },
      { node_id: "人间/青石镇/铁匠铺", level: 3, name: "铁匠铺", parent_id: "人间/青石镇", character_ids: [], pending_long_term: [] },
    ],
  },
  pending: [],
};

describe("slashState", () => {
  it("敲命令词时是 commands", () => {
    expect(slashState("/mo", commands)).toEqual({ mode: "commands", query: "/mo" });
  });

  it("命令词后面落在第一个参数位", () => {
    const s = slashState("/move 林", commands);
    expect(s.mode).toBe("arg");
    if (s.mode === "arg") {
      expect(s.index).toBe(0);
      expect(s.query).toBe("林");
    }
  });

  it("第一位填好后换到位置", () => {
    const s = slashState("/move char_1 人间:", commands);
    expect(s.mode === "arg" && s.spec.kind).toBe("location");
  });

  it("台词位不弹候选，敲了字就算填完", () => {
    expect(slashState("/as char_1 你好", commands).mode).toBe("done");
  });

  it("/map 没写子命令时跳到变更位", () => {
    const s = slashState("/map 3 ", commands);
    expect(s.mode === "arg" && s.spec.kind).toBe("text");
  });

  it("不是命令就是 none", () => {
    expect(slashState("你好", commands).mode).toBe("none");
    expect(slashState("/nope x", commands).mode).toBe("none");
  });
});

describe("candidates", () => {
  it("角色按名字搜，选中写入 id，同场景排前", () => {
    const rows = buildCandidates(commands[2].args[0], "", data, {});
    expect(rows.map((r) => r.value)).toEqual(["user_1", "char_1", "char_2"]);
    expect(rows[0].section).toBe("当前场景");
    expect(rows[2].section).toBe("其他");
    expect(buildCandidates(commands[2].args[0], "林", data, {}).map((r) => r.value)).toEqual(["char_1"]);
    expect(buildCandidates(commands[2].args[0], "char_2", data, {}).map((r) => r.label)).toEqual(["乐师"]);
  });

  it("玩家位只列玩家", () => {
    expect(buildCandidates(commands[3].args[0], "", data, {}).map((r) => r.value)).toEqual(["user_1"]);
  });

  it("位置逐级：有子节点的停在这一位；名册站位补全地图缺失的场景", () => {
    const top = buildCandidates(commands[2].args[1], "", data, {});
    expect(top).toEqual([expect.objectContaining({ value: "人间:", close: false })]);
    const scenes = buildCandidates(commands[2].args[1], "人间:青石镇:", data, {});
    expect(scenes[0].key).toBe("__here");
    // 地图正本的两个场景 + 乐师实际站着的「集市」（地图上还没有这个节点）。
    expect(scenes.slice(1).map((r) => r.value)).toEqual([
      "人间:青石镇:酒馆",
      "人间:青石镇:铁匠铺",
      "人间:青石镇:集市",
    ]);
    expect(scenes[1].tag).toBe("当前所在");
    expect(scenes[3].tag).toBe("站位");
  });

  it("预览把 id 和路径译回名字", () => {
    expect(previewToken(commands[2].args[0], "char_1", { char_1: "林雪" })).toBe("林雪");
    expect(previewToken(commands[2].args[1], "人间:青石镇:酒馆", {})).toBe("人间 › 青石镇 › 酒馆");
  });
});

describe("helpers", () => {
  it("替换行尾一段", () => {
    expect(replaceLastToken("/move 林", "char_1", true)).toBe("/move char_1 ");
    expect(replaceLastToken("/move char_1 人", "人间:", false)).toBe("/move char_1 人间:");
  });

  it("按段分组保持表序", () => {
    expect(groupCommands(commands).map((g) => g.group)).toEqual(["对话", "角色", "羁绊", "地图"]);
  });
});
