import { useCallback, useEffect, useMemo, useState } from "react";
import { toast } from "sonner";
import {
  characterChapterLines,
  getSessionRoster,
  getWorldBackground,
  listSessions,
  setWorldBackground,
  WORLD_BACKGROUND_CHANGED,
  type ChapterLineDto,
  type SessionRosterEntryDto,
  type SessionSummaryDto,
} from "../api";
import { MANAGER_TOKENS_CSS } from "../layout/managerTokens";
import { SessionListColumn } from "../layout/SessionListColumn";
import { useBackGuard } from "../layout/useBackGuard";
import { ManagerListChrome, ManagerListToggle, usePhoneListDrawer } from "../layout/phoneListDrawer";
import { AvatarBadge } from "../character/AvatarBadge";
import { useSquareAvatarMap } from "../character/useSquareAvatar";
import { MemoryPanel } from "./MemoryPanel";
import { StoryBook } from "./StoryBook";
import { imageFileToDataUrl } from "./background";

export type WorldTab = "book" | "characters" | "background" | "lore" | "scenes";

const TABS: { id: WorldTab; label: string }[] = [
  { id: "book", label: "故事书" },
  { id: "characters", label: "角色记忆" },
  { id: "background", label: "背景" },
  { id: "lore", label: "设定集" },
  { id: "scenes", label: "场景" },
];

export interface WorldManagerProps {
  /** 打开时选中的世界。 */
  sessionId: string | null;
  /** 正在跑的世界（左列「当前」徽章）。 */
  currentSessionId?: string | null;
  initialTab?: WorldTab;
  onClose: () => void;
  /** 打开那个世界的设定集管理页。 */
  onOpenLore: (sessionId: string) => void;
  /** 打开那个世界的场景管理页。 */
  onOpenScenes: (sessionId: string) => void;
  /** 打开角色页（角色状态在那里）。 */
  onOpenCharacter?: (characterId: string) => void;
}

/**
 * 世界管理：一个世界下面的故事书、角色记忆（及状态）、背景、设定集、场景。
 *
 * 外壳与角色管理、场景管理同一套（左列世界、右侧详情）。设定集与场景沿用已有的
 * 管理页，这里只是入口；故事书、角色记忆、背景住在这一页。
 */
