import { useState, useCallback, useEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useEventDrivenRefresh } from "../hooks/useEventDrivenRefresh";

/** ⭐ Bilingual-ready: every user-visible string in this rail is inline Chinese
 *  so a future i18n layer can be introduced by moving them into a lookup table.
 *  Keep new strings here, never in a computed position, so the table stays flat.
 *
 *  The right rail holds exactly two blocks (FORM-1-DESIGN.md §1, mockup v2
 *  `<aside class="right">`): the action inbox and the heartbeat. Nothing else
 *  lives here — the rail is not a junk drawer. Scenes and cast moved to the
 *  left rail, LLM status is the heartbeat's three lanes, and tool calls / job
 *  queue / memory browsing keep their own components and entry points. */

// --- Types: mirror the Tauri DTOs field for field (lib.rs) ---

/** `ActionKind` is serialized `snake_case` on the Rust side. */
type ActionKind = "task_failed" | "retries_spent" | "needs_ruling" | "map_pending";

interface ActionDef {
  id: string;
  label: string;
}

interface ActionAnchor {
  /** serde rename → `type` on the wire */
  type: "scene" | "character";
  id: string;
}

interface ActionItem {
  id: string;
  kind: ActionKind;
  title: string;
  target_character: string | null;
  age_ms: number;
  anchor: ActionAnchor | null;
  /** Backend offers at least one action per item; the inbox with no actions
   *  would be an item nobody can resolve, so the list is typed non-optional. */
  actions: ActionDef[];
}

interface ActionInbox {
  items: ActionItem[];
  total_open: number;
}

/** Lane state is a plain string from the queue layer — `inactive` / `error` /
 *  `working` / `idle` (see get_heartbeat in lib.rs). */
type LaneState = "idle" | "working" | "degraded" | "error" | "inactive";

interface HeartbeatLane {
  lane: "write" | "director" | "state";
  state: LaneState;
  queue_depth: number;
  head_pending_ms: number;
  last_call_at_ms: number;
  error_count: number;
  last_outcomes: unknown[];
}

interface Heartbeat {
  lanes: HeartbeatLane[];
  total_anomalies: number;
}

/** ⭐ Bilingual-ready: one label per lane key. The backend lane ids stay in
 *  Latin script (they are the queue's own names); only what a person reads is
 *  translated here. */
const LANES: readonly ("write" | "director" | "state")[] = ["write", "director", "state"];

const LANE_LABEL: Record<string, string> = {
  write: "记忆提取",
  director: "导演",
  state: "世界状态",
};

/** ⭐ Bilingual-ready: one short word per lamp state. */
const STATE_TEXT: Record<LaneState, string> = {
  idle: "空闲",
  working: "处理中",
  degraded: "降级",
  error: "异常",
  inactive: "未启用",
};

const KIND_LABEL: Record<ActionKind, string> = {
  task_failed: "任务失败",
  retries_spent: "重试耗尽",
  needs_ruling: "待裁决",
  map_pending: "新地点",
};

/** `age_ms` renders as the mockup does — "刚才 / 5 分钟前" — coarse because a
 *  to-the-second age on an item nobody has looked at for an hour is noise. */
