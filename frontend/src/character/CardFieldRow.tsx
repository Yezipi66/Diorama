import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { DivergenceBadge } from "./DivergenceBadge";
import { DivergenceView } from "./useDivergence";
import { CardEditResult, CardFieldSpec, CharacterCardData } from "./types";

/**
 * ⭐ One field's row: the value, an explicit edit toggle, and a save button
 * that exists only while the value actually differs.
 *
 * Both affordances are conditional, and each for a reason. The toggle is
 * explicit because six always-open textareas turn a detail view into a form the
 * user has to read past to find the name. The save button is conditional because
 * an always-enabled save on an unchanged value would surface "this field
 * already reads the proposed value" as an error the user caused, which is a
 * confusing way to say "nothing happened because you typed nothing".
 */
export function CardFieldRow({
  field,
  card,
  divergence,
  onSaved,
  disabled,
}: {
  field: CardFieldSpec;
  card: CharacterCardData;
  divergence: DivergenceView;
  onSaved: (result: CardEditResult) => void;
  disabled: boolean;
}) {
  const current = field.read(card);
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState(current);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // Re-seed whenever the displayed value changes underneath, so a save that
  // lands a *normalised* value (a list re-split on "; ", say) shows what was
  // stored rather than what was typed.
  useEffect(() => { setValue(current); }, [current]);

  const dirty = value !== current;
  if (!editing) {
    return (
      <div className="flex items-start justify-between gap-2">
        <div className="min-w-0 flex-1">
          <div className="flex items-center justify-between gap-2 mb-1">
            <span className="text-sm font-semibold text-[var(--fg-muted)]">{field.label}</span>
            {/* Right-aligned and half-transparent: present enough to read at a
                glance, quiet enough that the value stays the thing being read.
                It sits on the label's line so the box's own height does not
                change when a counter appears. */}
            <DivergenceBadge counterKey={field.counterKey} view={divergence} />
          </div>
          <div className="text-sm break-words whitespace-pre-wrap">{current || "—"}</div>
        </div>
        <button
          onClick={() => { setEditing(true); setError(null); }}
          disabled={disabled}
          className="text-xs text-[var(--fg-muted)] hover:text-[var(--accent)] shrink-0 disabled:opacity-50"
        >
          编辑
        </button>
      </div>
    );
  }

  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      const result = await invoke<CardEditResult>("edit_card_field", {
        characterId: card.character_id,
        field: field.path,
        value: field.write(value),
      });
      setEditing(false);
      onSaved(result);
    } catch (e: any) {
      setError(e?.toString() || "保存失败");
    } finally {
      setSaving(false);
    }
  };

  return (
    <div>
      <div className="text-sm font-semibold text-[var(--fg-muted)] mb-1">{field.label}</div>
      {field.choices ? (
        // ⭐ A dropdown, because the backend has a closed vocabulary here and a
        // textbox for one is a control whose only other behaviour is refusing
        // what was typed. Every option is a value the store will accept.
        <select
          value={value}
          onChange={(e) => setValue(e.target.value)}
          disabled={saving || disabled}
          className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)] disabled:opacity-50"
        >
          {field.choices.map((c) => (
            <option key={c.value} value={c.value}>
              {c.label}
            </option>
          ))}
        </select>
      ) : (
        <textarea
          value={value}
          onChange={(e) => setValue(e.target.value)}
          disabled={saving || disabled}
          rows={2}
          className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)] disabled:opacity-50"
        />
      )}
      {error && <div className="text-xs text-[var(--error)] mt-1">{error}</div>}
      <div className="flex items-center gap-2 mt-1">
        <button
          onClick={save}
          // Disabled until the value differs, so the button never reports a
          // refusal the user did not cause.
          disabled={!dirty || saving || disabled}
          className="px-2 py-0.5 rounded bg-[var(--accent)] text-[var(--bg-canvas)] text-xs disabled:opacity-50"
        >
          {saving ? "保存中…" : "保存"}
        </button>
        <button
          onClick={() => { setValue(current); setError(null); setEditing(false); }}
          disabled={saving || disabled}
          className="px-2 py-0.5 rounded bg-[var(--bg-overlay)] text-xs disabled:opacity-50"
        >
          取消
        </button>
      </div>
    </div>
  );
}
