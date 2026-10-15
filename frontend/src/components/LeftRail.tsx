import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { rosterName } from "../utils/roster";

/** One character as the runtime reports it — mirrored field for field from the
 *  `world-state` event, nothing computed here because a number the UI derives
 *  is a second opinion about the runtime's own state. */
export interface RailCharacter {
  id: string;
  name: string;
  active: boolean;
  health?: string;
  location?: string;
}

/** Life states map onto distinct colours or onto no colour at all: a healthy
 *  character is the one that needs no marker, so the map has no entry for
 *  "正常" and the caller falls back to a neutral dot. */
const LIFE: Record<string, string> = {
  受伤: "bg-[var(--life-hurt)]",
  昏迷: "bg-[var(--life-unconscious)]",
  死亡: "bg-[var(--life-dead)]",
  沉睡: "bg-[var(--life-sleeping)]",
  缺席: "bg-[var(--life-absent)]",
};

function lifeDot(health?: string) {
  if (!health || health === "正常") return "bg-transparent border border-[var(--edge-strong)]";
  return LIFE[health] ?? "bg-[var(--idle)]";
}

/** The scene tree is `realm › zone › scene › detail`, four levels of one
 *  location string. Splitting on the separator rather than modelling a nested
 *  tree is honest: the backend has no tree, it has one breadcrumb. */
function splitLocation(location?: string): string[] {
  if (!location) return [];
  return location.split(":").filter(Boolean);
}

/**
 * The left rail: 场景树 / 在场 / 角色库 (FORM-1-DESIGN.md §1-§2).
 *
 * The rail answers two questions and nothing else — *who is where* (the tree,
 * the spatial truth) and *who is speaking* (the cast strip, the temporal
 * truth). Colour is never used to tell characters apart: identity is avatar +
 * name + size, and the strip distinguishes the speaker by size and underline
 * alone.
 *
 * This replaces the old bottom `CharacterBar`. Removing it is the point — with
 * the heartbeat folded into the right rail's foot there is no bottom bar any
 * more, and the cast now sits where the design puts it: under the tree, above
 * the roster, in the left column.
 */
