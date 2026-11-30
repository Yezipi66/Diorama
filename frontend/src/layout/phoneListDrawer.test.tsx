import { afterEach, describe, expect, it } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";

import { ManagerListChrome, ManagerListToggle, usePhoneListDrawer } from "./phoneListDrawer";

/**
 * 管理页的列表抽屉。
 *
 * 这三页（角色库 / 世界设定 / 场景）在手机上把手风琴式的上下分栏换成了抽屉：
 * 详情（立绘）拿全屏，列表按需滑出。这里钉的是**入口与出口**：手机上要有一颗
 * 「角色栏」能打开它，开着的时候要有遮罩和「收起」，收起之后两者都不该留下。
 *
 * 滑出的动画由 CSS 负责（`.mgr-split` 里 `translateX`），jsdom 不算样式，
 * 所以这里只断言 `data-open` 这个开关 —— 它是 CSS 唯一读的东西。
 */

function installMatchMedia(matches: boolean) {
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    configurable: true,
    value: (query: string) => ({
      media: query,
      matches,
      onchange: null,
      addEventListener: () => {},
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
      dispatchEvent: () => false,
    }),
  });
}

afterEach(() => {
  // @ts-expect-error 卸掉装的 matchMedia，别留给别的测试。
  delete window.matchMedia;
});

/** 一个最小的宿主：列表 + 入口 + 遮罩，模拟管理页里那三处的位置关系。 */
function Harness() {
  const drawer = usePhoneListDrawer();
  return (
    <>
      <aside data-slot="manager-list" data-open={drawer.open}>
        列表
      </aside>
      {drawer.phone && (
        <ManagerListToggle label="角色栏" expanded={drawer.open} onClick={drawer.toggle} />
      )}
      <ManagerListChrome phone={drawer.phone} open={drawer.open} onClose={drawer.hide} />
    </>
  );
}

describe("手机上的列表抽屉", () => {
  it("默认收起：只有入口，没有遮罩也没有「收起」", () => {
    installMatchMedia(true);
    render(<Harness />);

    expect(screen.getByLabelText("打开角色栏")).toBeTruthy();
    expect(document.querySelector('[data-slot="manager-list"]')?.getAttribute("data-open")).toBe(
      "false",
    );
    expect(document.querySelector('[data-slot="manager-list-scrim"]')).toBeNull();
    expect(document.querySelector('[data-slot="manager-list-close"]')).toBeNull();
  });

  it("点入口滑出列表，遮罩与「收起」同时出现", () => {
    installMatchMedia(true);
    render(<Harness />);

    fireEvent.click(screen.getByLabelText("打开角色栏"));

    expect(document.querySelector('[data-slot="manager-list"]')?.getAttribute("data-open")).toBe(
      "true",
    );
    expect(document.querySelector('[data-slot="manager-list-scrim"]')).not.toBeNull();
    expect(screen.getByText("收起")).toBeTruthy();
    // 开着的时候入口仍要说自己开着，读屏才知道状态。
    expect(screen.getByLabelText("打开角色栏").getAttribute("aria-expanded")).toBe("true");
  });

  it("点「收起」收回列表，两个出口一起消失", () => {
    installMatchMedia(true);
    render(<Harness />);

    fireEvent.click(screen.getByLabelText("打开角色栏"));
    fireEvent.click(screen.getByText("收起"));

    expect(document.querySelector('[data-slot="manager-list"]')?.getAttribute("data-open")).toBe(
      "false",
    );
    expect(document.querySelector('[data-slot="manager-list-scrim"]')).toBeNull();
    expect(document.querySelector('[data-slot="manager-list-close"]')).toBeNull();
  });

  it("点遮罩也能收回（手滑关掉列表应当是很便宜的动作）", () => {
    installMatchMedia(true);
    render(<Harness />);

    fireEvent.click(screen.getByLabelText("打开角色栏"));
    fireEvent.click(document.querySelector('[data-slot="manager-list-scrim"]')!);

    expect(document.querySelector('[data-slot="manager-list"]')?.getAttribute("data-open")).toBe(
      "false",
    );
  });

  it("宽屏下没有抽屉：不渲染入口、也不渲染那层全屏遮罩", () => {
    installMatchMedia(false);
    render(<Harness />);

    expect(screen.queryByLabelText("打开角色栏")).toBeNull();
    expect(document.querySelector('[data-slot="manager-list-scrim"]')).toBeNull();
    // 列表本身照常在（宽屏是常驻列），只是不需要 `data-open`。
    expect(document.querySelector('[data-slot="manager-list"]')).not.toBeNull();
  });
});
