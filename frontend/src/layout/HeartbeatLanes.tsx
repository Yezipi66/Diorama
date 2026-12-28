import { useCallback, useEffect, useRef, useState } from "react";
import { getLaneDetail, getLlmLanes, type LlmLaneDto, type LaneDetailDto } from "@/api";
import { useTauriEvent } from "@/hooks/useTauriEvent";
import {
  HoverCard,
  HoverCardContent,
  HoverCardTrigger,
} from "@/components/ui/hover-card";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { SkeletonList } from "../components/skeleton/Skeleton";

/**
 * 右下角的脉象区：三个**不直接出话**的模型此刻在干什么（#71）。
 *
 * 它们是 记忆提取 / 导演 / 状态 —— 说话的是角色 LLM，这三个只在幕后干活。
 * 「状态」管的不只是世界，还有每个角色自己的健康与位置，所以叫状态不叫
 * 世界状态。
 *
 * # 灯与脉（所有者 2026-10-26 定稿的理念）
 *
 * **需要你的才动，一切照常的就静下来。**
 *
 * | 状态 | 灯 | 脉 |
 * |---|---|---|
 * | `idle` | 灰 | **不跳** —— 没有事件，就没有理由动 |
 * | `working` | 黄 | 常脉（2.4s）—— 正常跳动 |
 * | `ok` | 绿 | 息脉（4s，很淡）—— 不需要关注，淡到几乎不显 |
 * | `retrying` | 黄底转圈 | 转圈本身就是动 |
 * | `parked` | 红 | **急脉（1.2s）** —— 只有它该跳得急 |
 *
 * # 脉只跳 30 秒，然后淡出停住
 *
 * 状态一变，脉立刻亮起来把视线引过去；半分钟后淡出收成一枚安静的灯
 * （[`lanePulse`] 的 `animate-settle`，forwards 停在暗处）。常看常新，
 * 但不晃眼 —— 灯色本身记得状态，脉只负责「刚发生」。
 *
 * # 为什么是轮询 + 事件两条腿
 *
 * 事件只讲**变化**：页面重挂载时它什么都不会说，于是三条 lane 会停在「灰」
 * 直到下一次变化 —— 而「上一次成功是绿的」恰恰是个**已经发生**的事实。
 * 所以挂载时和每次事件后都查一次（`get_llm_lanes` 是现在时）。
 */

/** 状态变化后脉跳多久，之后淡出停住。 */
const SETTLE_MS = 30_000;
/** 轮询间隔。 */
const POLL_MS = 2000;

/**
 * 某条 lane 此刻该用什么脉。
 *
 * 纯函数：`changedAtMs` 是这个状态**开始**的时刻。超过 [`SETTLE_MS`] 就淡出
 * 停住（`animate-settle`），否则按状态给各自的脉。
 */
export function lanePulse(
  state: string,
  changedAtMs: number,
  nowMs: number,
): string | null {
  //  没有变化记录（changedAt = 0，面板刚挂载）也当作已停：脉只属于「刚
  //  发生」，一次挂载不该让三条 lane 集体跳 30 秒。
  if (changedAtMs <= 0 || nowMs - changedAtMs > SETTLE_MS) {
    return "animate-settle";
  }
  switch (state) {
    case "working":
      return "animate-breathe";
    case "ok":
      return "animate-breathe-rest";
    case "parked":
      return "animate-breathe-urgent";
    case "retrying":
      return null; // 转圈本身就是动
    default:
      return null; // idle 不跳：没有事件就没有理由动
  }
}

/** 状态的中文说法（hover/明细用）。 */
const STATE_LABEL: Record<string, string> = {
  idle: "空闲",
  working: "处理中",
  ok: "上次成功",
  retrying: "重试中",
  parked: "搁置",
};

