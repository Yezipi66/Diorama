import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { useEffect, useRef } from 'react';

/**
 * Subscribe to a Tauri event with automatic cleanup.
 *
 * The handler is kept in a ref so that the latest closure is always called
 * without re-subscribing on every render. The event name is the only
 * dependency — changing it re-subscribes.
 *
 * # 每个 effect 自己的 cancelled 标志（不是 ref）
 *
 * 之前这里是一个共享的 `mountedRef`。React 在开发模式下会把 effect 跑两遍
 * （mount → unmount → mount），而 `listen()` 是异步的：
 *
 * 1. 第一次 mount：`mountedRef = true`，`listen` 的 promise 还没回来
 * 2. cleanup：`mountedRef = false`，此时 `unlisten` 还是 undefined，**没退订**
 * 3. 第二次 mount：`mountedRef = true`
 * 4. 第一个 promise 回来，看到 `mountedRef` 是 true —— 于是把它的 unlisten
 *    存下来，订阅 1 就这么活着；第二个 promise 回来覆盖了 `unlisten`
 *
 * 结果是两个活着的订阅，每条事件处理两次。ref 是跨 effect 共享的，所以它
 * 无法区分「我这一轮的挂载」和「下一轮的挂载」；只有每一轮自己的局部变量
 * 才能。这个泄漏在 `chat-note` 上第一次暴露出来（重复的运行时行），因为
 * 世界注记会去重、思考点是幂等的，那两个都掩盖了它。
 */
export function useTauriEvent<T>(event: string, handler: (payload: T) => void) {
    const handlerRef = useRef(handler);

    useEffect(() => {
        handlerRef.current = handler;
    }, [handler]);

    useEffect(() => {
        let cancelled = false;
        let unlisten: UnlistenFn | undefined;

        listen<T>(event, (e) => {
            if (!cancelled) {
                handlerRef.current(e.payload);
            }
        })
            .then((fn) => {
                if (cancelled) {
                    fn(); // 这一轮已经结束：立即退订，别留给下一次挂载
                } else {
                    unlisten = fn;
                }
            })
            .catch((err) => {
                console.error(`Failed to listen to ${event}:`, err);
            });

        return () => {
            cancelled = true;
            unlisten?.();
        };
    }, [event]);
}
