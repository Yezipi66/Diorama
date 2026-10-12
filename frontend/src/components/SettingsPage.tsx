import { useState, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Field } from "./Field";

interface AppSettings {
  chat_api_key: string;
  write_api_key: string;
  director_api_key: string;
  state_api_key: string;
  chat_endpoint: string;
  chat_model: string;
  write_endpoint: string;
  write_model: string;
  director_endpoint: string;
  director_model: string;
  state_endpoint: string;
  state_model: string;
  chat_timeout_secs: number | null;
  write_timeout_secs: number | null;
  director_timeout_secs: number | null;
  state_timeout_secs: number | null;
  director_max_retries: number;
  state_max_retries: number;
  director_retry_delay_ms: number;
  state_retry_delay_ms: number;
  chat_thinking: boolean;
  max_tool_iterations: number;
  max_tool_calls_per_iteration: number;
  hard_cap: number;
  decay_factor: number;
  divergence_threshold: number;
  role_anchor_unlock_turn: number;
}

const defaultSettings: AppSettings = {
  chat_api_key: "",
  write_api_key: "",
  director_api_key: "",
  state_api_key: "",
  chat_endpoint: "",
  chat_model: "",
  write_endpoint: "",
  write_model: "",
  director_endpoint: "",
  director_model: "",
  state_endpoint: "",
  state_model: "",
  chat_timeout_secs: 120,
  write_timeout_secs: null,
  director_timeout_secs: null,
  state_timeout_secs: null,
  director_max_retries: 3,
  state_max_retries: 3,
  director_retry_delay_ms: 500,
  state_retry_delay_ms: 500,
  chat_thinking: false,
  max_tool_iterations: 3,
  max_tool_calls_per_iteration: 4,
  hard_cap: 8,
  decay_factor: 0.7,
  divergence_threshold: 10,
  role_anchor_unlock_turn: 50,
};

