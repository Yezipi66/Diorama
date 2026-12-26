import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";

const getCharacterVoice = vi.fn();
vi.mock("../api", () => ({
  getCharacterVoice: (...a: unknown[]) => getCharacterVoice(...a),
  saveCharacterVoice: vi.fn(),
  ttsSpeak: vi.fn(),
}));

import { VoiceSection } from "./VoiceSection";

describe("语音设置（角色状态页）", () => {
  beforeEach(() => getCharacterVoice.mockReset());

  it("默认收起，只显示一行概要；展开后才是字段", async () => {
    getCharacterVoice.mockResolvedValue(null);
    render(<VoiceSection characterId="char_00000001" />);
    await waitFor(() => expect(screen.getByText("未设置，角色不朗读")).toBeTruthy());
    expect(screen.queryByPlaceholderText("例如 alloy")).toBeNull();

    fireEvent.click(screen.getByRole("button", { expanded: false }));
    expect(screen.getByPlaceholderText("例如 alloy")).toBeTruthy();
    expect(screen.getByRole("button", { expanded: true })).toBeTruthy();
  });

  it("设置过的声音在概要里直接看到", async () => {
    getCharacterVoice.mockResolvedValue({ voice: "alloy", tones: [{ name: "冷", keywords: ["冷笑"], voice: "echo" }] });
    render(<VoiceSection characterId="char_00000001" />);
    await waitFor(() => expect(screen.getByText("声音：alloy，语气变体 1 个")).toBeTruthy());
  });
});
