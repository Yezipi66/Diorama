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
  chat_thinking: false,
  no_reply_notice: "此刻没有可回应的角色。",
card_tool_enabled: true,
portrait_endpoint: "",
portrait_workflow: "",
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

  it("对话路显示两态的对话思考开关", () => {
    render(<ConnectionSection settings={{ ...BASE, chat_thinking: true } as never} onSaved={() => {}} />);
    const box = screen.getByLabelText("对话思考");
    expect(box.getAttribute("type")).toBe("checkbox");
    expect((box as HTMLInputElement).checked).toBe(true);
    expect(screen.getByText("对话思考关闭时禁用；开启时由服务端决定。")).toBeTruthy();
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
    expect(payload.chat_thinking).toBe(false);
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
  });

  it("切换对话思考后整包回传带新值", async () => {
    render(<ConnectionSection settings={BASE as never} onSaved={() => {}} />);
    fireEvent.click(screen.getByLabelText("对话思考"));
    const save = screen.getByRole("button", { name: "保存连接配置" });
    await waitFor(() => expect(save.hasAttribute("disabled")).toBe(false));
    fireEvent.click(save);
    await waitFor(() => expect(saveSettings).toHaveBeenCalledTimes(1));
    expect(saveSettings.mock.calls[0][0].chat_thinking).toBe(true);
  });

  it("超时填成非法值时禁用保存", async () => {
    render(<ConnectionSection settings={BASE as never} onSaved={() => {}} />);
    fireEvent.change(screen.getByLabelText("对话超时"), { target: { value: "abc" } });
    const save = screen.getByRole("button", { name: "保存连接配置" });
    await waitFor(() => expect(save.hasAttribute("disabled")).toBe(true));
  });
});
