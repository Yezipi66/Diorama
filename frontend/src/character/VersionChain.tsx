import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { CardFieldChange, CardVersionView } from "./types";

/**
 * ⭐ The card's version chain: switch baseline, compare, roll back.
 *
 * "Set this version as the baseline" is implemented as a rollback, because that
 * is the only write the backend exposes: `rollback_card_version` appends a new
 * revision whose content is the target's, which is exactly what "this is now
 * the card" means. Naming it a baseline switch in the UI would hide that the
 * chain grows by one version, so the label says 设为基线 and the result line
 * reports the version the rollback actually wrote.
 *
 * The reason is asked for because a rollback is an operator action on somebody's
 * long-term model, and a version chain with unexplained entries is a chain
 * nobody can read. The refusal is shown as the refusal it is — not as a failure
 * of the app, and not as a silent no-op.
 */
export function VersionChain({ characterId }: { characterId: string }) {
  const [history, setHistory] = useState<CardVersionView[]>([]);
  const [selected, setSelected] = useState<number | null>(null);
  const [compareTo, setCompareTo] = useState<CardFieldChange[] | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      const h = await invoke<CardVersionView[]>("get_card_history", { characterId });
      const rows = h ?? [];
      setHistory(rows);
      // Default the dropdown to the head, so the panel is never showing an
      // empty selection that looks like a character with no history.
      setSelected((cur) => cur ?? rows.reduce<number | null>((m, v) => (m === null || v.version > m ? v.version : m), null));
    } catch (e) {
      setError(String(e));
    }
  }, [characterId]);

  useEffect(() => { setSelected(null); setCompareTo(null); setNotice(null); void load(); }, [load]);

  const head = history.reduce<CardVersionView | null>(
    (m, v) => (m === null || v.version > m.version ? v : m),
    null,
  );

  const compare = async () => {
    if (selected === null || head === null || selected === head.version) {
      setCompareTo(null);
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const diff = await invoke<CardFieldChange[]>("compare_card_versions", {
        characterId,
        from: selected,
        to: head.version,
      });
      setCompareTo(diff ?? []);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const setBaseline = async () => {
    if (selected === null || head === null) return;
    if (selected === head.version) {
      setNotice("已经是当前基线");
      return;
    }
    const reason = window.prompt(
      `将 ${characterId} 的基线切到 v${selected}？请说明原因（会记录在版本历史里）：`,
    );
    if (reason === null) return;
    setBusy(true);
    setError(null);
    try {
      const result = await invoke<string>("rollback_card_version", {
        characterId,
        targetVersion: selected,
        reason,
      });
      setNotice(result);
      setCompareTo(null);
      await load();
    } catch (e) {
      setNotice(`切换被拒绝: ${e}`);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="text-xs space-y-2">
      <div className="flex items-center gap-2">
        <select
          value={selected ?? ""}
          onChange={(e) => {
            setSelected(e.target.value === "" ? null : Number(e.target.value));
            setCompareTo(null);
            setNotice(null);
          }}
          className="flex-1 bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-2 py-1 text-xs focus:outline-none focus:border-[var(--accent)]"
        >
          {history.length === 0 && <option value="">（无版本）</option>}
          {[...history].reverse().map((v) => (
            <option key={v.version} value={v.version}>
              v{v.version}
              {v.version === head?.version ? " · 生效中" : ""}
              {v.reason ? ` · ${v.reason.slice(0, 24)}` : ""}
            </option>
          ))}
        </select>
        <button
          onClick={compare}
          disabled={busy || selected === null || selected === head?.version}
          className="px-2 py-1 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-[10px] transition-colors disabled:opacity-50"
        >
          对比
        </button>
        <button
          onClick={setBaseline}
          disabled={busy || selected === null}
          className="px-2 py-1 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-[10px] transition-colors disabled:opacity-50"
        >
          设为基线
        </button>
      </div>

      {error && <div className="text-[var(--error)] break-words">读取失败: {error}</div>}
      {notice && <div className="text-[var(--fg-muted)] break-words">{notice}</div>}

      {compareTo !== null && (
        compareTo.length === 0 ? (
          <div className="text-[var(--fg-muted)]">两版之间没有字段差异</div>
        ) : (
          <div className="space-y-1">
            <div className="text-[var(--fg-muted)]">
              v{selected} → v{head?.version} 的字段差异
            </div>
            {compareTo.map((c) => (
              <div key={c.field} className="break-words">
                <span className="text-[var(--fg-muted)]">{c.field}</span>:{" "}
                <span className="line-through opacity-60">{c.before ?? "—"}</span>{" "}
                <span>→</span> <span>{c.after ?? "—"}</span>
              </div>
            ))}
          </div>
        )
      )}

      {history.length > 0 && (
        <details className="text-[var(--fg-muted)]">
          <summary className="cursor-pointer hover:text-[var(--fg)]">全部版本（{history.length}）</summary>
          <div className="mt-1 space-y-1">
            {[...history].reverse().map((v) => (
              <div key={v.version} className="py-0.5 border-b border-[var(--edge-border)]">
                <div className="flex justify-between">
                  <span>
                    v{v.version}
                    {v.is_head && <span className="text-[var(--accent)]"> · 生效中</span>}
                  </span>
                  <span className="text-[10px]">
                    {v.changes.length} 处变更
                  </span>
                </div>
                {v.reason && <div className="text-[10px] break-words">{v.reason}</div>}
              </div>
            ))}
          </div>
        </details>
      )}
    </div>
  );
}
