import { useState, useEffect, useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Field } from "./Field";

// ─── Tab definitions ────────────────────────────────────────────────────────

const TABS = [
  { id: "llm", label: "LLM" },
  { id: "turns", label: "轮次" },
  { id: "prompt", label: "提示词" },
  { id: "memory", label: "记忆" },
  { id: "world", label: "世界" },
  { id: "ui", label: "界面" },
] as const;

type TabId = (typeof TABS)[number]["id"];

// ─── Settings model ─────────────────────────────────────────────────────────

interface AppSettings {
  // Chat LLM
  chat_api_key: string;
  chat_endpoint: string;
  chat_model: string;
  chat_timeout_secs: number | null;
  chat_thinking: boolean;
  // Write LLM
  write_api_key: string;
  write_endpoint: string;
  write_model: string;
  write_timeout_secs: number | null;
  // Director LLM
  director_api_key: string;
  director_endpoint: string;
  director_model: string;
  director_timeout_secs: number | null;
  director_max_retries: number;
  director_retry_delay_ms: number;
  // State LLM
  state_api_key: string;
  state_endpoint: string;
  state_model: string;
  state_timeout_secs: number | null;
  state_max_retries: number;
  state_retry_delay_ms: number;
  // Tool Budget
  max_tool_iterations: number;
  max_tool_calls_per_iteration: number;
  hard_cap: number;
  decay_factor: number;
  // Long-term evolution
  divergence_threshold: number;
  role_anchor_unlock_turn: number;
  // Turn windows (new)
  user_turn_window: number;
  char_turn_window: number;
  reply_order: string; // "natural" | "list" | "auto"
  // World name shown in the top bar; empty string = show nothing.
  world_name: string;
  // Memory (new)
  retrieval_threshold: number;
  cooldown_turns: number;
  show_attribution: boolean;
  // UI (new)
  theme: string; // "dark" | "light" | "system"
  font_size: string; // "sm" | "base" | "lg"
  chat_style: string; // "flat" | "bubbles" | "document"
}

const defaultSettings: AppSettings = {
  chat_api_key: "",
  chat_endpoint: "",
  chat_model: "",
  chat_timeout_secs: 120,
  chat_thinking: false,
  write_api_key: "",
  write_endpoint: "",
  write_model: "",
  write_timeout_secs: null,
  director_api_key: "",
  director_endpoint: "",
  director_model: "",
  director_timeout_secs: null,
  director_max_retries: 3,
  director_retry_delay_ms: 500,
  state_api_key: "",
  state_endpoint: "",
  state_model: "",
  state_timeout_secs: null,
  state_max_retries: 3,
  state_retry_delay_ms: 500,
  max_tool_iterations: 3,
  max_tool_calls_per_iteration: 4,
  hard_cap: 8,
  decay_factor: 0.7,
  divergence_threshold: 10,
  role_anchor_unlock_turn: 50,
  user_turn_window: 20,
  char_turn_window: 20,
  reply_order: "natural",
  world_name: "",
  retrieval_threshold: 0.7,
  cooldown_turns: 5,
  show_attribution: true,
  theme: "dark",
  font_size: "base",
  chat_style: "bubbles",
};

// ─── Prompt Tab ─────────────────────────────────────────────────────────────

interface PromptTemplatesDto {
  chat: string;
  write: string;
  director: string;
  state: string;
}

const PROMPT_META: { key: keyof PromptTemplatesDto; title: string; desc: string }[] = [
  {
    key: "chat",
    title: "Chat LLM 提示词",
    desc: "角色对话生成时使用的系统提示词，定义角色的行为准则和回复风格。",
  },
  {
    key: "write",
    title: "Write LLM 提示词",
    desc: "长期记忆写入评估时使用的系统提示词，决定哪些信息值得写入角色卡。",
  },
  {
    key: "director",
    title: "Director LLM 提示词",
    desc: "导演 LLM 使用的系统提示词，控制多角色场景的调度和叙事推进。",
  },
  {
    key: "state",
    title: "State LLM 提示词",
    desc: "状态 LLM 使用的系统提示词，用于角色状态变更和偏离检测。",
  },
];

