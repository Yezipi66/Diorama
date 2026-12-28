/**
 * 内容加载的骨架条（UI 第二守则 #7 / #10）。
 *
 * 内容还没到时画**真实内容的块结构**：列表画条目、两行条目画两条，而不是一行
 * 「正在读取…」小字。小字只有一行高，内容到了版面整片往下推，就是 #7 说的乱跳。
 * 转圈（Loader2）只给动作进行中，不给内容加载。
 *
 * 读屏：容器带 `role="status"` + `aria-busy`，`aria-label` 报「读取中」；
 * 骨架条本身对读屏隐藏。
 */
import type { CSSProperties } from "react";

export function SkeletonBar({ className = "", style }: { className?: string; style?: CSSProperties }) {
  return <div aria-hidden="true" className={`animate-pulse rounded-md bg-muted ${className}`} style={style} />;
}

export interface SkeletonListProps {
  /** 行数：接近真实内容一屏能看到的条目数。 */
  rows?: number;
  /** 每行几条：1 = 单行条目，2 = 标题 + 副行。 */
  lines?: 1 | 2;
  /** 容器的 testid，测试按它断言加载态。 */
  testId?: string;
  className?: string;
  /** 每行的外框（带边框的卡片行在这里给 `rounded-lg border p-3`）。 */
  rowClassName?: string;
}

/** 列表骨架：`rows` 行，每行一到两条，宽度错落，看起来像真条目而不是色块墙。 */
export function SkeletonList({
  rows = 3,
  lines = 1,
  testId,
  className = "flex flex-col gap-2",
  rowClassName = "",
}: SkeletonListProps) {
  const widths = ["w-3/4", "w-2/3", "w-5/6", "w-1/2"];
  return (
    <div role="status" aria-busy="true" aria-label="读取中" data-testid={testId} className={className}>
      {Array.from({ length: rows }, (_, i) => (
        <div key={i} className={`flex flex-col gap-1.5 ${rowClassName}`}>
          <SkeletonBar className={`h-4 ${widths[i % widths.length]}`} />
          {lines === 2 ? <SkeletonBar className="h-3 w-1/3" /> : null}
        </div>
      ))}
    </div>
  );
}
