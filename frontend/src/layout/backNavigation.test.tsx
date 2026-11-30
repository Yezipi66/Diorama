import { describe, expect, it, vi, beforeEach } from "vitest";
import { act, render, renderHook, waitFor } from "@testing-library/react";

import { Dialog, DialogContent, DialogDescription, DialogTitle } from "../components/ui/dialog";
import { closeTopOverlay, resetOverlaysForTest } from "./overlayStack";
import { useBackGuard } from "./useBackGuard";

/**
 * 返回键的唯一规则：**关掉最上面那一层**。
 *
 * 这条文件钉的是「谁算一层、顺序对不对」。以前只有抽屉登记过，其余界面靠
 * 「栈空时派一颗 Escape」的兜底 —— 于是抽屉和设置同时开着时，返回先收的是
 * 下面那个抽屉；角色管理页、世界设定、角色包管理这些根本不是 Radix 对话框
 * 的界面，返回干脆直接退应用。用户的原话是「现在这个我也摸不透的实现」。
 */

beforeEach(() => {
  resetOverlaysForTest();
});

describe("useBackGuard", () => {
  it("回调换了身份也不会把自己顶到栈顶（后开的那层才是该关的）", () => {
    const lower = vi.fn();
    const upper = vi.fn();

    const a = renderHook(({ run }: { run: () => void }) => useBackGuard(run), {
      initialProps: { run: () => lower() },
    });
    const b = renderHook(({ run }: { run: () => void }) => useBackGuard(run), {
      initialProps: { run: () => upper() },
    });

    // 重渲染必然带来新的箭头函数；若它进了依赖，这里就会把 a 重新压到栈顶。
    a.rerender({ run: () => lower() });
    b.rerender({ run: () => upper() });

    let handled = false;
    act(() => {
      handled = closeTopOverlay();
    });

    expect(handled).toBe(true);
    expect(upper, "关的是后开的那一层").toHaveBeenCalledTimes(1);
    expect(lower, "先开的那一层还开着").not.toHaveBeenCalled();
  });

  it("注销之后不再响应返回", () => {
    const close = vi.fn();
    const view = renderHook(({ run }: { run: () => void }) => useBackGuard(run), {
      initialProps: { run: () => close() },
    });

    view.unmount();
    let handled = false;
    act(() => {
      handled = closeTopOverlay();
    });

    expect(handled).toBe(false);
    expect(close).not.toHaveBeenCalled();
  });

  it("active 为 false 时不登记（同一个组件里的子视图接管）", () => {
    const close = vi.fn();
    renderHook(({ run }: { run: () => void }) => useBackGuard(run, false), {
      initialProps: { run: () => close() },
    });

    let handled = false;
    act(() => {
      handled = closeTopOverlay();
    });

    expect(handled).toBe(false);
    expect(close).not.toHaveBeenCalled();
  });
});

describe("对话框自己就是一层", () => {
  it("开着对话框时返回关掉它，而不是退出应用", async () => {
    const onOpenChange = vi.fn();
    render(
      <Dialog open onOpenChange={onOpenChange}>
        <DialogContent>
          <DialogTitle>设置</DialogTitle>
          <DialogDescription>测试用对话框</DialogDescription>
        </DialogContent>
      </Dialog>,
    );

    let handled = false;
    act(() => {
      handled = closeTopOverlay();
    });

    expect(handled).toBe(true);
    await waitFor(() => expect(onOpenChange).toHaveBeenCalledWith(false));
  });
});
