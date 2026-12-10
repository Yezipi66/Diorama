import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ChapterDto } from "../api";

vi.mock("../api", async (orig) => {
  const actual = await orig<typeof import("../api")>();
  return {
    ...actual,
    draftChapterEach: vi.fn(async () => [
      {
        character_id: "char_00000001",
        name: "陆迟",
        items: [
          { body: "新事", target_memory_id: null, target_body: null, cite_turn_ids: ["t1"] },
          { body: "旧事的新进展", target_memory_id: "M-2", target_body: "旧事", cite_turn_ids: ["t2"] },
        ],
      },
    ]),
    saveChapterEach: vi.fn(async () => [{ character_id: "char_00000001", created: ["M-1"], updated: ["M-2"] }]),
    draftUnifiedMemories: vi.fn(async () => [
      { character_id: "char_00000001", name: "陆迟", body: "预填的记忆", updates_existing: true },
    ]),
    saveUnifiedMemories: vi.fn(async () => []),
  };
});

import { isPlayer, parentsFor, takenAt, WriteMemoryDialog } from "./ChapterDialogs";
import { draftChapterEach, saveChapterEach, draftUnifiedMemories } from "../api";

function chapter(over: Partial<ChapterDto>): ChapterDto {
  return {
    id: "CH-1",
    level: 1,
    parent: "",
    title: "第一章",
    summary: "",
    turn_ids: [],
    first_seq: null,
    summary_stale: false,
    memory_stale: false,
    has_memories: false,
    cast: [],
    ...over,
  };
}

describe("建章节的规则", () => {
  const book = [
    chapter({ id: "A", level: 1, turn_ids: ["t1", "t2", "t3"] }),
    chapter({ id: "B", level: 1, turn_ids: ["t4"] }),
    chapter({ id: "A1", level: 2, parent: "A", turn_ids: ["t1", "t2"] }),
  ];

  it("上级只能是高一级、且包含全部所选发言的章节", () => {
    expect(parentsFor(book, 2, ["t1", "t3"]).map((c) => c.id)).toEqual(["A"]);
    expect(parentsFor(book, 2, ["t3", "t4"])).toEqual([]);
    expect(parentsFor(book, 3, ["t1"]).map((c) => c.id)).toEqual(["A1"]);
    expect(parentsFor(book, 1, ["t1"])).toEqual([]);
  });

  it("同一层级里已被占用的发言被挑出来", () => {
    expect(takenAt(book, 1, ["t3", "t5"])).toEqual(["t3"]);
    expect(takenAt(book, 2, ["t3"])).toEqual([]);
  });

  it("玩家不在写入记忆的名单里", () => {
    expect(isPlayer("user_00000001")).toBe(true);
    expect(isPlayer("char_00000001")).toBe(false);
  });
});

describe("写入记忆", () => {
  const target = chapter({ cast: ["user_00000001", "char_00000001"], has_memories: true });

  it("分视角写入先预填，去掉的那条不保存，更新带着目标", async () => {
    const onDone = vi.fn();
    render(<WriteMemoryDialog chapter={target} names={{ char_00000001: "陆迟" }} onClose={() => {}} onDone={onDone} />);
    expect(screen.getByText("重新写入记忆：第一章")).toBeTruthy();
    expect(screen.queryByText("user_00000001")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "AI 预填" }));
    await waitFor(() => expect(screen.getByLabelText("陆迟的记忆 1")).toBeTruthy());
    expect(draftChapterEach).toHaveBeenCalledWith("CH-1", ["char_00000001"]);
    expect(screen.getByText("旧事")).toBeTruthy();
    fireEvent.click(screen.getAllByRole("checkbox", { name: "新写一条" })[0]);
    fireEvent.click(screen.getByRole("button", { name: "重新写入" }));
    await waitFor(() => expect(onDone).toHaveBeenCalled());
    expect(saveChapterEach).toHaveBeenCalledWith("CH-1", [
      { character_id: "char_00000001", body: "旧事的新进展", target_memory_id: "M-2", cite_turn_ids: ["t2"] },
    ]);
  });

  it("统一写入先预填，可以改，确认后保存", async () => {
    const onDone = vi.fn();
    render(<WriteMemoryDialog chapter={target} names={{ char_00000001: "陆迟" }} onClose={() => {}} onDone={onDone} />);
    fireEvent.click(screen.getByRole("radio", { name: "统一写入" }));
    fireEvent.click(screen.getByLabelText("包含心声与私语"));
    fireEvent.click(screen.getByRole("button", { name: "AI 预填" }));
    await waitFor(() => expect(screen.getByLabelText("陆迟的统一记忆")).toBeTruthy());
    expect(draftUnifiedMemories).toHaveBeenCalledWith("CH-1", ["char_00000001"], true);
    expect(screen.getByText(/更新已有的统一记忆/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(onDone).toHaveBeenCalled());
  });
});
