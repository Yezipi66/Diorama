import { useEffect, useState } from "react";

/**
 * 进行中时每秒加一，停下就归零。
 *
 * 给所有「在等模型」的地方共用：已用秒数是最诚实的进度 —— 模型不报真实进度，
 * 但一个在走的数字足以说明「没卡住，还在等」。
 */
export function useElapsedSeconds(active: boolean): number {
  const [seconds, setSeconds] = useState(0);
  useEffect(() => {
    if (!active) {
      setSeconds(0);
      return;
    }
    const started = Date.now();
    setSeconds(0);
    const timer = setInterval(() => setSeconds(Math.floor((Date.now() - started) / 1000)), 1000);
    return () => clearInterval(timer);
  }, [active]);
  return seconds;
}

/** `已用 12 秒` / `已用 1 分 05 秒`。 */
export function formatElapsed(seconds: number): string {
  if (seconds < 60) return `已用 ${seconds} 秒`;
  const m = Math.floor(seconds / 60);
  const s = String(seconds % 60).padStart(2, "0");
  return `已用 ${m} 分 ${s} 秒`;
}

/**
 * 「取消」按钮在等待开始约 1 秒后才出现。
 *
 * 学 KoboldAI Lite：刚按下生成的那一下，手指还在附近，立刻出现的取消键最容易被
 * 误触；晚一秒出现，按到它的人就是真想取消。
 */
export function useDelayedReveal(active: boolean, delayMs = 1000): boolean {
  const [shown, setShown] = useState(false);
  useEffect(() => {
    if (!active) {
      setShown(false);
      return;
    }
    const timer = setTimeout(() => setShown(true), delayMs);
    return () => clearTimeout(timer);
  }, [active, delayMs]);
  return shown;
}
