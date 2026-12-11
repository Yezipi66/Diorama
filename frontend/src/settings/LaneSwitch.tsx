import { useState } from "react";
import { toast } from "sonner";

import { saveSettings, type AppSettingsDto } from "../api";

/**
 * 一路模型的「启用」开关（2026-12-12）：导演、状态两页顶部各一个。
 *
 * 配置与启用分开：以前填了端点和模型就等于开着，想停一路只能删配置。关掉后
 * 连接配置原样保留，下次开始对话起生效。勾选即保存（整包回传，只改这一项）。
 */
export function LaneSwitch({
  settings,
  field,
  title,
  description,
  onSaved,
}: {
  settings: AppSettingsDto;
  field: "state_enabled" | "director_enabled";
  title: string;
  description: string;
  onSaved: () => void;
}) {
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const checked = settings[field] !== false;

  const toggle = async (next: boolean) => {
    setSaving(true);
    setError(null);
    try {
      await saveSettings({ ...settings, [field]: next });
      toast.success(next ? `已启用${title}。下次开始对话起生效。` : `已停用${title}。下次开始对话起生效。`);
      onSaved();
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="grid gap-1.5">
      <label className="flex items-start gap-2.5 rounded-md border p-3">
        <input
          type="checkbox"
          data-testid={`field-${field.replace("_", "-")}`}
          className="mt-0.5 size-4 shrink-0"
          checked={checked}
          disabled={saving}
          onChange={(event) => void toggle(event.target.checked)}
        />
        <span className="min-w-0">
          <span className="block text-sm">启用{title}</span>
          <span className="mt-0.5 block text-xs text-muted-foreground">{description}</span>
        </span>
      </label>
      {error ? (
        <p role="alert" className="text-xs text-destructive">
          {error}
        </p>
      ) : null}
    </div>
  );
}
