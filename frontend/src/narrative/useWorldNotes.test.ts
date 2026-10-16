import { describe, it, expect } from "vitest";
import { diffSnapshots, snapshotFromWorldState } from "./useWorldNotes";

describe("world notes", () => {
  it("第一次收到 world-state 不生成注记", () => {
    const current = snapshotFromWorldState({
      characters: [{ name: "剑修", health: "受伤", location: "酒馆 · 大厅" }],
    });
    expect(diffSnapshots(null, current, 1000)).toEqual([]);
  });

  it("第二次只对 health 有变化的角色生成注记", () => {
    const prev = snapshotFromWorldState({
      characters: [
        { name: "剑修", health: "正常", location: "酒馆 · 大厅" },
        { name: "云锦", health: "正常", location: "酒馆 · 大厅" },
      ],
    });
    const curr = snapshotFromWorldState({
      characters: [
        { name: "剑修", health: "受伤", location: "酒馆 · 大厅" },
        { name: "云锦", health: "正常", location: "酒馆 · 大厅" },
      ],
    });
    const notes = diffSnapshots(prev, curr, 2000);
    expect(notes).toHaveLength(1);
    expect(notes[0].characterName).toBe("剑修");
    expect(notes[0].description).toBe("受伤");
  });

  it("location 变化生成移动注记", () => {
    const prev = snapshotFromWorldState({
      characters: [{ name: "狐妖", health: "正常", location: "酒馆 · 大厅" }],
    });
    const curr = snapshotFromWorldState({
      characters: [{ name: "狐妖", health: "正常", location: "酒馆 · 后院" }],
    });
    const notes = diffSnapshots(prev, curr, 3000);
    expect(notes).toHaveLength(1);
    expect(notes[0].description).toContain("后院");
  });

  it("没有任何变化时不生成注记", () => {
    const snapshot = {
      characters: [{ name: "剑修", health: "正常", location: "酒馆 · 大厅" }],
    };
    const prev = snapshotFromWorldState(snapshot);
    const curr = snapshotFromWorldState(snapshot);
    expect(diffSnapshots(prev, curr, 4000)).toEqual([]);
  });
});
