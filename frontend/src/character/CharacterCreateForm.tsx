import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";

/**
 * ⭐ The create-character form: 8 fields, Chinese labels, required/optional
 * marking, no template — a plain empty form.
 *
 * Required: 姓名 (name), 性别 (gender). The rest are optional but some are
 * recommended (物种). Required fields get a red *, optional fields get a
 * dimmed 「可选」/「建议填」 marker.
 */

export interface CreateCharacterResult {
  character_id: string;
  name: string;
  species: string;
}

/** Gender options with their Chinese labels and pronoun hints. */
const GENDER_OPTIONS: { value: string; label: string }[] = [
  { value: "female", label: "女（用 她）" },
  { value: "male", label: "男（用 他）" },
  { value: "neutral", label: "中性（用 TA）" },
  { value: "unspecified", label: "未指定（用 TA）" },
];

interface FormState {
  name: string;
  gender: string;
  species: string;
  coreIdentity: string;
  corePersonality: string;
  corePrinciples: string;
  roleAnchors: string;
  longTermGoals: string;
}

const EMPTY_FORM: FormState = {
  name: "",
  gender: "",
  species: "",
  coreIdentity: "",
  corePersonality: "",
  corePrinciples: "",
  roleAnchors: "",
  longTermGoals: "",
};

/**
 * Split a semicolon-separated string into a trimmed array.
 * Empty / whitespace-only input → empty array.
 */
function splitSemicolon(input: string): string[] {
  if (!input.trim()) return [];
  return input.split(";").map((s) => s.trim()).filter(Boolean);
}

