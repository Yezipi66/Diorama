import {
  PORTRAIT_FADE,
  PORTRAIT_OPACITY,
  useAppearancePrefs,
} from "../layout/appearancePrefs";

/**
 * 设置页「外观」一节：只管界面怎么画。
 *
 * # 为什么没有保存按钮
 *
 * 这一节改的是显示偏好，改完当场就看得见，没有「草稿」这回事，也就没有
 * 「保存」可点。其余各节改的是要写进配置文件、并且与某一局世界绑定的东西，
 * 所以各自留一个保存按钮 —— 两种粒度不要混成一套。
 *
 * # 为什么是这几项
 *
 * 只放**已经接线**的开关：一个改完不生效的控件比没有更糟。主题在 `main` 与
 * `App` 落到根元素；显示与否、渐隐起点、整体不透明度在 `CharacterManager`
 * 的详情区立绘上都有读取点。
 *
 * # 渐隐只有一个数
 *
 * 曲线本身是线性的（`detailPortraitMask`）。给人选 ease-in / ease-out 是把这个
 * 控件变成一条调色曲线，而它要回答的只是「从右边多宽开始淡」—— 一个百分比就
 * 说完了，改完立刻在详情区看得见。
 */
export function AppearanceSection() {
  const { prefs, update } = useAppearancePrefs();

  return (
    <section data-slot="settings-appearance" className="grid gap-4">
      <div className="grid gap-2">
        <h3 className="font-serif text-sm font-semibold">界面主题</h3>
        <div role="group" aria-label="界面主题" className="flex flex-wrap gap-2">
          {[
            { value: "light", label: "浅色" },
            { value: "dark", label: "深色" },
            { value: "system", label: "跟随系统" },
          ].map((option) => (
            <button
              key={option.value}
              type="button"
              data-testid={`field-theme-${option.value}`}
              aria-pressed={prefs.theme === option.value}
              onClick={() => update({ theme: option.value as typeof prefs.theme })}
              className="rounded-md border px-3 py-1.5 text-xs transition-colors"
              style={{
                borderColor:
                  prefs.theme === option.value ? "var(--primary)" : "var(--border)",
                background:
                  prefs.theme === option.value
                    ? "color-mix(in srgb, var(--secondary) 90%, transparent)"
                    : "transparent",
                color:
                  prefs.theme === option.value
                    ? "var(--foreground)"
                    : "var(--muted-foreground)",
              }}
            >
              {option.label}
            </button>
          ))}
        </div>
        <p className="text-[11px] text-muted-foreground">
          浅色与深色共用同一套界面配色；选择跟随系统时由设备外观决定。改动立即生效。
        </p>
      </div>

      <h3 className="border-t border-border/60 pt-4 font-serif text-sm font-semibold">详情区立绘</h3>

      <label className="flex items-start gap-2.5 rounded-md border p-3">
        <input
          type="checkbox"
          data-testid="field-detail-portrait"
          className="mt-0.5 size-4 shrink-0"
          checked={prefs.detailPortrait}
          onChange={(event) => update({ detailPortrait: event.target.checked })}
        />
        <span className="min-w-0">
          <span className="block text-sm">显示立绘</span>
          <span className="mt-0.5 block text-xs text-muted-foreground">
            开启后，选中的角色在详情区铺一层立绘。没有立绘的角色不显示。
          </span>
        </span>
      </label>

      <div className="grid gap-1.5">
        <div className="flex items-baseline justify-between">
          <span className="text-xs text-muted-foreground">渐隐起点</span>
          <span className="text-xs tabular-nums" data-testid="field-detail-portrait-fade-value">
            {prefs.detailPortraitFade}%
          </span>
        </div>
        <input
          type="range"
          data-testid="field-detail-portrait-fade"
          aria-label="立绘渐隐起点"
          min={PORTRAIT_FADE.min}
          max={PORTRAIT_FADE.max}
          step={PORTRAIT_FADE.step}
          value={prefs.detailPortraitFade}
          disabled={!prefs.detailPortrait}
          onChange={(event) => update({ detailPortraitFade: Number(event.target.value) })}
          className="w-full accent-primary"
        />
        <p className="text-[11px] text-muted-foreground">
          数值表示立绘从右边多宽的范围开始向左淡出。100 表示不渐隐。
        </p>
      </div>

      <div className="grid gap-1.5">
        <div className="flex items-baseline justify-between">
          <span className="text-xs text-muted-foreground">整体不透明度</span>
          <span className="text-xs tabular-nums" data-testid="field-detail-portrait-opacity-value">
            {prefs.detailPortraitOpacity}%
          </span>
        </div>
        <input
          type="range"
          data-testid="field-detail-portrait-opacity"
          aria-label="立绘整体不透明度"
          min={PORTRAIT_OPACITY.min}
          max={PORTRAIT_OPACITY.max}
          step={PORTRAIT_OPACITY.step}
          value={prefs.detailPortraitOpacity}
          disabled={!prefs.detailPortrait}
          onChange={(event) => update({ detailPortraitOpacity: Number(event.target.value) })}
          className="w-full accent-primary"
        />
        <p className="text-[11px] text-muted-foreground">
          数值表示立绘的不透明程度，100 为完全不透明。
        </p>
      </div>
    </section>
  );
}
