import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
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
 * Polled rather than pushed because the only notification available is the same
 * one-second world poll the rest of the UI already runs; a counter that only
 * updates on a page reload would be a counter nobody trusts.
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
        invoke<DivergenceCount[]>("get_divergence_counts"),
        invoke<{ divergence_threshold?: number }>("get_settings"),
      ]);
      setCounts(rows ?? []);
      setThreshold(settings?.divergence_threshold ?? null);
    } catch {
      // No session, or the store is closed. The previous numbers stay on
      // screen: they were true when they were read, and blanking them on a
      // transient failure would make a working counter look broken.
    }
  }, []);

  useEffect(() => {
    void refresh();
    const interval = setInterval(() => void refresh(), 1000);
    return () => clearInterval(interval);
  }, [refresh]);

  const out = new Map<string, number>();
  for (const row of counts) {
    if (row.character === characterId) out.set(row.field, row.count);
  }
  return { counts: out, threshold };
}