export function CharacterCreateForm({
  cardsDir,
  onCreated,
  onCancel,
}: {
  cardsDir: string;
  onCreated: (result: CreateCharacterResult) => void;
  onCancel: () => void;
}) {
  const [form, setForm] = useState<FormState>(EMPTY_FORM);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const update = <K extends keyof FormState>(key: K, value: FormState[K]) => {
    setForm((prev) => ({ ...prev, [key]: value }));
    setError(null);
  };

  const canSubmit = form.name.trim().length > 0 && form.gender.length > 0 && !submitting;

  const handleSubmit = async () => {
    setSubmitting(true);
    setError(null);
    try {
      const result = await invoke<CreateCharacterResult>("create_character", {
        cardsDir,
        name: form.name.trim(),
        species: form.species.trim(),
        coreIdentity: form.coreIdentity.trim(),
        corePersonality: splitSemicolon(form.corePersonality),
        corePrinciples: splitSemicolon(form.corePrinciples),
        roleAnchors: splitSemicolon(form.roleAnchors),
        longTermGoals: splitSemicolon(form.longTermGoals),
        gender: form.gender,
      });
      onCreated(result);
    } catch (e: any) {
      setError(e?.toString() ?? "创建角色失败");
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="space-y-5">
      {/* Header */}
      <div>
        <h3 className="text-sm font-semibold text-[var(--fg)]">新建角色</h3>
        <p className="text-xs text-[var(--fg-faint)] mt-1">* 必填，其余可选</p>
      </div>

      {/* Error */}
      {error && (
        <div className="p-3 border border-[var(--error)] rounded text-sm text-[var(--error)] bg-[var(--bg-raised)]">
          {error}
        </div>
      )}

      {/* ── 必填字段 ── */}
      <div className="space-y-4">
        {/* 姓名 — 必填 */}
        <div>
          <label className="flex items-center gap-1 text-sm font-medium text-[var(--fg)] mb-1.5">
            姓名
            <span className="text-[var(--error)] text-xs">*</span>
          </label>
          <input
            type="text"
            value={form.name}
            onChange={(e) => update("name", e.target.value)}
            placeholder="角色姓名"
            className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-3 py-2 text-sm text-[var(--fg)] placeholder:text-[var(--fg-faint)] focus:outline-none focus:border-[var(--accent)]"
          />
        </div>

        {/* 性别 — 必填 */}
        <div>
          <label className="flex items-center gap-1 text-sm font-medium text-[var(--fg)] mb-1.5">
            性别
            <span className="text-[var(--error)] text-xs">*</span>
          </label>
          <select
            value={form.gender}
            onChange={(e) => update("gender", e.target.value)}
            className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-3 py-2 text-sm text-[var(--fg)] focus:outline-none focus:border-[var(--accent)]"
          >
            <option value="">选择性别…</option>
            {GENDER_OPTIONS.map((opt) => (
              <option key={opt.value} value={opt.value}>
                {opt.label}
              </option>
            ))}
          </select>
        </div>
      </div>

      {/* ── 建议填 ── */}
      <div className="space-y-4">
        {/* 物种 — 建议填 */}
        <div>
          <label className="flex items-center gap-1.5 text-sm font-medium text-[var(--fg)] mb-1.5">
            物种
            <span className="text-[10px] text-[var(--fg-faint)]">建议填</span>
          </label>
          <input
            type="text"
            value={form.species}
            onChange={(e) => update("species", e.target.value)}
            placeholder="如：人类、精灵、机器人…"
            className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-3 py-2 text-sm text-[var(--fg)] placeholder:text-[var(--fg-faint)] focus:outline-none focus:border-[var(--accent)]"
          />
        </div>
      </div>

      {/* ── 可选字段 ── */}
      <div className="space-y-4">
        {/* 核心身份 — 可选 */}
        <div>
          <label className="flex items-center gap-1.5 text-sm font-medium text-[var(--fg)] mb-1.5">
            核心身份
            <span className="text-[10px] text-[var(--fg-faint)]">可选</span>
          </label>
          <input
            type="text"
            value={form.coreIdentity}
            onChange={(e) => update("coreIdentity", e.target.value)}
            placeholder="一句话描述角色的核心身份"
            className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-3 py-2 text-sm text-[var(--fg)] placeholder:text-[var(--fg-faint)] focus:outline-none focus:border-[var(--accent)]"
          />
        </div>

        {/* 性格特征 — 可选 */}
        <div>
          <label className="flex items-center gap-1.5 text-sm font-medium text-[var(--fg)] mb-1.5">
            性格特征
            <span className="text-[10px] text-[var(--fg-faint)]">可选</span>
          </label>
          <textarea
            value={form.corePersonality}
            onChange={(e) => update("corePersonality", e.target.value)}
            placeholder="用分号分隔，如：寡言；重诺；外冷内热"
            rows={2}
            className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-3 py-2 text-sm text-[var(--fg)] placeholder:text-[var(--fg-faint)] focus:outline-none focus:border-[var(--accent)] resize-none"
          />
        </div>

        {/* 核心原则 — 可选 */}
        <div>
          <label className="flex items-center gap-1.5 text-sm font-medium text-[var(--fg)] mb-1.5">
            核心原则
            <span className="text-[10px] text-[var(--fg-faint)]">可选</span>
          </label>
          <textarea
            value={form.corePrinciples}
            onChange={(e) => update("corePrinciples", e.target.value)}
            placeholder="用分号分隔，如：绝不背叛同伴；说到做到"
            rows={2}
            className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-3 py-2 text-sm text-[var(--fg)] placeholder:text-[var(--fg-faint)] focus:outline-none focus:border-[var(--accent)] resize-none"
          />
        </div>

        {/* 角色定位 — 可选 */}
        <div>
          <label className="flex items-center gap-1.5 text-sm font-medium text-[var(--fg)] mb-1.5">
            角色定位
            <span className="text-[10px] text-[var(--fg-faint)]">可选</span>
          </label>
          <textarea
            value={form.roleAnchors}
            onChange={(e) => update("roleAnchors", e.target.value)}
            placeholder="用分号分隔，如：队伍领袖；情报专家"
            rows={2}
            className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-3 py-2 text-sm text-[var(--fg)] placeholder:text-[var(--fg-faint)] focus:outline-none focus:border-[var(--accent)] resize-none"
          />
        </div>

        {/* 长期目标 — 可选 */}
        <div>
          <label className="flex items-center gap-1.5 text-sm font-medium text-[var(--fg)] mb-1.5">
            长期目标
            <span className="text-[10px] text-[var(--fg-faint)]">可选</span>
          </label>
          <textarea
            value={form.longTermGoals}
            onChange={(e) => update("longTermGoals", e.target.value)}
            placeholder="用分号分隔，如：找到失散的家人；成为传奇冒险者"
            rows={2}
            className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-3 py-2 text-sm text-[var(--fg)] placeholder:text-[var(--fg-faint)] focus:outline-none focus:border-[var(--accent)] resize-none"
          />
        </div>
      </div>

      {/* Actions */}
      <div className="flex items-center gap-2 pt-2">
        <button
          onClick={handleSubmit}
          disabled={!canSubmit}
          className="px-4 py-2 rounded bg-[var(--accent)] text-[var(--bg-canvas)] text-sm font-medium disabled:opacity-40 hover:opacity-90 transition-opacity"
        >
          {submitting ? "创建中…" : "创建"}
        </button>
        <button
          onClick={onCancel}
          disabled={submitting}
          className="px-4 py-2 rounded bg-[var(--bg-overlay)] text-[var(--fg-muted)] text-sm hover:text-[var(--fg)] transition-colors disabled:opacity-40"
        >
          取消
        </button>
      </div>
    </div>
  );
}