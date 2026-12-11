import { formatElapsed, useElapsedSeconds } from "./useElapsed";

/** 行内的已用时间（「已用 12 秒」），挂上即开始计。 */
export function ElapsedText({ className = "" }: { className?: string }) {
  const seconds = useElapsedSeconds(true);
  return <span className={`tabular-nums ${className}`}>{formatElapsed(seconds)}</span>;
}
