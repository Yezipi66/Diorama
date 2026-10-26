import { Vibrant } from "node-vibrant/browser";

/**
 * 角色的主题色：从立绘提取，允许手动覆盖（#72）。
 *
 * # 三级优先
 *
 * 1. **手动覆盖** —— 所有者在角色库的色板上亲手定的 hex，存 localStorage
 *    （按角色 id 键）。最高优先：人定的 beats 机器猜的。
 * 2. **自动提取** —— 立绘 data URL 喂给 Vibrant（业界标准的图片取色），选
 *    Vibrant 色板（次选 VibrantDark/Light，再退人口最多的）。每角色只算
 *    一次，结果缓存内存。
 * 3. **null** —— 没立绘也提取不出。调用方退化为无色描边。
 *
 * # 覆盖值存 localStorage 的局限（如实记）
 *
 * 它是**本机**的：换机器不跟。要跟机器无关就得进卡文件（schema）——那是
 * 另一个决定，v1 先不背。
 */

/** 每角色一份提取结果（含 null = 提取不出）。立绘不换就不重算。 */
const cache = new Map<string, string | null>();

/** 手动覆盖在 localStorage 里的键。 */
export function themeOverrideKey(id: string): string {
  return `diorama.theme-color.${id}`;
}

export function getThemeOverride(id: string): string | null {
  try {
    return localStorage.getItem(themeOverrideKey(id));
  } catch {
    return null;
  }
}

export function setThemeOverride(id: string, hex: string | null): void {
  try {
    if (hex === null) {
      localStorage.removeItem(themeOverrideKey(id));
    } else {
      localStorage.setItem(themeOverrideKey(id), hex);
    }
  } catch {
    //  存不下就算了：覆盖是可选增强，不该因为它坏掉主路径。
  }
}

function rgbToHex(rgb: readonly [number, number, number]): string {
  const h = (v: number) =>
    Math.max(0, Math.min(255, Math.round(v)))
      .toString(16)
      .padStart(2, "0");
  return `#${h(rgb[0])}${h(rgb[1])}${h(rgb[2])}`;
}

/** 一块色板里够不够格当主题色：Vibrant 家族自带饱和度门槛，人口兜底排序用。 */
function pickSwatch(
  swatches: Record<string, { rgb: [number, number, number]; population: number } | undefined>,
): { rgb: [number, number, number]; population: number } | null {
  const list = Object.values(swatches).filter(
    (s): s is { rgb: [number, number, number]; population: number } => !!s,
  );
  if (list.length === 0) return null;
  return (
    swatches.Vibrant ??
    swatches.VibrantDark ??
    swatches.VibrantLight ??
    list.sort((a, b) => b.population - a.population)[0]
  );
}

/** 从立绘 data URL 提取主题色。提取不出（无像素/全透明）返回 null。 */
export async function extractThemeColor(dataUrl: string): Promise<string | null> {
  //  node-vibrant v4 的入口是 getPalette()（v3 的 getSwatches() 已不存在）。
  const palette = (await Vibrant.from(dataUrl).getPalette()) as Record<
    string,
    { rgb: [number, number, number]; population: number } | undefined
  >;
  const best = pickSwatch(palette);
  return best ? rgbToHex(best.rgb) : null;
}

/** 三级优先合流。UI 取色应该只调这一个。 */
export async function resolveThemeColor(
  id: string,
  dataUrl: string | null,
): Promise<string | null> {
  const override = getThemeOverride(id);
  if (override) return override;

  if (!dataUrl) return cache.get(id) ?? null;

  if (!cache.has(id)) {
    const extracted = await extractThemeColor(dataUrl).catch(() => null);
    cache.set(id, extracted);
  }
  return cache.get(id) ?? null;
}

/** 测试用：清掉内存缓存（localStorage 由测试自己管）。 */
export function clearThemeCache(): void {
  cache.clear();
}
