import { useEffect, useRef, useState } from "react";

/**
 * 打字机：把一整句按字吐出来（方案 A，2026-12-12）。
 *
 * 后端仍是整句一次到达（过了泄漏检查才显示），节奏全在这里做：
 * - 学 Lobe Chat 的平滑流式：每帧按剩余量取字，剩得越多吐得越快，长句不拖；
 *   速度下限 40 字/秒，整句最长约 2.5 秒吐完。
 * - 已经打完的句子记在模块级集合里：分组重排、组件重挂都不重播。
 * - 系统开了「减弱动画」就直接整句显示。
 *
 * 以后换成真流式（方案 B）时，`text` 会一段段变长，同一套队列照样适用。
 */

/** 打完的消息 id；重挂时据此直接显示整句。 */
const finished = new Set<string>();

/** 整句吐完的目标时长上限（毫秒）。 */
const MAX_DURATION_MS = 2500;
/** 最慢速度：每秒多少字。 */
const MIN_CHARS_PER_SEC = 40;

function prefersReducedMotion(): boolean {
  return typeof window !== "undefined" && window.matchMedia?.("(prefers-reduced-motion: reduce)").matches === true;
}

export interface Typewriter {
  /** 当前可见的文字。 */
  shown: string;
  /** 还在打。 */
  typing: boolean;
  /** 点一下直接显示整句。 */
  skip: () => void;
}

export function useTypewriter(text: string, id: string | null | undefined, enabled: boolean): Typewriter {
  const active = enabled && id != null && !finished.has(id) && !prefersReducedMotion();
  const chars = Array.from(text);
  const [count, setCount] = useState(active ? 0 : chars.length);
  const countRef = useRef(count);
  countRef.current = count;
  const total = chars.length;

  useEffect(() => {
    if (!active) {
      setCount(total);
      return;
    }
    let frame = 0;
    let last = performance.now();
    let carry = 0;
    const step = (now: number) => {
      const dt = Math.max(0, now - last);
      last = now;
      const remaining = total - countRef.current;
      if (remaining <= 0) {
        if (id) finished.add(id);
        return;
      }
      const rate = Math.max(MIN_CHARS_PER_SEC, (remaining * 1000) / MAX_DURATION_MS);
      carry += (rate * dt) / 1000;
      const take = Math.floor(carry);
      if (take > 0) {
        carry -= take;
        const next = Math.min(total, countRef.current + take);
        countRef.current = next;
        setCount(next);
        if (next >= total && id) finished.add(id);
      }
      frame = requestAnimationFrame(step);
    };
    frame = requestAnimationFrame(step);
    return () => cancelAnimationFrame(frame);
  }, [active, total, id]);

  const typing = active && count < total;
  return {
    shown: typing ? chars.slice(0, count).join("") : text,
    typing,
    skip: () => {
      if (id) finished.add(id);
      countRef.current = total;
      setCount(total);
    },
  };
}

/** 测试用：清掉「已打完」记录。 */
export function resetTypewriterMemory(): void {
  finished.clear();
}
