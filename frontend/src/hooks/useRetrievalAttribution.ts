import { invoke } from '@tauri-apps/api/tauri';
import { useEffect, useState } from 'react';
import type { RetrievalAttributionDto } from '../types/RetrievalAttributionDto';

export function useRetrievalAttribution(turnId: string | undefined) {
    const [attributions, setAttributions] = useState<RetrievalAttributionDto[]>([]);
    const [loading, setLoading] = useState(false);
    const [error, setError] = useState<string | null>(null);

    useEffect(() => {
        if (!turnId) return;
        setLoading(true);
        invoke<RetrievalAttributionDto[]>('get_retrieval_attribution', { turnId })
            .then(setAttributions)
            .catch((e) => setError(String(e)))
            .finally(() => setLoading(false));
    }, [turnId]);

    return { attributions, loading, error };
}
