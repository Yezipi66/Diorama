import { useEffect, useState, useSyncExternalStore } from "react";
import { getCharacterAvatarSquare } from "../api";

// 取景好的 1:1 头像来自角色卡目录（`extensions.avatar_ref`）。这里做一次
// 进程级缓存：同一角色在列表、聊天、左栏各处反复读，只 invoke 一次。
// 落盘 / 清除后调 `invalidateSquareAvatar`，缓存失效并通知所有订阅者重取，
// 于是"截取头像"之后头部、列表、聊天里的头像会一起更新（不是旧图）。
const squareAvatarCache = new Map<string, string | null>();

let cacheVersion = 0;
const listeners = new Set<() => void>();

function subscribe(fn: () => void): () => void {
  listeners.add(fn);
  return () => {
    listeners.delete(fn);
  };
}
function getVersion(): number {
  return cacheVersion;
}

function normalize(url: string | null): string | null {
  return url && url.length > 0 ? url : null;
}

/** 头像落盘 / 清除后调它：清掉该角色的缓存并让所有在读的组件重取一次。 */
export function invalidateSquareAvatar(characterId: string): void {
  squareAvatarCache.delete(characterId);
  cacheVersion += 1;
  for (const fn of listeners) fn();
}

/**
 * 读某角色的方形头像（data URL）；没有时为 null（调用方回落首字）。
 *
 * 依赖全局 cacheVersion：`invalidateSquareAvatar` 一变，所有已挂载的订阅者
 * 都会重取——这就是裁剪后各处头像同步更新的地方。
 */
export function useSquareAvatar(characterId: string | null | undefined): string | null {
  const version = useSyncExternalStore(subscribe, getVersion, getVersion);
  const [url, setUrl] = useState<string | null>(() =>
    characterId ? (squareAvatarCache.get(characterId) ?? null) : null,
  );

  useEffect(() => {
    if (!characterId) {
      setUrl(null);
      return;
    }
    const cached = squareAvatarCache.get(characterId);
    if (cached !== undefined) {
      setUrl(cached);
      return;
    }
    let alive = true;
    getCharacterAvatarSquare(characterId)
      .then((u) => {
        const value = normalize(u);
        squareAvatarCache.set(characterId, value);
        if (alive) setUrl(value);
      })
      .catch(() => {
        squareAvatarCache.set(characterId, null);
        if (alive) setUrl(null);
      });
    return () => {
      alive = false;
    };
  }, [characterId, version]);

  return url;
}

/**
 * 一批角色的方形头像映射（聊天 `avatars` 用）：id → data URL，没有的不放。
 * 角色集合或缓存版本任一变化时重取。
 */
export function useSquareAvatarMap(characterIds: string[]): Record<string, string> {
  const version = useSyncExternalStore(subscribe, getVersion, getVersion);
  const key = characterIds.slice().sort().join("\u0000");
  const [map, setMap] = useState<Record<string, string>>({});

  useEffect(() => {
    let alive = true;
    void (async () => {
      const results = await Promise.all(
        characterIds.map(async (id) => [id, await getCharacterAvatarSquare(id)] as const),
      );
      if (!alive) return;
      const next: Record<string, string> = {};
      for (const [id, url] of results) {
        const value = normalize(url);
        if (value) next[id] = value;
      }
      setMap(next);
    })();
    return () => {
      alive = false;
    };
  }, [key, version]);

  return map;
}
