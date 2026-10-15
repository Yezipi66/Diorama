import { invoke } from '@tauri-apps/api/core';
import { useCallback, useEffect, useState } from 'react';
import type { MemoryDto } from '../types/MemoryDto';

interface MemoryBrowserProps {
    characterId: string;
    sessionId?: string;
    /** Bump this number to force a refresh from outside. */
    refreshKey?: number;
}

/**
 * Memory list for one character, with inline editing through the revision
 * path. Editing is never an UPDATE: it calls `update_memory`, which appends a
 * new revision via the same `add_revision` the runtime uses, so the version
 * chain stays auditable.
 */
export function MemoryBrowser({ characterId, sessionId, refreshKey }: MemoryBrowserProps) {
    const [memories, setMemories] = useState<MemoryDto[]>([]);
    const [loading, setLoading] = useState(false);
    const [error, setError] = useState<string | null>(null);
    const [editingId, setEditingId] = useState<string | null>(null);
    const [editContent, setEditContent] = useState('');
    const [saving, setSaving] = useState(false);

    const load = useCallback(async () => {
        if (!characterId) return;
        setLoading(true);
        setError(null);
        try {
            const data = await invoke<MemoryDto[]>('get_memories', { characterId, sessionId });
            setMemories(data ?? []);
        } catch (e) {
            setError(String(e));
        } finally {
            setLoading(false);
        }
    }, [characterId, sessionId]);

    useEffect(() => { void load(); }, [load, refreshKey]);

    const startEdit = (memory: MemoryDto) => {
        setEditingId(memory.id);
        setEditContent(memory.content);
        setError(null);
    };

    const cancelEdit = () => {
        setEditingId(null);
        setEditContent('');
    };

    const saveEdit = async () => {
        if (!editingId || saving) return;
        setSaving(true);
        setError(null);
        try {
            await invoke('update_memory', {
                memoryId: editingId,
                content: editContent,
                reason: 'manual edit',
            });
            setEditingId(null);
            setEditContent('');
            // Reload to get the new revision number from the backend.
            await load();
        } catch (e) {
            setError(String(e));
        } finally {
            setSaving(false);
        }
    };

    if (loading) return <div className="text-[var(--fg-muted)] text-xs">加载中…</div>;
    if (error) return <div className="text-[var(--error)] text-xs break-words">{error}</div>;
    if (memories.length === 0) {
        return (
            <div className="text-[var(--inactive)] text-xs">
                暂无记忆 — 对话中角色提到的关键信息会记录在这里。
            </div>
        );
    }

    return (
        <div className="space-y-2">
            {memories.map((memory) => (
                <div
                    key={memory.id}
                    className="p-2 border border-[var(--edge-border)] rounded text-xs"
                >
                    {editingId === memory.id ? (
                        <div className="space-y-2">
                            <textarea
                                value={editContent}
                                onChange={(e) => setEditContent(e.target.value)}
                                className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-2 py-1 text-xs text-[var(--fg)] resize-none focus:outline-none focus:border-[var(--accent)]"
                                rows={3}
                                autoFocus
                            />
                            <div className="flex gap-2 justify-end">
                                <button
                                    onClick={cancelEdit}
                                    className="px-2 py-0.5 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-[10px] transition-colors"
                                >
                                    取消
                                </button>
                                <button
                                    onClick={saveEdit}
                                    disabled={saving}
                                    className="px-2 py-0.5 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-[10px] transition-colors disabled:opacity-50"
                                >
                                    {saving ? '保存中…' : '保存'}
                                </button>
                            </div>
                        </div>
                    ) : (
                        <>
                            <p className="text-[var(--fg)] break-words whitespace-pre-wrap">
                                {memory.content}
                            </p>
                            <div className="flex items-center gap-2 mt-1">
                                <span className="text-[var(--fg-muted)] text-[10px]">
                                    {memory.category || '未分类'} · rev{memory.revision}
                                </span>
                                <button
                                    onClick={() => startEdit(memory)}
                                    className="ml-auto px-2 py-0.5 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-[10px] text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors"
                                >
                                    编辑
                                </button>
                            </div>
                        </>
                    )}
                </div>
            ))}
        </div>
    );
}