export function WorldManager({
  sessionId,
  currentSessionId,
  initialTab = "book",
  onClose,
  onOpenLore,
  onOpenScenes,
  onOpenCharacter,
}: WorldManagerProps) {
  const [sessions, setSessions] = useState<SessionSummaryDto[]>([]);
  const [loadingSessions, setLoadingSessions] = useState(true);
  const [sessionsError, setSessionsError] = useState<string | null>(null);
  const [reloadSessions, setReloadSessions] = useState(0);
  const [selectedId, setSelectedId] = useState<string | null>(sessionId);
  const [tab, setTab] = useState<WorldTab>(initialTab);
  const [roster, setRoster] = useState<SessionRosterEntryDto[]>([]);
  const listDrawer = usePhoneListDrawer();

  useBackGuard(() => {
    if (listDrawer.open) listDrawer.hide();
    else onClose();
  });

  useEffect(() => {
    let cancelled = false;
    setSessionsError(null);
    void listSessions()
      .then((rows) => {
        if (cancelled) return;
        setSessions(rows);
        setSelectedId((prev) => prev ?? rows[0]?.session_id ?? null);
      })
      .catch((e) => !cancelled && setSessionsError(String(e)))
      .finally(() => !cancelled && setLoadingSessions(false));
    return () => {
      cancelled = true;
    };
  }, [reloadSessions]);

  useEffect(() => {
    setRoster([]);
    if (!selectedId) return;
    let cancelled = false;
    void getSessionRoster(selectedId)
      .then((rows) => !cancelled && setRoster(rows))
      .catch(() => !cancelled && setRoster([]));
    return () => {
      cancelled = true;
    };
  }, [selectedId]);

  const names = useMemo(() => {
    const map: Record<string, string> = {};
    for (const row of roster) if (row.name) map[row.character_id] = row.name;
    return map;
  }, [roster]);

  const title = sessions.find((s) => s.session_id === selectedId)?.title ?? "";

  return (
    <>
      <style>{MANAGER_TOKENS_CSS}</style>
      <div className="relative flex h-full flex-col overflow-hidden" data-testid="world-manager">
        <header
          className="flex shrink-0 items-center gap-2 border-b px-4 sm:gap-3"
          style={{ minHeight: 44, borderColor: "color-mix(in srgb, var(--border) 60%, transparent)" }}
        >
          <button className="cm-btn-page" onClick={onClose}>
            ← 返回
          </button>
          <span className="cm-page-title">世界管理</span>
          {listDrawer.phone && (
            <ManagerListToggle label="世界栏" expanded={listDrawer.open} onClick={listDrawer.toggle} />
          )}
          {title ? <span className="truncate font-serif text-sm text-muted-foreground">{title}</span> : null}
        </header>

        <div className="mgr-split min-h-0 flex-1 overflow-hidden" style={{ "--mgr-list-w": "220px" } as React.CSSProperties}>
          <aside
            data-slot="manager-list"
            data-open={listDrawer.open}
            className="flex min-h-0 flex-col overflow-hidden border-r"
            style={{ borderColor: "color-mix(in srgb, var(--border) 60%, transparent)" }}
          >
            <SessionListColumn
              sessions={sessions}
              loading={loadingSessions}
              error={sessionsError}
              onRetry={() => setReloadSessions((n) => n + 1)}
              currentSessionId={currentSessionId}
              selectedId={selectedId}
              onSelect={(id) => {
                setSelectedId(id);
                listDrawer.hide();
              }}
            />
          </aside>

          <section data-slot="manager-detail" className="flex min-w-0 flex-col overflow-hidden">
            <div
              role="tablist"
              aria-label="世界管理分页"
              className="flex shrink-0 gap-1 overflow-x-auto border-b px-3 py-2"
              style={{ borderColor: "color-mix(in srgb, var(--border) 60%, transparent)" }}
            >
              {TABS.map((t) => (
                <button
                  key={t.id}
                  role="tab"
                  aria-selected={tab === t.id}
                  className="cm-btn-page shrink-0"
                  aria-pressed={tab === t.id}
                  onClick={() => setTab(t.id)}
                >
                  {t.label}
                </button>
              ))}
            </div>
            <div className="min-h-0 flex-1 overflow-hidden">
              {!selectedId ? (
                <p className="p-6 text-sm text-muted-foreground">还没有任何世界。</p>
              ) : tab === "book" ? (
                <StoryBook key={selectedId} sessionId={selectedId} names={names} />
              ) : tab === "characters" ? (
                <WorldCharacters
                  key={selectedId}
                  sessionId={selectedId}
                  roster={roster}
                  onOpenCharacter={onOpenCharacter}
                />
              ) : tab === "background" ? (
                <WorldBackgroundPane key={selectedId} sessionId={selectedId} />
              ) : tab === "lore" ? (
                <EntryPane
                  text="设定集按标准章节整理：世界总纲、地区与地理、势力与组织等。"
                  action="打开设定集"
                  onClick={() => onOpenLore(selectedId)}
                />
              ) : (
                <EntryPane
                  text="场景树分界、域、场、处四层，角色的位置都落在场景树上。"
                  action="打开场景"
                  onClick={() => onOpenScenes(selectedId)}
                />
              )}
            </div>
          </section>
        </div>
        <ManagerListChrome phone={listDrawer.phone} open={listDrawer.open} onClose={listDrawer.hide} />
      </div>
    </>
  );
}

function EntryPane({ text, action, onClick }: { text: string; action: string; onClick: () => void }) {
  return (
    <div className="flex flex-col items-start gap-3 p-6 text-sm">
      <p className="text-muted-foreground">{text}</p>
      <button className="cm-btn-page" onClick={onClick}>
        {action}
      </button>
    </div>
  );
}

