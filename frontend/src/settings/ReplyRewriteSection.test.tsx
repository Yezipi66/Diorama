import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { ReplyRewriteSection } from "./ReplyRewriteSection";

const saveSettings = vi.fn();
vi.mock("../api", () => ({
  saveSettings: (value: unknown) => saveSettings(value),
}));

const BASE = {
  reply_candidates: 3,
  reply_autogen: true,
  // 一个没展示的字段：整包回传时必须原样带上。
  history_window: 20,
};

beforeEach(() => {
  saveSettings.mockReset();
  saveSettings.mockResolvedValue(undefined);
});

const count = () => screen.getByTestId("field-reply-candidates") as HTMLInputElement;
const autoBox = () => screen.getByTestId("field-reply-autogen") as HTMLInputElement;
const save = () => screen.getByTestId("reply-rewrite-save") as HTMLButtonElement;

describe("修改候选的设置", () => {
  it("显示盘上的两个值", () => {
    render(<ReplyRewriteSection settings={BASE as never} onSaved={() => {}} />);
    expect(count().value).toBe("3");
    expect(autoBox().checked).toBe(true);
  });

  it("没动过时不能保存", () => {
    render(<ReplyRewriteSection settings={BASE as never} onSaved={() => {}} />);
    expect(save().disabled).toBe(true);
  });

  it("改条数后整包回传，未展示的字段原样保留", async () => {
    const onSaved = vi.fn();
    render(<ReplyRewriteSection settings={BASE as never} onSaved={onSaved} />);
    fireEvent.change(count(), { target: { value: "5" } });
    await waitFor(() => expect(save().disabled).toBe(false));
    fireEvent.click(save());

    await waitFor(() => expect(saveSettings).toHaveBeenCalledTimes(1));
    const payload = saveSettings.mock.calls[0][0];
    expect(payload.reply_candidates).toBe(5);
    expect(payload.reply_autogen).toBe(true);
    expect(payload.history_window).toBe(20);
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
  });

  it("关掉自动生成时明确写 false，而不是「没改」", async () => {
    // 删键会被读成「开」（`Map_or(true)`），所以关必须落成 false。
    render(<ReplyRewriteSection settings={BASE as never} onSaved={() => {}} />);
    fireEvent.click(autoBox());
    await waitFor(() => expect(save().disabled).toBe(false));
    fireEvent.click(save());
    await waitFor(() => expect(saveSettings).toHaveBeenCalledTimes(1));
    expect(saveSettings.mock.calls[0][0].reply_autogen).toBe(false);
  });

  it("条数越界时说明原因并禁止保存", async () => {
    render(<ReplyRewriteSection settings={BASE as never} onSaved={() => {}} />);
    fireEvent.change(count(), { target: { value: "9" } });
    await waitFor(() =>
      expect(screen.getByText("条数须为 1 到 6 之间的整数。")).toBeTruthy(),
    );
    expect(save().disabled).toBe(true);
    fireEvent.change(count(), { target: { value: "0" } });
    expect(save().disabled).toBe(true);
  });

  it("设置还没读到时画结构骨架，不画控件", () => {
    render(<ReplyRewriteSection settings={null} onSaved={() => {}} />);
    expect(screen.getByTestId("settings-loading-skeleton")).toBeTruthy();
    expect(screen.queryByTestId("field-reply-candidates")).toBeNull();
  });
});