function PromptTab() {
  const [templates, setTemplates] = useState<PromptTemplatesDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    invoke<PromptTemplatesDto>("get_prompt_templates")
      .then((t) => {
        setTemplates(t);
        setLoading(false);
      })
      .catch((e) => {
        setError(String(e));
        setLoading(false);
      });
  }, []);

  if (loading) {
    return (
      <div className="flex items-center justify-center py-8">
        <span className="text-sm text-[var(--fg-muted)]">加载提示词模板…</span>
      </div>
    );
  }

  if (error) {
    return (
      <div className="py-4">
        <p className="text-sm text-red-400">加载失败：{error}</p>
      </div>
    );
  }

  return (
    <div className="space-y-6">
      {PROMPT_META.map(({ key, title, desc }) => (
        <section key={key} className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
          <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-2">
            {title}
          </h3>
          <p className="text-xs text-[var(--fg-muted)] mb-2">{desc}</p>
          <textarea
            readOnly
            value={templates?.[key] ?? ""}
            className="w-full h-48 p-3 text-xs font-mono bg-[var(--bg-overlay)] border border-[var(--edge-border)] rounded text-[var(--fg)] resize-y focus:outline-none focus:border-[var(--accent)]"
            spellCheck={false}
          />
        </section>
      ))}
    </div>
  );
}

// ─── World Tab ──────────────────────────────────────────────────────────────

interface WorldVersion {
  version: number;
  parent: number | null;
  canon: string;
  rules: string | null;
  reason: string;
  recorded_at: number;
}

interface WorldView {
  present: boolean;
  canon: string;
  rules: string | null;
  history: WorldVersion[];
}

