import { invoke } from '@tauri-apps/api/core';
import { useEffect, useState } from 'react';
import type { MemoryDto } from '../types/MemoryDto';

interface MemoryBrowserProps {
    characterId: string;
    sessionId?: string;
}

export function MemoryBrowser({ characterId, sessionId }: MemoryBrowserProps) {
    const [memories, setMemories] = useState<MemoryDto[]>([]);
    const [loading, setLoading] = useState(false);
    const [error, setError] = useState<string | null>(null);

    useEffect(() => {
        if (!characterId) return;
        setLoading(true);
        invoke<MemoryDto[]>('get_memories', { characterId, sessionId })
            .then(setMemories)
            .catch((e) => setError(String(e)))
            .finally(() => setLoading(false));
    }, [characterId, sessionId]);

    if (loading) return <div>加载中...</div>;
    if (error) return <div className="text-red-500">{error}</div>;

    return (
        <div className="space-y-2">
            {memories.map((memory) => (
                <div key={memory.id} className="p-2 border rounded">
                    <p className="text-sm">{memory.content}</p>
                    <p className="text-xs text-gray-500">{memory.category} - {memory.created_at}</p>
                </div>
            ))}
        </div>
    );
}
