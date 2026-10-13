import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

interface Character {
  id: string;
  name: string;
  active: boolean;
  health?: string;
  location?: string;
}

interface CharacterBarProps {
  characters: Character[];
  activeSpeaker?: string | null;
  typingCharacters?: Set<string>;
}

export function CharacterBar({ characters, activeSpeaker, typingCharacters = new Set() }: CharacterBarProps) {
  const [avatars, setAvatars] = useState<Record<string, string>>({});

  useEffect(() => {
    const loadAvatars = async () => {
      const result: Record<string, string> = {};
      for (const char of characters) {
        try {
          const avatar = await invoke<string>("get_character_avatar", { characterId: char.id });
          if (avatar) result[char.id] = avatar;
        } catch {
          // 头像加载失败，跳过
        }
      }
      setAvatars(result);
    };
    if (characters.length > 0) loadAvatars();
  }, [characters]);

  if (characters.length === 0) return null;

  return (
    <div className="flex items-end justify-center gap-4 px-4 py-3 border-t border-[var(--border)] bg-[var(--bg)]">
      {characters.map((char) => {
        const isActive = activeSpeaker === char.id;
        const isTyping = typingCharacters.has(char.id);
        const avatar = avatars[char.id];

        return (
          <div key={char.id} className="flex flex-col items-center gap-1.5">
            {/* 头像 */}
            <div
              className={`relative rounded-full transition-all duration-300 ${
                isActive
                  ? "w-14 h-14 ring-2 ring-[var(--accent)] shadow-lg shadow-[var(--accent)]/20"
                  : "w-10 h-10 opacity-50"
              }`}
            >
              {avatar ? (
                <img
                  src={avatar}
                  alt={char.name}
                  className="w-full h-full rounded-full object-cover"
                />
              ) : (
                <div className="w-full h-full rounded-full bg-[var(--bg-card)] flex items-center justify-center text-[var(--fg-muted)]">
                  <span className="text-lg">{char.name[0]}</span>
                </div>
              )}
              {/* 打字指示器 */}
              {isTyping && (
                <div className="absolute -bottom-1 left-1/2 -translate-x-1/2 flex gap-0.5">
                  <span className="w-1 h-1 rounded-full bg-[var(--accent)] animate-bounce" style={{ animationDelay: "0ms" }} />
                  <span className="w-1 h-1 rounded-full bg-[var(--accent)] animate-bounce" style={{ animationDelay: "150ms" }} />
                  <span className="w-1 h-1 rounded-full bg-[var(--accent)] animate-bounce" style={{ animationDelay: "300ms" }} />
                </div>
              )}
            </div>
            {/* 名字牌 */}
            <span
              className={`text-xs font-medium transition-all duration-300 ${
                isActive ? "text-[var(--accent)]" : "text-[var(--fg-muted)]"
              }`}
            >
              {char.name}
            </span>
          </div>
        );
      })}
    </div>
  );
}
