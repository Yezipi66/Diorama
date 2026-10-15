import { useState } from "react";

export function NewStoryDialog({ onClose, onStart }: {
  onClose: () => void;
  onStart: (config: {
    store: string;
    session: string;
    user: string;
    characters: string[];
    cards_dir: string;
    window: number;
  }) => void;
}) {
  const [store, setStore] = useState("");
  const [session, setSession] = useState("");
  const [user, setUser] = useState("user_00000001");
  const [cardsDir, setCardsDir] = useState("");
  const [charInput, setCharInput] = useState("");
  const [windowSize, setWindowSize] = useState(20);

  const handleStart = () => {
    const chars = charInput.split(",").map(s => s.trim()).filter(Boolean);
    onStart({
      store,
      session: session || `story_${Date.now()}`,
      user,
      characters: chars,
      cards_dir: cardsDir,
      window: windowSize,
    });
  };

  return (
    <div className="fixed inset-0 bg-[var(--bg-canvas)] z-50 overflow-y-auto">
      <div className="max-w-2xl mx-auto py-8 px-4">
        <div className="flex items-center justify-between mb-6">
          <h2 className="text-xl font-bold text-[var(--accent)]">新建故事</h2>
          <button
            onClick={onClose}
            className="px-3 py-1 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-sm transition-colors"
          >
            取消
          </button>
        </div>

        <div className="space-y-4">
          <div>
            <label className="block text-sm text-[var(--fg-muted)] mb-1">故事名称（Session）</label>
            <input
              value={session}
              onChange={(e) => setSession(e.target.value)}
              placeholder="留空自动生成"
              className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
            />
          </div>
          <div>
            <label className="block text-sm text-[var(--fg-muted)] mb-1">数据库路径（Store）</label>
            <input
              value={store}
              onChange={(e) => setStore(e.target.value)}
              placeholder="留空使用默认路径"
              className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
            />
          </div>
          <div>
            <label className="block text-sm text-[var(--fg-muted)] mb-1">角色卡目录</label>
            <input
              value={cardsDir}
              onChange={(e) => setCardsDir(e.target.value)}
              placeholder="留空使用默认路径"
              className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
            />
          </div>
          <div>
            <label className="block text-sm text-[var(--fg-muted)] mb-1">用户 ID</label>
            <input
              value={user}
              onChange={(e) => setUser(e.target.value)}
              className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
            />
          </div>
          <div>
            <label className="block text-sm text-[var(--fg-muted)] mb-1">角色列表（逗号分隔）</label>
            <input
              value={charInput}
              onChange={(e) => setCharInput(e.target.value)}
              placeholder="char_00000113, char_00000125"
              className="w-full bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
            />
          </div>
          <div>
            <label className="block text-sm text-[var(--fg-muted)] mb-1">窗口大小</label>
            <input
              type="number"
              value={windowSize}
              onChange={(e) => setWindowSize(parseInt(e.target.value) || 20)}
              min={5}
              max={100}
              className="w-32 bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded px-3 py-2 text-sm focus:outline-none focus:border-[var(--accent)]"
            />
          </div>
        </div>

        <div className="mt-8 flex gap-3">
          <button
            onClick={handleStart}
            className="px-6 py-2 bg-[var(--accent)] text-[var(--bg-canvas)] rounded font-medium hover:opacity-85 transition-opacity"
          >
            开始故事
          </button>
          <button
            onClick={onClose}
            className="px-4 py-2 bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] rounded transition-colors"
          >
            取消
          </button>
        </div>
      </div>
    </div>
  );
}
