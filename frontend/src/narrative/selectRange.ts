/**
 * 多选时的「选择到这里」（仿 QQ）：从上一次点选的那条（锚点）一直选到屏幕边上的那条。
 *
 * 锚点在屏幕上方 —— 往下翻过了 —— 选到屏幕最下面看得见的那条，箭头朝下；
 * 锚点在屏幕下方 —— 往上翻过了 —— 选到屏幕最上面看得见的那条，箭头朝上；
 * 锚点就在屏幕里，不出这颗按钮（点一下就行）。
 */
export interface RangeHint {
  direction: "up" | "down";
  targetId: string;
}

export interface Box {
  id: string;
  top: number;
  bottom: number;
}

/** `boxes` 按屏幕先后排好；`viewTop`/`viewBottom` 是可见区的上下沿。 */
export function rangeHint(
  boxes: Box[],
  anchorId: string | null,
  viewTop: number,
  viewBottom: number,
): RangeHint | null {
  if (!anchorId) return null;
  const anchor = boxes.find((b) => b.id === anchorId);
  if (!anchor) return null;
  const visible = boxes.filter((b) => b.bottom > viewTop && b.top < viewBottom);
  if (visible.length === 0) return null;
  if (anchor.bottom <= viewTop) {
    return { direction: "down", targetId: visible[visible.length - 1].id };
  }
  if (anchor.top >= viewBottom) {
    return { direction: "up", targetId: visible[0].id };
  }
  return null;
}

/** 锚点到目标之间（含两端）的所有 id，按 `order` 的先后。 */
export function idsBetween(order: string[], a: string, b: string): string[] {
  const i = order.indexOf(a);
  const j = order.indexOf(b);
  if (i < 0 || j < 0) return [];
  const [from, to] = i <= j ? [i, j] : [j, i];
  return order.slice(from, to + 1);
}
