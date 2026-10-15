import { useState, useEffect, useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";
import { CharacterCardPage } from "./CharacterCardPage";

export interface CharacterSummary {
  character_id: string;
  name: string;
  species: string;
  active: boolean;
}

export function CharacterCardListPage({ cardsDir, onClose }: {
  cardsDir: string;
  onClose: () => void;
}) {
  const [characters, setCharacters] = useState<CharacterSummary[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const result = await invoke<CharacterSummary[]>("list_characters", { cardsDir });
      setCharacters(result);
    } catch (e: any) {
      setError(e?.toString() || "无法加载角色列表");
    } finally {
      setLoading(false);
    }
  }, [cardsDir]);

  useEffect(() => { void load(); }, [load]);

  const handleDelete = async (characterId: string) => {
    if (!window.confirm(`确定要删除角色 ${characterId} 吗？此操作不可恢复。`)) return;
    try {
      await invoke("delete_character", { cardsDir, characterId });
      setCharacters(prev => prev.filter(c => c.character_id !== characterId));
      if (selectedId === characterId) setSelectedId(null);
    } catch (e: any) {
      setError(e?.toString() || "删除角色失败");
    }
  };

  const handleToggleActive = async (characterId: string, currentlyActive: boolean) => {
    try {
      await invoke("set_character_active", {
        cardsDir,
        characterId,
        active: !currentlyActive,
      });
      setCharacters(prev =>
        prev.map(c =>
          c.character_id === characterId ? { ...c, active: !currentlyActive } : c
        )
      );
    } catch (e: any) {
      setError(e?.toString() || "切换角色状态失败");
    }
  };

  if (selectedId) {
    return (
      <div className="h-full bg-[var(--bg-canvas)] overflow-y-auto">
        <div className="max-w-4xl mx-auto p-6">
          <div className="flex items-center justify-between mb-6">
            <button
              onClick={() => setSelectedId(null)}
              className="px-3 py-1 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-sm transition-colors"
            >
              ← 返回列表
            </button>
            <button
              onClick={onClose}
              className="px-3 py-1 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-sm transition-colors"
            >
              关闭
            </button>
          </div>
          <CharacterCardPage
            characterId={selectedId}
            cardsDir={cardsDir}
            runtime={null}
            onClose={() => setSelectedId(null)}
            onRuntimeUpdated={() => { void load(); }}
          />
        </div>
      </div>
    );
  }

  return (
    <div className="h-full bg-[var(--bg-canvas)] overflow-y-auto">
      <div className="max-w-4xl mx-auto p-6 space-y-4">
        <div className="flex items-center justify-between">
          <h2 className="text-xl font-bold text-[var(--accent)]">角色卡管理</h2>
          <button
            onClick={onClose}
            className="px-3 py-1 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-sm transition-colors"
          >
            关闭
          </button>
        </div>

        {error && (
          <div className="p-3 border border-[var(--error)] rounded text-sm text-[var(--error)]">
            {error}
          </div>
        )}

        {loading && (
          <div className="text-[var(--fg-muted)] text-center py-8">加载中…</div>
        )}

        {!loading && characters.length === 0 && (
          <div className="text-[var(--fg-muted)] text-center py-8">
            暂无角色卡<br />
            <span className="text-xs">点击左侧「添加」按钮创建角色</span>
          </div>
        )}

        {!loading && characters.length > 0 && (
          <div className="space-y-2">
            {characters.map((c) => (
              <div
                key={c.character_id}
                className="flex items-center gap-4 p-3 border border-[var(--edge-border)] rounded hover:bg-[var(--bg-raised)] transition-colors"
              >
                <span
                  className={`w-2 h-2 rounded-full ${
                    c.active ? "bg-[var(--success)]" : "bg-[var(--idle)]"
                  }`}
                />
                <div className="flex-1 min-w-0">
                  <div className="flex items-center gap-2">
                    <span className="font-medium truncate">{c.name}</span>
                    <span className="text-xs text-[var(--fg-muted)]">{c.species}</span>
                  </div>
                  <div className="text-xs text-[var(--fg-muted)] truncate">{c.character_id}</div>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  <button
                    onClick={() => setSelectedId(c.character_id)}
                    className="px-2 py-1 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-xs transition-colors"
                  >
                    详情
                  </button>
                  <button
                    onClick={() => handleToggleActive(c.character_id, c.active)}
                    className={`px-2 py-1 rounded text-xs transition-colors ${
                      c.active
                        ? "bg-[var(--error)]/20 hover:bg-[var(--error)]/30 text-[var(--error)]"
                        : "bg-[var(--accent)]/20 hover:bg-[var(--accent)]/30 text-[var(--accent)]"
                    }`}
                  >
                    {c.active ? "停用" : "启用"}
                  </button>
                  <button
                    onClick={() => handleDelete(c.character_id)}
                    className="px-2 py-1 rounded bg-[var(--error)]/20 hover:bg-[var(--error)]/30 text-[var(--error)] text-xs transition-colors"
                  >
                    删除
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
