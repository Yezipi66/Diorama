import { afterEach, describe, expect, it, vi } from "vitest";
import { dispatchEscape, installEscapeClose, pushOverlay, resetOverlaysForTest } from "./overlayStack";

/** 桌面 Esc 和返回键同一条栈：关最上面那一层。 */
describe("installEscapeClose", () => {
  let uninstall: (() => void) | null = null;
  afterEach(() => {
    uninstall?.();
    uninstall = null;
    resetOverlaysForTest();
    document.body.innerHTML = "";
  });

  const pressEsc = () =>
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));

  it("Esc 关掉后开的那一层，再按一次关下一层", () => {
    uninstall = installEscapeClose();
    const first = vi.fn();
    const second = vi.fn();
    pushOverlay(first);
    pushOverlay(second);
    pressEsc();
    expect(second).toHaveBeenCalledTimes(1);
    expect(first).not.toHaveBeenCalled();
    pressEsc();
    expect(first).toHaveBeenCalledTimes(1);
  });

  it("Radix 对话框开着时不抢，让它自己关", () => {
    uninstall = installEscapeClose();
    const page = vi.fn();
    pushOverlay(page);
    const dlg = document.createElement("div");
    dlg.setAttribute("role", "dialog");
    dlg.setAttribute("data-state", "open");
    document.body.appendChild(dlg);
    pressEsc();
    expect(page).not.toHaveBeenCalled();
  });

  it("dispatchEscape 派给 Radix 的那颗不会被当成用户按键", () => {
    uninstall = installEscapeClose();
    const page = vi.fn();
    pushOverlay(page);
    dispatchEscape();
    expect(page).not.toHaveBeenCalled();
  });
});
