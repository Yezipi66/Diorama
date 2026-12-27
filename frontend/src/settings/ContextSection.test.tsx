import { describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import { ContextSection } from "./ContextSection";

/**
 * 设置页第二节：上下文窗口与消息上限倍数。
 *
 * 这一节要守住的是**三个数之间的关系**，不是三个输入框长什么样：
 *
 * 1. 窗口与倍数是同一个上限的两个因式，界面上必须能看见乘出来的结果
 *    （写死一个 200 会随窗口一起失真）；
 * 2. 两个零的含义不同 —— 窗口 0 是合法对照，倍数 0 是打字错误；
 * 3. 出错时说的是**哪一个**框错了。
 */

function renderSection(overrides: {
  value?: { window: number; multiplier: number } | null;
  saved?: (next: { window: number; multiplier: number }) => void;
  saving?: boolean;
  error?: string | null;
} = {}) {
  const onSave = vi.fn(overrides.saved);
  render(
    <ContextSection
      value={"value" in overrides ? (overrides.value ?? null) : { window: 20, multiplier: 10 }}
      onSave={onSave}
      saving={overrides.saving ?? false}
      error={overrides.error ?? null}
    />,
  );
  return { onSave };
}

const saveButton = () => screen.getByTestId("context-save") as HTMLButtonElement;
const windowInput = () => screen.getByTestId("context-window-input") as HTMLInputElement;
const multiplierInput = () =>
  screen.getByTestId("context-multiplier-input") as HTMLInputElement;

describe("上下文窗口：两个因式合起来才是上限", () => {
  it("换算行显示的是乘出来的数，不是写死的 200", () => {
    // 默认 20 × 10 = 200。把窗口改成 40，这一行必须跟着变成 400 ——
    // 如果它写着固定文案，用户改完窗口就看到一个假标签。
    renderSection();
    expect(screen.getByTestId("context-ceiling").textContent).toContain("消息上限 200 条");
    expect(screen.getByTestId("context-ceiling").textContent).toContain("（20 × 10）");

    fireEvent.change(windowInput(), { target: { value: "40" } });

    expect(screen.getByTestId("context-ceiling").textContent).toContain("消息上限 400 条");
    expect(screen.getByTestId("context-ceiling").textContent).toContain("（40 × 10）");
  });

  it("只改倍数也会重算", () => {
    renderSection();
    fireEvent.change(multiplierInput(), { target: { value: "4" } });
    expect(screen.getByTestId("context-ceiling").textContent).toContain("消息上限 80 条");
  });

  it("窗口与倍数一起提交，不分成两次保存", () => {
    // 只存窗口会让「记得更多」被旧的倍数截断，而截断之后界面上没有任何
    // 地方看得出这件事。
    const { onSave } = renderSection();
    fireEvent.change(windowInput(), { target: { value: "40" } });
    fireEvent.change(multiplierInput(), { target: { value: "5" } });
    fireEvent.click(saveButton());
    expect(onSave).toHaveBeenCalledWith({ window: 40, multiplier: 5 });
  });

  it("没改过就没有可保存的东西", () => {
    renderSection();
    expect(saveButton().disabled).toBe(true);
  });
});

describe("窗口 0 是合法值，倍数 0 不是", () => {
  it("窗口填 0 可以保存 —— 那是「不要历史」的对照组", () => {
    const { onSave } = renderSection();
    fireEvent.change(windowInput(), { target: { value: "0" } });

    expect(screen.queryByRole("alert")).toBeNull();
    expect(saveButton().disabled).toBe(false);
    fireEvent.click(saveButton());
    expect(onSave).toHaveBeenCalledWith({ window: 0, multiplier: 10 });
  });

  it("倍数填 0 被挡在提交之前，并说明原因", () => {
    // 后端遇到 0 会回落到 10 —— 放它过去，框里写着 0、实际跑的是 10。
    const { onSave } = renderSection();
    fireEvent.change(multiplierInput(), { target: { value: "0" } });

    expect(screen.getByRole("alert").textContent).toContain("倍数须为不小于 1 的整数。");
    expect(document.body.textContent).toContain("该值须为不小于 1 的整数；0 不予保存。");
    expect(document.body.textContent).not.toContain("按 10 计算");
    expect(saveButton().disabled).toBe(true);
    fireEvent.click(saveButton());
    expect(onSave).not.toHaveBeenCalled();
  });

  it("负数与小数都不算整数", () => {
    renderSection();
    fireEvent.change(windowInput(), { target: { value: "-5" } });
    expect(screen.getByRole("alert").textContent).toContain("窗口须为不小于 0 的整数。");
    fireEvent.change(windowInput(), { target: { value: "2.5" } });
    expect(screen.getByRole("alert").textContent).toContain("窗口须为不小于 0 的整数。");
  });
});

describe("报错报的是哪一个框", () => {
  it("清空窗口时说的是窗口，不是倍数", () => {
    renderSection();
    fireEvent.change(windowInput(), { target: { value: "" } });
    expect(screen.getByRole("alert").textContent).toContain("窗口须填写数值。");
  });

  it("清空倍数时说的是倍数", () => {
    renderSection();
    fireEvent.change(multiplierInput(), { target: { value: "  " } });
    expect(screen.getByRole("alert").textContent).toContain("倍数须填写数值。");
  });

  it("后端的话原样显示，不改写成「操作失败」", () => {
    // 「missing field `history_window`」比「保存失败」有用得多。
    renderSection({ error: "missing field `history_window`" });
    expect(screen.getByRole("alert").textContent).toContain("missing field `history_window`");
  });
});

describe("还没读到设置时不假装有值", () => {
  it("不给输入框，也不给保存按钮", () => {
    // 一个空输入框会被当成「当前值是空的」，用户按下保存时交出去的
    // 会是一个他自己都没看见过的数。
    renderSection({ value: null });
    expect(screen.queryByTestId("context-save")).toBeNull();
    expect(screen.queryByTestId("context-window-input")).toBeNull();
    expect(screen.getByTestId("settings-loading-skeleton")).toBeTruthy();
  });
});

describe("草稿与已存值分开", () => {
  it("外部值变了，没动过的框跟着变；动过的框不被覆盖", () => {
    const { rerender } = render(
      <ContextSection
        value={{ window: 20, multiplier: 10 }}
        onSave={() => {}}
        saving={false}
      />,
    );
    fireEvent.change(windowInput(), { target: { value: "40" } });

    // 保存成功之后 SettingsDialog 会回写 settings；用户改到一半的框不该被冲掉。
    rerender(
      <ContextSection
        value={{ window: 20, multiplier: 7 }}
        onSave={() => {}}
        saving={false}
      />,
    );

    expect(windowInput().value).toBe("40");
    expect(multiplierInput().value).toBe("7");
  });
});
