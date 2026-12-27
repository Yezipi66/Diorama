/**
 * 角色页的「语音」：这个角色用哪副嗓子说话，不同语气下换成哪种读法。
 *
 * 字段一一对应 OpenAI 兼容 `/audio/speech` 的请求体（`dio_tts::VoiceProfile`）：
 * 声音、模型、语速、读法说明，加一格原样透传的 JSON（Aurivox 的 `language`、
 * `engine_params` 之类放那里）。语气变体按括号里的关键词认，第一个命中的生效。
 *
 * 情绪表：角色报的情绪标签（28 个，和表情同一套）各自换一种读法，零样本引擎
 * 上就是换一份参考音频（Aurivox 的一份配方）。空着的行用默认声音，所以默认声音
 * 就算「平静」。常用的几种先摆出来，其余收在「全部情绪」里。
 *
 * 音色存在卡片旁边的文件里，不进角色卡版本历史；保存即生效，不用重进世界。
 */
import { useEffect, useRef, useState } from "react";
import { Plus, Trash2, Volume2 } from "lucide-react";
import { toast } from "sonner";

import { STANDARD_EXPRESSIONS } from "./expressions";
import {
  getCharacterVoice,
  type EmotionReadingDto,
  saveCharacterVoice,
  ttsSpeak,
  type ToneVariantDto,
  type VoiceProfileDto,
} from "../api";
import { useConfirm } from "../components/useConfirm";

interface ToneDraft {
  name: string;
  keywords: string;
  voice: string;
  speed: string;
  instructions: string;
}

interface EmotionDraft {
  voice: string;
  speed: string;
}

/** 默认摆出来的情绪：最常见、最容易听出差别的几种。平静就是默认声音，不单列。 */
export const COMMON_EMOTIONS = [
  "joy",
  "sadness",
  "anger",
  "fear",
  "surprise",
  "embarrassment",
  "nervousness",
  "disgust",
] as const;

interface Draft {
  voice: string;
  model: string;
  speed: string;
  instructions: string;
  toneAsInstructions: boolean;
  extra: string;
  tones: ToneDraft[];
  emotions: Record<string, EmotionDraft>;
}

const EMPTY: Draft = {
  voice: "",
  model: "",
  speed: "",
  instructions: "",
  toneAsInstructions: false,
  extra: "",
  tones: [],
  emotions: {},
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
    emotions: Object.fromEntries(
      Object.entries(p.emotions ?? {}).map(([label, e]) => [
        label,
        { voice: e.voice ?? "", speed: e.speed != null ? String(e.speed) : "" },
      ]),
    ),
  };
}

