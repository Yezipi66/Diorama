import { Field } from "../../components/Field";
import type { AppSettings } from "../useSettingsForm";

// ⭐ Bilingual-ready: theme, font, chat style, and world name settings
export function InterfaceTab({ settings, update }: {
  settings: AppSettings;
  update: (key: keyof AppSettings, value: string | number | boolean | null) => void;
}) {
  return (
    <>
      <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
        <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">世界名</h3>
        <p className="text-xs text-[var(--fg-muted)] mb-3">显示在顶栏。留空则不显示。</p>
        <Field
          label="世界名"
          value={settings.world_name}
          onChange={(v: string) => update("world_name", v)}
          placeholder="云隐剑冢"
        />
      </section>

      <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
        <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">主题</h3>
        <div className="space-y-2">
          {[
            { value: "dark", label: "深色" },
            { value: "light", label: "浅色" },
            { value: "system", label: "跟随系统" },
          ].map((opt) => (
            <label key={opt.value} className="flex items-center gap-2 cursor-pointer">
              <input
                type="radio"
                name="theme"
                value={opt.value}
                checked={settings.theme === opt.value}
                onChange={(e) => update("theme", e.target.value)}
                className="rounded"
              />
              <span className="text-sm">{opt.label}</span>
            </label>
          ))}
        </div>
      </section>

      <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
        <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">字体大小</h3>
        <div className="space-y-2">
          {[
            { value: "sm", label: "小" },
            { value: "base", label: "标准" },
            { value: "lg", label: "大" },
          ].map((opt) => (
            <label key={opt.value} className="flex items-center gap-2 cursor-pointer">
              <input
                type="radio"
                name="font_size"
                value={opt.value}
                checked={settings.font_size === opt.value}
                onChange={(e) => update("font_size", e.target.value)}
                className="rounded"
              />
              <span className="text-sm">{opt.label}</span>
            </label>
          ))}
        </div>
      </section>

      <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
        <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">聊天风格</h3>
        <div className="space-y-2">
          {[
            { value: "flat", label: "平铺" },
            { value: "bubbles", label: "气泡" },
            { value: "document", label: "文档" },
          ].map((opt) => (
            <label key={opt.value} className="flex items-center gap-2 cursor-pointer">
              <input
                type="radio"
                name="chat_style"
                value={opt.value}
                checked={settings.chat_style === opt.value}
                onChange={(e) => update("chat_style", e.target.value)}
                className="rounded"
              />
              <span className="text-sm">{opt.label}</span>
            </label>
          ))}
        </div>
      </section>
    </>
  );
}