export function HeartbeatLanes({ active = true }: { active?: boolean }) {
  const [lanes, setLanes] = useState<LlmLaneDto[]>([]);
  /** 每条 lane 的状态从什么时候开始（毫秒）。脉只跳这之后的 30 秒。 */
  const changedAt = useRef<Record<string, number>>({});
  /** 前一轮的 state，用来发现「变了」。 */
  const prevState = useRef<Record<string, string>>({});
  const [, setTick] = useState(0);

  const refresh = useCallback(async () => {
    try {
      const rows = await getLlmLanes();
      const now = Date.now();
      for (const row of rows) {
        if (prevState.current[row.id] !== row.state) {
          prevState.current[row.id] = row.state;
          changedAt.current[row.id] = now;
        }
      }
      setLanes(rows);
    } catch {
      //  没有队列文件不是错误，lane 保持原样（和右栏「未开局」同一道理）。
    }
  }, []);

  //  事件讲变化：导演的每次状态迁移都会推一条，收到就立刻查现状。
  useTauriEvent<{ id: string; state: string }>("llm-lane", () => {
    void refresh();
  });

  useEffect(() => {
    if (!active) return;
    void refresh();
    const poll = setInterval(() => void refresh(), POLL_MS);
    //  每秒走一格，settle 的时刻才有人执行。
    const tick = setInterval(() => setTick((t) => t + 1), 1000);
    return () => {
      clearInterval(poll);
      clearInterval(tick);
    };
  }, [active, refresh]);

  const [openId, setOpenId] = useState<string | null>(null);

  if (!active || lanes.length === 0) return null;

  const abnormal = lanes.filter((l) => l.state === "parked").length;
  const now = Date.now();

  return (
    <div className="border-t px-3 py-3" data-slot="heartbeat-lanes">
      <div className="mb-2 text-micro font-semibold uppercase tracking-[0.09em] text-subtle-foreground">
        后台动态
      </div>
      <div className="flex flex-col gap-[3px]">
        {lanes.map((lane) => (
          <Lane
            key={lane.id}
            lane={lane}
            now={now}
            changedAt={changedAt.current[lane.id] ?? 0}
            onOpen={() => setOpenId(lane.id)}
          />
        ))}
      </div>
      {abnormal > 0 ? (
        <div className="mt-2 border-t pt-2 text-micro text-destructive">
          ⚠ {abnormal} 项搁置
        </div>
      ) : null}

      <LaneDetailDialog laneId={openId} onClose={() => setOpenId(null)} />
    </div>
  );
}

function Lane({
  lane,
  now,
  changedAt,
  onOpen,
}: {
  lane: LlmLaneDto;
  now: number;
  changedAt: number;
  onOpen: () => void;
}) {
  const appearance = APPEARANCE[lane.state] ?? APPEARANCE.idle;
  const pulse = lanePulse(lane.state, changedAt, now);
  const stateLabel = STATE_LABEL[lane.state] ?? lane.state;

  const lamp =
    appearance.spinning ? (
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
        className={`size-[7px] shrink-0 rounded-full ${appearance.dot} ${pulse ?? ""}`}
        data-testid="lane-dot"
      />
    );

  return (
    <HoverCard openDelay={150} closeDelay={80}>
      <HoverCardTrigger asChild>
        <button
          type="button"
          onClick={onOpen}
          className="flex w-full cursor-pointer items-center gap-2 rounded-sm py-1 text-left text-caption hover:bg-hover-surface"
          data-slot="heartbeat-lane"
          data-testid="heartbeat-lane"
          data-lane={lane.id}
          data-state={lane.state}
        >
          {lamp}
          <span className="w-[62px] text-muted-foreground">{lane.name}</span>
          {lane.detail ? (
            <span className="ml-auto truncate text-micro tabular-nums text-subtle-foreground">
              {lane.detail}
            </span>
          ) : null}
        </button>
      </HoverCardTrigger>
      <HoverCardContent side="left" className="w-64 p-3 text-caption">
        <div className="mb-1 font-medium">
          {lane.name} · {stateLabel}
        </div>
        {lane.detail ? (
          <div className="mb-1 text-muted-foreground">{lane.detail}</div>
        ) : null}
        <div className="text-micro text-subtle-foreground">
          点击查看处理详情
        </div>
      </HoverCardContent>
    </HoverCard>
  );
}

/** 五种状态 → 长相。一个地方定义，测试和渲染读同一份。 */
const APPEARANCE: Record<string, { dot: string; spinning: boolean }> = {
  idle: { dot: "bg-muted-foreground/40", spinning: false },
  working: { dot: "bg-amber-500", spinning: false },
  ok: { dot: "bg-emerald-500", spinning: false },
  //  红灯 = 搁置（连续失败到上限、保留待下次启动重放），不是「扔了」。
  parked: { dot: "bg-destructive", spinning: false },
  retrying: { dot: "bg-amber-500/25", spinning: true },
};

/** 给测试用：某状态的灯色，和渲染读同一份。 */
export const laneDotClass = (state: string): string =>
  (APPEARANCE[state] ?? APPEARANCE.idle).dot;

// ── 点击后的明细 ────────────────────────────────────────────────────────────

