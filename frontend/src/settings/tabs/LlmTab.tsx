import { Field } from "../../components/Field";
import type { AppSettings } from "../useSettingsForm";

interface LlmTabProps {
  settings: AppSettings;
  update: (key: keyof AppSettings, value: string | number | boolean | null) => void;
}

export function LlmTab({ settings, update }: LlmTabProps) {
  return (
    <>
      {/* Chat LLM */}
      <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
        <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">Chat LLM</h3>
        <div className="space-y-3">
          <Field label="接口地址" value={settings.chat_endpoint} onChange={(v: string) => update("chat_endpoint", v)} placeholder="https://api.openai.com/v1/chat/completions" />
          <Field label="模型" value={settings.chat_model} onChange={(v: string) => update("chat_model", v)} placeholder="gpt-4o" />
          <Field label="API 密钥" value={settings.chat_api_key} onChange={(v: string) => update("chat_api_key", v)} placeholder="sk-..." password />
          <Field label="超时时间（秒）" value={settings.chat_timeout_secs} onChange={(v: string) => update("chat_timeout_secs", v === "" ? null : parseInt(v))} placeholder="120" type="number" />
          <div className="flex items-center gap-2">
            <input type="checkbox" checked={settings.chat_thinking} onChange={(e) => update("chat_thinking", e.target.checked)} className="rounded" />
            <label className="text-xs text-[var(--fg-muted)]">启用思考模式</label>
          </div>
        </div>
      </section>

      {/* Write LLM */}
      <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
        <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">Write LLM</h3>
        <div className="space-y-3">
          <Field label="接口地址" value={settings.write_endpoint} onChange={(v: string) => update("write_endpoint", v)} placeholder="https://api.openai.com/v1/chat/completions" />
          <Field label="模型" value={settings.write_model} onChange={(v: string) => update("write_model", v)} placeholder="gpt-4o" />
          <Field label="API 密钥" value={settings.write_api_key} onChange={(v: string) => update("write_api_key", v)} placeholder="sk-..." password />
          <Field label="超时时间（秒）" value={settings.write_timeout_secs} onChange={(v: string) => update("write_timeout_secs", v === "" ? null : parseInt(v))} placeholder="(default)" type="number" />
        </div>
      </section>

      {/* Director LLM */}
      <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
        <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">Director LLM</h3>
        <div className="space-y-3">
          <Field label="接口地址" value={settings.director_endpoint} onChange={(v: string) => update("director_endpoint", v)} placeholder="https://api.openai.com/v1/chat/completions" />
          <Field label="模型" value={settings.director_model} onChange={(v: string) => update("director_model", v)} placeholder="gpt-4o" />
          <Field label="API 密钥" value={settings.director_api_key} onChange={(v: string) => update("director_api_key", v)} placeholder="sk-..." password />
          <Field label="超时时间（秒）" value={settings.director_timeout_secs} onChange={(v: string) => update("director_timeout_secs", v === "" ? null : parseInt(v))} placeholder="(default)" type="number" />
          <Field label="最大重试次数" value={settings.director_max_retries} onChange={(v: string) => update("director_max_retries", parseInt(v) || 0)} type="number" />
          <Field label="重试延迟（毫秒）" value={settings.director_retry_delay_ms} onChange={(v: string) => update("director_retry_delay_ms", parseInt(v) || 0)} type="number" />
        </div>
      </section>

      {/* State LLM */}
      <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
        <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">State LLM</h3>
        <div className="space-y-3">
          <Field label="接口地址" value={settings.state_endpoint} onChange={(v: string) => update("state_endpoint", v)} placeholder="https://api.openai.com/v1/chat/completions" />
          <Field label="模型" value={settings.state_model} onChange={(v: string) => update("state_model", v)} placeholder="gpt-4o" />
          <Field label="API 密钥" value={settings.state_api_key} onChange={(v: string) => update("state_api_key", v)} placeholder="sk-..." password />
          <Field label="超时时间（秒）" value={settings.state_timeout_secs} onChange={(v: string) => update("state_timeout_secs", v === "" ? null : parseInt(v))} placeholder="(default)" type="number" />
          <Field label="最大重试次数" value={settings.state_max_retries} onChange={(v: string) => update("state_max_retries", parseInt(v) || 0)} type="number" />
          <Field label="重试延迟（毫秒）" value={settings.state_retry_delay_ms} onChange={(v: string) => update("state_retry_delay_ms", parseInt(v) || 0)} type="number" />
        </div>
      </section>
    </>
  );
}
