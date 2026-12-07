import { afterEach, describe, expect, it } from "vitest";
import { installWebKeyboard, occludedBottom } from "./webKeyboard";

const ime = () => document.documentElement.style.getPropertyValue("--ime-bottom");

describe("occludedBottom", () => {
  it("is the strip below the visual viewport when the keyboard shrinks it", () => {
    expect(occludedBottom(800, { height: 480, offsetTop: 0, scale: 1 })).toBe(320);
  });

  it("subtracts how far the visual viewport has scrolled down", () => {
    expect(occludedBottom(800, { height: 480, offsetTop: 100, scale: 1 })).toBe(220);
  });

  it("ignores pinch zoom, which also shrinks the visual viewport", () => {
    expect(occludedBottom(800, { height: 400, offsetTop: 0, scale: 2 })).toBe(0);
  });

  it("treats a few pixels of jitter as no keyboard", () => {
    expect(occludedBottom(800, { height: 790, offsetTop: 0, scale: 1 })).toBe(0);
  });

  it("is 0 without a visual viewport", () => {
    expect(occludedBottom(800, null)).toBe(0);
  });
});

describe("installWebKeyboard", () => {
  let uninstall: (() => void) | null = null;
  const original = Object.getOwnPropertyDescriptor(window, "visualViewport");
  afterEach(() => {
    uninstall?.();
    uninstall = null;
    if (original) Object.defineProperty(window, "visualViewport", original);
    else delete (window as { visualViewport?: unknown }).visualViewport;
  });

  function fakeViewport(height: number) {
    const vv = Object.assign(new EventTarget(), { height, offsetTop: 0, scale: 1 });
    Object.defineProperty(window, "visualViewport", { value: vv, configurable: true });
    return vv;
  }

  it("writes the covered strip into --ime-bottom as the visual viewport shrinks and grows", () => {
    const h = window.innerHeight;
    const vv = fakeViewport(h);
    uninstall = installWebKeyboard();
    expect(ime()).toBe("0px");

    vv.height = h - 300;
    vv.dispatchEvent(new Event("resize"));
    expect(ime()).toBe("300px");

    vv.height = h;
    vv.dispatchEvent(new Event("resize"));
    expect(ime()).toBe("0px");
  });

  it("does not touch the VirtualKeyboard API, so the visual viewport keeps shrinking", () => {
    const vk = { overlaysContent: false };
    Object.defineProperty(navigator, "virtualKeyboard", { value: vk, configurable: true });
    fakeViewport(window.innerHeight);
    uninstall = installWebKeyboard();
    expect(vk.overlaysContent).toBe(false);
    delete (navigator as { virtualKeyboard?: unknown }).virtualKeyboard;
  });

  it("clears --ime-bottom on uninstall", () => {
    const vv = fakeViewport(window.innerHeight - 300);
    uninstall = installWebKeyboard();
    expect(ime()).toBe("300px");
    uninstall();
    uninstall = null;
    expect(ime()).toBe("0px");
    void vv;
  });
});
