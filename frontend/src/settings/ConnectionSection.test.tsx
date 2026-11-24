import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, waitFor, fireEvent } from "@testing-library/react";
import { ConnectionSection } from "./ConnectionSection";

const saveSettings = vi.fn();

vi.mock("../api", () => ({
  saveSettings: (value: unknown) => saveSettings(value),
}));

const BASE = {
  chat_endpoint: "https://chat.example/v1",
  chat_model: "chat-x",
  chat_timeout_secs: 30,
  write_endpoint: "",
  write_model: "",
  write_timeout_secs: null,
  director_endpoint: "",
  director_model: "",
  director_timeout_secs: null,
  state_endpoint: "",
  state_model: "",
  state_timeout_secs: null,
  card_endpoint: "",
  card_model: "",
  card_timeout_secs: null,
  // 一个「没展示」的字段：保存时必须原样交回。
  history_window: 20,
};

beforeEach(() => {
  saveSettings.mockReset();
  saveSettings.mockResolvedValue(undefined);
});

describe("连接与模型页", () => {
  it("展示五路的接口地址、模型名与超时", () => {
    render(<ConnectionSection settings={BASE as never} onSaved={() => {}} />);
    for (const lane of ["对话", "写入", "导演", "状态", "角色卡"]) {
      expect(screen.getByLabelText(`${lane}接口地址`)).toBeTruthy();
      expect(screen.getByLabelText(`${lane}模型名`)).toBeTruthy();
      expect(screen.getByLabelText(`${lane}超时`)).toBeTruthy();
    }
  });

  it("保存整包回传，空超时写成 null", async () => {
    const onSaved = vi.fn();
    render(<ConnectionSection settings={BASE as never} onSaved={onSaved} />);
    const save = screen.getByRole("button", { name: "保存连接配置" });
    // 改一个字段让保存可用。
    fireEvent.change(screen.getByLabelText("对话模型名"), { target: { value: "chat-y" } });
    await waitFor(() => expect(save.hasAttribute("disabled")).toBe(false));
    fireEvent.click(save);
    await waitFor(() => expect(saveSettings).toHaveBeenCalledTimes(1));

    const payload = saveSettings.mock.calls[0][0];
    expect(payload.chat_model).toBe("chat-y");
    // 原本就是 null 的空超时保持 null，不是 0。
    expect(payload.write_timeout_secs).toBeNull();
    expect(payload.state_timeout_secs).toBeNull();
    // 没展示的字段原样交回。
    expect(payload.history_window).toBe(20);
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
  });

  it("超时填成非法值时禁用保存", async () => {
    render(<ConnectionSection settings={BASE as never} onSaved={() => {}} />);
    fireEvent.change(screen.getByLabelText("对话超时"), { target: { value: "abc" } });
    const save = screen.getByRole("button", { name: "保存连接配置" });
    await waitFor(() => expect(save.hasAttribute("disabled")).toBe(true));
  });
});
