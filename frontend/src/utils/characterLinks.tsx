import React from "react";

// Minimal shape needed by the link builder — mirrors the `Character` interface
// in App.tsx so this module is self-contained and can be imported by any
// component that holds a roster.
export interface CharacterLinkTarget {
  id: string;
  name: string;
}

//
// Matching is on the roster the UI already holds, so a name nobody on stage
// mentions stays plain text. Over-eager linking would make prose full of links
// to people who are not there.
//
/** Longest-first, so 陆迟小 wins over a bare 陆迟 when both are on stage. */
export function characterNamePattern(characters: CharacterLinkTarget[]): RegExp | null {
  const names = [...new Set(characters.map((c) => c.name.trim()))]
    .filter((n) => n.length > 0)
    // Escaped because a name is author-supplied text and may hold regex
    // metacharacters; `new RegExp` on an unescaped name is an injection.
    .sort((a, b) => b.length - a.length)
    .map((n) => n.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  if (names.length === 0) return null;
  return new RegExp(names.join("|"), "g");
}

export function withCharacterLinks(text: string, characters: CharacterLinkTarget[]): React.ReactNode {
  const pattern = characterNamePattern(characters);
  if (!pattern) return text;
  const byName = new Map(characters.map((c) => [c.name.trim(), c]));

  const out: React.ReactNode[] = [];
  let cursor = 0;
  // A fresh regex per call: `lastIndex` survives on the object, and a shared
  // one would make the second message on screen start mid-string.
  const scanner = new RegExp(pattern.source, "g");
  for (let m = scanner.exec(text); m; m = scanner.exec(text)) {
    const at = m.index;
    if (at > cursor) out.push(text.slice(cursor, at));
    const who = byName.get(m[0]);
    out.push(
      <a
        key={`${at}-${m[0]}`}
        href={`#/character/${who?.id ?? ""}`}
        className="underline decoration-dotted underline-offset-2 hover:text-[var(--accent)]"
        title={who?.id}
      >
        {m[0]}
      </a>,
    );
    cursor = at + m[0].length;
  }
  if (cursor < text.length) out.push(text.slice(cursor));
  return out.length > 0 ? out : text;
}
