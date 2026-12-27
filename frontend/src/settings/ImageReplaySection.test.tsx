import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { ImageReplaySection } from "./ImageReplaySection";

const saveSettings = vi.fn();
vi.mock("../api", () => ({
  saveSettings: (value: unknown) => saveSettings(value),
}));

const BASE = {
  image_replay_mode: "user",
  image_replay_rounds: 5,
  // 一个没展示的字段：整包回传时必须原样带上。
  history_window: 20,
};

beforeEach(() => {
  saveSettings.mockReset();
  saveSettings.mockResolvedValue(undefined);
});

const mode = () => screen.getByTestId("field-image-replay-mode") as HTMLSelectElement;
const rounds = () => screen.getByTestId("field-image-replay-rounds") as HTMLInputElement;
const save = () => screen.getByTestId("image-replay-save") as HTMLButtonElement;

describe("历史图片的设置", () => {
  it("显示盘上的两个值", () => {
    render(<ImageReplaySection settings={BASE as never} onSaved={() => {}} />);
    expect(mode().value).toBe("user");
    expect(rounds().value).toBe("5");
  });

  it("两种方式都在下拉里 —— 选哪种由用户定", () => {
    render(<ImageReplaySection settings={BASE as never} onSaved={() => {}} />);
    const values = Array.from(mode().options).map((option) => option.value);
    expect(values).toEqual(["user", "character"]);
  });

  it("换方式后整包回传，未展示的字段原样保留", async () => {
    const onSaved = vi.fn();
    render(<ImageReplaySection settings={BASE as never} onSaved={onSaved} />);
    fireEvent.change(mode(), { target: { value: "character" } });
    await waitFor(() => expect(save().disabled).toBe(false));
    fireEvent.click(save());

    await waitFor(() => expect(saveSettings).toHaveBeenCalledTimes(1));
    const payload = saveSettings.mock.calls[0][0];
    expect(payload.image_replay_mode).toBe("character");
    expect(payload.image_replay_rounds).toBe(5);
    expect(payload.history_window).toBe(20);
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
  });

  it("0 是合法值：只带当前这一轮", async () => {
    render(<ImageReplaySection settings={BASE as never} onSaved={() => {}} />);
    fireEvent.change(rounds(), { target: { value: "0" } });
    await waitFor(() => expect(save().disabled).toBe(false));
    fireEvent.click(save());
    await waitFor(() => expect(saveSettings).toHaveBeenCalledTimes(1));
    expect(saveSettings.mock.calls[0][0].image_replay_rounds).toBe(0);
  });

  it("不设上限：写 50 就交 50", async () => {
    // 上限是上下文窗口，不是这里的一个数字（owner 明确过）。
    render(<ImageReplaySection settings={BASE as never} onSaved={() => {}} />);
    fireEvent.change(rounds(), { target: { value: "50" } });
    await waitFor(() => expect(save().disabled).toBe(false));
    fireEvent.click(save());
    await waitFor(() => expect(saveSettings).toHaveBeenCalledTimes(1));
    expect(saveSettings.mock.calls[0][0].image_replay_rounds).toBe(50);
  });

  it("负数不是轮数：说明原因并禁止保存", async () => {
    render(<ImageReplaySection settings={BASE as never} onSaved={() => {}} />);
    fireEvent.change(rounds(), { target: { value: "-1" } });
    await waitFor(() => expect(screen.getByText("回合数须为 0 或正整数。")).toBeTruthy());
    expect(save().disabled).toBe(true);
  });

  it("设置还没读到时画结构骨架，不画控件", () => {
    render(<ImageReplaySection settings={null} onSaved={() => {}} />);
    expect(screen.getByTestId("settings-loading-skeleton")).toBeTruthy();
    expect(screen.queryByTestId("field-image-replay-mode")).toBeNull();
  });
});
