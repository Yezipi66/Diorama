import { useWorldLorebook } from "../settings/useWorldLorebook";

export function WorldPage() {
  const {
    world, canon, setCanon, rules, setRules,
    loading, busy, notice, setNotice, error, setError, selected, setSelected,
    save, revert, replay,
  } = useWorldLorebook();

  if (loading) {
    return <div className="text-xs text-[var(--fg-muted)]">读取中…</div>;
  }

  return (
    <div className="text-xs space-y-4">
      <div className="space-y-1">
        <h2 className="text-sm font-medium">世界设定</h2>
        <p className="text-[var(--fg-muted)] leading-relaxed">
          设定集是所有角色共享的客观基调。角色第一次出场时会读一次，
          之后随对话窗口滑出——所以角色「记不清设定」是正常的，
          需要时用下面的「召回」重新注入下一轮。
          <br />
          角色卡上的「角色读法」是每个角色自己的主观理解，和这里不是一回事。
        </p>
      </div>

      {error && (
        <div className="border border-red-500/40 bg-red-500/10 rounded px-2 py-1 text-red-400">
          {error}
        </div>
      )}
      {notice && !error && (
        <div className="border border-[var(--edge-border)] rounded px-2 py-1 text-[var(--fg-muted)]">
          {notice}
        </div>
      )}

      {!world?.present ? (
        <div className="border border-dashed border-[var(--edge-border)] rounded px-3 py-4 text-[var(--fg-muted)]">
          这个项目还没有设定集。在下面写下第一条即可。
        </div>
      ) : null}

      <div className="space-y-2">
        <label className="block space-y-1">
          <span className="text-[var(--fg-muted)]">基调（canon）</span>
          <textarea
            value={canon}
            onChange={(e) => setCanon(e.target.value)}
            rows={5}
            placeholder="所有人都当作真的事。例：魏国危在旦夕，蜀汉正在北伐。"
            className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-2 py-1.5 text-xs leading-relaxed focus:outline-none focus:border-[var(--accent)] resize-y"
          />
        </label>
        <label className="block space-y-1">
          <span className="text-[var(--fg-muted)]">细节（rules，可选）</span>
          <textarea
            value={rules}
            onChange={(e) => setRules(e.target.value)}
            rows={3}
            placeholder="为真但不人人皆知的事。例：钟楼敲十三下不是宵禁，是城破的信号。"
            className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-2 py-1.5 text-xs leading-relaxed focus:outline-none focus:border-[var(--accent)] resize-y"
          />
        </label>
        <div className="flex items-center justify-end gap-2">
          <button
            onClick={replay}
            disabled={busy}
            title="让下一轮对话重新读一遍设定集。一次性：连点两次也只注入一次。"
            className="px-3 py-1 rounded border border-[var(--edge-border)] disabled:opacity-50 hover:border-[var(--accent)]"
          >
            🔄 召回设定
          </button>
          <button
            onClick={save}
            disabled={busy}
            className="px-3 py-1 rounded bg-white text-black disabled:opacity-50 hover:bg-gray-200"
          >
            💾 写入新版本
          </button>
        </div>
      </div>

      {world && world.history.length > 0 && (
        <div className="space-y-2">
          <div className="flex items-center gap-2">
            <span className="text-[var(--fg-muted)]">版本</span>
            <select
              value={selected ?? ""}
              onChange={(e) => {
                setSelected(e.target.value === "" ? null : Number(e.target.value));
                setNotice(null);
                setError(null);
              }}
              className="flex-1 bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-2 py-1 text-xs focus:outline-none focus:border-[var(--accent)]"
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
              className="px-3 py-1 rounded border border-[var(--edge-border)] disabled:opacity-50 hover:border-[var(--accent)]"
            >
              回退
            </button>
          </div>

          <ul className="space-y-1">
            {world.history.map((h) => (
              <li
                key={h.version}
                className="border-l-2 border-[var(--edge-border)] pl-2 py-0.5 text-[var(--fg-muted)]"
              >
                <span className="text-[var(--fg)]">v{h.version}</span>
                {h.parent !== null && <span className="opacity-60"> ← v{h.parent}</span>}
                <span className="opacity-70"> · {h.canon.length} 字符 · {h.reason}</span>
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}