function ageLabel(age_ms: number): string {
  if (age_ms <= 0) return "刚刚";
  const mins = Math.floor(age_ms / 60000);
  if (mins < 1) return "刚才";
  if (mins < 60) return `${mins} 分钟前`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours} 小时前`;
  return `${Math.floor(hours / 24)} 天前`;
}

/** The mockup's queue caption is `队列 2 · 退避 4s`: depth first, then — only
 *  when a job is actually waiting — how long it has waited. A lane with depth 0
 *  says nothing about a wait, so it falls back to its state word. */
function laneCaption(lane: HeartbeatLane): string {
  const parts: string[] = [`队列 ${lane.queue_depth}`];
  if (lane.queue_depth > 0) {
    parts.push(`退避 ${Math.max(1, Math.round(lane.head_pending_ms / 1000))}s`);
  }
  return parts.join(" · ");
}

// --- Block one: the action inbox ---

function ActionInboxBlock() {
  const [items, setItems] = useState<ActionItem[] | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const inbox = await invoke<ActionInbox>("get_action_inbox");
      setItems(inbox.items ?? []);
    } catch {
      // No active chat session yet — the inbox has nothing to say, and
      // inventing an empty list would look like "nothing needs you".
      setItems([]);
    }
  }, []);

  useEventDrivenRefresh({
    event: "bg-job-outcome",
    idleMs: 15_000,
    onRefresh: load,
  });

  const resolve = async (item: ActionItem, def: ActionDef) => {
    setBusyId(`${item.id}:${def.id}`);
    try {
      await invoke<string>("resolve_action", { actionId: item.id, actionDefId: def.id });
    } catch {
      // A refused resolution is not a reason to drop the item: it stays in the
      // inbox so the next poll re-reads the queue's own truth.
    } finally {
      setBusyId(null);
      await load();
    }
  };

  // Empty state takes no space — with nothing to resolve the rail is the
  // heartbeat alone (FORM-1-IMPL-PLAN.md §五之三 acceptance).
  if (!items || items.length === 0) return null;

  return (
    <div className="border-b border-[var(--edge-hairline)]">
      <div className="px-3 pt-2.5 pb-1.5 flex items-center text-[10px] font-semibold uppercase tracking-[.09em] text-[var(--fg-faint)]">
        {/* ⭐ Bilingual-ready */}
        需要你处理 <b className="ml-1 font-semibold text-[var(--fg-subtle)]">{items.length}</b>
      </div>
      <div className="px-3 pb-3 flex flex-col gap-2">
        {items.map((item) => (
          <div key={item.id} className="bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded-lg px-2.5 py-[9px] text-[11.5px]">
            <div className="flex items-center gap-1.5 text-[11px] text-[var(--fg)] mb-[3px]">
              {/* ⭐ Bilingual-ready */}
              <span className="text-[9px] px-1 py-[1px] rounded bg-[var(--bg-overlay)] text-[var(--fg-subtle)] shrink-0">
                {KIND_LABEL[item.kind] ?? item.kind}
              </span>
              <span className="truncate">{item.title}</span>
              <span className="ml-auto text-[9px] text-[var(--fg-faint)] shrink-0 tabular-nums">{ageLabel(item.age_ms)}</span>
            </div>
            <div className="text-[10px] leading-[1.6] text-[var(--fg-faint)]">
              {/* ⭐ Bilingual-ready: the backend sentence, already bilingual-safe; the
                  fallback covers an item whose target the queue dropped. */}
              {item.target_character ? `${item.target_character} · ` : ""}
              {STATE_TEXT[item.kind === "task_failed" ? "error" : item.kind === "map_pending" ? "degraded" : "idle"]}
            </div>
            <div className="flex gap-1.5 mt-[7px]">
              {item.actions.map((def, i) => (
                <span
                  key={def.id}
                  role="button"
                  tabIndex={0}
                  onClick={() => void resolve(item, def)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") void resolve(item, def);
                  }}
                  className={`text-[10px] px-2 py-[3px] rounded border border-[var(--edge-border)] text-[var(--fg-muted)] cursor-pointer select-none ${
                    busyId === `${item.id}:${def.id}` ? "opacity-50" : ""
                  } ${
                    i === 0
                      ? "bg-[var(--accent)] text-[oklch(.20_.04_82)] border-transparent"
                      : "hover:border-[var(--error)] hover:text-[var(--error)]"
                  }`}
                >
                  {/* ⭐ Bilingual-ready: the label comes from the backend ActionDef */}
                  {def.label}
                </span>
              ))}
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}

// --- Block two: the heartbeat ---

function HeartbeatBlock() {
  const [hb, setHb] = useState<Heartbeat | null>(null);
  const [beating, setBeating] = useState<Record<string, boolean>>({});
  const prevLanesRef = useRef<Record<string, number>>({});
  const timerRef = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  const load = useCallback(async () => {
    try {
      setHb(await invoke<Heartbeat>("get_heartbeat"));
    } catch {
      setHb(null);
    }
  }, []);

  useEventDrivenRefresh({
    event: "bg-job-outcome",
    idleMs: 10_000,
    onRefresh: load,
  });

  // 检测 last_call_at_ms 变化，触发搏动
  useEffect(() => {
    if (!hb) return;
    const prev = prevLanesRef.current;
    const newBeating: Record<string, boolean> = {};
    let changed = false;
    for (const lane of hb.lanes) {
      const prevMs = prev[lane.lane];
      if (prevMs !== undefined && prevMs !== lane.last_call_at_ms) {
        newBeating[lane.lane] = true;
        changed = true;
      }
      prev[lane.lane] = lane.last_call_at_ms;
    }
    if (changed) {
      setBeating(newBeating);
      if (timerRef.current) clearTimeout(timerRef.current);
      timerRef.current = setTimeout(() => setBeating({}), 600);
    }
  }, [hb]);

  const lanes = hb?.lanes ?? [];
  const anomalies = hb?.total_anomalies ?? 0;

  return (
    <div className="mt-auto pb-3">
      {/* ⭐ Bilingual-ready: lane labels + queue captions, no per-lane prose */}
      <div className="px-3 flex flex-col gap-[3px]">
        {LANES.map((key) => {
          const lane = lanes.find((l) => l.lane === key);
          const caption = lane ? laneCaption(lane) : "未启用";
          return (
            <div key={key} className="flex items-center gap-2 py-1 text-[11.5px]">
              {/* 脉冲线：LLM 触发时搏动（心电图式） */}
              <span className={`w-[12px] h-[2px] bg-[var(--accent)] shrink-0 ${beating[key] ? "pulse-line" : ""}`} />
              <span className="text-[var(--fg-muted)] w-[62px] shrink-0">{LANE_LABEL[key]}</span>
              <span className="ml-auto text-[10px] text-[var(--fg-faint)] tabular-nums truncate">{caption}</span>
            </div>
          );
        })}
      </div>
      <div className="flex items-center gap-2 px-3 pt-[9px] mt-1 border-t border-[var(--edge-hairline)] text-[10px] text-[var(--fg-faint)]">
        {/* ⭐ Bilingual-ready */}
        {anomalies > 0 ? (
          <span className="text-[var(--degraded)]">⚠ {anomalies} 项异常</span>
        ) : (
          <span>运行正常</span>
        )}
        <span className="ml-auto cursor-pointer hover:text-[var(--fg-muted)] transition-colors">查看明细</span>
      </div>
    </div>
  );
}

// --- The rail ---

/**
 * ⭐ Bilingual-ready: the rail is the machine's confession booth and nothing
 * else. The inbox answers "what needs me"; the heartbeat answers "is the
 * machine healthy". Both are readings rather than messages, so they refresh on
 * `bg-job-outcome` (the backend announcing queue work) with a lazy idle
 * fallback as insurance — no tight polling cadence anymore. */
export function RightSidebar() {
  return (
    <aside className="bg-[var(--bg-rail)] border-l border-[var(--edge-hairline)] flex flex-col overflow-hidden">
      <ActionInboxBlock />
      <HeartbeatBlock />
    </aside>
  );
}
