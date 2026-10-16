import { useState, useCallback } from "react";

export interface NarrativePerspective {
  selected: string | null;
  toggle: (characterId: string) => void;
}

// ⭐ Bilingual-ready
export function useNarrativePerspective(): NarrativePerspective {
  const [selected, setSelected] = useState<string | null>(null);

  const toggle = useCallback((characterId: string) => {
    setSelected((prev) => (prev === characterId ? null : characterId));
  }, []);

  return { selected, toggle };
}
