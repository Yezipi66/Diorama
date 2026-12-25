import { describe, expect, it } from "vitest";

import { COMMON_EMOTIONS, fillEmotionsByLabel, fromDraft } from "./VoiceSection";

const base = {
  voice: "mikael/neutral",
  model: "",
  speed: "",
  instructions: "",
  toneAsInstructions: false,
  extra: "",
  tones: [],
  emotions: {} as Record<string, { voice: string; speed: string }>,
};

describe("情绪表", () => {
  it("按标签名填只填空行，保留已填的", () => {
    const d = fillEmotionsByLabel(
      { ...base, emotions: { anger: { voice: "mikael/怒", speed: "" } } },
      COMMON_EMOTIONS,
    );
    expect(d.emotions.anger.voice).toBe("mikael/怒");
    expect(d.emotions.joy.voice).toBe("mikael/joy");
    expect(Object.keys(d.emotions)).toHaveLength(COMMON_EMOTIONS.length);
  });

  it("默认声音没有斜杠时不填", () => {
    const d = fillEmotionsByLabel({ ...base, voice: "alloy" }, COMMON_EMOTIONS);
    expect(d.emotions).toEqual({});
  });

  it("空行不进音色，语速不对报错", () => {
    const ok = fromDraft({
      ...base,
      emotions: { joy: { voice: "mikael/joy", speed: "" }, fear: { voice: " ", speed: "" } },
    });
    expect("profile" in ok && ok.profile.emotions).toEqual({ joy: { voice: "mikael/joy", speed: null } });
    const bad = fromDraft({ ...base, emotions: { joy: { voice: "", speed: "快" } } });
    expect("error" in bad).toBe(true);
  });
});
