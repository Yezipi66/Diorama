const ROSTER_ID = /\((char_[0-9a-zA-Z]+)\)/;

export function rosterId(name: string, index: number): string {
  const m = ROSTER_ID.exec(name);
  return m ? m[1] : `char_${index}`;
}

/** The display name with the trailing `(char_…)` id removed when present. */
export function rosterName(raw: string): string {
  return raw.replace(/\s*\((char_[0-9a-zA-Z]+)\)\s*$/, "").trim() || raw;
}
