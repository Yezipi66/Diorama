import { useState, useCallback, useEffect } from "react";

/**
 * ⭐ The `#/character/<id>` route, read from the hash and kept in step with it.
 *
 * A hash route rather than a real path because the app is loaded from
 * `tauri://localhost` with no server to rewrite paths — a `history.pushState`
 * route would resolve to a file that does not exist on reload. The hash is the
 * only part of the URL that survives both the load and a reload.
 *
 * Reading `hashchange` rather than only the initial hash is what makes the
 * in-prose links (`#/character/…`) work: they change the hash without a
 * re-render, so a page that never listened would sit there showing the chat.
 */
export function useCharacterRoute(): string | null {
  const read = useCallback(() => {
    const m = /^#\/character\/(.+)$/.exec(window.location.hash);
    return m ? decodeURIComponent(m[1]) : null;
  }, []);

  const [id, setId] = useState<string | null>(read);

  useEffect(() => {
    const onChange = () => setId(read());
    window.addEventListener("hashchange", onChange);
    return () => window.removeEventListener("hashchange", onChange);
  }, [read]);

  return id;
}