/** 角色记忆：本世界的角色名册，选一个看 TA 的记忆与参与过的对话。 */
function WorldCharacters({
  sessionId,
  roster,
  onOpenCharacter,
}: {
  sessionId: string;
  roster: SessionRosterEntryDto[];
  onOpenCharacter?: (characterId: string) => void;
}) {
  const [selected, setSelected] = useState<string | null>(null);
  const [lines, setLines] = useState<ChapterLineDto[] | null>(null);
  const avatars = useSquareAvatarMap(roster.map((r) => r.character_id));

  useEffect(() => {
    setSelected((prev) => prev ?? roster[0]?.character_id ?? null);
  }, [roster]);

  useEffect(() => {
    setLines(null);
    if (!selected) return;
    let cancelled = false;
    void characterChapterLines(sessionId, selected, [])
      .then((rows) => !cancelled && setLines(rows))
      .catch(() => !cancelled && setLines([]));
    return () => {
      cancelled = true;
    };
  }, [selected, sessionId]);

  const entry = roster.find((r) => r.character_id === selected);

  if (roster.length === 0) {
    return <p className="p-6 text-sm text-muted-foreground">本世界还没有角色。</p>;
  }

  return (
    <div className="flex h-full min-h-0 flex-col sm:flex-row">
      <nav
        aria-label="本世界的角色"
        className="flex shrink-0 gap-1 overflow-x-auto border-b p-3 sm:w-56 sm:flex-col sm:overflow-y-auto sm:border-b-0 sm:border-r"
        style={{ borderColor: "color-mix(in srgb, var(--border) 60%, transparent)" }}
      >
        {roster.map((r) => (
          <button
            key={r.character_id}
            type="button"
            aria-current={r.character_id === selected}
            className="flex shrink-0 items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm hover:bg-accent"
            style={{ background: r.character_id === selected ? "var(--accent)" : undefined }}
            onClick={() => setSelected(r.character_id)}
          >
            <AvatarBadge src={avatars[r.character_id]} name={r.name ?? r.character_id} size={24} />
            <span className="truncate">{r.name ?? r.character_id}</span>
          </button>
        ))}
      </nav>
      <section className="min-h-0 min-w-0 flex-1 overflow-y-auto p-4 sm:p-6">
        {selected && entry ? (
          <div className="flex flex-col gap-5">
            <div className="flex items-center gap-3">
              <AvatarBadge src={avatars[selected]} name={entry.name ?? selected} size={40} />
              <span className="font-serif text-lg">{entry.name ?? selected}</span>
              {onOpenCharacter ? (
                <button className="cm-btn-page ml-auto" onClick={() => onOpenCharacter(selected)}>
                  角色状态
                </button>
              ) : null}
            </div>
            <MemoryPanel sessionId={sessionId} characterId={selected} />
            <div className="flex flex-col gap-1.5">
              <span className="text-xs text-muted-foreground">在故事书各章里参与过的对话</span>
              {lines === null ? (
                <p className="text-xs text-muted-foreground">正在读取…</p>
              ) : lines.length === 0 ? (
                <p className="text-xs text-muted-foreground">还没有分进章节的对话。</p>
              ) : (
                <ol className="flex flex-col gap-1.5">
                  {lines.map((l) => (
                    <li
                      key={l.turn_id}
                      className="text-sm leading-relaxed"
                      style={{ fontWeight: l.speaker === selected ? 600 : undefined }}
                    >
                      <span className="text-muted-foreground">{l.name ?? l.speaker}：</span>
                      {l.body}
                    </li>
                  ))}
                </ol>
              )}
            </div>
          </div>
        ) : null}
      </section>
    </div>
  );
}

/** 世界背景：也是聊天区的背景。 */
function WorldBackgroundPane({ sessionId }: { sessionId: string }) {
  const [current, setCurrent] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      setCurrent(await getWorldBackground(sessionId));
    } catch {
      setCurrent("");
    }
  }, [sessionId]);

  useEffect(() => {
    void load();
  }, [load]);

  const save = async (value: string, done: string) => {
    setBusy(true);
    try {
      await setWorldBackground(sessionId, value);
      setCurrent(value);
      window.dispatchEvent(new CustomEvent(WORLD_BACKGROUND_CHANGED, { detail: { sessionId } }));
      toast.success(done);
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="flex flex-col gap-4 p-6 text-sm">
      <p className="text-muted-foreground">世界背景同时是聊天区的背景，文字区会自动压暗以保持可读。</p>
      <div
        data-slot="world-background-preview"
        className="flex aspect-video w-full max-w-xl items-center justify-center overflow-hidden rounded-lg border"
        style={{
          backgroundImage: current ? `url(${current})` : undefined,
          backgroundSize: "cover",
          backgroundPosition: "center",
        }}
      >
        {current === null ? (
          <span className="text-xs text-muted-foreground">正在读取…</span>
        ) : current === "" ? (
          <span className="text-xs text-muted-foreground">还没有背景</span>
        ) : null}
      </div>
      <div className="flex gap-2">
        <label className="cm-btn-page cursor-pointer" aria-disabled={busy}>
          上传背景
          <input
            type="file"
            accept="image/*"
            className="hidden"
            disabled={busy}
            onChange={async (e) => {
              const file = e.target.files?.[0];
              e.target.value = "";
              if (!file) return;
              try {
                await save(await imageFileToDataUrl(file), "背景已更新");
              } catch (err) {
                toast.error(String(err));
              }
            }}
          />
        </label>
        {current ? (
          <button className="cm-btn-page" disabled={busy} onClick={() => void save("", "背景已清除")}>
            清除背景
          </button>
        ) : null}
      </div>
    </div>
  );
}
