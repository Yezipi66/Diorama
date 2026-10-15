import type { Message } from "../../types/Message";

interface Character {
  id: string;
  name: string;
  active: boolean;
  health?: string;
  location?: string;
}

interface DirectorBarProps {
  messages: Message[];
  characters: Character[];
  activeSpeaker?: string | null;
}

// ⭐ Bilingual-ready
export function DirectorBar({ messages, characters, activeSpeaker }: DirectorBarProps) {
  const lastCharacterMsg = [...messages].reverse().find((m) => m.role === "character");
  const currentSpeakerName = lastCharacterMsg?.characterName ?? activeSpeaker ?? "—";

  const presentCharacters = characters.filter((c) => c.active);
  const candidateNames = presentCharacters.map((c) => c.name);

  return (
    <div className="text-[11px] text-[var(--fg-subtle)] flex items-center gap-[7px] px-2 py-[3px] mb-[10px] rounded-md cursor-pointer border border-transparent hover:bg-[var(--bg-rail)] hover:border-[var(--edge-hairline)] hover:text-[var(--fg-muted)] transition-colors group">
      <span>下一位</span>
      <span className="text-[var(--fg)] font-medium">{currentSpeakerName}</span>
      <span className="ml-auto text-[9px] text-[var(--fg-faint)]">▾</span>
      <div className="grid grid-template-rows-[0fr] group-hover:grid-template-rows-[1fr] transition-[grid-template-rows] duration-[180ms] ease-in-out w-full">
        <div className="overflow-hidden">
          <div className="px-0.5 py-2">
            <div className="text-[10.5px] text-[var(--fg-faint)] leading-[1.7]">
              可发言：{candidateNames.join(" · ")}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
