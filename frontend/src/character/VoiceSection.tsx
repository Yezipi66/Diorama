/**
 * 角色页的「语音」：这个角色用哪副嗓子说话，不同语气下换成哪种读法。
 *
 * 字段一一对应 OpenAI 兼容 `/audio/speech` 的请求体（`dio_tts::VoiceProfile`）：
 * 声音、模型、语速、读法说明，加一格原样透传的 JSON（Aurivox 的 `language`、
 * `engine_params` 之类放那里）。语气变体按括号里的关键词认，第一个命中的生效。
 *
 * 音色存在卡片旁边的文件里，不进角色卡版本历史；保存即生效，不用重进世界。
 */
import { useEffect, useRef, useState } from "react";
import { Plus, Trash2, Volume2 } from "lucide-react";
import { toast } from "sonner";

import {
  getCharacterVoice,
  saveCharacterVoice,
  ttsSpeak,
  type ToneVariantDto,
  type VoiceProfileDto,
} from "../api";

interface ToneDraft {
  name: string;
  keywords: string;
  voice: string;
  speed: string;
  instructions: string;
}

interface Draft {
  voice: string;
  model: string;
  speed: string;
  instructions: string;
  toneAsInstructions: boolean;
  extra: string;
  tones: ToneDraft[];
}

const EMPTY: Draft = {
  voice: "",
  model: "",
  speed: "",
  instructions: "",
  toneAsInstructions: false,
  extra: "",
  tones: [],
};

const PREVIEW_DEFAULT = "初次见面。今天的风有点大，进屋坐坐。";

function toDraft(p: VoiceProfileDto | null): Draft {
  if (!p) return EMPTY;
  return {
    voice: p.voice ?? "",
    model: p.model ?? "",
    speed: p.speed != null ? String(p.speed) : "",
    instructions: p.instructions ?? "",
    toneAsInstructions: !!p.tone_as_instructions,
    extra: p.extra && Object.keys(p.extra).length > 0 ? JSON.stringify(p.extra, null, 2) : "",
    tones: (p.tones ?? []).map((t) => ({
      name: t.name ?? "",
      keywords: (t.keywords ?? []).join("、"),
      voice: t.voice ?? "",
      speed: t.speed != null ? String(t.speed) : "",
      instructions: t.instructions ?? "",
    })),
  };
}

/** 草稿转成请求里的音色；格式不对时返回错误说明。 */
export function fromDraft(d: Draft): { profile: VoiceProfileDto } | { error: string } {
  const num = (raw: string, label: string): number | null | string => {
    const t = raw.trim();
    if (!t) return null;
    const n = Number(t);
    return Number.isFinite(n) && n > 0 ? n : `${label}填的不是正数。`;
  };
  const speed = num(d.speed, "语速");
  if (typeof speed === "string") return { error: speed };
  let extra: Record<string, unknown> = {};
  if (d.extra.trim()) {
    try {
      const parsed = JSON.parse(d.extra);
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
        return { error: "透传参数要写成 JSON 对象，形如 {\"language\": \"zh\"}。" };
      }
      extra = parsed as Record<string, unknown>;
    } catch {
      return { error: "透传参数不是合法的 JSON。" };
    }
  }
  const tones: ToneVariantDto[] = [];
  for (const t of d.tones) {
    const keywords = t.keywords
      .split(/[、,，\s]+/)
      .map((k) => k.trim())
      .filter(Boolean);
    if (keywords.length === 0) continue;
    const s = num(t.speed, `语气「${t.name || keywords[0]}」的语速`);
    if (typeof s === "string") return { error: s };
    tones.push({
      name: t.name.trim() || keywords[0],
      keywords,
      voice: t.voice.trim() || null,
      speed: s,
      instructions: t.instructions.trim() || null,
    });
  }
  return {
    profile: {
      voice: d.voice.trim(),
      model: d.model.trim() || null,
      speed,
      instructions: d.instructions.trim() || null,
      tone_as_instructions: d.toneAsInstructions,
      extra,
      tones,
    },
  };
}

