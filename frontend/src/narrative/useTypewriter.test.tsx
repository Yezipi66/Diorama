import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { resetTypewriterMemory, useTypewriter } from "./useTypewriter";

function Probe({ text, id, on }: { text: string; id: string; on: boolean }) {
  const tw = useTypewriter(text, id, on);
  return (
    <p data-testid="out" data-typing={tw.typing ? "1" : "0"} onClick={tw.skip}>
      {tw.shown}
    </p>
  );
}

describe("打字机（方案 A）", () => {
  let now = 0;
  beforeEach(() => {
    resetTypewriterMemory();
    now = 0;
    vi.spyOn(performance, "now").mockImplementation(() => now);
    let queue: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      queue.push(cb);
      return queue.length;
    });
    vi.stubGlobal("cancelAnimationFrame", () => {
      queue = [];
    });
    (globalThis as { __flush?: (ms: number) => void }).__flush = (ms: number) => {
      now += ms;
      const run = queue;
      queue = [];
      run.forEach((cb) => cb(now));
    };
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });
  const flush = (ms: number) => act(() => (globalThis as unknown as { __flush: (ms: number) => void }).__flush(ms));

  it("按字吐出，吐完停在整句", () => {
    const text = "雨停了，街灯一盏盏亮起来。";
    render(<Probe text={text} id="live_1" on />);
    expect(screen.getByTestId("out").textContent).toBe("");
    flush(100);
    const partial = screen.getByTestId("out").textContent ?? "";
    expect(partial.length).toBeGreaterThan(0);
    expect(partial.length).toBeLessThan(text.length);
    for (let i = 0; i < 60; i += 1) flush(50);
    expect(screen.getByTestId("out").textContent).toBe(text);
    expect(screen.getByTestId("out").dataset.typing).toBe("0");
  });

  it("打完的句子重挂不重播", () => {
    const { unmount } = render(<Probe text="好。" id="live_2" on />);
    for (let i = 0; i < 20; i += 1) flush(50);
    unmount();
    render(<Probe text="好。" id="live_2" on />);
    expect(screen.getByTestId("out").textContent).toBe("好。");
  });

  it("点一下直接显示整句", () => {
    render(<Probe text="很长很长的一句话。" id="live_3" on />);
    act(() => screen.getByTestId("out").click());
    expect(screen.getByTestId("out").textContent).toBe("很长很长的一句话。");
  });

  it("没开就整句显示", () => {
    render(<Probe text="历史里的一句。" id="t_9" on={false} />);
    expect(screen.getByTestId("out").textContent).toBe("历史里的一句。");
  });
});
