import { DivergenceView } from "./useDivergence";

/**
 * ⭐ The `a / b` badge that rides in the corner of a field's box.
 *
 * It lives inside the field rather than in a panel of its own because a field
 * and its drift are one fact: the number is only meaningful next to the thing
 * that drifted, and a separate list of counters is a list the reader has to
 * match back up by name.
 *
 * `a` is the observed streak, `b` the runtime's threshold. A field with no
 * observed streak shows a dash rather than `0/10`, because "never observed" and
 * "observed and came back" are different facts and `0/10` reads as the second.
 * A field nobody observes shows a dash too, with no denominator — there is no
 * `b` to print.
 *
 * The colour turns once the streak reaches the threshold, and only then: the
 * threshold is the moment the scheduler will act, so a number below it is
 * information and a number at it is a warning.
 */
export function DivergenceBadge({
  counterKey,
  view,
}: {
  counterKey: string | null;
  view: DivergenceView;
}) {
  if (!counterKey) {
    return <span className="text-[10px] text-[var(--inactive)]">—</span>;
  }
  const observed = view.counts.get(counterKey);
  if (observed === undefined) {
    return <span className="text-[10px] text-[var(--inactive)]">—</span>;
  }
  const threshold = view.threshold;
  if (threshold === null) {
    // The streak is real; only the denominator is not yet. Showing `a / ?`
    // would be a guess about a number the runtime owns.
    return <span className="text-[10px] text-[var(--fg-muted)]">{observed} / ?</span>;
  }
  const due = observed >= threshold;
  return (
    <span
      className={`text-[10px] tabular-nums ${due ? "text-[var(--warning)]" : "text-[var(--fg-muted)] opacity-60"}`}
      title={`连续偏离 ${observed} 轮 / 阈值 ${threshold}`}
    >
      {observed} / {threshold}
    </span>
  );
}
