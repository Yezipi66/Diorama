import { useState, useEffect, useCallback, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { JobQueuePanel } from "./JobQueuePanel";

// --- Types ---

interface Character {
  id: string;
  name: string;
  active: boolean;
  health?: string;
  location?: string;
}

interface LLMStatus {
  name: string;
  status: "idle" | "working" | "error" | "degraded" | "inactive";
  queueDepth: number;
  lastCall?: string;
  errorCount: number;
}

interface WorldLocation {
  realm: string;
  zone: string;
  scene: string;
  detail: string;
}

interface AppSettings {
  chat_api_key: string;
  write_api_key: string;
  director_api_key: string;
  state_api_key: string;
  chat_endpoint: string;
  chat_model: string;
  write_endpoint: string;
  write_model: string;
  director_endpoint: string;
  director_model: string;
  state_endpoint: string;
  state_model: string;
  chat_timeout_secs: number | null;
  write_timeout_secs: number | null;
  director_timeout_secs: number | null;
  state_timeout_secs: number | null;
  director_max_retries: number;
  state_max_retries: number;
  director_retry_delay_ms: number;
  state_retry_delay_ms: number;
  chat_thinking: boolean;
  max_tool_iterations: number;
  max_tool_calls_per_iteration: number;
  hard_cap: number;
  decay_factor: number;
  divergence_threshold: number;
  role_anchor_unlock_turn: number;
}

interface LongTermTrigger {
  character: string;
  field: string;
  observations: number;
  threshold: number;
  status: string;
  created_at: number;
}

interface PendingMapChange {
  id: number;
  layer: number;
  action: string;
  parent_id: string;
  name: string;
  reason: string;
  proposed_at: string;
}

// --- DivergenceCount / CardVersionView (from character/types) ---

interface DivergenceCount {
  character: string;
  field: string;
  count: number;
}

interface CardVersionView {
  version: number;
  is_head: boolean;
  reason: string;
  changes: { field: string; before: string | null; after: string | null }[];
}

// --- Hooks ---

function useRightResizableSidebar(initialWidth: number, minWidth: number, maxWidth: number) {
  const [width, setWidth] = useState(initialWidth);
  const [collapsed, setCollapsed] = useState(false);
  const isDragging = useRef(false);
  const containerRef = useRef<HTMLDivElement>(null);

  const onMouseDown = useCallback(() => {
    isDragging.current = true;
    const onMouseMove = (e: MouseEvent) => {
      if (!isDragging.current) return;
      const rect = containerRef.current?.getBoundingClientRect();
      if (!rect) return;
      const newWidth = Math.max(minWidth, Math.min(maxWidth, rect.right - e.clientX));
      setWidth(newWidth);
    };
    const onMouseUp = () => {
      isDragging.current = false;
      document.removeEventListener("mousemove", onMouseMove);
      document.removeEventListener("mouseup", onMouseUp);
    };
    document.addEventListener("mousemove", onMouseMove);
    document.addEventListener("mouseup", onMouseUp);
  }, [minWidth, maxWidth]);

  return { width, collapsed, setCollapsed, onMouseDown, containerRef };
}

// --- Collapsible Section ---

function CollapsibleSection({ title, children, defaultOpen = true, className = "" }: {
  title: string;
  children: React.ReactNode;
  defaultOpen?: boolean;
  className?: string;
}) {
  const [open, setOpen] = useState(defaultOpen);
  return (
    <div className={`border-b border-[var(--border)] ${className}`}>
      <button
        onClick={() => setOpen(!open)}
        className="w-full px-3 py-2 text-xs font-semibold text-[var(--fg-muted)] uppercase tracking-wider flex items-center justify-between hover:bg-[var(--bg-hover)] transition-colors"
      >
        <span>{title}</span>
        <span className="text-[10px]">{open ? "▼" : "▶"}</span>
      </button>
      {open && <div className="px-3 pb-3">{children}</div>}
    </div>
  );
}

// --- World Panel ---

function WorldPanel({ location, characters }: { location: WorldLocation | null; characters: Character[] }) {
  const presentChars = characters.filter(c => c.active);

  if (!location) {
    return (
      <div className="text-xs text-[var(--fg-muted)]">暂无场景信息</div>
    );
  }

  return (
    <div className="space-y-2 text-xs">
      <div className="space-y-1">
        <div className="flex gap-1">
          <span className="text-[var(--fg-muted)]">L1</span>
          <span>{location.realm}</span>
        </div>
        <div className="flex gap-1 pl-3">
          <span className="text-[var(--fg-muted)]">L2</span>
          <span>{location.zone}</span>
        </div>
        <div className="flex gap-1 pl-6">
          <span className="text-[var(--fg-muted)]">L3</span>
          <span>{location.scene}</span>
        </div>
        <div className="flex gap-1 pl-9">
          <span className="text-[var(--fg-muted)]">L4</span>
          <span>{location.detail}</span>
        </div>
      </div>
      <div className="pt-1 text-[var(--fg-muted)]">在场人物</div>
      {presentChars.map(c => (
        <div key={c.id} className="pl-2">
          {c.name} — {c.location} — {c.health}
        </div>
      ))}
    </div>
  );
}

// --- Map Approval Panel ---

function MapApprovalPanel() {
  const [pendingChanges, setPendingChanges] = useState<PendingMapChange[]>([]);
  const [loading, setLoading] = useState(false);

  const fetchPending = useCallback(async () => {
    setLoading(true);
    try {
      const changes = await invoke<PendingMapChange[]>("list_pending_changes");
      setPendingChanges(changes || []);
    } catch {
      // Chat not started or no store — keep previous list
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    fetchPending();
  }, [fetchPending]);

  const handleApprove = async (id: number) => {
    try {
      await invoke("approve_map_change", { changeId: id });
      setPendingChanges((prev) => prev.filter((c) => c.id !== id));
    } catch (e) {
      console.error("Approve failed:", e);
    }
  };

  const handleReject = async (id: number) => {
    try {
      await invoke("reject_map_change", { changeId: id });
      setPendingChanges((prev) => prev.filter((c) => c.id !== id));
    } catch (e) {
      console.error("Reject failed:", e);
    }
  };

  const layerLabel = (layer: number) => {
    switch (layer) {
      case 1: return "realm";
      case 2: return "zone";
      case 3: return "scene";
      default: return "?";
    }
  };

  if (pendingChanges.length === 0 && !loading) {
    return (
      <div className="space-y-1 text-xs">
        <div className="flex items-center gap-1 px-2 py-1 rounded bg-[var(--bg-card)]">
          <span className="text-[var(--fg-muted)]">没有待处理的地图变更</span>
          <button
            onClick={fetchPending}
            className="ml-auto text-[10px] text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors"
            title="刷新"
          >
            ↻
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className="space-y-2 text-xs">
      <div className="flex items-center px-2">
        <span className="text-[var(--fg-muted)]">待处理变更</span>
        <button
          onClick={fetchPending}
          disabled={loading}
          className="ml-auto text-[10px] text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors disabled:opacity-50"
          title="刷新"
        >
          {loading ? "…" : "↻"}
        </button>
      </div>
      {pendingChanges.map((c) => (
        <div key={c.id} className="p-2 rounded bg-[var(--bg-card)] border border-[var(--border)] space-y-1">
          <div className="flex items-center gap-1">
            <span className="font-mono text-[10px] text-[var(--accent)]">#{c.id}</span>
            <span className="text-[var(--fg-muted)]">[{layerLabel(c.layer)}]</span>
            <span>{c.action}</span>
          </div>
          <div className="font-medium">{c.name}</div>
          {c.reason && (
            <div className="text-[10px] text-[var(--fg-muted)]">{c.reason}</div>
          )}
          <div className="flex gap-2 pt-1">
            <button
              onClick={() => handleApprove(c.id)}
              className="px-2 py-0.5 rounded bg-[var(--success)] text-[var(--bg)] text-[10px] font-medium hover:opacity-80 transition-opacity"
            >
              批准
            </button>
            <button
              onClick={() => handleReject(c.id)}
              className="px-2 py-0.5 rounded bg-[var(--error)] text-[var(--bg)] text-[10px] font-medium hover:opacity-80 transition-opacity"
            >
              驳回
            </button>
          </div>
        </div>
      ))}
    </div>
  );
}

// --- Long-term Audit Panel ---

function LongTermAuditPanel({ characters }: { characters: Character[] }) {
  const [counts, setCounts] = useState<DivergenceCount[]>([]);
  const [triggers, setTriggers] = useState<LongTermTrigger[]>([]);
  const [selected, setSelected] = useState<string | null>(null);
  const [history, setHistory] = useState<CardVersionView[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  useEffect(() => {
    if (!selected && characters.length > 0) {
      setSelected(characters[0].id);
    }
  }, [characters, selected]);

  const refresh = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [c, t] = await Promise.all([
        invoke<DivergenceCount[]>("get_divergence_counts"),
        invoke<LongTermTrigger[]>("get_long_term_triggers"),
      ]);
      setCounts(c);
      setTriggers(t);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { refresh(); }, [refresh]);

  const loadHistory = useCallback(async (characterId: string) => {
    setSelected(characterId);
    setNotice(null);
    try {
      setHistory(await invoke<CardVersionView[]>("get_card_history", { characterId }));
    } catch (e) {
      setError(String(e));
    }
  }, []);

  const rollback = async (version: number) => {
    if (!selected) return;
    const reason = window.prompt(`回退 ${selected} 到 v${version}？请说明原因（会记录在版本历史里）：`);
    if (reason === null) return;
    try {
      const result = await invoke<string>("rollback_card_version", {
        characterId: selected,
        targetVersion: version,
        reason,
      });
      setNotice(result);
      await loadHistory(selected);
    } catch (e) {
      setNotice(`回退被拒绝: ${e}`);
    }
  };

  const fieldLabel = (field: string) =>
    field === "relationship_state" ? "关系" : field === "emotional_state" ? "情绪" : field;

  return (
    <div className="space-y-3 text-xs">
      <div className="flex items-center justify-between">
        <span className="text-[var(--fg-muted)]">
          {loading ? "读取中…" : `阈值 ${counts.length > 0 ? "" : ""}`}
        </span>
        <button
          onClick={refresh}
          className="px-2 py-0.5 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-[10px] transition-colors"
        >
          刷新
        </button>
      </div>

      {error && <div className="text-[var(--error)]">读取失败: {error}</div>}

      <div>
        <div className="text-[var(--fg-muted)] mb-1">当前偏离计数</div>
        {counts.length === 0 ? (
          <div className="text-[var(--fg-muted)]">暂无记录</div>
        ) : (
          counts.map(c => (
            <div key={`${c.character}:${c.field}`} className="flex justify-between py-0.5 border-b border-[var(--border)]">
              <span className="truncate">{c.character} · {fieldLabel(c.field)}</span>
              <span className={c.count > 0 ? "text-[var(--degraded)]" : "text-[var(--fg-muted)]"}>
                {c.count}
              </span>
            </div>
          ))
        )}
      </div>

      <div>
        <div className="text-[var(--fg-muted)] mb-1">最近记忆更新</div>
        {triggers.length === 0 ? (
          <div className="text-[var(--fg-muted)]">尚未触发</div>
        ) : (
          triggers.slice(0, 8).map(t => (
            <div key={`${t.character}:${t.field}:${t.created_at}`} className="py-0.5 border-b border-[var(--border)]">
              <div className="flex justify-between">
                <span className="truncate">{t.character} · {fieldLabel(t.field)}</span>
                <span className={t.status === "done" ? "text-[var(--idle)]" : "text-[var(--degraded)]"}>
                  {t.status}
                </span>
              </div>
              <div className="text-[var(--fg-muted)] text-[10px]">
                离离 {t.observations} 次 / 阈值 {t.threshold}
              </div>
            </div>
          ))
        )}
      </div>

      <div>
        <div className="text-[var(--fg-muted)] mb-1">角色卡版本</div>
        {characters.length > 1 && (
          <select
            value={selected ?? ""}
            onChange={(e) => loadHistory(e.target.value)}
            className="w-full mb-1 bg-[var(--bg-card)] border border-[var(--border)] rounded px-2 py-1 text-xs focus:outline-none focus:border-[var(--accent)]"
          >
            {characters.map(c => (
              <option key={c.id} value={c.id}>{c.name}</option>
            ))}
          </select>
        )}
        {history.length === 0 ? (
          <div className="text-[var(--fg-muted)]">暂无版本记录</div>
        ) : (
          [...history].reverse().map(v => (
            <div key={v.version} className="py-1 border-b border-[var(--border)]">
              <div className="flex justify-between items-center">
                <span>
                  v{v.version}
                  {v.is_head && <span className="text-[var(--accent)]"> · 生效中</span>}
                </span>
                {!v.is_head && v.version !== history[history.length - 1].version && (
                  <button
                    onClick={() => rollback(v.version)}
                    className="px-1.5 py-0.5 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-[10px] transition-colors"
                  >
                    回退
                  </button>
                )}
              </div>
              {v.reason && <div className="text-[var(--fg-muted)] text-[10px] break-words">{v.reason}</div>}
              {v.changes.map(c => (
                <div key={c.field} className="text-[10px] break-words">
                  <span className="text-[var(--fg-muted)]">{c.field}</span>:{" "}
                  <span className="line-through opacity-60">{c.before ?? "—"}</span>{" "}
                  <span>→</span> <span>{c.after ?? "—"}</span>
                </div>
              ))}
            </div>
          ))
        )}
      </div>

      {notice && <div className="text-[var(--fg-muted)] break-words">{notice}</div>}
    </div>
  );
}

// --- LLM Status Panel ---

function LLMStatusPanel({ llms, settings }: { llms: LLMStatus[]; settings: AppSettings }) {
  const [expanded, setExpanded] = useState<string | null>(null);

  const statusColor = (s: LLMStatus["status"]) => {
    switch (s) {
      case "idle": return "bg-[var(--idle)]";
      case "working": return "bg-[var(--working)]";
      case "error": return "bg-[var(--error)]";
      case "degraded": return "bg-[var(--degraded)]";
      case "inactive": return "bg-[var(--inactive)]";
    }
  };

  const statusLabel = (s: LLMStatus["status"]) => {
    switch (s) {
      case "idle": return "空闲";
      case "working": return "工作中";
      case "error": return "错误";
      case "degraded": return "降级";
      case "inactive": return "未激活";
    }
  };

  const isConfigured = (name: string): boolean => {
    const n = name.toLowerCase();
    if (n.includes("chat")) return !!settings.chat_endpoint;
    if (n.includes("director")) return !!settings.director_endpoint;
    if (n.includes("state")) return !!settings.state_endpoint;
    if (n.includes("write")) return !!settings.write_endpoint;
    return false;
  };

  return (
    <div className="space-y-1">
      {llms.map((llm) => {
        const configured = isConfigured(llm.name);
        return (
          <div
            key={llm.name}
            className="flex items-center gap-1.5 px-2 py-1 rounded bg-[var(--bg-card)] cursor-pointer hover:bg-[var(--bg-hover)] transition-colors"
            onClick={() => setExpanded(expanded === llm.name ? null : llm.name)}
          >
            <span className={`w-2 h-2 rounded-full ${configured ? statusColor(llm.status) : "bg-[var(--inactive)]"}`} />
            <span className="text-xs">{llm.name}</span>
            {!configured && (
              <span className="text-[10px] text-[var(--inactive)]">●</span>
            )}
            <span className="text-xs text-[var(--fg-muted)] ml-auto">{configured ? statusLabel(llm.status) : "未配置"}</span>
          </div>
        );
      })}
      {expanded && (
        <div className="mt-2 p-2 bg-[var(--bg-card)] border border-[var(--border)] rounded text-xs space-y-1">
          <div>状态: {statusLabel(llms.find(l => l.name === expanded)?.status || "idle")}</div>
          <div>队列: {llms.find(l => l.name === expanded)?.queueDepth} 个任务</div>
          {llms.find(l => l.name === expanded)?.lastCall && (
            <div>最近: {llms.find(l => l.name === expanded)?.lastCall}</div>
          )}
          <div>错误: {llms.find(l => l.name === expanded)?.errorCount} 次</div>
          <div className="text-[var(--fg-muted)]">
            端点: {(() => {
              const n = expanded.toLowerCase();
              if (n.includes("chat")) return settings.chat_endpoint || "(未设置)";
              if (n.includes("director")) return settings.director_endpoint || "(未设置)";
              if (n.includes("state")) return settings.state_endpoint || "(未设置)";
              if (n.includes("write")) return settings.write_endpoint || "(未设置)";
              return "(未知)";
            })()}
          </div>
          <div className="text-[var(--fg-muted)]">
            模型: {(() => {
              const n = expanded.toLowerCase();
              if (n.includes("chat")) return settings.chat_model || "(未设置)";
              if (n.includes("director")) return settings.director_model || "(未设置)";
              if (n.includes("state")) return settings.state_model || "(未设置)";
              if (n.includes("write")) return settings.write_model || "(未设置)";
              return "(未知)";
            })()}
          </div>
        </div>
      )}
    </div>
  );
}

// --- Right Sidebar ---

export function RightSidebar({ characters, llms, worldLocation, settings }: {
  characters: Character[];
  llms: LLMStatus[];
  worldLocation: WorldLocation | null;
  settings: AppSettings;
}) {
  const { width, collapsed, setCollapsed, onMouseDown, containerRef } = useRightResizableSidebar(256, 200, 480);

  const statusColor = (s: LLMStatus["status"]) => {
    switch (s) {
      case "idle": return "bg-[var(--idle)]";
      case "working": return "bg-[var(--working)]";
      case "error": return "bg-[var(--error)]";
      case "degraded": return "bg-[var(--degraded)]";
      case "inactive": return "bg-[var(--inactive)]";
    }
  };

  if (collapsed) {
    const displayLocation = worldLocation;
    return (
      <div className="w-10 border-l border-[var(--border)] bg-[var(--bg-card)] flex flex-col items-center py-2 gap-2">
        <button
          onClick={() => setCollapsed(false)}
          className="text-[var(--fg-muted)] hover:text-[var(--fg)] text-lg transition-colors"
          title="展开"
        >
          ◀
        </button>
        <div className="text-[10px] text-[var(--fg-muted)]" style={{ writingMode: "vertical-rl" }}>
          {displayLocation ? `${displayLocation.realm}·${displayLocation.zone}·${displayLocation.scene}·${displayLocation.detail}` : "未连接"}
        </div>
        <div className="mt-auto flex flex-col items-center gap-2 pb-2">
          <div className="w-6 border-t border-[var(--border)]" />
          {llms.map((llm) => (
            <span key={llm.name} className={`w-2 h-2 rounded-full ${statusColor(llm.status)}`} title={`${llm.name}: ${llm.status}`} />
          ))}
        </div>
      </div>
    );
  }

  return (
    <div className="flex" ref={containerRef}>
      <div
        className="w-1 flex-shrink-0 cursor-col-resize bg-[var(--border)] hover:bg-[var(--accent)] transition-colors"
        onMouseDown={onMouseDown}
      />
      <aside className="border-l border-[var(--border)] bg-[var(--bg-card)] flex flex-col overflow-y-auto" style={{ width }}>
        <div className="flex items-center justify-end px-2 py-1 border-b border-[var(--border)]">
          <button
            onClick={() => setCollapsed(true)}
            className="text-[10px] text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors"
            title="折叠"
          >
            ▶
          </button>
        </div>
        <CollapsibleSection title="当前场景">
          <WorldPanel location={worldLocation} characters={characters} />
        </CollapsibleSection>
        <CollapsibleSection title="在场人物">
          <div className="space-y-1 text-xs">
            {characters.filter(c => c.active).map(c => (
              <div key={c.id}>{c.name} — {c.location} — {c.health}</div>
            ))}
          </div>
        </CollapsibleSection>
        <CollapsibleSection title="地图变更" defaultOpen={true}>
          <MapApprovalPanel />
        </CollapsibleSection>
        <CollapsibleSection title="长期记忆" defaultOpen={false}>
          <LongTermAuditPanel characters={characters} />
        </CollapsibleSection>
        <CollapsibleSection title="后台任务" className="mt-auto">
          <LLMStatusPanel llms={llms} settings={settings} />
        </CollapsibleSection>
        <JobQueuePanel />
      </aside>
    </div>
  );
}