function WorldSection() {
  const [world, setWorld] = useState<WorldView | null>(null);
  const [canon, setCanon] = useState("");
  const [rules, setRules] = useState("");
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<number | null>(null);

  const load = useCallback(async () => {
    try {
      const w = await invoke<WorldView>("get_world_lorebook");
      setWorld(w);
      setCanon(w.canon);
      setRules(w.rules ?? "");
      setError(null);
    } catch (e) {
      setError(`读取设定集失败: ${e}`);
      setWorld(null);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const save = async () => {
    if (!canon.trim() && !rules.trim()) {
      setError("设定集不能为空：没有规则的世界不是世界");
      return;
    }
    const reason = window.prompt("这次改动的说明（会记录在版本历史里）：");
    if (reason === null) return;
    setBusy(true);
    setError(null);
    try {
      const version = await invoke<number>("set_world_lorebook", {
        canon,
        rules: rules.trim() ? rules : null,
        reason,
      });
      setNotice(`已写入版本 v${version}`);
      setSelected(null);
      await load();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const revert = async () => {
    if (selected === null) return;
    const target = world?.history.find((h) => h.version === selected);
    if (!target) return;
    const reason = window.prompt(
      `把世界回退到 v${selected}？\n\n` +
        "回退是追加一个新版本，不是删除后面的版本——\n" +
        "写错的那一版仍然在历史里，这次回退本身也可以再回退。\n\n" +
        "请说明原因：",
    );
    if (reason === null) return;
    setBusy(true);
    setError(null);
    try {
      const version = await invoke<number>("revert_world_lorebook", { to: selected, reason });
      setNotice(`已回退到 v${selected} 的内容（写入新版本 v${version}）`);
      setSelected(null);
      await load();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const replay = async () => {
    setBusy(true);
    setError(null);
    try {
      await invoke("arm_world_replay");
      setNotice("已设定：下一轮会重新注入设定集");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  if (loading) {
    return (
      <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
        <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">世界</h3>
        <span className="text-xs text-[var(--fg-muted)]">读取中…</span>
      </section>
    );
  }

  return (
    <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4 space-y-4">
      <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider">世界</h3>
      <p className="text-xs text-[var(--fg-muted)] leading-relaxed">
        设定集是所有角色共享的客观基调。角色第一次出场时会读一次，
        之后随对话窗口滑出——所以角色「记不清设定」是正常的，
        需要时用下面的「召回」重新注入下一轮。
        <br />
        角色卡上的「角色读法」是每个角色自己的主观理解，和这里不是一回事。
      </p>

      {error && (
        <div className="border border-red-500/40 bg-red-500/10 rounded px-2 py-1 text-xs text-red-400">
          {error}
        </div>
      )}
      {notice && !error && (
        <div className="border border-[var(--edge-border)] rounded px-2 py-1 text-xs text-[var(--fg-muted)]">
          {notice}
        </div>
      )}

      {!world?.present ? (
        <div className="border border-dashed border-[var(--edge-border)] rounded px-3 py-4 text-xs text-[var(--fg-muted)]">
          这个项目还没有设定集。在下面写下第一条即可。
        </div>
      ) : null}

      <div className="space-y-3">
        <label className="block space-y-1">
          <span className="text-xs text-[var(--fg-muted)]">基调（canon）</span>
          <textarea
            value={canon}
            onChange={(e) => setCanon(e.target.value)}
            rows={5}
            placeholder="所有人都当作真的事。例：魏国危在旦夕，蜀汉正在北伐。"
            className="w-full bg-[var(--bg-canvas)] border border-[var(--edge-border)] rounded px-3 py-2 text-xs leading-relaxed focus:outline-none focus:border-[var(--accent)] resize-y"
          />
        </label>
        <label className="block space-y-1">
          <span className="text-xs text-[var(--fg-muted)]">细节（rules，可选）</span>
          <textarea
            value={rules}
            onChange={(e) => setRules(e.target.value)}
            rows={3}
            placeholder="为真但不人人皆知的事。例：钟楼敲十三下不是宵禁，是城破的信号。"
            className="w-full bg-[var(--bg-canvas)] border border-[var(--edge-border)] rounded px-3 py-2 text-xs leading-relaxed focus:outline-none focus:border-[var(--accent)] resize-y"
          />
        </label>
        <div className="flex items-center justify-end gap-2">
          <button
            onClick={replay}
            disabled={busy}
            title="让下一轮对话重新读一遍设定集。一次性：连点两次也只注入一次。"
            className="px-3 py-2 rounded border border-[var(--edge-border)] disabled:opacity-50 hover:border-[var(--accent)] text-xs transition-colors"
          >
            🔄 召回设定
          </button>
          <button
            onClick={save}
            disabled={busy}
            className="px-3 py-2 rounded bg-[var(--accent)] text-[var(--bg-canvas)] disabled:opacity-50 hover:opacity-85 text-xs transition-opacity"
          >
            💾 写入新版本
          </button>
        </div>
      </div>

      {world && world.history.length > 0 && (
        <div className="space-y-2">
          <div className="flex items-center gap-2">
            <span className="text-xs text-[var(--fg-muted)]">版本</span>
            <select
              value={selected ?? ""}
              onChange={(e) => {
                setSelected(e.target.value === "" ? null : Number(e.target.value));
                setNotice(null);
                setError(null);
              }}
              className="flex-1 bg-[var(--bg-canvas)] border border-[var(--edge-border)] rounded px-3 py-2 text-xs focus:outline-none focus:border-[var(--accent)]"
            >
              <option value="">（选择要回退的版本）</option>
              {world.history.map((h) => (
                <option key={h.version} value={h.version}>
                  v{h.version} — {h.reason}
                </option>
              ))}
            </select>
            <button
              onClick={revert}
              disabled={busy || selected === null}
              className="px-3 py-2 rounded border border-[var(--edge-border)] disabled:opacity-50 hover:border-[var(--accent)] text-xs transition-colors"
            >
              回退
            </button>
          </div>

          <ul className="space-y-1">
            {world.history.map((h) => (
              <li
                key={h.version}
                className="border-l-2 border-[var(--edge-border)] pl-2 py-0.5 text-xs text-[var(--fg-muted)]"
              >
                <span className="text-[var(--fg)]">v{h.version}</span>
                {h.parent !== null && <span className="opacity-60"> ← v{h.parent}</span>}
                <span className="opacity-70"> · {h.canon.length} 字符 · {h.reason}</span>
              </li>
            ))}
          </ul>
        </div>
      )}
    </section>
  );
}

// ─── Component ──────────────────────────────────────────────────────────────

export function SettingsPage({ onClose, onSave }: {
  onClose: () => void;
  onSave: (settings: AppSettings) => void;
}) {
  const [settings, setSettings] = useState<AppSettings>(defaultSettings);
  const [loading, setLoading] = useState(true);
  const [activeTab, setActiveTab] = useState<TabId>("llm");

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
      <div className="fixed inset-0 bg-[var(--bg-canvas)] z-50 flex items-center justify-center">
        <span className="text-[var(--fg-muted)]">加载中…</span>
      </div>
    );
  }

  return (
    <div className="fixed inset-0 bg-[var(--bg-canvas)] z-50 overflow-y-auto">
      <div className="max-w-3xl mx-auto py-8 px-4">
        {/* Header */}
        <div className="flex items-center justify-between mb-6">
          <h2 className="text-xl font-bold text-[var(--accent)]">设置</h2>
          <button
            onClick={onClose}
            className="px-3 py-2 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-sm transition-colors"
          >
            关闭
          </button>
        </div>

        {/* Tab bar */}
        <div className="flex gap-1 border-b border-[var(--edge-border)] mb-6 overflow-x-auto">
          {TABS.map((tab) => (
            <button
              key={tab.id}
              onClick={() => setActiveTab(tab.id)}
              className={`px-4 py-2 text-sm font-medium whitespace-nowrap transition-colors rounded-t-md border-b-2 -mb-px ${
                activeTab === tab.id
                  ? "border-[var(--accent)] text-[var(--accent)]"
                  : "border-transparent text-[var(--fg-muted)] hover:text-[var(--fg)]"
              }`}
            >
              {tab.label}
            </button>
          ))}
        </div>

        {/* Content */}
        <div className="space-y-6">
          {activeTab === "llm" && (
            <>
              {/* Chat LLM */}
              <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
                <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">Chat LLM</h3>
                <div className="space-y-3">
                  <Field label="接口地址" value={settings.chat_endpoint} onChange={(v) => update("chat_endpoint", v)} placeholder="https://api.openai.com/v1/chat/completions" />
                  <Field label="模型" value={settings.chat_model} onChange={(v) => update("chat_model", v)} placeholder="gpt-4o" />
                  <Field label="API 密钥" value={settings.chat_api_key} onChange={(v) => update("chat_api_key", v)} placeholder="sk-..." password />
                  <Field label="超时时间（秒）" value={settings.chat_timeout_secs} onChange={(v) => update("chat_timeout_secs", v === "" ? null : parseInt(v))} placeholder="120" type="number" />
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
                  <Field label="接口地址" value={settings.write_endpoint} onChange={(v) => update("write_endpoint", v)} placeholder="https://api.openai.com/v1/chat/completions" />
                  <Field label="模型" value={settings.write_model} onChange={(v) => update("write_model", v)} placeholder="gpt-4o" />
                  <Field label="API 密钥" value={settings.write_api_key} onChange={(v) => update("write_api_key", v)} placeholder="sk-..." password />
                  <Field label="超时时间（秒）" value={settings.write_timeout_secs} onChange={(v) => update("write_timeout_secs", v === "" ? null : parseInt(v))} placeholder="(default)" type="number" />
                </div>
              </section>

              {/* Director LLM */}
              <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
                <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">Director LLM</h3>
                <div className="space-y-3">
                  <Field label="接口地址" value={settings.director_endpoint} onChange={(v) => update("director_endpoint", v)} placeholder="https://api.openai.com/v1/chat/completions" />
                  <Field label="模型" value={settings.director_model} onChange={(v) => update("director_model", v)} placeholder="gpt-4o" />
                  <Field label="API 密钥" value={settings.director_api_key} onChange={(v) => update("director_api_key", v)} placeholder="sk-..." password />
                  <Field label="超时时间（秒）" value={settings.director_timeout_secs} onChange={(v) => update("director_timeout_secs", v === "" ? null : parseInt(v))} placeholder="(default)" type="number" />
                  <Field label="最大重试次数" value={settings.director_max_retries} onChange={(v) => update("director_max_retries", parseInt(v) || 0)} type="number" />
                  <Field label="重试延迟（毫秒）" value={settings.director_retry_delay_ms} onChange={(v) => update("director_retry_delay_ms", parseInt(v) || 0)} type="number" />
                </div>
              </section>

              {/* State LLM */}
              <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
                <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">State LLM</h3>
                <div className="space-y-3">
                  <Field label="接口地址" value={settings.state_endpoint} onChange={(v) => update("state_endpoint", v)} placeholder="https://api.openai.com/v1/chat/completions" />
                  <Field label="模型" value={settings.state_model} onChange={(v) => update("state_model", v)} placeholder="gpt-4o" />
                  <Field label="API 密钥" value={settings.state_api_key} onChange={(v) => update("state_api_key", v)} placeholder="sk-..." password />
                  <Field label="超时时间（秒）" value={settings.state_timeout_secs} onChange={(v) => update("state_timeout_secs", v === "" ? null : parseInt(v))} placeholder="(default)" type="number" />
                  <Field label="最大重试次数" value={settings.state_max_retries} onChange={(v) => update("state_max_retries", parseInt(v) || 0)} type="number" />
                  <Field label="重试延迟（毫秒）" value={settings.state_retry_delay_ms} onChange={(v) => update("state_retry_delay_ms", parseInt(v) || 0)} type="number" />
                </div>
              </section>
            </>
          )}

          {activeTab === "turns" && (
            <>
              <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
                <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">轮次窗口</h3>
                <div className="space-y-3">
                  <Field label="用户轮次窗口" value={settings.user_turn_window} onChange={(v) => update("user_turn_window", parseInt(v) || 0)} type="number" />
                  <Field label="角色轮次窗口" value={settings.char_turn_window} onChange={(v) => update("char_turn_window", parseInt(v) || 0)} type="number" />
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

              {/* Tool Budget — moved from LLM tab */}
              <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
                <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">工具预算</h3>
                <div className="space-y-3">
                  <Field label="最大工具迭代次数" value={settings.max_tool_iterations} onChange={(v) => update("max_tool_iterations", parseInt(v) || 0)} type="number" />
                  <p className="text-xs text-[var(--fg-muted)] leading-relaxed">
                    单个回答中工具协议最多尝试几轮
                  </p>
                  <Field label="每次迭代最大工具调用数" value={settings.max_tool_calls_per_iteration} onChange={(v) => update("max_tool_calls_per_iteration", parseInt(v) || 0)} type="number" />
                  <p className="text-xs text-[var(--fg-muted)] leading-relaxed">
                    每轮工具协议最多并行调用几个工具
                  </p>
                </div>
              </section>

              {/* Multi-Char — moved from LLM tab */}
              <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
                <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">多角色</h3>
                <div className="space-y-3">
                  <Field label="角色上限" value={settings.hard_cap} onChange={(v) => update("hard_cap", parseInt(v) || 0)} type="number" />
                  <p className="text-xs text-[var(--fg-muted)] leading-relaxed">
                    同场最多几个角色同时在场
                  </p>
                  <Field label="衰减因子" value={settings.decay_factor} onChange={(v) => update("decay_factor", parseFloat(v) || 0)} type="number" step="0.1" />
                  <p className="text-xs text-[var(--fg-muted)] leading-relaxed">
                    角色连续未发言多少轮后权重衰减（0-1）
                  </p>
                </div>
              </section>
            </>
          )}

          {activeTab === "prompt" && (
            <PromptTab />
          )}

          {activeTab === "memory" && (
            <>
              <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
                <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">检索</h3>
                <div className="space-y-3">
                  <Field label="检索阈值" value={settings.retrieval_threshold} onChange={(v) => update("retrieval_threshold", parseFloat(v) || 0)} type="number" step="0.05" />
                  <Field label="冷却期（轮）" value={settings.cooldown_turns} onChange={(v) => update("cooldown_turns", parseInt(v) || 0)} type="number" />
                </div>
              </section>

              <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
                <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">显示</h3>
                <div className="flex items-center gap-2">
                  <input type="checkbox" checked={settings.show_attribution} onChange={(e) => update("show_attribution", e.target.checked)} className="rounded" />
                  <label className="text-xs text-[var(--fg-muted)]">显示归因</label>
                </div>
              </section>

              {/* Long-term evolution — moved from LLM tab */}
              <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
                <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">长期记忆策略</h3>
                <div className="space-y-3">
                  <Field
                    label="偏离阈值（轮）"
                    value={settings.divergence_threshold}
                    onChange={(v) => update("divergence_threshold", Math.max(1, parseInt(v) || 1))}
                    placeholder="10"
                    type="number"
                  />
                  <p className="text-xs text-[var(--fg-muted)] leading-relaxed">
                    角色某个字段连续偏离角色卡基线多少轮后触发长期评估。最小为 1。
                  </p>
                  <Field
                    label="角色定位解锁轮次（轮）"
                    value={settings.role_anchor_unlock_turn}
                    onChange={(v) => update("role_anchor_unlock_turn", Math.max(0, parseInt(v) || 0))}
                    placeholder="50"
                    type="number"
                  />
                  <p className="text-xs text-[var(--fg-muted)] leading-relaxed">
                    第几轮后角色可以写下自己的角色定位。填 0 表示从第一轮就开放。
                  </p>
                </div>
              </section>
            </>
          )}

          {activeTab === "world" && (
            <WorldSection />
          )}

          {activeTab === "ui" && (
            <>
              <section className="rounded-lg border border-[var(--edge-border)] bg-[var(--bg-raised)] p-4">
                <h3 className="text-sm font-semibold text-[var(--fg-muted)] uppercase tracking-wider mb-3">世界名</h3>
                <p className="text-xs text-[var(--fg-muted)] mb-3">显示在顶栏。留空则不显示。</p>
                <Field
                  label="世界名"
                  value={settings.world_name}
                  onChange={(v) => update("world_name", v)}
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
          )}
        </div>

        {/* Footer buttons */}
        <div className="mt-8 flex gap-3">
          <button
            onClick={handleSave}
            className="px-4 py-2 bg-[var(--accent)] text-[var(--bg-canvas)] rounded font-medium hover:opacity-85 transition-opacity"
          >
            保存
          </button>
          <button
            onClick={onClose}
            className="px-4 py-2 border border-[var(--edge-border)] hover:bg-[var(--bg-overlay)] rounded transition-colors"
          >
            取消
          </button>
        </div>
      </div>
    </div>
  );
}
