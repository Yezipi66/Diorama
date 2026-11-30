import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("sonner", () => ({ toast: vi.fn() }));

import { toast } from "sonner";
import { installAndroidHost, pickFileOnAndroid } from "./androidHost";
import { closeTopOverlay, pushOverlay, resetOverlaysForTest } from "./overlayStack";

/**
 * 安卓宿主接口的契约。
 *
 * 这三条都是「真机上错了也不会报错、只是点不到」的那种坏，所以必须有断言：
 * 缺了它，回归时唯一的表现是有人拿手机再试一次。
 */

let uninstall: (() => void) | null = null;

function fakeHost(insets: Record<string, number> = { top: 24, bottom: 8, left: 0, right: 0 }) {
  const host = {
    insets: () => JSON.stringify(insets),
    pickFile: vi.fn(),
  };
  (window as any).DioramaHost = host;
  return host;
}

beforeEach(() => {
  resetOverlaysForTest();
  vi.mocked(toast).mockClear();
});

afterEach(() => {
  uninstall?.();
  uninstall = null;
  delete (window as any).DioramaHost;
  const root = document.documentElement;
  ["--safe-top", "--safe-bottom", "--safe-left", "--safe-right", "--ime-bottom"].forEach((k) =>
    root.style.removeProperty(k),
  );
  setInnerHeight(768);
});

/** jsdom 的 `innerHeight` 可以改写；键盘弹起时它可能变小，也可能不变。 */
function setInnerHeight(h: number) {
  Object.defineProperty(window, "innerHeight", {
    configurable: true,
    writable: true,
    value: h,
  });
}

function imeVar() {
  return document.documentElement.style.getPropertyValue("--ime-bottom");
}

describe("系统栏留白", () => {
  it("启动时主动拉一次，把 inset 写成 CSS 变量", () => {
    fakeHost({ top: 24, bottom: 12, left: 0, right: 3 });
    uninstall = installAndroidHost();

    const style = document.documentElement.style;
    expect(style.getPropertyValue("--safe-top")).toBe("24px");
    expect(style.getPropertyValue("--safe-bottom")).toBe("12px");
    expect(style.getPropertyValue("--safe-right")).toBe("3px");
  });

  it("原生推送变化后跟着改（转屏、手势条显隐）", () => {
    fakeHost();
    uninstall = installAndroidHost();
    expect(document.documentElement.style.getPropertyValue("--safe-top")).toBe("24px");

    window.__dioramaHostInsets?.({ top: 40, bottom: 0, left: 0, right: 0 });
    expect(document.documentElement.style.getPropertyValue("--safe-top")).toBe("40px");
  });

  it("宿主缺失时不动样式，留给 env() 兜底", () => {
    uninstall = installAndroidHost();
    expect(document.documentElement.style.getPropertyValue("--safe-top")).toBe("");
  });
});

describe("软键盘让位", () => {
  it("键盘弹起而布局视口没缩时，底部让出键盘高度", () => {
    setInnerHeight(800);
    fakeHost({ top: 24, bottom: 8, left: 0, right: 0, ime: 0 });
    uninstall = installAndroidHost();
    expect(imeVar()).toBe("0px");

    window.__dioramaHostInsets?.({ top: 24, bottom: 0, left: 0, right: 0, ime: 300 });
    expect(imeVar()).toBe("300px");
  });

  it("系统已经替我们缩过窗口时不再让，否则输入框会被顶到半空", () => {
    setInnerHeight(800);
    fakeHost({ top: 24, bottom: 8, left: 0, right: 0, ime: 0 });
    uninstall = installAndroidHost();

    // 窗口高度正好少了键盘那 300px —— 内容本来就在键盘上方。
    setInnerHeight(500);
    window.__dioramaHostInsets?.({ top: 24, bottom: 0, left: 0, right: 0, ime: 300 });
    expect(imeVar()).toBe("0px");
  });

  it("键盘收起后归零，且不会把满高度记成缩小后的值", () => {
    setInnerHeight(800);
    fakeHost({ top: 24, bottom: 8, left: 0, right: 0, ime: 0 });
    uninstall = installAndroidHost();

    setInnerHeight(500);
    window.__dioramaHostInsets?.({ top: 24, bottom: 0, left: 0, right: 0, ime: 300 });
    window.__dioramaHostInsets?.({ top: 24, bottom: 8, left: 0, right: 0, ime: 0 });
    expect(imeVar()).toBe("0px");

    // 回到满高度、键盘再次弹起：仍然按整键盘让位。
    setInnerHeight(800);
    window.__dioramaHostInsets?.({ top: 24, bottom: 0, left: 0, right: 0, ime: 300 });
    expect(imeVar()).toBe("300px");
  });

  it("转屏后重新学满高度，横屏不会被当成「缩过窗口」", () => {
    setInnerHeight(800);
    fakeHost({ top: 24, bottom: 8, left: 0, right: 0, ime: 0 });
    uninstall = installAndroidHost();

    setInnerHeight(400);
    window.dispatchEvent(new Event("orientationchange"));
    window.__dioramaHostInsets?.({ top: 0, bottom: 0, left: 8, right: 8, ime: 150 });
    expect(imeVar()).toBe("150px");
  });
});

