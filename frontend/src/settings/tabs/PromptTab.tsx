import { useState, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";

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

export function PromptTab() {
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
