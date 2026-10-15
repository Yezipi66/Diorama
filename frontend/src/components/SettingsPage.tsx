import { useState } from "react";
import { useSettingsForm, type AppSettings } from "../settings/useSettingsForm";
import { LlmTab } from "../settings/tabs/LlmTab";
import { TurnsTab } from "../settings/tabs/TurnsTab";
import { PromptTab } from "../settings/tabs/PromptTab";
import { MemoryTab } from "../settings/tabs/MemoryTab";
import { WorldTab } from "../settings/tabs/WorldTab";
import { InterfaceTab } from "../settings/tabs/InterfaceTab";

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

// ─── Component ──────────────────────────────────────────────────────────────

export function SettingsPage({ onClose, onSave }: {
  onClose: () => void;
  onSave: (settings: AppSettings) => void;
}) {
  const { settings, loading, update, handleSave } = useSettingsForm(onSave);
  const [activeTab, setActiveTab] = useState<TabId>("llm");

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
          {activeTab === "llm" && <LlmTab settings={settings} update={update} />}
          {activeTab === "turns" && <TurnsTab settings={settings} update={update} />}
          {activeTab === "prompt" && <PromptTab />}
          {activeTab === "memory" && <MemoryTab settings={settings} update={update} />}
          {activeTab === "world" && <WorldTab />}
          {activeTab === "ui" && <InterfaceTab settings={settings} update={update} />}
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