describe("返回键", () => {
  it("没有浮层时返回 false，交给原生去决定退不退", () => {
    fakeHost();
    uninstall = installAndroidHost();
    expect(window.__dioramaBack?.()).toBe(false);
  });

  it("有浮层时关掉**最上层**那个，并说已处理", () => {
    fakeHost();
    uninstall = installAndroidHost();
    const first = vi.fn();
    const second = vi.fn();
    pushOverlay(first);
    pushOverlay(second);

    expect(window.__dioramaBack?.()).toBe(true);
    expect(second).toHaveBeenCalledTimes(1);
    expect(first).not.toHaveBeenCalled();

    expect(window.__dioramaBack?.()).toBe(true);
    expect(first).toHaveBeenCalledTimes(1);
    expect(window.__dioramaBack?.()).toBe(false);
  });

  it("提示文案只说一次事实，不催用户", () => {
    fakeHost();
    uninstall = installAndroidHost();
    window.__dioramaHostEvent?.("back-hint");
    expect(toast).toHaveBeenCalledWith("再按一次返回键回到桌面");
  });

  it("不认识的宿主事件不弹任何东西", () => {
    fakeHost();
    uninstall = installAndroidHost();
    window.__dioramaHostEvent?.("something-else");
    expect(toast).not.toHaveBeenCalled();
  });
});

describe("选文件", () => {
  it("原生交回路径后 resolve", async () => {
    const host = fakeHost();
    uninstall = installAndroidHost();

    const p = pickFileOnAndroid("*/*");
    expect(host.pickFile).toHaveBeenCalledTimes(1);
    const [mime, id] = host.pickFile.mock.calls[0] as [string, string];
    expect(mime).toBe("*/*");

    window.__dioramaPickDone?.(id, "/data/user/0/x/cache/imports/a.char", null);
    await expect(p).resolves.toBe("/data/user/0/x/cache/imports/a.char");
  });

  it("用户取消（路径为空、无错）时 resolve 成 null，不当作失败", async () => {
    const host = fakeHost();
    uninstall = installAndroidHost();

    const p = pickFileOnAndroid();
    const id = (host.pickFile.mock.calls[0] as [string, string])[1];
    window.__dioramaPickDone?.(id, null, null);
    await expect(p).resolves.toBeNull();
  });

  it("读文件失败时 reject，带上原生给的原因", async () => {
    const host = fakeHost();
    uninstall = installAndroidHost();

    const p = pickFileOnAndroid();
    const id = (host.pickFile.mock.calls[0] as [string, string])[1];
    window.__dioramaPickDone?.(id, null, "无法打开所选文件");
    await expect(p).rejects.toThrow("无法打开所选文件");
  });

  it("不在安卓宿主里时明确拒绝，而不是永远挂着", async () => {
    uninstall = installAndroidHost();
    await expect(pickFileOnAndroid()).rejects.toThrow("不在安卓宿主里");
  });

  it("同一时刻两次请求互不串台", async () => {
    const host = fakeHost();
    uninstall = installAndroidHost();

    const a = pickFileOnAndroid();
    const b = pickFileOnAndroid();
    const [, idA] = host.pickFile.mock.calls[0] as [string, string];
    const [, idB] = host.pickFile.mock.calls[1] as [string, string];
    expect(idA).not.toBe(idB);

    window.__dioramaPickDone?.(idB, "/b.char", null);
    window.__dioramaPickDone?.(idA, "/a.char", null);
    await expect(a).resolves.toBe("/a.char");
    await expect(b).resolves.toBe("/b.char");
  });
});

describe("浮层栈", () => {
  it("注销是幂等的，重复调用不会把别人踢出栈", () => {
    const first = vi.fn();
    const second = vi.fn();
    const release = pushOverlay(first);
    pushOverlay(second);
    release();
    release();
    closeTopOverlay();
    expect(second).toHaveBeenCalled();
    expect(first).not.toHaveBeenCalled();
  });

  it("栈空时退回给 Radix 对话框派发 Escape", () => {
    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    dialog.setAttribute("data-state", "open");
    document.body.appendChild(dialog);
    // Radix 把 Escape 监听装在 `document` 上，不是装在节点上；这里照同样
    // 的位置收，才能证明派发的位置是对的。
    const onKey = vi.fn();
    document.addEventListener("keydown", onKey);

    expect(closeTopOverlay()).toBe(true);
    expect(onKey).toHaveBeenCalledTimes(1);
    expect((onKey.mock.calls[0][0] as KeyboardEvent).key).toBe("Escape");

    document.removeEventListener("keydown", onKey);
    dialog.remove();
  });
});
