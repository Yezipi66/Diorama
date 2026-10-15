import { Field } from "../../components/Field";
import type { AppSettings } from "../useSettingsForm";

interface TurnsTabProps {
  settings: AppSettings;
  update: (key: keyof AppSettings, value: string | number | boolean | null) => void;
}

export function TurnsTab({ settings, update }: TurnsTabProps) {
  return (
    <>
      <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
        <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">轮次窗口</h3>
        <div className="space-y-3">
          <Field label="用户轮次窗口" value={settings.user_turn_window} onChange={(v: string) => update("user_turn_window", parseInt(v) || 0)} type="number" />
          <Field label="角色轮次窗口" value={settings.char_turn_window} onChange={(v: string) => update("char_turn_window", parseInt(v) || 0)} type="number" />
        </div>
      </section>

      <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
        <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">回复顺序</h3>
        <div className="space-y-2">
          {[
            { value: "natural", label: "自然顺序" },
            { value: "list", label: "列表顺序" },
            { value: "auto", label: "自动选择" },
          ].map((opt) => (
            <label key={opt.value} className="flex items-center gap-2 cursor-pointer">
              <input
                type="radio"
                name="reply_order"
                value={opt.value}
                checked={settings.reply_order === opt.value}
                onChange={(e) => update("reply_order", e.target.value)}
                className="rounded"
              />
              <span className="text-sm">{opt.label}</span>
            </label>
          ))}
        </div>
      </section>

      {/* Tool Budget */}
      <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
        <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">工具预算</h3>
        <div className="space-y-3">
          <Field label="最大工具迭代次数" value={settings.max_tool_iterations} onChange={(v: string) => update("max_tool_iterations", parseInt(v) || 0)} type="number" />
          <p className="text-xs text-[var(--fg-muted)] leading-relaxed">
            单个回答中工具协议最多尝试几轮
          </p>
          <Field label="每次迭代最大工具调用数" value={settings.max_tool_calls_per_iteration} onChange={(v: string) => update("max_tool_calls_per_iteration", parseInt(v) || 0)} type="number" />
          <p className="text-xs text-[var(--fg-muted)] leading-relaxed">
            每轮工具协议最多并行调用几个工具
          </p>
        </div>
      </section>

      {/* Multi-Char */}
      <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
        <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">多角色</h3>
        <div className="space-y-3">
          <Field label="角色上限" value={settings.hard_cap} onChange={(v: string) => update("hard_cap", parseInt(v) || 0)} type="number" />
          <p className="text-xs text-[var(--fg-muted)] leading-relaxed">
            同场最多几个角色同时在场
          </p>
          <Field label="衰减因子" value={settings.decay_factor} onChange={(v: string) => update("decay_factor", parseFloat(v) || 0)} type="number" step="0.1" />
          <p className="text-xs text-[var(--fg-muted)] leading-relaxed">
            角色连续未发言多少轮后权重衰减（0-1）
          </p>
        </div>
      </section>
    </>
  );
}