function LaneDetailDialog({
  laneId,
  onClose,
}: {
  laneId: string | null;
  onClose: () => void;
}) {
  const [detail, setDetail] = useState<LaneDetailDto | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!laneId) return;
    setDetail(null);
    setError(null);
    getLaneDetail(laneId)
      .then(setDetail)
      .catch((e) => setError(String(e)));
  }, [laneId]);

  const laneName =
    ({ memory: "记忆提取", director: "导演", world: "状态" } as Record<string, string>)[
      laneId ?? ""
    ] ?? laneId ?? "";

  return (
    <Dialog open={laneId !== null} onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="flex max-h-[calc(80dvh-var(--ime-bottom))] max-w-lg flex-col overflow-hidden sm:max-h-[calc(80dvh-var(--ime-bottom))]">
        <DialogHeader>
          <DialogTitle className="text-sm">{laneName} · 处理详情</DialogTitle>
        </DialogHeader>
        {/* 只让正文滚：滚 DialogContent 本身会把右上角的关闭按钮一起滚走。 */}
        <div className="-mx-6 flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-6">

        {error ? <p className="text-xs text-destructive">{error}</p> : null}
        {!error && !detail ? (
          <SkeletonList rows={4} testId="lane-detail-skeleton" className="flex flex-col gap-2.5" />
        ) : null}

        {detail ? (
          <div className="flex flex-col gap-4 text-xs">
            {/* 「状态」通道的现在时：它结算出来的世界。 */}
            {detail.now.length > 0 ? (
              <Section title="角色现状">
                <div className="flex flex-col gap-1">
                  {detail.now.map((row) => (
                    <div key={row.name} className="flex gap-2">
                      <span className="w-20 shrink-0 font-medium">{row.name}</span>
                      <span className="text-muted-foreground">
                        {row.health} · {row.position}
                      </span>
                    </div>
                  ))}
                </div>
              </Section>
            ) : null}

            {/* 导演的迁移史。 */}
            {detail.transitions.length > 0 ? (
              <Section title="调度记录（新的在前）">
                <ol className="flex flex-col gap-1">
                  {detail.transitions.slice(0, 12).map((t, i) => (
                    <li key={i} className="flex gap-2">
                      <span className="w-16 shrink-0 tabular-nums text-subtle-foreground">
                        {fmtTime(t.at)}
                      </span>
                      <span className="w-16 shrink-0">
                        {STATE_LABEL[t.state] ?? t.state}
                      </span>
                      <span className="truncate text-muted-foreground">
                        {t.detail || "—"}
                      </span>
                    </li>
                  ))}
                </ol>
              </Section>
            ) : null}

            {/* 队列 job 的时间线。 */}
            {detail.jobs.length > 0 ? (
              <Section title="经手记录（新的在前）">
                <ol className="flex flex-col gap-1">
                  {detail.jobs.slice(0, 12).map((j, i) => (
                    <li key={i} className="flex gap-2">
                      <span className="w-16 shrink-0 tabular-nums text-subtle-foreground">
                        {fmtTime(j.at * 1000)}
                      </span>
                      <span className="w-16 shrink-0">
                        {jobLabel(j.status, j.retry_count)}
                      </span>
                      <span className="truncate text-muted-foreground">
                        {j.retry_count > 0 ? `重试 ${j.retry_count} 次` : ""}
                      </span>
                    </li>
                  ))}
                </ol>
              </Section>
            ) : null}

            {/* 它读到的上下文：名册 + 对话，气泡式。 */}
            {detail.context ? (
              <Section
                title={`读取的对话（在场：${detail.context.participants.join("、")}）`}
              >
                <div className="flex max-h-56 flex-col gap-1.5 overflow-y-auto rounded-md border bg-muted/30 p-2">
                  {detail.context.turns.map((t, i) => (
                    <div key={i} className="text-caption leading-relaxed">
                      <span className="mr-1 font-medium">{t.speaker}：</span>
                      <span className="text-muted-foreground">{t.body}</span>
                    </div>
                  ))}
                </div>
              </Section>
            ) : null}

            {detail.jobs.length === 0 && detail.transitions.length === 0 ? (
              <p className="text-muted-foreground">暂无处理记录。</p>
            ) : null}
          </div>
        ) : null}
        </div>
      </DialogContent>
    </Dialog>
  );
}

function Section({
  title,
  children,
}: {
  title: string;
  children: React.ReactNode;
}) {
  return (
    <section>
      <div className="mb-1 text-micro font-semibold uppercase tracking-[0.09em] text-subtle-foreground">
        {title}
      </div>
      {children}
    </section>
  );
}

function fmtTime(ms: number): string {
  const d = new Date(ms);
  return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
}

function jobLabel(status: string, retries: number): string {
  if (status === "done") return "成功";
  if (status === "failed") return "搁置";
  if (status === "running") return "处理中";
  if (retries > 0) return "重试中";
  return "排队";
}
