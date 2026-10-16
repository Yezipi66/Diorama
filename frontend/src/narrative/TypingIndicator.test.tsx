import { describe, it, expect } from "vitest";
import { render, screen } from "@testing-library/react";
import { TypingIndicator } from "./TypingIndicator";

describe("TypingIndicator", () => {
  it("显示角色名（去掉 id 后缀）和三个点", () => {
    render(<TypingIndicator characterName="剑修 (char_001)" />);
    expect(screen.getByText("剑修")).toBeTruthy();
    expect(screen.getByLabelText("剑修 正在输入")).toBeTruthy();
  });

  it("只有三个点，不多不少", () => {
    const { container } = render(<TypingIndicator characterName="云锦" />);
    const dots = container.querySelectorAll(".animate-pulse");
    expect(dots).toHaveLength(3);
  });

  it("有位置时显示位置", () => {
    render(<TypingIndicator characterName="剑修" position="酒馆 · 大厅 · 角落" />);
    expect(screen.getByText("酒馆 · 大厅 · 角落")).toBeTruthy();
  });

  it("没有头像时用名字首字回退", () => {
    render(<TypingIndicator characterName="云锦" />);
    expect(screen.getByText("云")).toBeTruthy();
  });
});
