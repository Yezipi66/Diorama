import {
  LIST_PORTRAIT_HEIGHT_LABELS,
  LIST_PORTRAIT_HEIGHTS,
  PORTRAIT_FADE,
  PORTRAIT_OPACITY,
  useAppearancePrefs,
  type ListPortraitHeight,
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
 * # 为什么是这四个，而不是更多
 *
 * 只放**已经接线**的开关：一个改完不生效的控件比没有更糟。显示与否、高度、
 * 底部渐隐、整体不透明度在 `CharacterManager` 的左栏立绘上都有读取点，所以
 * 列在这里；其余观感旋钮（水印浓度之类）随详情区那版立绘一起进了历史，不再
 * 有对应代码。
 *
 * # 渐隐为什么只有一个滑杆
 *
 * 遮罩本身是线性的（`portraitMask`）。给人选「ease-in / ease-out / 三次曲线」
 * 是把这个控件变成一条调色曲线，而他要回答的问题只是「淡多少、从多高开始」——
 * 一个百分比就能说完，并且改完立刻在左栏看得见。所以曲线形状写死在代码里，
 * 露出来的只有起点。
 */
export function AppearanceSection() {
  const { prefs, update } = useAppearancePrefs();

  return (
    <section data-slot="settings-appearance" className="grid gap-4">
      <h3 className="font-serif text-sm font-semibold">角色栏立绘</h3>

      <label className="flex items-start gap-2.5 rounded-md border p-3">
        <input
          type="checkbox"
          data-testid="field-list-portrait"
          className="mt-0.5 size-4 shrink-0"
          checked={prefs.listPortrait}
          onChange={(event) => update({ listPortrait: event.target.checked })}
        />
        <span className="min-w-0">
          <span className="block text-sm">显示立绘</span>
          <span className="mt-0.5 block text-xs text-muted-foreground">
            关闭时，角色管理页的角色栏只列出角色。
          </span>
        </span>
      </label>

      <div className="grid gap-1.5">
        <span className="text-xs text-muted-foreground">立绘高度</span>
        <div role="radiogroup" aria-label="立绘高度" className="flex gap-2">
          {(Object.keys(LIST_PORTRAIT_HEIGHTS) as ListPortraitHeight[]).map((height) => {
            const checked = prefs.listPortraitHeight === height;
            return (
              <label
                key={height}
                className={`flex flex-1 cursor-pointer items-center justify-center gap-1.5 rounded-md border px-3 py-2 text-xs transition-colors ${
                  checked
                    ? "border-primary bg-muted font-medium text-foreground"
                    : "border-border text-muted-foreground hover:bg-muted/50"
                } ${prefs.listPortrait ? "" : "opacity-50"}`}
              >
                <input
                  type="radio"
                  name="list-portrait-height"
                  data-testid={`field-list-portrait-${height}`}
                  className="size-3.5"
                  value={height}
                  checked={checked}
                  disabled={!prefs.listPortrait}
                  onChange={() => update({ listPortraitHeight: height })}
                />
                {LIST_PORTRAIT_HEIGHT_LABELS[height]}
              </label>
            );
          })}
        </div>
        <p className="text-[11px] text-muted-foreground">
          高度决定立绘占用的空间，角色列表使用剩余空间。
        </p>
      </div>

      <div className="grid gap-1.5">
        <div className="flex items-baseline justify-between">
          <span className="text-xs text-muted-foreground">底部渐隐</span>
          <span className="text-xs tabular-nums" data-testid="field-list-portrait-fade-value">
            {prefs.listPortraitFade}%
          </span>
        </div>
        <input
          type="range"
          data-testid="field-list-portrait-fade"
          aria-label="立绘底部渐隐"
          min={PORTRAIT_FADE.min}
          max={PORTRAIT_FADE.max}
          step={PORTRAIT_FADE.step}
          value={prefs.listPortraitFade}
          disabled={!prefs.listPortrait}
          onChange={(event) => update({ listPortraitFade: Number(event.target.value) })}
          className="w-full accent-primary"
        />
        <p className="text-[11px] text-muted-foreground">
          数值表示立绘底部多高的范围淡出到透明。为 0 时不渐隐，图片下沿保留一条分隔线。
        </p>
      </div>

      <div className="grid gap-1.5">
        <div className="flex items-baseline justify-between">
          <span className="text-xs text-muted-foreground">整体不透明度</span>
          <span className="text-xs tabular-nums" data-testid="field-list-portrait-opacity-value">
            {prefs.listPortraitOpacity}%
          </span>
        </div>
        <input
          type="range"
          data-testid="field-list-portrait-opacity"
          aria-label="立绘整体不透明度"
          min={PORTRAIT_OPACITY.min}
          max={PORTRAIT_OPACITY.max}
          step={PORTRAIT_OPACITY.step}
          value={prefs.listPortraitOpacity}
          disabled={!prefs.listPortrait}
          onChange={(event) => update({ listPortraitOpacity: Number(event.target.value) })}
          className="w-full accent-primary"
        />
        <p className="text-[11px] text-muted-foreground">
          数值表示立绘的不透明程度，100 为完全不透明。
        </p>
      </div>
    </section>
  );
}
