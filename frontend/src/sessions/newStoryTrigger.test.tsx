import { describe, it, expect } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";

/**
 * 开局对话框的触发器。
 *
 * 会话列表里的「开新故事」按钮住在**世界名的下拉**里，而 Radix 的
 * Popover 关闭时会卸载自己的内容 —— 住在里面的触发器会跟着消失，
 * 对话框刚要开就没了。所以触发器住在外面（App 里），下拉里的按钮去
 * **点它**。
 *
 * 这条测试锁死「怎么找到那个触发器」：选错属性名，按钮就点不到，
 * 而界面上看不出任何异常 —— 只是「开新故事」没反应。
 *
 * 注意这里**不改** `StartChatDialog`（`narrative/` 是清单 7 正在动的
 * 目录），所以走的是 DOM 查询这条路。
 */

import { StartChatDialog } from "../narrative/StartChatDialog";

describe("StartChatDialog 的触发器", () => {
  it("渲染出一个带 aria-haspopup=dialog 的按钮", () => {
    render(<StartChatDialog />);
    const trigger = screen.getByRole("button", { name: /开新故事/ });
    expect(trigger.getAttribute("aria-haspopup")).toBe("dialog");
  });

  it("data-slot 是 dialog-trigger（外面按它找触发器）", () => {
    // Radix 的 Slot 合并 props 时，**外层**（DialogTrigger）的
    // `data-slot="dialog-trigger"` 赢过 Button 的 `data-slot="button"`
    // —— mergeProps 里 slotProps 在前，外层的先到。
    //
    // 记下这一点是因为：如果哪天 Radix 改了合并顺序，按 data-slot 找
    // 就会落空，`trigger?.click()` 静默地什么都不做 —— 「开新故事」
    // 点了没反应，没有任何报错。
    render(<StartChatDialog />);
    const trigger = screen.getByRole("button", { name: /开新故事/ });
    expect(trigger.getAttribute("data-slot")).toBe("dialog-trigger");
  });

  it("点它能打开对话框", async () => {
    render(<StartChatDialog />);
    const trigger = screen.getByRole("button", { name: /开新故事/ });
    // 用 fireEvent（它自己包 act）而不是裸 .click()：对话框是 portal
    // 出去的，还带进出动画，裸 click 的 state 更新落在 act 之外。
    fireEvent.click(trigger);

    await waitFor(() =>
      expect(screen.getByText("开新故事", { selector: "h2" })).toBeTruthy(),
    );
    expect(screen.getByText("我扮演")).toBeTruthy();
  });
});
