import { describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";

vi.mock("../../api", async (orig) => {
  const real = await orig<typeof import("../../api")>();
  const arg = (kind: string, name: string) => ({ name, kind, optional: false, choices: [], rest: false });
  return {
    ...real,
    listSlashCommands: async () => [
      { command: "/retry", summary: "原样重发最近一轮", usage: "/retry", group: "对话", args: [] },
      { command: "/move", summary: "把角色移到指定位置", usage: "", group: "角色", args: [arg("character", "角色"), arg("location", "位置")] },
      { command: "/pending", summary: "列出待审批", usage: "/pending", group: "地图", args: [] },
    ],
    getSessionRoster: async () => [
      { character_id: "char_1", name: "林雪", health: "Normal", realm: "人间", zone: "青石镇", scene: "酒馆", detail: "" },
    ],
    getSceneTree: async () => ({ nodes: [], current_path: [] }),
    listPendingChanges: async () => [],
  };
});

import { Composer } from "../Composer";

describe("Composer slash 候选", () => {
  it("只输 / 按段列出，选命令后弹角色候选，选中写入 id 并显示预览", async () => {
    render(<Composer onSend={async () => {}} sessionId="s1" />);
    const box = screen.getByRole("textbox") as HTMLTextAreaElement;
    fireEvent.change(box, { target: { value: "/" } });
    await waitFor(() => expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual(["对话", "角色", "地图"]));

    fireEvent.click(screen.getByText("/move"));
    expect(box.value).toBe("/move ");
    fireEvent.change(box, { target: { value: "/move 林" } });
    const pick = await screen.findByText("林雪");
    fireEvent.click(pick);
    expect(box.value).toBe("/move char_1 ");
    expect(screen.getByTestId("slash-preview").textContent).toContain("/move 林雪");
  });

  it("参数位敲了字时 Enter 选候选而不是发送", async () => {
    const onSend = vi.fn(async () => {});
    render(<Composer onSend={onSend} sessionId="s1" />);
    const box = screen.getByRole("textbox") as HTMLTextAreaElement;
    fireEvent.change(box, { target: { value: "/move 林" } });
    await screen.findByText("林雪");
    fireEvent.keyDown(box, { key: "Enter" });
    expect(box.value).toBe("/move char_1 ");
    expect(onSend).not.toHaveBeenCalled();
  });
});