export function LeftRail({
  characters,
  worldLocation,
  activeSpeaker,
  typingCharacters,
  onOpenCharacters,
}: {
  characters: RailCharacter[];
  worldLocation: { realm: string; zone: string; scene: string; detail: string } | null;
  activeSpeaker: string | null;
  typingCharacters: Set<string>;
  onOpenCharacters: () => void;
}) {
  const [avatars, setAvatars] = useState<Record<string, string>>({});
  const [treeOpen, setTreeOpen] = useState<Record<number, boolean>>({ 0: true, 1: true });

  useEffect(() => {
    let cancelled = false;
    const load = async () => {
      const result: Record<string, string> = {};
      for (const c of characters) {
        try {
          const avatar = await invoke<string>("get_character_avatar", { characterId: c.id });
          if (avatar) result[c.id] = avatar;
        } catch {
          // A missing avatar is a degraded card, not an error: the strip and
          // the roster both fall back to the surname.
        }
      }
      if (!cancelled) setAvatars(result);
    };
    if (characters.length > 0) void load();
    return () => {
      cancelled = true;
    };
  }, [characters]);

  const present = characters.filter((c) => c.active);
  const tree = worldLocation ? splitLocation(`${worldLocation.realm}:${worldLocation.zone}:${worldLocation.scene}:${worldLocation.detail}`) : [];

  // Group the present cast by location so the tree can hang avatars on the
  // leaf they are standing in. Keyed by the joined path, not by character id.
  const byLocation = new Map<string, RailCharacter[]>();
  for (const c of present) {
    const key = c.location ?? "";
    const list = byLocation.get(key) ?? [];
    list.push(c);
    byLocation.set(key, list);
  }

  return (
    <aside className="bg-[var(--bg-rail)] border-r border-[var(--edge-hairline)] flex flex-col overflow-hidden">
      {/* ── 场景树（空间真值） ── */}
      <div className="px-3 pt-3 pb-1 flex items-center justify-between">
        <span className="text-[10px] font-semibold uppercase tracking-[.09em] text-[var(--fg-faint)]">
          场景
        </span>
      </div>
      <div className="px-3 pb-2 text-xs">
        {tree.length === 0 ? (
          <div className="text-xs text-[var(--fg-faint)] py-3 text-center">暂无场景信息</div>
        ) : (
          tree.map((node, i) => {
            const path = tree.slice(0, i + 1).join(":");
            const faces = byLocation.get(path) ?? [];
            const isCurrent = i === tree.length - 1;
            const open = treeOpen[i] ?? true;
            return (
              <div key={path}>
                <div
                  className={`flex items-center gap-1.5 py-0.5 ${isCurrent ? "text-[var(--fg)] font-semibold" : "text-[var(--fg-muted)]"}`}
                  style={{ paddingLeft: i * 12 }}
                >
                  {/* The current scene carries a 2px accent mark — and it is
                      deliberately not a character colour: inside the tree a
                      colour must always mean "this is a person". */}
                  {isCurrent && <span className="w-0.5 h-3 rounded-sm bg-[var(--accent)] -ml-1.5 shrink-0" />}
                  {i < tree.length - 1 ? (
                    <button
                      onClick={() => setTreeOpen((p) => ({ ...p, [i]: !open }))}
                      className="w-3 text-[9px] text-[var(--fg-faint)] shrink-0 cursor-pointer hover:text-[var(--fg-muted)] transition-colors"
                      aria-label={open ? "折叠" : "展开"}
                    >
                      {open ? "▾" : "▸"}
                    </button>
                  ) : (
                    <span className="w-3 shrink-0" />
                  )}
                  <span className="truncate">{node}</span>
                  {faces.length > 0 && (
                    <span className="flex items-center ml-auto shrink-0">
                      {faces.slice(0, 3).map((c) => (
                        <span
                          key={c.id}
                          className="w-4 h-4 rounded-full -ml-1.5 border border-[var(--bg-rail)] bg-[oklch(.32_.015_265)] text-[oklch(.86_.005_265)] flex items-center justify-center font-serif text-[9px] first:ml-0"
                          title={rosterName(c.name)}
                        >
                          {c.name[0]}
                        </span>
                      ))}
                      {faces.length > 3 && (
                        <span className="text-[10px] text-[var(--fg-faint)] ml-1">+{faces.length - 3}</span>
                      )}
                    </span>
                  )}
                </div>
              </div>
            );
          })
        )}
      </div>

      {/* ── cast strip（时间真值，96px 固定高度）
          尺寸不是颜色：说话 88 / 在场 56 / 缺席 40。hover 绝不变尺寸，否则
          鼠标扫过整排会让所有头像依次跳动。 */}
      <div className="flex items-end gap-2 h-[96px] px-3 pt-1 pb-2 border-y border-[var(--edge-hairline)] bg-[var(--bg-canvas)] overflow-hidden">
        {characters.length === 0 && (
          <div className="text-xs text-[var(--fg-faint)] py-3">无角色</div>
        )}
        {characters.map((c) => {
          const speaking = activeSpeaker === c.id;
          const typing = typingCharacters.has(c.id);
          const size = speaking ? 88 : c.active ? 56 : 40;
          const avatar = avatars[c.id];
          return (
            <div key={c.id} className="flex flex-col items-center gap-1.5 shrink-0" title={rosterName(c.name)}>
              <div className="relative" style={{ width: size, height: size }}>
                {avatar ? (
                  <img
                    src={avatar}
                    alt={rosterName(c.name)}
                    className={`w-full h-full rounded-full object-cover border transition-[border-color,opacity] duration-200 ${
                      speaking ? "border-[var(--edge-strong)] opacity-100" : c.active ? "border-[var(--edge-border)] opacity-50" : "border-dashed border-[var(--edge-border)] opacity-60"
                    }`}
                  />
                ) : (
                  <div
                    className={`w-full h-full rounded-full border bg-[oklch(.32_.015_265)] text-[oklch(.90_.005_265)] flex items-center justify-center font-serif transition-[border-color,opacity] duration-200 ${
                      speaking
                        ? "border-[var(--edge-strong)] opacity-100 text-2xl"
                        : c.active
                          ? "border-[var(--edge-border)] opacity-50 text-base"
                          : "border-dashed border-[var(--edge-border)] opacity-60 text-[13px]"
                    }`}
                  >
                    {c.name[0]}
                  </div>
                )}
                {typing && (
                  <span className="absolute -bottom-1 left-1/2 -translate-x-1/2 flex gap-0.5">
                    <span className="w-[3px] h-[3px] rounded-full bg-[var(--accent)] animate-bounce" style={{ animationDelay: "0ms" }} />
                    <span className="w-[3px] h-[3px] rounded-full bg-[var(--accent)] animate-bounce" style={{ animationDelay: "150ms" }} />
                    <span className="w-[3px] h-[3px] rounded-full bg-[var(--accent)] animate-bounce" style={{ animationDelay: "300ms" }} />
                  </span>
                )}
              </div>
              {/* 名牌：说话者 1px accent 下划线 200ms 划入 */}
              <span
                className={`text-[10px] whitespace-nowrap relative ${speaking ? "text-[var(--fg)]" : "text-[var(--fg-muted)]"}`}
              >
                {rosterName(c.name)}
                <span
                  className={`absolute left-0 right-0 -bottom-0.5 h-px bg-[var(--accent)] origin-center transition-transform duration-200 ${
                    speaking ? "scale-x-100" : "scale-x-0"
                  }`}
                />
              </span>
            </div>
          );
        })}
      </div>

      {/* ── 角色库（作者工作台） ── */}
      <div className="px-3 pt-2 flex items-center justify-between">
        <span className="text-[10px] font-semibold uppercase tracking-[.09em] text-[var(--fg-faint)]">
          角色库 <b className="text-[var(--fg-subtle)] font-semibold">{characters.length}</b>
        </span>
        <button
          onClick={onOpenCharacters}
          className="text-[10px] text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors cursor-pointer"
        >
          管理
        </button>
      </div>
      <div className="flex-1 overflow-y-auto px-3 pb-3">
        {characters.length === 0 ? (
          <div className="text-xs text-[var(--fg-faint)] py-3 text-center">无角色</div>
        ) : (
          characters.map((c) => (
            <div key={c.id} className="flex items-center gap-2 py-1.5 border-b border-[var(--edge-hairline)] last:border-b-0 text-xs">
              <span
                className={`w-5 h-5 rounded-full shrink-0 bg-[oklch(.32_.015_265)] border border-[var(--edge-border)] flex items-center justify-center font-serif text-[10px] text-[oklch(.86_.005_265)]`}
              >
                {c.name[0]}
              </span>
              <span className="text-[var(--fg)] font-medium truncate">{rosterName(c.name)}</span>
              <span className="ml-auto text-[10px] text-[var(--fg-faint)] whitespace-nowrap truncate max-w-[110px]">
                {c.active ? splitLocation(c.location).slice(-1)[0] ?? c.location : "未到场"}
              </span>
              {/* 生命状态：正常无色，病重才显 */}
              <span className={`w-[5px] h-[5px] rounded-full shrink-0 ${lifeDot(c.health)}`} title={c.health ?? "正常"} />
            </div>
          ))
        )}
      </div>
    </aside>
  );
}