export function SettingsPage({ onClose, onSave }: {
  onClose: () => void;
  onSave: (settings: AppSettings) => void;
}) {
  const [settings, setSettings] = useState<AppSettings>(defaultSettings);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    invoke<AppSettings>("get_settings").then((s) => {
      setSettings(s);
      setLoading(false);
    }).catch(() => setLoading(false));
  }, []);

  const update = (key: keyof AppSettings, value: string | number | boolean | null) => {
    setSettings(prev => ({ ...prev, [key]: value }));
  };

  const handleSave = () => {
    onSave(settings);
    onClose();
  };

  if (loading) {
    return (
      <div className="fixed inset-0 bg-[var(--bg)] z-50 flex items-center justify-center">
        <span className="text-[var(--fg-muted)]">加载中…</span>
      </div>
    );
  }

  return (
    <div className="fixed inset-0 bg-[var(--bg)] z-50 overflow-y-auto">
      <div className="max-w-3xl mx-auto py-8 px-4">
        <div className="flex items-center justify-between mb-6">
          <h2 className="text-xl font-bold text-[var(--accent)]">设置</h2>
          <button
            onClick={onClose}
            className="px-3 py-1 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-sm transition-colors"
          >
            关闭
          </button>
        </div>

        <div className="space-y-6">
          {/* Chat LLM */}
          <section>
            <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">Chat LLM</h3>
            <div className="space-y-3">
              <Field label="Endpoint" value={settings.chat_endpoint} onChange={(v) => update("chat_endpoint", v)} placeholder="https://api.openai.com/v1/chat/completions" />
              <Field label="Model" value={settings.chat_model} onChange={(v) => update("chat_model", v)} placeholder="gpt-4o" />
              <Field label="API Key" value={settings.chat_api_key} onChange={(v) => update("chat_api_key", v)} placeholder="sk-..." password />
              <Field label="Timeout (secs)" value={settings.chat_timeout_secs} onChange={(v) => update("chat_timeout_secs", v === "" ? null : parseInt(v))} placeholder="120" type="number" />
              <div className="flex items-center gap-2">
                <input type="checkbox" checked={settings.chat_thinking} onChange={(e) => update("chat_thinking", e.target.checked)} className="rounded" />
                <label className="text-xs text-[var(--fg-muted)]">启用思考模式 (chat_thinking)</label>
              </div>
            </div>
          </section>

          {/* Write LLM */}
          <section>
            <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">Write LLM</h3>
            <div className="space-y-3">
              <Field label="Endpoint" value={settings.write_endpoint} onChange={(v) => update("write_endpoint", v)} placeholder="https://api.openai.com/v1/chat/completions" />
              <Field label="Model" value={settings.write_model} onChange={(v) => update("write_model", v)} placeholder="gpt-4o" />
              <Field label="API Key" value={settings.write_api_key} onChange={(v) => update("write_api_key", v)} placeholder="sk-..." password />
              <Field label="Timeout (secs)" value={settings.write_timeout_secs} onChange={(v) => update("write_timeout_secs", v === "" ? null : parseInt(v))} placeholder="(default)" type="number" />
            </div>
          </section>

          {/* Director LLM */}
          <section>
            <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">Director LLM</h3>
            <div className="space-y-3">
              <Field label="Endpoint" value={settings.director_endpoint} onChange={(v) => update("director_endpoint", v)} placeholder="https://api.openai.com/v1/chat/completions" />
              <Field label="Model" value={settings.director_model} onChange={(v) => update("director_model", v)} placeholder="gpt-4o" />
              <Field label="API Key" value={settings.director_api_key} onChange={(v) => update("director_api_key", v)} placeholder="sk-..." password />
              <Field label="Timeout (secs)" value={settings.director_timeout_secs} onChange={(v) => update("director_timeout_secs", v === "" ? null : parseInt(v))} placeholder="(default)" type="number" />
              <Field label="Max Retries" value={settings.director_max_retries} onChange={(v) => update("director_max_retries", parseInt(v) || 0)} type="number" />
              <Field label="Retry Delay (ms)" value={settings.director_retry_delay_ms} onChange={(v) => update("director_retry_delay_ms", parseInt(v) || 0)} type="number" />
            </div>
          </section>

          {/* State LLM */}
          <section>
            <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">State LLM</h3>
            <div className="space-y-3">
              <Field label="Endpoint" value={settings.state_endpoint} onChange={(v) => update("state_endpoint", v)} placeholder="https://api.openai.com/v1/chat/completions" />
              <Field label="Model" value={settings.state_model} onChange={(v) => update("state_model", v)} placeholder="gpt-4o" />
              <Field label="API Key" value={settings.state_api_key} onChange={(v) => update("state_api_key", v)} placeholder="sk-..." password />
              <Field label="Timeout (secs)" value={settings.state_timeout_secs} onChange={(v) => update("state_timeout_secs", v === "" ? null : parseInt(v))} placeholder="(default)" type="number" />
              <Field label="Max Retries" value={settings.state_max_retries} onChange={(v) => update("state_max_retries", parseInt(v) || 0)} type="number" />
              <Field label="Retry Delay (ms)" value={settings.state_retry_delay_ms} onChange={(v) => update("state_retry_delay_ms", parseInt(v) || 0)} type="number" />
            </div>
          </section>

          {/* Tool Budget */}
          <section>
            <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">工具预算 (Tool Budget)</h3>
            <div className="space-y-3">
              <Field label="Max Tool Iterations" value={settings.max_tool_iterations} onChange={(v) => update("max_tool_iterations", parseInt(v) || 0)} type="number" />
              <Field label="Max Tool Calls / Iteration" value={settings.max_tool_calls_per_iteration} onChange={(v) => update("max_tool_calls_per_iteration", parseInt(v) || 0)} type="number" />
            </div>
          </section>

          {/* Long-term evolution */}
          <section>
            <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">长期演化 (Long-term)</h3>
            <div className="space-y-3">
              <Field
                label="偏离阈值 Divergence Threshold (轮)"
                value={settings.divergence_threshold}
                onChange={(v) => update("divergence_threshold", Math.max(1, parseInt(v) || 1))}
                placeholder="10"
                type="number"
              />
              <p className="text-xs text-[var(--fg-muted)] leading-relaxed">
                一个角色的某个字段连续偏离角色卡基线多少轮后，触发一次 State LLM 长期评估。
                最小为 1：轮换掉一只是时钟，不是阈值。修改后下次启动生效。
              </p>
              <Field
                label="角色定位解锁轮 Role Anchor Unlock (轮)"
                value={settings.role_anchor_unlock_turn}
                onChange={(v) => update("role_anchor_unlock_turn", Math.max(0, parseInt(v) || 0))}
                placeholder="50"
                type="number"
              />
              <p className="text-xs text-[var(--fg-muted)] leading-relaxed">
                第几轮之后，角色才可以自己写下它在这个故事里扮演的角色
                （妖修 / 寻人者 / 债主）。此前这个工具根本不提供给模型。
                填 0 表示从第一轮就开放。修改后下次启动生效。
              </p>
            </div>
          </section>

          {/* Multi-char */}
          <section>
            <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">多角色 (Multi-Char)</h3>
            <div className="space-y-3">
              <Field label="Hard Cap" value={settings.hard_cap} onChange={(v) => update("hard_cap", parseInt(v) || 0)} type="number" />
              <Field label="Decay Factor" value={settings.decay_factor} onChange={(v) => update("decay_factor", parseFloat(v) || 0)} type="number" step="0.1" />
            </div>
          </section>
        </div>

        <div className="mt-8 flex gap-3">
          <button
            onClick={handleSave}
            className="px-4 py-2 bg-[var(--accent)] text-[var(--bg)] rounded font-medium hover:bg-[var(--accent-dim)] transition-colors"
          >
            保存
          </button>
          <button
            onClick={onClose}
            className="px-4 py-2 bg-[var(--bg-hover)] hover:bg-[var(--border)] rounded transition-colors"
          >
            取消
          </button>
        </div>
      </div>
    </div>
  );
}
