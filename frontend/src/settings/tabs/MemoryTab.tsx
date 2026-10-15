import { Field } from "../../components/Field";
import type { AppSettings } from "../useSettingsForm";

interface MemoryTabProps {
  settings: AppSettings;
  update: (key: keyof AppSettings, value: string | number | boolean | null) => void;
}

export function MemoryTab({ settings, update }: MemoryTabProps) {
  return (
    <>
      <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
        <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">检索</h3>
        <div className="space-y-3">
          <Field label="检索阈值" value={settings.retrieval_threshold} onChange={(v: string) => update("retrieval_threshold", parseFloat(v) || 0)} type="number" step="0.05" />
          <Field label="冷却期（轮）" value={settings.cooldown_turns} onChange={(v: string) => update("cooldown_turns", parseInt(v) || 0)} type="number" />
        </div>
      </section>

      <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
        <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">显示</h3>
        <div className="flex items-center gap-2">
          <input type="checkbox" checked={settings.show_attribution} onChange={(e) => update("show_attribution", e.target.checked)} className="rounded" />
          <label className="text-xs text-[var(--fg-muted)]">显示归因</label>
        </div>
      </section>

      {/* Long-term evolution */}
      <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
        <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">长期记忆策略</h3>
        <div className="space-y-3">
          <Field
            label="偏离阈值（轮）"
            value={settings.divergence_threshold}
            onChange={(v: string) => update("divergence_threshold", Math.max(1, parseInt(v) || 1))}
            placeholder="10"
            type="number"
          />
          <p className="text-xs text-[var(--fg-muted)] leading-relaxed">
            角色某个字段连续偏离角色卡基线多少轮后触发长期评估。最小为 1。
          </p>
          <Field
            label="角色定位解锁轮次（轮）"
            value={settings.role_anchor_unlock_turn}
            onChange={(v: string) => update("role_anchor_unlock_turn", Math.max(0, parseInt(v) || 0))}
            placeholder="50"
            type="number"
          />
          <p className="text-xs text-[var(--fg-muted)] leading-relaxed">
            第几轮后角色可以写下自己的角色定位。填 0 表示从第一轮就开放。
          </p>
        </div>
      </section>
    </>
  );
}
