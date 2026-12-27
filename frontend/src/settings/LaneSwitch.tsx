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
  label,
  defaultOn = true,
  disabled = false,
  effect = "下次开始对话起生效。",
}: {
  settings: AppSettingsDto;
  field:
    | "state_enabled"
    | "director_enabled"
    | "as_triggers_reply"
    | "tts_autoplay"
    | "note_slot_enabled"
    | "retract_on_delete"
    | "retract_positions";
  title: string;
  description: string;
  onSaved: () => void;
  /** 勾选框旁的字；缺省为「启用{title}」。 */
  label?: string;
  /** 缺键时算开还是关；一路模型的启用开关缺键为开。 */
  defaultOn?: boolean;
  /** 不可用（例如上一级开关关着）。 */
  disabled?: boolean;
  /** 保存成功提示的后半句；缺省为「下次开始对话起生效。」 */
  effect?: string;
}) {
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const checked = defaultOn ? settings[field] !== false : settings[field] === true;

  const toggle = async (next: boolean) => {
    setSaving(true);
    setError(null);
    try {
      await saveSettings({ ...settings, [field]: next });
      toast.success(
        label
          ? `${next ? "已开启" : "已关闭"}「${label}」。${effect}`
          : next
            ? `已启用${title}。${effect}`
            : `已停用${title}。${effect}`,
      );
      onSaved();
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="grid gap-1.5">
      <label
        className={
          disabled
            ? "flex items-start gap-2.5 rounded-md border p-3 opacity-60"
            : "flex items-start gap-2.5 rounded-md border p-3"
        }
        aria-disabled={disabled || undefined}
      >
        <input
          type="checkbox"
          data-testid={`field-${field.replace(/_/g, "-")}`}
          className="mt-0.5 size-4 shrink-0"
          checked={checked}
          disabled={saving || disabled}
          onChange={(event) => void toggle(event.target.checked)}
        />
        <span className="min-w-0">
          <span className="block text-sm">{label ?? `启用${title}`}</span>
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
