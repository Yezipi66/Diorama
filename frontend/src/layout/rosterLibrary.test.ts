import { describe, it, expect } from "vitest";
import {
  healthLampClass,
  filterRoster,
  positionText,
  sortRoster,
  type RosterRow,
} from "./rosterLibrary";

function row(
  id: string,
  name: string | null,
  realm: string,
  zone: string,
  scene: string,
  detail = "",
  health = "Normal",
): RosterRow {
  return { id, name, realm, zone, scene, detail, health } as RosterRow & {
    health: string;
  };
}

describe("healthLampClass（灯的语义：类型才重要，名字不重要）", () => {
  it("绿 = 正常", () => {
    expect(healthLampClass("Normal")).toContain("bg-emerald-500");
  });
  it("黄 = 异常（受伤，但仍能说能动）", () => {
    expect(healthLampClass("Injured")).toContain("bg-amber-500");
  });
  it("红 = 无法行动（昏迷、沉睡同档）", () => {
    expect(healthLampClass("Unconscious")).toContain("bg-destructive");
    expect(healthLampClass("Sleeping")).toContain("bg-destructive");
  });
  it("灰 = 死亡", () => {
    expect(healthLampClass("Dead")).toContain("bg-muted-foreground");
  });
});

describe("filterRoster（名字和 id 双匹配）", () => {
  const rows = [
    row("char_00000003", "鬼差", "冥界", "渡口", "石阶"),
    row("char_00000004", "吟游诗人", "冥界", "渡口", "渡口边"),
    row("user_00000002", "旅人", "冥界", "渡口", "石阶"),
  ];

  it("按名字匹配（大小写不敏感）", () => {
    expect(filterRoster(rows, "鬼差").map((r) => r.id)).toEqual([
      "char_00000003",
    ]);
  });
  it("按 id 匹配", () => {
    expect(filterRoster(rows, "00000004").map((r) => r.id)).toEqual([
      "char_00000004",
    ]);
    expect(filterRoster(rows, "USER_").map((r) => r.id)).toEqual([
      "user_00000002",
    ]);
  });
  it("空查询全过", () => {
    expect(filterRoster(rows, "  ")).toHaveLength(3);
  });
});

describe("positionText（四层位置，处空则省略）", () => {
  it("四层全有", () => {
    expect(
      positionText({ realm: "冥界", zone: "渡口", scene: "石阶", detail: "井边" }),
    ).toBe("冥界 › 渡口 › 石阶 › 井边");
  });
  it("处为空就三段", () => {
    expect(
      positionText({ realm: "冥界", zone: "渡口", scene: "石阶", detail: "" }),
    ).toBe("冥界 › 渡口 › 石阶");
  });
});

describe("sortRoster（同场置顶：四层一致最前，其次同场，其余按名）", () => {
  const anchor = row("user_1", "旅人", "冥界", "渡口", "石阶", "井边");
  const rows = [
    row("char_a", "阿远", "冥界", "王城", "大殿"),
    row("char_b", "白秋", "冥界", "渡口", "石阶", "簿子旁"),
    row("char_c", "长庚", "冥界", "渡口", "石阶", "井边"),
    row("char_d", "冬雪", "冥界", "渡口", "石阶", "桥头"),
  ];

  it("四层一致最前，同场次之，其余按名", () => {
    const sorted = sortRoster(rows, anchor);
    expect(sorted.map((r) => r.id)).toEqual([
      "char_c", // 四层一致
      "char_b", // 同场
      "char_d", // 同场
      "char_a", // 不同场，按名
    ]);
  });

  it("锚点为 null 时无分组，纯按名（镜像比较器，不依赖 ICU 细节）", () => {
    const sorted = sortRoster(rows, null);
    const byName = [...rows]
      .sort((a, b) => (a.name ?? a.id).localeCompare(b.name ?? b.id, "zh"))
      .map((r) => r.id);
    expect(sorted.map((r) => r.id)).toEqual(byName);
    //  关键的反向断言：不是「同场置顶」的分组序（那会把 char_c/char_b/d 提前）。
    expect(sorted.map((r) => r.id)).not.toEqual(["char_c", "char_b", "char_d", "char_a"]);
  });
});
