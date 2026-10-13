import { useState, useRef, useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";
import { CharacterCardPage } from "../character/CharacterCardPage";

interface Character {
  id: string;
  name: string;
  active: boolean;
  health?: string;
  location?: string;
}

function useResizableSidebar(initialWidth: number, minWidth: number, maxWidth: number) {
  const [width, setWidth] = useState(initialWidth);
  const [collapsed, setCollapsed] = useState(false);
  const isDragging = useRef(false);

  const onMouseDown = useCallback(() => {
    isDragging.current = true;
    const onMouseMove = (e: MouseEvent) => {
      if (!isDragging.current) return;
      const newWidth = Math.max(minWidth, Math.min(maxWidth, e.clientX));
      setWidth(newWidth);
    };
    const onMouseUp = () => {
      isDragging.current = false;
      document.removeEventListener("mousemove", onMouseMove);
      document.removeEventListener("mouseup", onMouseUp);
    };
    document.addEventListener("mousemove", onMouseMove);
    document.addEventListener("mouseup", onMouseUp);
  }, [minWidth, maxWidth]);

  return { width, collapsed, setCollapsed, onMouseDown };
}

export function CharacterList({ characters, onHover, cardsDir, onOpenCharacterManager }: {
  characters: Character[];
  onHover: (char: Character | null) => void,
  cardsDir: string;
  onOpenCharacterManager: () => void;
}) {
  const { width, collapsed, setCollapsed, onMouseDown } = useResizableSidebar(192, 140, 320);
  const [addCharId, setAddCharId] = useState("");
  const [showAddDialog, setShowAddDialog] = useState(false);
  const [addError, setAddError] = useState<string | null>(null);
  const [browserCardId, setBrowserCardId] = useState<string | null>(null);
  const [showCreateDialog, setShowCreateDialog] = useState(false);
  const [createForm, setCreateForm] = useState({
    name: "",
    species: "",
    identity: "",
    personality: "",
    principles: "",
  });
  const [createError, setCreateError] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);

  const handleAddCharacter = async () => {
    if (!addCharId.trim()) return;
    try {
      await invoke("add_character_to_session", {
        cardsDir: cardsDir,
        characterId: addCharId.trim(),
      });
      setShowAddDialog(false);
      setAddCharId("");
      setAddError(null);
    } catch (e: any) {
      setAddError(e?.toString() || "添加角色失败");
    }
  };

  const handleCreateCharacter = async () => {
    if (!createForm.name.trim()) {
      setCreateError("角色名不能为空");
      return;
    }
    if (!createForm.species.trim()) {
      setCreateError("种族/身份不能为空");
      return;
    }
    setCreating(true);
    setCreateError(null);
    try {
      await invoke("create_character", {
        cardsDir: cardsDir,
        name: createForm.name.trim(),
        species: createForm.species.trim(),
        coreIdentity: createForm.identity.trim(),
        corePersonality: createForm.personality
          .split(";")
          .map((s) => s.trim())
          .filter(Boolean),
        corePrinciples: createForm.principles
          .split(";")
          .map((s) => s.trim())
          .filter(Boolean),
      });
      setShowCreateDialog(false);
      setCreateForm({ name: "", species: "", identity: "", personality: "", principles: "" });
      setCreateError(null);
    } catch (e: any) {
      setCreateError(e?.toString() || "创建角色失败");
    } finally {
      setCreating(false);
    }
  };

  const handleCharacterClick = (c: Character) => {
    setBrowserCardId(c.id);
    onHover(null);
  };

  if (collapsed) {
    return (
      <div className="w-10 border-r border-[var(--border)] bg-[var(--bg-card)] flex flex-col items-center py-2">
        <button
          onClick={() => setCollapsed(false)}
          className="text-[var(--fg-muted)] hover:text-[var(--fg)] text-lg transition-colors"
          title="展开"
        >
          ▶
        </button>
        {characters.map((c) => (
          <div
            key={c.id}
            className="w-6 h-6 rounded-full bg-[var(--bg-hover)] flex items-center justify-center text-[10px] mt-2 cursor-pointer hover:bg-[var(--border)]"
            title={c.name}
          >
            {c.name[0]}
          </div>
        ))}
      </div>
    );
  }

  return (
    <div className="flex">
      <aside className="border-r border-[var(--border)] bg-[var(--bg-card)] flex flex-col" style={{ width }}>
        <div className="px-3 py-2 text-xs font-semibold text-[var(--fg-muted)] uppercase tracking-wider border-b border-[var(--border)] flex items-center justify-between">
          <span>出场人物</span>
          <div className="flex items-center gap-2">
            <button
              onClick={() => setShowCreateDialog(true)}
              className="text-[10px] text-[var(--accent)] hover:underline transition-colors"
              title="新建角色卡"
            >
              + 新建
            </button>
            <button
              onClick={() => setShowAddDialog(true)}
              className="text-[10px] text-[var(--accent)] hover:underline transition-colors"
              title="添加角色到当前会话"
            >
              + 添加
            </button>
            <button
              onClick={onOpenCharacterManager}
              className="text-[10px] text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors"
              title="角色卡管理"
            >
              ☰
            </button>
            <button
              onClick={() => setCollapsed(true)}
              className="text-[10px] text-[var(--fg-muted)] hover:text-[var(--fg)] transition-colors"
              title="折叠"
            >
              ◀
            </button>
          </div>
        </div>
        <div className="flex-1 overflow-y-auto">
          {characters.length === 0 ? (
            <div className="px-3 py-4 text-xs text-[var(--fg-muted)] text-center">
              暂无角色<br />点击「新建故事」开始
            </div>
          ) : (
            characters.map((c) => (
              <div
                key={c.id}
                className={`flex items-center gap-2 px-3 py-2 cursor-pointer hover:bg-[var(--bg-hover)] transition-colors ${
                  c.active ? "bg-[var(--bg-hover)]" : ""
                }`}
                onMouseEnter={() => onHover(c)}
                onMouseLeave={() => onHover(null)}
                onClick={() => handleCharacterClick(c)}
              >
                <span
                  className={`w-2 h-2 rounded-full ${
                    c.active ? "bg-[var(--success)]" : "bg-[var(--idle)]"
                  }`}
                />
                <div className="flex flex-col min-w-0">
                  <span className="truncate">{c.name}</span>
                  {c.location && (
                    <span className="text-[10px] text-[var(--fg-muted)] truncate">
                      {c.location}
                    </span>
                  )}
                </div>
              </div>
            ))
          )}
        </div>
      </aside>
      <div
        className="w-1 cursor-col-resize bg-[var(--border)] hover:bg-[var(--accent)] transition-colors"
        onMouseDown={onMouseDown}
      />

      {browserCardId && (
        <div className="fixed inset-0 z-40 bg-[var(--bg)]">
          <CharacterCardPage
            characterId={browserCardId}
            cardsDir={cardsDir}
            runtime={
              characters.find((c) => c.id === browserCardId) ?? null
            }
            onClose={() => setBrowserCardId(null)}
          />
        </div>
      )}

      {showAddDialog && (
        <div className="fixed inset-0 bg-black/50 flex items-center justify-center z-50">
          <div className="bg-[var(--bg-card)] border border-[var(--border)] rounded-lg p-6 w-96">
            <h3 className="text-lg font-bold text-[var(--accent)] mb-4">添加角色到会话</h3>
            <div className="space-y-3">
              <div>
                <label className="block text-sm text-[var(--fg-muted)] mb-1">角色 ID</label>
                <input
                  value={addCharId}
                  onChange={(e) => setAddCharId(e.target.value)}
                  placeholder="char_00000125"
                  className="w-full bg-[var(--bg)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                />
              </div>
              {addError && (
                <div className="text-sm text-[var(--error)]">{addError}</div>
              )}
            </div>
            <div className="mt-4 flex gap-3 justify-end">
              <button
                onClick={() => {
                  setShowAddDialog(false);
                  setAddError(null);
                }}
                className="px-4 py-2 bg-[var(--bg-hover)] hover:bg-[var(--border)] rounded transition-colors"
              >
                取消
              </button>
              <button
                onClick={handleAddCharacter}
                className="px-4 py-2 bg-[var(--accent)] text-[var(--bg)] rounded font-medium hover:bg-[var(--accent-dim)] transition-colors"
              >
                添加并重启会话
              </button>
            </div>
          </div>
        </div>
      )}

      {showCreateDialog && (
        <div className="fixed inset-0 bg-black/50 flex items-center justify-center z-50">
          <div className="bg-[var(--bg-card)] border border-[var(--border)] rounded-lg p-6 w-[28rem]">
            <h3 className="text-lg font-bold text-[var(--accent)] mb-4">新建角色卡</h3>
            <div className="space-y-3">
              <div>
                <label className="block text-sm text-[var(--fg-muted)] mb-1">角色名 *</label>
                <input
                  value={createForm.name}
                  onChange={(e) => setCreateForm(f => ({ ...f, name: e.target.value }))}
                  placeholder="角色名称"
                  className="w-full bg-[var(--bg)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                />
              </div>
              <div>
                <label className="block text-sm text-[var(--fg-muted)] mb-1">种族/身份 *</label>
                <input
                  value={createForm.species}
                  onChange={(e) => setCreateForm(f => ({ ...f, species: e.target.value }))}
                  placeholder="人类、精灵、机器人…"
                  className="w-full bg-[var(--bg)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                />
              </div>
              <div>
                <label className="block text-sm text-[var(--fg-muted)] mb-1">核心身份</label>
                <input
                  value={createForm.identity}
                  onChange={(e) => setCreateForm(f => ({ ...f, identity: e.target.value }))}
                  placeholder="这个角色是谁？"
                  className="w-full bg-[var(--bg)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                />
              </div>
              <div>
                <label className="block text-sm text-[var(--fg-muted)] mb-1">性格（分号分隔）</label>
                <input
                  value={createForm.personality}
                  onChange={(e) => setCreateForm(f => ({ ...f, personality: e.target.value }))}
                  placeholder="勇敢; 好奇; 固执"
                  className="w-full bg-[var(--bg)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                />
              </div>
              <div>
                <label className="block text-sm text-[var(--fg-muted)] mb-1">原则（分号分隔）</label>
                <input
                  value={createForm.principles}
                  onChange={(e) => setCreateForm(f => ({ ...f, principles: e.target.value }))}
                  placeholder="永不放弃; 保护弱者"
                  className="w-full bg-[var(--bg)] border border-[var(--border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
                />
              </div>
              {createError && (
                <div className="text-sm text-[var(--error)]">{createError}</div>
              )}
            </div>
            <div className="mt-4 flex gap-3 justify-end">
              <button
                onClick={() => {
                  setShowCreateDialog(false);
                  setCreateError(null);
                }}
                className="px-4 py-2 bg-[var(--bg-hover)] hover:bg-[var(--border)] rounded transition-colors"
              >
                取消
              </button>
              <button
                onClick={handleCreateCharacter}
                disabled={creating}
                className="px-4 py-2 bg-[var(--accent)] text-[var(--bg)] rounded font-medium hover:bg-[var(--accent-dim)] transition-colors disabled:opacity-50"
              >
                {creating ? "创建中…" : "创建角色"}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
