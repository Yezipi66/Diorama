import { CardSkin, DEFAULT_SKIN } from "./skin";

/**
 * ⭐ The skin options.
 *
 * Two things the user named — the backdrop and the container's outer frame — get
 * real controls; the rest are the same controls at finer grain, present because
 * a skin with no way to reach its own variables is a skin nobody can adjust.
 *
 * Every control writes through to the live skin, so what is on screen while the
 * panel is open is the thing being changed. A preview card and an apply button
 * would be two implementations of the same rendering, and only one of them
 * would ever be exercised.
 */
export function SkinPanel({
  skin,
  onChange,
  hasPortrait,
}: {
  skin: CardSkin;
  onChange: (s: CardSkin) => void;
  hasPortrait: boolean;
}) {
  const set = <K extends keyof CardSkin>(key: K, value: CardSkin[K]) =>
    onChange({ ...skin, [key]: value });

  return (
    <div className="text-xs space-y-3">
      <div>
        <div className="text-[var(--fg-muted)] mb-1">底图</div>
        <div className="flex gap-2">
          <label className="flex items-center gap-1 cursor-pointer">
            <input
              type="radio"
              checked={skin.backdropSource === "portrait"}
              disabled={!hasPortrait}
              onChange={() => set("backdropSource", "portrait")}
            />
            <span className={hasPortrait ? "" : "opacity-50"}>立绘虚化</span>
          </label>
          <label className="flex items-center gap-1 cursor-pointer">
            <input
              type="radio"
              checked={skin.backdropSource === "none"}
              onChange={() => set("backdropSource", "none")}
            />
            <span>无底图</span>
          </label>
        </div>
        {!hasPortrait && (
          <div className="text-[10px] text-[var(--fg-muted)] mt-1">
            无立绘时无底图 — 底图取自立绘本身。
          </div>
        )}
        {skin.backdropSource === "portrait" && hasPortrait && (
          <div className="mt-2 space-y-1">
            <Slider
              label="虚化"
              value={skin.blur}
              min={0}
              max={40}
              step={1}
              suffix="px"
              onChange={(v) => set("blur", v)}
            />
            <Slider
              label="压暗"
              value={skin.dim}
              min={0}
              max={0.95}
              step={0.05}
              onChange={(v) => set("dim", v)}
            />
            <Slider
              label="去色"
              value={skin.saturation}
              min={0}
              max={1.4}
              step={0.1}
              onChange={(v) => set("saturation", v)}
            />
            <Slider
              label="不透明度"
              value={skin.opacity}
              min={0}
              max={1}
              step={0.05}
              onChange={(v) => set("opacity", v)}
            />
            <div className="text-[10px] text-[var(--fg-muted)]">
              去色拉到 0 即纯剪影 — 只对立绘是线稿时成立，默认不做。
            </div>
          </div>
        )}
      </div>

      <div>
        <div className="text-[var(--fg-muted)] mb-1">容器外框</div>
        <div className="grid grid-cols-2 gap-2">
          <ColorField
            label="边框色"
            value={skin.frameBorder}
            onChange={(v) => set("frameBorder", v)}
          />
          <ColorField
            label="底色"
            value={skin.frameBg}
            onChange={(v) => set("frameBg", v)}
          />
          <ColorField
            label="主色"
            value={skin.accent}
            onChange={(v) => set("accent", v)}
          />
          <ColorField
            label="内分隔线"
            value={skin.innerBorder}
            onChange={(v) => set("innerBorder", v)}
          />
        </div>
        <div className="mt-2 space-y-1">
          <Slider
            label="边框粗细"
            value={parseFloat(skin.frameWidth) || 0}
            min={0}
            max={8}
            step={1}
            suffix="px"
            onChange={(v) => set("frameWidth", `${v}px`)}
          />
          <Slider
            label="圆角"
            value={parseFloat(skin.frameRadius) || 0}
            min={0}
            max={32}
            step={1}
            suffix="px"
            onChange={(v) => set("frameRadius", `${v}px`)}
          />
          <label className="flex items-center gap-1 cursor-pointer">
            <input
              type="checkbox"
              checked={skin.texture}
              onChange={(e) => set("texture", e.target.checked)}
            />
            <span>底纹</span>
          </label>
        </div>
      </div>

      <button
        onClick={() => onChange(DEFAULT_SKIN)}
        className="px-2 py-1 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-border)] text-[10px] transition-colors"
      >
        恢复默认皮肤
      </button>
    </div>
  );
}

function Slider({
  label,
  value,
  min,
  max,
  step,
  suffix = "",
  onChange,
}: {
  label: string;
  value: number;
  min: number;
  max: number;
  step: number;
  suffix?: string;
  onChange: (v: number) => void;
}) {
  return (
    <div className="flex items-center gap-2">
      <span className="text-[var(--fg-muted)] w-16 shrink-0">{label}</span>
      <input
        type="range"
        value={value}
        min={min}
        max={max}
        step={step}
        onChange={(e) => onChange(Number(e.target.value))}
        className="flex-1"
      />
      <span className="w-12 text-right text-[10px] text-[var(--fg-muted)]">
        {value}
        {suffix}
      </span>
    </div>
  );
}

function ColorField({
  label,
  value,
  onChange,
}: {
  label: string;
  value: string;
  onChange: (v: string) => void;
}) {
  return (
    <label className="flex items-center gap-1 cursor-pointer">
      <span className="text-[var(--fg-muted)] shrink-0">{label}</span>
      <input
        type="color"
        value={value}
        onChange={(e) => onChange(e.target.value)}
        className="w-8 h-6 bg-transparent border border-[var(--edge-border)] rounded cursor-pointer"
      />
    </label>
  );
}
