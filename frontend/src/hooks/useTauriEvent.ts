import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { useEffect, useRef } from 'react';

/**
 * Subscribe to a Tauri event with automatic cleanup.
 *
 * The handler is kept in a ref so that the latest closure is always called
 * without re-subscribing on every render. The event name is the only
 * dependency — changing it re-subscribes.
 */
export function useTauriEvent<T>(event: string, handler: (payload: T) => void) {
    const handlerRef = useRef(handler);
    handlerRef.current = handler;

    useEffect(() => {
        let unlisten: UnlistenFn | undefined;
        listen<T>(event, (e) => handlerRef.current(e.payload))
            .then((fn) => { unlisten = fn; })
            .catch(() => {});
        return () => { unlisten?.(); };
    }, [event]);
}
