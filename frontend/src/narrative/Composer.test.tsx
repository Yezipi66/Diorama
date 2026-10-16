import { describe, it, expect } from "vitest";
import { render, screen } from "@testing-library/react";
import { Composer } from "./Composer";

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
});

