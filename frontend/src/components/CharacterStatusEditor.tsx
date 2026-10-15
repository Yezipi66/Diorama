import { invoke } from '@tauri-apps/api/core';
import { useState } from 'react';

interface CharacterStatusEditorProps {
  characterId: string;
  /** Initial health value, if known from runtime. */
  initialHealth?: string;
  /** Initial location string, if known from runtime. */
  initialLocation?: string;
  /** Called after a successful update so the parent can refresh. */
  onUpdated?: () => void;
}

/**
 * Status editor for one character: position (realm/zone/scene) and health.
 *
 * Writes go through `update_character_position` / `update_character_health`
 * rather than through the CLI process, so the edit lands in the store even
 * while the chat loop is running. The backend refuses the write when a
 * StateLlm task is in flight, which this component reports as a plain error
 * line — the user can try again once the queue drains.
 */
export function CharacterStatusEditor({
  characterId,
  initialHealth,
  initialLocation,
  onUpdated,
}: CharacterStatusEditorProps) {
  // Position fields. `initialLocation` arrives as "realm/zone/scene[/detail]"
  // from the world dump; the first three segments pre-fill the inputs.
  const [initialRealm, initialZone, initialScene] = splitLocation(initialLocation);
  const [realm, setRealm] = useState(initialRealm);
  const [zone, setZone] = useState(initialZone);
  const [scene, setScene] = useState(initialScene);

  const [health, setHealth] = useState(initialHealth ?? '正常');

  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [success, setSuccess] = useState(false);

  const savePosition = async () => {
    if (!realm || !zone || !scene) {
      setError('位置不完整：realm、zone、scene 都必须填写');
      return;
    }
    setSaving(true);
    setError(null);
    setSuccess(false);
    try {
      await invoke('update_character_position', {
        characterId,
        realm,
        zone,
        scene,
      });
      setSuccess(true);
      onUpdated?.();
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  };

  const saveHealth = async () => {
    if (!health) {
      setError('健康状态不能为空');
      return;
    }
    setSaving(true);
    setError(null);
    setSuccess(false);
    try {
      await invoke('update_character_health', { characterId, health });
      setSuccess(true);
      onUpdated?.();
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="space-y-3">
      {error && (
        <div className="p-2 border border-[var(--warning)] rounded text-xs text-[var(--error)] break-words">
          {error}
        </div>
      )}
      {success && (
        <div className="p-2 border border-[var(--accent)] rounded text-xs text-[var(--fg-muted)]">
          已保存。
        </div>
      )}

      <div>
        <label className="text-xs text-[var(--fg-muted)] block mb-1">
          位置（realm / zone / scene）
        </label>
        <div className="flex gap-1">
          <input
            value={realm}
            onChange={(e) => setRealm(e.target.value)}
            placeholder="realm"
            disabled={saving}
            className="w-1/3 bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-2 py-1 text-xs text-[var(--fg)] focus:outline-none focus:border-[var(--accent)]"
          />
          <input
            value={zone}
            onChange={(e) => setZone(e.target.value)}
            placeholder="zone"
            disabled={saving}
            className="w-1/3 bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-2 py-1 text-xs text-[var(--fg)] focus:outline-none focus:border-[var(--accent)]"
          />
          <input
            value={scene}
            onChange={(e) => setScene(e.target.value)}
            placeholder="scene"
            disabled={saving}
            className="w-1/3 bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-2 py-1 text-xs text-[var(--fg)] focus:outline-none focus:border-[var(--accent)]"
          />
        </div>
        <button
          onClick={savePosition}
          disabled={saving}
          className="mt-1 px-2 py-0.5 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-xs text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors disabled:opacity-50"
        >
          保存位置
        </button>
      </div>

      <div>
        <label className="text-xs text-[var(--fg-muted)] block mb-1">
          健康状态
        </label>
        <select
          value={health}
          onChange={(e) => setHealth(e.target.value)}
          disabled={saving}
          className="bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-2 py-1 text-xs text-[var(--fg)] focus:outline-none focus:border-[var(--accent)]"
        >
          <option value="正常">正常</option>
          <option value="受伤">受伤</option>
          <option value="昏迷">昏迷</option>
          <option value="死亡">死亡</option>
          <option value="沉睡">沉睡</option>
          <option value="缺席">缺席</option>
        </select>
        <button
          onClick={saveHealth}
          disabled={saving}
          className="ml-1 px-2 py-0.5 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-xs text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors disabled:opacity-50"
        >
          保存状态
        </button>
      </div>
    </div>
  );
}

/** Split "realm/zone/scene[/detail]" into the first three segments. */
function splitLocation(loc: string | undefined): [string, string, string] {
  if (!loc) return ['', '', ''];
  const parts = loc.split('/');
  return [parts[0] ?? '', parts[1] ?? '', parts[2] ?? ''];
}
