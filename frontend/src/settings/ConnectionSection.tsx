import { useEffect, useState } from "react";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { Label } from "../components/ui/label";
import { saveSettings, type AppSettingsDto } from "../api";
import { APPLIES_NEXT_HINT } from "./sessionLabels";

/**
 * 连接与模型页的编辑区：五路的接口地址、模型名、超时。
 *
 * 这三项在 DTO / 后端链路里都已生效（endpoint + model + 密钥齐全才注册该路），
 * 但此前界面没有控件，只能手改 env.conf。这里把它们收进一张表：
 * 一路一行，端到端改完一起保存（整包回传，见 AppSettingsDto 的注释）。
 *
 * 密钥不在这里：它有自己的「清除」语义和二次确认，留在 KeySection。
 */

type TextField = "endpoint" | "model";

const LANES: ReadonlyArray<{
  label: string;
  endpoint: keyof AppSettingsDto;
  model: keyof AppSettingsDto;
  timeout: keyof AppSettingsDto;
}> = [
  { label: "对话", endpoint: "chat_endpoint", model: "chat_model", timeout: "chat_timeout_secs" },
  { label: "写入", endpoint: "write_endpoint", model: "write_model", timeout: "write_timeout_secs" },
  {
    label: "导演",
    endpoint: "director_endpoint",
    model: "director_model",
    timeout: "director_timeout_secs",
  },
  { label: "状态", endpoint: "state_endpoint", model: "state_model", timeout: "state_timeout_secs" },
  { label: "角色卡", endpoint: "card_endpoint", model: "card_model", timeout: "card_timeout_secs" },
];

type Draft = {
  endpoint: string;
  model: string;
  timeout: string;
};

function draftFrom(settings: AppSettingsDto): Record<string, Draft> {
  const out: Record<string, Draft> = {};
  for (const lane of LANES) {
    out[lane.label] = {
      endpoint: String(settings[lane.endpoint] ?? ""),
      model: String(settings[lane.model] ?? ""),
      timeout:
        settings[lane.timeout] === null || settings[lane.timeout] === undefined
          ? ""
          : String(settings[lane.timeout]),
    };
  }
  return out;
}

export interface ConnectionSectionProps {
  settings: AppSettingsDto | null;
  onSaved: () => void;
}

export function ConnectionSection({ settings, onSaved }: ConnectionSectionProps) {
  const [drafts, setDrafts] = useState<Record<string, Draft>>({});
  const [dirty, setDirty] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!settings) return;
    setDrafts(draftFrom(settings));
    setDirty(false);
  }, [settings]);

  const change = (lane: string, field: keyof Draft, value: string) => {
    setDrafts((prev) => ({ ...prev, [lane]: { ...prev[lane], [field]: value } }));
    setDirty(true);
  };

  const save = async () => {
    if (!settings) return;
    setSaving(true);
    setError(null);
    try {
      const next: AppSettingsDto = { ...settings };
      for (const lane of LANES) {
        const d = drafts[lane.label];
        if (!d) continue;
        (next[lane.endpoint] as string) = d.endpoint;
        (next[lane.model] as string) = d.model;
        const timeout = d.timeout.trim();
        (next[lane.timeout] as number | null) =
          timeout === "" ? null : Number.parseInt(timeout, 10);
      }
      await saveSettings(next);
      setDirty(false);
      onSaved();
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  };

  const invalid = LANES.some((lane) => {
    const d = drafts[lane.label];
    if (!d) return false;
    const t = d.timeout.trim();
    return t !== "" && (!Number.isFinite(Number(t)) || Number(t) <= 0);
  });

  return (
    <section data-slot="settings-connections" className="space-y-4">
      <div>
        <h3 className="text-sm font-medium">五路连接配置</h3>
        <p className="mt-1 text-xs text-muted-foreground">
          接口地址、模型名与超时按路独立配置；某一路缺接口地址或模型名时不会启用。
        </p>
      </div>

      <div className="space-y-3">
        {LANES.map((lane) => {
          const d = drafts[lane.label];
          return (
            <div
              key={lane.label}
              className="grid grid-cols-[64px_minmax(0,1.4fr)_minmax(0,1fr)_76px] items-end gap-2 rounded-lg border border-border/60 p-3"
            >
              <div className="pb-1 text-xs text-muted-foreground">{lane.label}</div>
              <div className="space-y-1">
                <Label className="text-[10px] text-muted-foreground">接口地址</Label>
                <Input
                  aria-label={`${lane.label}接口地址`}
                  value={d?.endpoint ?? ""}
                  onChange={(e) => change(lane.label, "endpoint" as TextField, e.target.value)}
                  placeholder="https://…/v1"
                  className="h-8 text-xs"
                />
              </div>
              <div className="space-y-1">
                <Label className="text-[10px] text-muted-foreground">模型名</Label>
                <Input
                  aria-label={`${lane.label}模型名`}
                  value={d?.model ?? ""}
                  onChange={(e) => change(lane.label, "model", e.target.value)}
                  className="h-8 text-xs"
                />
              </div>
              <div className="space-y-1">
                <Label className="text-[10px] text-muted-foreground">超时（秒）</Label>
                <Input
                  aria-label={`${lane.label}超时`}
                  value={d?.timeout ?? ""}
                  onChange={(e) => change(lane.label, "timeout", e.target.value)}
                  inputMode="numeric"
                  placeholder="默认"
                  className="h-8 text-xs"
                />
              </div>
            </div>
          );
        })}
      </div>

      {error ? (
        <p role="alert" className="text-xs text-destructive">
          {error}
        </p>
      ) : null}

      <div className="flex items-center gap-3">
        <Button type="button" size="sm" onClick={() => void save()} disabled={!dirty || saving || invalid}>
          {saving ? "保存中…" : "保存连接配置"}
        </Button>
        <span className="text-[11px] text-muted-foreground">{APPLIES_NEXT_HINT}</span>
      </div>
    </section>
  );
}
