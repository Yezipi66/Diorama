import { describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import { Composer } from "./Composer";

/**
 * 发送按钮的三个状态（#47）。
 *
 * 所有者原话：「LLM 在回复的时候右边的 → 变成转圈的图标，但是一旦有输入就
 * 立马变成 →（需要和普通的情况换个颜色）」。
 */

function arrow() {
  return screen.queryByTestId("send-arrow");
}

function spinner() {
  return screen.queryByTestId("send-spinner");
}

describe("Composer", () => {
  it("未开局时输入框禁用并显示原因", () => {
    render(
      <Composer onSend={async () => {}} disabled disabledReason="当前没有进行中的对话" />,
    );
    const textarea = screen.getByRole("textbox") as HTMLTextAreaElement;
    expect(textarea.disabled).toBe(true);
    expect(screen.getByText("当前没有进行中的对话")).toBeTruthy();
  });

  it("正常状态下输入框可用", () => {
    render(<Composer onSend={async () => {}} />);
    const textarea = screen.getByRole("textbox") as HTMLTextAreaElement;
    expect(textarea.disabled).toBe(false);
  });

  // ── #47 ──────────────────────────────────────────────────────────────────

  it("模型在回答、输入框是空的时候，箭头变成转圈", () => {
    render(<Composer onSend={async () => {}} generating />);
    expect(spinner()).toBeTruthy();
    expect(arrow()).toBeNull();
  });

  it("转圈时按钮不可点 —— 那时候没有东西可发", () => {
    render(<Composer onSend={async () => {}} generating />);
    const button = screen.getByRole("button", { name: "等待回复" }) as HTMLButtonElement;
    expect(button.disabled).toBe(true);
  });

  it("一旦有输入，立刻变回箭头 —— 即使模型还在回答", () => {
    render(<Composer onSend={async () => {}} generating />);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "下一句" } });
    expect(spinner()).toBeNull();
    expect(arrow()).toBeTruthy();
  });

  it("回答中那个箭头是灰的，和普通状态的箭头颜色不同", () => {
    // 空闲 + 有字 → 普通箭头（text-primary）
    const idle = render(<Composer onSend={async () => {}} />);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "一句话" } });
    const idleClass = arrow()!.getAttribute("class") ?? "";
    expect(idleClass).toContain("text-primary");
    idle.unmount();

    // 回答中 + 有字 → 灰箭头（text-muted-foreground）
    render(<Composer onSend={async () => {}} generating />);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "一句话" } });
    const busyClass = arrow()!.getAttribute("class") ?? "";
    expect(busyClass).toContain("text-muted-foreground");
    expect(busyClass).not.toContain("text-primary");
  });

  it("回答中那句可以点，发出去（排队到这一轮之后）", async () => {
    const onSend = vi.fn(async () => {});
    render(<Composer onSend={onSend} generating />);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "排队的一句" } });
    const button = screen.getByRole("button", { name: "发送" }) as HTMLButtonElement;
    expect(button.disabled).toBe(false);
    fireEvent.click(button);
    expect(onSend).toHaveBeenCalledWith("排队的一句");
  });

  it("空闲、没有输入时是箭头，不是转圈", () => {
    render(<Composer onSend={async () => {}} />);
    expect(spinner()).toBeNull();
    expect(arrow()).toBeTruthy();
  });
});