export function VoiceSection({ characterId }: { characterId: string }) {
  const [draft, setDraft] = useState<Draft>(EMPTY);
  const [saved, setSaved] = useState<Draft>(EMPTY);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [previewText, setPreviewText] = useState(PREVIEW_DEFAULT);
  const [previewCue, setPreviewCue] = useState("");
  const [previewing, setPreviewing] = useState(false);
  const audioRef = useRef<HTMLAudioElement | null>(null);

  useEffect(() => {
    let cancelled = false;
    setLoadError(null);
    getCharacterVoice(characterId)
      .then((p) => {
        if (cancelled) return;
        const d = toDraft(p);
        setDraft(d);
        setSaved(d);
      })
      .catch((e) => !cancelled && setLoadError(String(e)));
    return () => {
      cancelled = true;
      audioRef.current?.pause();
    };
  }, [characterId]);

  const dirty = JSON.stringify(draft) !== JSON.stringify(saved);
  const set = <K extends keyof Draft>(key: K, value: Draft[K]) => setDraft((d) => ({ ...d, [key]: value }));
  const setTone = (i: number, patch: Partial<ToneDraft>) =>
    setDraft((d) => ({ ...d, tones: d.tones.map((t, j) => (j === i ? { ...t, ...patch } : t)) }));

  const save = async () => {
    const built = fromDraft(draft);
    if ("error" in built) {
      toast.error(built.error);
      return;
    }
    setSaving(true);
    try {
      await saveCharacterVoice(characterId, built.profile.voice ? built.profile : null);
      setSaved(draft);
      toast.success(built.profile.voice ? "声音已保存。" : "已清除声音设置。");
    } catch (e) {
      toast.error(`保存失败：${String(e)}`);
    } finally {
      setSaving(false);
    }
  };

  const preview = async () => {
    const built = fromDraft(draft);
    if ("error" in built) {
      toast.error(built.error);
      return;
    }
    if (!built.profile.voice) {
      toast.error("先填声音名。");
      return;
    }
    setPreviewing(true);
    try {
      const audio = await ttsSpeak(characterId, previewText, previewCue, built.profile);
      const el = audioRef.current ?? new Audio();
      audioRef.current = el;
      el.src = audio.data_url;
      await el.play();
      if (audio.tone) toast.message(`用了语气「${audio.tone}」的读法。`);
    } catch (e) {
      toast.error(`试听失败：${String(e)}`);
    } finally {
      setPreviewing(false);
    }
  };

  const field = (label: string, input: React.ReactNode, hint?: string) => (
    <div className="cm-row items-start">
      <span className="min-w-18 pt-1 text-xs text-muted-foreground">{label}</span>
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        {input}
        {hint ? <span className="text-micro text-subtle-foreground">{hint}</span> : null}
      </div>
    </div>
  );

  return (
    <div data-slot="voice-section">
      {loadError ? <p className="mb-2 text-xs text-destructive">读取声音设置失败：{loadError}</p> : null}
      <div className="cm-panel is-editing">
        {field(
          "声音",
          <input
            className="cm-input px-2 py-1 text-body"
            value={draft.voice}
            placeholder="例如 米迦勒/平静，或 alloy"
            onChange={(e) => set("voice", e.target.value)}
          />,
          "发给语音服务的 voice。Aurivox 填「音色」或「音色/配方」。留空表示不朗读。",
        )}
        {field(
          "模型",
          <input
            className="cm-input px-2 py-1 text-body"
            value={draft.model}
            placeholder="留空用语音一路的模型"
            onChange={(e) => set("model", e.target.value)}
          />,
        )}
        {field(
          "语速",
          <input
            className="cm-input w-24 px-2 py-1 text-body"
            inputMode="decimal"
            value={draft.speed}
            placeholder="1.0"
            onChange={(e) => set("speed", e.target.value)}
          />,
        )}
        {field(
          "读法说明",
          <textarea
            className="cm-input resize-none px-2 py-1 text-body"
            rows={2}
            value={draft.instructions}
            placeholder="支持指令的模型才读，例如：年轻女性，声音清亮，说话干脆"
            onChange={(e) => set("instructions", e.target.value)}
          />,
        )}
        {field(
          "括号语气",
          <label className="flex items-center gap-2 text-xs">
            <input
              type="checkbox"
              checked={draft.toneAsInstructions}
              onChange={(e) => set("toneAsInstructions", e.target.checked)}
            />
            把台词前括号里的神态接在读法说明后面一起发
          </label>,
          "只对支持指令的模型有用。",
        )}
        {field(
          "透传参数",
          <textarea
            className="cm-input resize-y px-2 py-1 font-mono text-caption"
            rows={3}
            value={draft.extra}
            placeholder={'{"language": "zh"}'}
            onChange={(e) => set("extra", e.target.value)}
          />,
          "原样并进请求体的 JSON 对象，用于服务自带的扩展字段。",
        )}
      </div>

      <div className="mt-3 mb-2 flex items-center justify-between">
        <span className="text-micro font-semibold tracking-wider text-subtle-foreground">语气变体</span>
        <button
          type="button"
          className="cm-btn inline-flex items-center gap-1 px-2.5 py-1 text-caption"
          onClick={() =>
            set("tones", [...draft.tones, { name: "", keywords: "", voice: "", speed: "", instructions: "" }])
          }
        >
          <Plus className="size-3" /> 添加语气
        </button>
      </div>
      {draft.tones.length === 0 ? (
        <p className="cm-hint">
          台词前的括号里出现关键词（「冷笑」「声音很轻」）时换一种读法，例如换成同一角色的另一个配方。排在前面的语气先生效。
        </p>
      ) : (
        <div className="flex flex-col gap-2">
          {draft.tones.map((t, i) => (
            <div key={i} className="cm-panel is-editing">
              <div className="cm-row gap-2">
                <input
                  className="cm-input w-24 px-2 py-1 text-body"
                  value={t.name}
                  placeholder="名称"
                  onChange={(e) => setTone(i, { name: e.target.value })}
                />
                <input
                  className="cm-input min-w-0 flex-1 px-2 py-1 text-body"
                  value={t.keywords}
                  placeholder="关键词，用顿号隔开：怒、冷笑、咬牙"
                  onChange={(e) => setTone(i, { keywords: e.target.value })}
                />
                <button
                  type="button"
                  className="cm-btn cm-btn-danger shrink-0 p-1.5"
                  aria-label="移除语气"
                  onClick={() => set("tones", draft.tones.filter((_, j) => j !== i))}
                >
                  <Trash2 className="size-3.5" />
                </button>
              </div>
              <div className="cm-row gap-2">
                <input
                  className="cm-input min-w-0 flex-1 px-2 py-1 text-body"
                  value={t.voice}
                  placeholder="换成的声音（留空沿用）"
                  onChange={(e) => setTone(i, { voice: e.target.value })}
                />
                <input
                  className="cm-input w-20 px-2 py-1 text-body"
                  inputMode="decimal"
                  value={t.speed}
                  placeholder="语速"
                  onChange={(e) => setTone(i, { speed: e.target.value })}
                />
              </div>
              <div className="cm-row">
                <input
                  className="cm-input min-w-0 flex-1 px-2 py-1 text-body"
                  value={t.instructions}
                  placeholder="读法说明（留空沿用）"
                  onChange={(e) => setTone(i, { instructions: e.target.value })}
                />
              </div>
            </div>
          ))}
        </div>
      )}

      <div className="mt-3 cm-panel is-editing">
        <div className="cm-row gap-2">
          <input
            className="cm-input w-28 px-2 py-1 text-body"
            value={previewCue}
            placeholder="括号语气"
            onChange={(e) => setPreviewCue(e.target.value)}
          />
          <input
            className="cm-input min-w-0 flex-1 px-2 py-1 text-body"
            value={previewText}
            onChange={(e) => setPreviewText(e.target.value)}
          />
          <button
            type="button"
            className="cm-btn inline-flex shrink-0 items-center gap-1 px-2.5 py-1 text-caption"
            disabled={previewing || !previewText.trim()}
            onClick={() => void preview()}
          >
            <Volume2 className="size-3.5" /> {previewing ? "合成中" : "试听"}
          </button>
        </div>
      </div>

      <div className="mt-3 flex justify-end">
        <button
          type="button"
          className="cm-btn-accent px-3 py-1.5 text-xs font-medium"
          disabled={saving || !dirty}
          onClick={() => void save()}
        >
          {saving ? "保存中" : "保存声音"}
        </button>
      </div>
    </div>
  );
}
