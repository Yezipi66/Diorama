/**
 * 「最上层还有没有可关的东西」这件事的唯一答案来源。
 *
 * # 为什么需要一层栈
 *
 * 安卓的返回键/侧滑手势在 Tauri 里默认直接 `finish()`：用户在抽屉里想退回去，
 * 结果被弹回桌面。要改成「先关浮层」，就得知道**现在**有没有浮层、关哪一个。
 *
 * 判断「有没有 dialog」不能靠查 DOM 的可见性：Radix 的对话框打开时节点在、
 * 关闭时节点早就没了，可我们自己的抽屉是条件渲染，两者规则不同。更麻烦的是
 * 顺序 —— 同时开着设置对话框和抽屉时，返回应该先关**后开**的那一个。
 *
 * 所以凡是可以被「返回」关掉的东西，打开时 `push`、关闭时调用返回的
 * `release`，栈顶就是该关的那一个。这比按选择器猜可靠。
 *
 * 栈是空的但屏幕上确实有个 Radix 对话框时，退回按 Escape 键 —— Radix 自己
 * 监听它。这条兜底是为了「新加了一个对话框但忘了注册」不至于又把用户弹回桌面。
 *
 * # 唯一的规则：返回 = 关掉最上面那一层
 *
 * 抽屉、设置、新建世界向导、三个管理页、确认框，全都是「盖在当前页面上的
 * 一层」。规则只有一条，谁开得晚谁先关，关完就退到下一层；一层都没有才轮到
 * 原生决定退不退应用。任何给自己发明一套返回语义的地方，用户都得试一次才
 * 知道按下去会发生什么 —— 那正是这条栈要消掉的东西。
 */

type Closer = () => void;

const stack: Closer[] = [];

/**
 * 登记一个可被返回键关掉的浮层。返回**注销函数**。
 *
 * 注销是幂等的：组件卸载和「自己主动关了」都会调它，重复调用不该把别人踢出栈。
 */
export function pushOverlay(closer: Closer): () => void {
  const token: Closer = closer;
  stack.push(token);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    const i = stack.lastIndexOf(token);
    if (i >= 0) stack.splice(i, 1);
  };
}

/**
 * 朝 `document` 派一颗 Escape：Radix 的对话框、弹层、下拉都听这个事件关自己。
 *
 * 派在 `document` 上而不是那个 dialog 节点上 —— 这不是随手选的：Radix 的
 * Escape 是 `document.addEventListener` 里的监听，而 Radix 把对话框 portal 到
 * `document.body`，原生事件不会经过 React 的根容器，所以派在节点上 React
 * 那套合成事件收不到。
 */
export function dispatchEscape(): void {
  const ev = new KeyboardEvent("keydown", { key: "Escape", bubbles: true });
  SYNTHETIC.add(ev);
  document.dispatchEvent(ev);
}

/** `dispatchEscape` 自己派出的 Escape：`installEscapeClose` 认出来就不接。 */
const SYNTHETIC = new WeakSet<Event>();

/**
 * 关掉最上层的一个浮层。返回 true 表示「已处理，返回键不要继续往下走」。
 *
 * 顺序：栈顶 → Radix 对话框的 Escape → false（交给原生决定要不要退出）。
 */
export function closeTopOverlay(): boolean {
  const top = stack.pop();
  if (top) {
    top();
    return true;
  }

  const dialog = document.querySelector<HTMLElement>(
    '[role="dialog"][data-state="open"], [role="alertdialog"][data-state="open"]',
  );
  if (dialog) {
    dispatchEscape();
    return true;
  }
  return false;
}

/**
 * 桌面上的 Esc：和安卓返回键走同一条栈。
 *
 * 以前三个管理页（世界设定 / 场景 / 角色管理）只认左上角「← 返回」，按 Esc
 * 没反应；而同样盖在页面上的设置、角色卡副本是 Radix 对话框，Esc 能关。
 * 同类东西两种关法，这里补齐。
 *
 * 不接 `dispatchEscape` 派的那颗：它是给 Radix 的，再被这里接住就会一次关两层。Radix 对话框或弹层开着时不抢，让它自己关。
 */
export function installEscapeClose(): () => void {
  const onKey = (e: KeyboardEvent) => {
    if (e.key !== "Escape" || SYNTHETIC.has(e) || e.defaultPrevented) return;
    const radixOpen = document.querySelector(
      '[role="dialog"][data-state="open"], [role="alertdialog"][data-state="open"], [data-radix-popper-content-wrapper]',
    );
    if (radixOpen) return;
    const top = stack[stack.length - 1];
    if (!top) return;
    e.preventDefault();
    stack.pop();
    top();
  };
  document.addEventListener("keydown", onKey);
  return () => document.removeEventListener("keydown", onKey);
}

/** 仅测试用：清空栈，避免用例之间互相污染。 */
export function resetOverlaysForTest(): void {
  stack.length = 0;
}
