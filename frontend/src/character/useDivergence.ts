import { useCallback, useState } from "react";
import { getDivergenceCounts, getSettings } from "../api";
import { useEventDrivenRefresh } from "../hooks/useEventDrivenRefresh";
import { DivergenceCount } from "./types";

/**
 * ⭐ How far each of this character's fields has drifted from its baseline,
 * as `observed / threshold`.
 *
 * The number comes from `get_divergence_counts` and the threshold from the
 * settings the runtime itself uses. Neither is computed here: a counter the UI
 * derives is a second opinion about the runtime's own state, and a second
 * opinion that disagrees is worse than no opinion. The threshold is read
 * because the backend's command does not carry it, and a `a/b` whose `b` was
 * invented would quietly disagree with the scheduler the moment the setting
 * changed.
 *
 * Refreshed rather than polled: `bg-job-outcome` fires when a queue job
 * resolves, which is exactly when a divergence count can change (a failed or
 * retried write job lands in the trigger ledger). The idle fallback keeps a
 * dropped event from leaving a stale counter on screen.
 */
export interface DivergenceView {
  /** Observed streak per counter key, for this character only. */
  counts: Map<string, number>;
  /** The runtime's own threshold, or null while it is unknown. */
  threshold: number | null;
}

export function useDivergenceCounts(characterId: string): DivergenceView {
  const [counts, setCounts] = useState<DivergenceCount[]>([]);
  const [threshold, setThreshold] = useState<number | null>(null);

  const refresh = useCallback(async () => {
    try {
      const [rows, settings] = await Promise.all([
        getDivergenceCounts() as Promise<DivergenceCount[]>,
        getSettings() as Promise<{ divergence_threshold?: number }>,
      ]);
      setCounts(rows ?? []);
      setThreshold(settings?.divergence_threshold ?? null);
    } catch {
      // No session, or the store is closed. The previous numbers stay on
      // screen: they were true when they were read, and blanking them on a
      // transient failure would make a working counter look broken.
    }
  }, []);

  useEventDrivenRefresh({
    event: "bg-job-outcome",
    idleMs: 15_000,
    onRefresh: refresh,
  });

  const out = new Map<string, number>();
  for (const row of counts) {
    if (row.character === characterId) out.set(row.field, row.count);
  }
  return { counts: out, threshold };
}
