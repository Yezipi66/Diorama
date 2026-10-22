import { describe, it, expect } from "vitest";
import tauriConf from "../../src-tauri/tauri.conf.json";
import { LEFT_RAIL_BREAKPOINT, RIGHT_RAIL_BREAKPOINT } from "./ThreeColumn";

/**
 * #43 所有者真机：「左栏不会自动收起」。
 *
 * 左栏断点原来是 1024，而窗口最小宽度也是 1024 —— 窗口永远缩不到断点以下，
 * 自动收起永远不会发生。这条测试直接读 tauri.conf.json，把两个数绑在一起：
 * 以后谁改了窗口最小宽度或断点，让它们又重叠，这里会挂。
 */
describe("自动收起断点 vs 窗口最小宽度", () => {
  const minWidth: number = tauriConf.app.windows[0].minWidth;

  it("左栏断点大于窗口最小宽度（否则永远触发不了）", () => {
    expect(LEFT_RAIL_BREAKPOINT).toBeGreaterThan(minWidth);
  });

  it("左栏先于右栏保持展开：左栏断点小于右栏断点", () => {
    expect(LEFT_RAIL_BREAKPOINT).toBeLessThan(RIGHT_RAIL_BREAKPOINT);
  });
});
