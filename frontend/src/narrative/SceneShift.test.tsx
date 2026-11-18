import { describe, it, expect } from "vitest";
import { render, screen } from "@testing-library/react";
import { SceneShift, SCENE_SHIFT_CLASS } from "./SceneShift";

/**
 * 场景切换行是一个**样式 token**，不是一张卡片：它只负责“换场”这件事的
 * 视觉与措辞。这里钉住三件：措辞、两条路径都在、以及不变时不渲染。
 */
describe("场景切换行", () => {
  it("说清从哪到哪，两条路径都在", () => {
    render(<SceneShift from="冥界/渡口/石阶" to="冥界/渡口/岸边" />);
    expect(screen.getByText("冥界/渡口/石阶")).toBeTruthy();
    expect(screen.getByText("冥界/渡口/岸边")).toBeTruthy();
    expect(screen.getByText(/场景由/)).toBeTruthy();
    expect(screen.getByText(/切换至/)).toBeTruthy();
  });

  it("同一处不渲染 —— 界面不该出现「由石阶切换至石阶」", () => {
    const { container } = render(
      <SceneShift from="冥界/渡口/石阶" to="冥界/渡口/石阶" />,
    );
    expect(container.textContent).toBe("");
  });

  it("缺一边也不渲染", () => {
    const { container } = render(<SceneShift from="" to="冥界/渡口/岸边" />);
    expect(container.textContent).toBe("");
  });

  it("样式挂在导出的 token 上，改一处两处都变", () => {
    const { container } = render(
      <SceneShift from="冥界/渡口/石阶" to="冥界/渡口/岸边" />,
    );
    expect(container.firstElementChild?.className).toBe(SCENE_SHIFT_CLASS);
    //  12px 比环境段（13.5px）小一号，这是 token 的定义，不是巧合。
    expect(SCENE_SHIFT_CLASS).toContain("text-[12px]");
    expect(SCENE_SHIFT_CLASS).toContain("text-muted-foreground");
  });
});
