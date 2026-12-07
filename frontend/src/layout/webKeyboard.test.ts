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
  afterEach(() => {
    uninstall?.();
    uninstall = null;
    delete (navigator as { virtualKeyboard?: unknown }).virtualKeyboard;
  });

  it("writes the VirtualKeyboard height into --ime-bottom and clears it on hide", () => {
    const vk = Object.assign(new EventTarget(), {
      overlaysContent: false,
      boundingRect: new DOMRectReadOnly(0, 0, 0, 0),
    });
    Object.defineProperty(navigator, "virtualKeyboard", { value: vk, configurable: true });
    uninstall = installWebKeyboard();
    expect(vk.overlaysContent).toBe(true);
    expect(ime()).toBe("0px");

    const h = window.innerHeight;
    vk.boundingRect = new DOMRectReadOnly(0, h - 300, 1000, 300);
    vk.dispatchEvent(new Event("geometrychange"));
    expect(ime()).toBe("300px");

    vk.boundingRect = new DOMRectReadOnly(0, 0, 0, 0);
    vk.dispatchEvent(new Event("geometrychange"));
    expect(ime()).toBe("0px");
  });
});
