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
    const mountedRef = useRef(true);

    useEffect(() => {
        handlerRef.current = handler;
    }, [handler]);

    useEffect(() => {
        mountedRef.current = true;
        let unlisten: UnlistenFn | undefined;

        listen<T>(event, (e) => {
            if (mountedRef.current) {
                handlerRef.current(e.payload);
            }
        })
            .then((fn) => {
                if (mountedRef.current) {
                    unlisten = fn;
                } else {
                    fn(); // 立即清理
                }
            })
            .catch((err) => {
                console.error(`Failed to listen to ${event}:`, err);
            });

        return () => {
            mountedRef.current = false;
            unlisten?.();
        };
    }, [event]);
}