/** 按默认声音的「角色/」前缀，把空着的常用情绪行填成「角色/标签」。默认声音没有斜杠时不填。 */
export function fillEmotionsByLabel(d: Draft, labels: ReadonlyArray<string>): Draft {
  const slash = d.voice.trim().indexOf("/");
  if (slash <= 0) return d;
  const role = d.voice.trim().slice(0, slash);
  const emotions = { ...d.emotions };
  for (const label of labels) {
    const row = emotions[label] ?? { voice: "", speed: "" };
    if (!row.voice.trim()) emotions[label] = { ...row, voice: `${role}/${label}` };
  }
  return { ...d, emotions };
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
  const emotions: Record<string, EmotionReadingDto> = {};
  for (const [label, e] of Object.entries(d.emotions)) {
    const voice = e.voice.trim();
    const s = num(e.speed, `情绪「${label}」的语速`);
    if (typeof s === "string") return { error: s };
    if (!voice && s == null) continue;
    emotions[label] = { voice: voice || null, speed: s };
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
      emotions,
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
  const [previewEmotion, setPreviewEmotion] = useState("neutral");
  const [allEmotions, setAllEmotions] = useState(false);
  const [previewing, setPreviewing] = useState(false);
  const audioRef = useRef<HTMLAudioElement | null>(null);
  //  默认收起：语音是可选的一块，展开后字段很多，不该占满角色状态页（2026-12-26）。
  const [open, setOpen] = useState(false);
  const [confirm, confirmDialog] = useConfirm();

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
  //  常用的几种之外，已经填过的情绪也摆出来，免得收起后看不到自己配过的。
  const shownEmotions: string[] = allEmotions
    ? STANDARD_EXPRESSIONS.map((x) => x.label).filter((l) => l !== "neutral")
    : STANDARD_EXPRESSIONS.map((x) => x.label).filter(
        (l) =>
          (COMMON_EMOTIONS as ReadonlyArray<string>).includes(l) ||
          (l !== "neutral" && !!draft.emotions[l]?.voice.trim()),
      );
  const set = <K extends keyof Draft>(key: K, value: Draft[K]) => setDraft((d) => ({ ...d, [key]: value }));
  const setEmotion = (label: string, patch: Partial<EmotionDraft>) =>
    setDraft((d) => ({
      ...d,
      emotions: { ...d.emotions, [label]: { ...(d.emotions[label] ?? { voice: "", speed: "" }), ...patch } },
    }));
  const setTone = (i: number, patch: Partial<ToneDraft>) =>
    setDraft((d) => ({ ...d, tones: d.tones.map((t, j) => (j === i ? { ...t, ...patch } : t)) }));

  const emotionCount = Object.entries(draft.emotions).filter(([l, r]) => l !== "neutral" && r.voice.trim()).length;
  const askRemoveTone = async (i: number) => {
    const t = draft.tones[i];
    const filled = t && (t.name || t.keywords || t.voice || t.speed || t.instructions).trim();
    if (filled) {
      const ok = await confirm({
        title: `移除语气「${t.name || t.keywords || "未命名"}」`,
        detail: "从草稿里移除，点「保存声音」后生效。",
        action: "移除",
      });
      if (!ok) return;
    }
    set("tones", draft.tones.filter((_, j) => j !== i));
  };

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
      const audio = await ttsSpeak(characterId, previewText, previewCue, {
        profile: built.profile,
        emotionalState: previewEmotion,
      });
      const el = audioRef.current ?? new Audio();
      audioRef.current = el;
      el.src = audio.data_url;
      await el.play();
      const used = [
        audio.emotion ? `情绪「${emotionName(audio.emotion)}」` : "",
        audio.tone ? `语气「${audio.tone}」` : "",
      ].filter(Boolean);
      if (used.length > 0) toast.message(`用了${used.join("和")}的读法。`);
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

  const summary = saved.voice.trim()
    ? `声音：${saved.voice.trim()}${saved.tones.length > 0 ? `，语气变体 ${saved.tones.length} 个` : ""}`
    : "未设置，角色不朗读";
  const header = (
    <button
      type="button"
      className="cm-panel flex w-full items-center gap-2 px-3.5 py-2.5 text-left"
      aria-expanded={open}
      onClick={() => setOpen((v) => !v)}
    >
      <Volume2 className="size-4 shrink-0 text-subtle-foreground" />
      <span className="min-w-0 flex-1 truncate text-xs text-foreground">{summary}</span>
      <span className="shrink-0 text-caption text-muted-foreground">{open ? "收起" : dirty ? "有未保存的改动" : "展开设置"}</span>
    </button>
  );
  if (!open) {
    return (
      <div data-slot="voice-section">
        {loadError ? <p className="mb-2 text-xs text-destructive">读取声音设置失败：{loadError}</p> : null}
        {header}
      </div>
    );
  }

  return (
    <div data-slot="voice-section">
      {confirmDialog}
      {loadError ? <p className="mb-2 text-xs text-destructive">读取声音设置失败：{loadError}</p> : null}
      {header}
      <div className="mt-2" />
      <div className="cm-panel is-editing">
        {field(
          "声音",
          <input
            className="cm-input px-2 py-1 text-body"
            value={draft.voice}
            placeholder="例如 alloy"
            onChange={(e) => set("voice", e.target.value)}
          />,
          "语音服务里的声音名，原样作为请求的 voice 发出。留空表示不朗读。",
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
      </div>

      <details className="mt-2">
        <summary className="cursor-pointer text-caption text-muted-foreground">更多参数（读法说明、括号语气、透传参数）</summary>
        <div className="cm-panel is-editing mt-2">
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
      </details>

      <details className="mt-2">
        <summary className="cursor-pointer text-caption text-muted-foreground">
          语气变体{draft.tones.length > 0 ? `（${draft.tones.length} 个）` : ""}
        </summary>
      <div className="mt-2 mb-2 flex items-center justify-end">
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
          台词前的括号里出现关键词（「冷笑」「声音很轻」）时换一种读法，例如换成另一个声音。排在前面的语气先生效。
        </p>
      ) : (
        <div className="flex flex-col gap-2">
          {draft.tones.map((t, i) => (
            <div key={i} className="cm-panel is-editing">
              <div className="cm-row gap-2">
                <span className="w-10 shrink-0 text-caption text-muted-foreground">名称</span>
                <input
                  className="cm-input w-24 px-2 py-1 text-body"
                  value={t.name}
                  placeholder="名称"
                  onChange={(e) => setTone(i, { name: e.target.value })}
                />
                <span className="shrink-0 text-caption text-muted-foreground">关键词</span>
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
                  onClick={() => void askRemoveTone(i)}
                >
                  <Trash2 className="size-3.5" />
                </button>
              </div>
              <div className="cm-row gap-2">
                <span className="w-10 shrink-0 text-caption text-muted-foreground">声音</span>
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
              <div className="cm-row gap-2">
                <span className="w-10 shrink-0 text-caption text-muted-foreground">读法</span>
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

      </details>

      <details className="mt-2">
        <summary className="cursor-pointer text-caption text-muted-foreground">
          情绪对应的声音{emotionCount > 0 ? `（已配 ${emotionCount} 种）` : ""}
        </summary>
      <div className="mt-2 mb-2 flex items-center justify-end">
        <button
          type="button"
          className="cm-btn inline-flex items-center gap-1 px-2.5 py-1 text-caption"
          disabled={draft.voice.trim().indexOf("/") <= 0}
          title="默认声音写成「前缀/名称」时可用：空行补成「前缀/情绪标签」"
          onClick={() => setDraft((d) => fillEmotionsByLabel(d, shownEmotions))}
        >
          按标签名填
        </button>
      </div>
      <p className="cm-hint mb-2">
        角色当前情绪对应的声音。空着的行用默认声音；台词前括号命中语气变体时，以语气变体为准。
      </p>
      <div className="cm-panel is-editing">
        {shownEmotions.map((label) => {
          const row = draft.emotions[label] ?? { voice: "", speed: "" };
          return (
            <div key={label} className="cm-row gap-2">
              <span className="w-14 shrink-0 text-xs text-muted-foreground">{emotionName(label)}</span>
              <input
                className="cm-input min-w-0 flex-1 px-2 py-1 text-body"
                value={row.voice}
                placeholder={label}
                aria-label={`${emotionName(label)}的声音`}
                onChange={(e) => setEmotion(label, { voice: e.target.value })}
              />
              <input
                className="cm-input w-16 px-2 py-1 text-body"
                inputMode="decimal"
                value={row.speed}
                placeholder="语速"
                aria-label={`${emotionName(label)}的语速`}
                onChange={(e) => setEmotion(label, { speed: e.target.value })}
              />
            </div>
          );
        })}
      </div>
      <button
        type="button"
        className="mt-1 text-caption text-muted-foreground underline-offset-2 hover:underline"
        onClick={() => setAllEmotions((v) => !v)}
      >
        {allEmotions ? "只看常用情绪" : `全部情绪（${STANDARD_EXPRESSIONS.length} 种）`}
      </button>
      </details>

      <div className="mt-3 cm-panel is-editing">
        <div className="cm-row gap-2">
          <span className="w-14 shrink-0 text-xs text-muted-foreground">试听</span>
          <select
            className="cm-input min-w-0 flex-1 px-2 py-1 text-body"
            value={previewEmotion}
            aria-label="试听用的情绪"
            onChange={(e) => setPreviewEmotion(e.target.value)}
          >
            {STANDARD_EXPRESSIONS.map((x) => (
              <option key={x.label} value={x.label}>
                {x.name}
              </option>
            ))}
          </select>
          <input
            className="cm-input w-28 px-2 py-1 text-body"
            value={previewCue}
            placeholder="括号语气"
            onChange={(e) => setPreviewCue(e.target.value)}
          />
        </div>
        <div className="cm-row gap-2">
          <input
            className="cm-input min-w-0 flex-1 px-2 py-1 text-body"
            value={previewText}
            aria-label="试听的台词"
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

function emotionName(label: string): string {
  return STANDARD_EXPRESSIONS.find((x) => x.label === label)?.name ?? label;
}
