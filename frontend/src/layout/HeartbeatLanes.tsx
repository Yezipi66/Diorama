import { useCallback, useEffect, useState } from "react";
import { getLlmLanes, type LlmLaneDto } from "@/api";
import { useTauriEvent } from "@/hooks/useTauriEvent";

/**
 * 右下角的脉象区：三个**不直接出话**的模型此刻在干什么（#71）。
 *
 * 它们是 记忆提取 / 导演 / 世界状态 —— 说话的是角色 LLM，这三个只在幕后
 * 干活。所有者 2026-10-26 的规格：
 *
 * | 状态 | 长相 |
 * |---|---|
 * | 正常（空闲） | 灰点 |
 * | 处理请求中 | 黄点 |
 * | 上一次请求成功 | 绿点 |
 * | 失败 | 红点 |
 * | 重试中 | **黄底 + 转圈** |
 *
 * # 「失败」不是真的失败
 *
 * 所有者原话：「这里的失败不是严格意义上的失败，其实是连续三次请求不到，
 * 所以搁置」。队列里的对应事实是 `mark_failed` 只在 `retry_count >=
 * max_retries` 时落 `failed`，而且那一行**保留待下次启动重放** —— 所以红灯
 * 的意思是「停下等你」，不是「扔了」。文案按这个说法写。
 *
 * # 为什么是轮询 + 事件两条腿
 *
 * 事件只讲**变化**：页面重挂载时它什么都不会说，于是三条 lane 会停在「灰」
 * 直到下一次变化 —— 而「上一次成功是绿的」恰恰是个**已经发生**的事实。
 * 所以挂载时和每次事件后都查一次（`get_llm_lanes` 是现在时）。
 */

/** 轮询间隔。三条 lane 都不是高频信号，2 秒足够，也不值得更密。 */
const POLL_MS = 2000;

export function HeartbeatLanes({ active = true }: { active?: boolean }) {
  const [lanes, setLanes] = useState<LlmLaneDto[]>([]);

  const refresh = useCallback(async () => {
    try {
      setLanes(await getLlmLanes());
    } catch {
      //  没有活跃会话时后端会说没有队列文件 —— 那不是错误，lane 保持原样。
    }
  }, []);

  //  事件讲变化：导演的每次状态迁移都会推一条，收到就立刻查一次现状，
  //  不必等下一轮轮询。
  useTauriEvent<{ id: string; state: string }>("llm-lane", () => {
    void refresh();
  });

  useEffect(() => {
    if (!active) return;
    void refresh();
    const timer = setInterval(() => void refresh(), POLL_MS);
    return () => clearInterval(timer);
  }, [active, refresh]);

  if (!active || lanes.length === 0) return null;

  const abnormal = lanes.filter((l) => l.state === "parked").length;

  return (
    <div className="border-t px-3 py-3" data-slot="heartbeat-lanes">
      <div className="mb-2 text-[10px] font-semibold uppercase tracking-[0.09em] text-muted-foreground/70">
        脉象
      </div>
      <div className="flex flex-col gap-[3px]">
        {lanes.map((lane) => (
          <Lane key={lane.id} lane={lane} />
        ))}
      </div>
      {abnormal > 0 ? (
        <div className="mt-2 border-t pt-2 text-[10px] text-muted-foreground">
          ⚠ {abnormal} 项搁置
        </div>
      ) : null}
    </div>
  );
}

function Lane({ lane }: { lane: LlmLaneDto }) {
  const appearance = APPEARANCE[lane.state] ?? APPEARANCE.idle;
  return (
    <div
      className="flex items-center gap-2 py-1 text-[11.5px]"
      data-slot="heartbeat-lane"
      data-testid="heartbeat-lane"
      data-lane={lane.id}
      data-state={lane.state}
      title={lane.detail || lane.name}
    >
      {appearance.spinning ? (
        //  重试中：**黄底 + 转圈**。底色比点更醒目，因为它表示「还没结束，
        //  它在自己等自己」——只画一个点会和「处理中」分不开。
        <span
          className="flex size-3 shrink-0 items-center justify-center rounded-full bg-amber-500/25"
          data-testid="lane-spinner"
        >
          <span className="size-2 animate-spin rounded-full border border-amber-500 border-t-transparent" />
        </span>
      ) : (
        <span
          className={`size-[7px] shrink-0 rounded-full ${appearance.dot} ${appearance.pulse ?? ""}`}
          data-testid="lane-dot"
        />
      )}
      <span className="w-[62px] text-muted-foreground">{lane.name}</span>
      {lane.detail ? (
        <span className="ml-auto truncate text-[10px] tabular-nums text-muted-foreground/70">
          {lane.detail}
        </span>
      ) : null}
    </div>
  );
}

/**
 * 五种状态 → 长相。一个地方定义，测试和渲染读同一份。
 *
 * # 脉冲：活着的东西在呼吸，搁置的停止呼吸（#71）
 *
 * 动 = 有气，静 = 该你管了。四档：
 *
 * | 状态 | 脉 |
 * |---|---|
 * | `working` | 快脉（1.2s）—— 在干活 |
 * | `ok` | 常脉（2.4s）—— 健康 |
 * | `idle` | 息脉（4s，很淡）—— 在睡觉 |
 * | `parked` | **不跳** —— 一片呼吸里的死寂，比红字更先被余光抓到 |
 * | `retrying` | 转圈本身就是动，不再叠脉 |
 */
const APPEARANCE: Record<
  string,
  { dot: string; spinning: boolean; pulse: string | null }
> = {
  idle: { dot: "bg-muted-foreground/40", spinning: false, pulse: "animate-breathe-rest" },
  working: { dot: "bg-amber-500", spinning: false, pulse: "animate-breathe-fast" },
  ok: { dot: "bg-emerald-500", spinning: false, pulse: "animate-breathe" },
  //  红灯 = 搁置（连续失败到上限、保留待下次启动重放），不是「扔了」。
  //  它**不呼吸** —— 在一片脉冲里，静止的那枚就是问题本身。
  parked: { dot: "bg-destructive", spinning: false, pulse: null },
  //  重试中不画点，画转圈（见上面的分支）。
  retrying: { dot: "bg-amber-500", spinning: true, pulse: null },
};

/** 给测试用：某状态的灯色，和渲染读同一份。 */
export const laneDotClass = (state: string): string =>
  (APPEARANCE[state] ?? APPEARANCE.idle).dot;

/** 给测试用：某状态的脉（动画类；null = 不跳）。 */
export const lanePulseClass = (state: string): string | null =>
  (APPEARANCE[state] ?? APPEARANCE.idle).pulse;
