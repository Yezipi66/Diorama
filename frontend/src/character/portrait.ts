// 立绘与头像裁剪的工具函数。
//
// 立绘 / 头像都落在角色卡目录（`extensions.profile_image_ref` / `avatar_ref`
// 指向卡片目录里的文件）。`get_character_avatar` 读出完整立绘，
// `get_character_avatar_square` 读出取景好的 1:1 头像。图不落在浏览器存储里。

import { getCharacterAvatar } from "../api";

/** 立绘缩减到 UI 需要的部分，加上头像用的裁剪框。 */
export interface PortraitAsset {
  /** data URL（原图，非破坏性裁剪不碰它）。 */
  dataUrl: string;
  /** 原图的自然尺寸，重新导入时用来保住裁剪框。 */
  naturalWidth: number;
  naturalHeight: number;
  /** 头像裁剪框（1:1），用图片自身盒子的比例表示。 */
  avatar: AvatarCrop;
  /**
   * 立绘裁剪框（自由矩形，宽/高独立），"截取立绘"时记录，显示立绘背景时按它裁。
   * 可选：老数据没有它（或存的是旧的方形 `size` 版），立绘就整张显示（contain）。
   * 非破坏性——原 dataUrl 不动，随时能重新裁。
   */
  crop?: RectCrop;
}

export interface AvatarCrop {
  /** 左边界，0..1。 */
  x: number;
  /** 上边界，0..1。 */
  y: number;
  /** 边长，0..1。系统固定 1:1，所以一个数就够。 */
  size: number;
}

/**
 * 自由矩形裁剪框（立绘用）：x/y 是左上角，w/h 是宽高，各按图盒子 0..1。
 * 宽、高独立——立绘能裁成任意比例；头像仍用 1:1 的 `AvatarCrop`。
 */
export interface RectCrop {
  /** 左边界，0..1。 */
  x: number;
  /** 上边界，0..1。 */
  y: number;
  /** 宽，0..1。 */
  w: number;
  /** 高，0..1。 */
  h: number;
}

/**
 * 默认裁剪框：图片上方、正方形、居中。
 *
 * 立绘一般是头肩构图，上三分之一是人脸所在；在用户还没裁剪之前，
 * 显示这个是合理的，而不是一张读起来像错误的全身缩略图。
 */
export const DEFAULT_AVATAR_CROP: AvatarCrop = { x: 0.35, y: 0.05, size: 0.3 };

/** 解码 data URL 拿自然尺寸。图解码失败时返回 null。 */
function naturalDims(dataUrl: string): Promise<{ w: number; h: number } | null> {
  return new Promise((resolve) => {
    const img = new Image();
    img.onload = () => resolve({ w: img.naturalWidth, h: img.naturalHeight });
    img.onerror = () => resolve(null);
    img.src = dataUrl;
  });
}

/**
 * 从角色卡目录读完整立绘（`get_character_avatar` → `extensions.profile_image_ref`）。
 *
 * 卡片没有 ref、文件读不出、后端不可达时返回 null。返回的 asset 头像裁剪框是
 * 默认取景——真正的方形头像另由 `get_character_avatar_square` 提供。
 */
export async function loadPortraitFromCards(
  characterId: string,
): Promise<PortraitAsset | null> {
  try {
    const dataUrl = await getCharacterAvatar(characterId);
    if (!dataUrl) return null;
    const dims = await naturalDims(dataUrl);
    if (!dims) return null;
    return {
      dataUrl,
      naturalWidth: dims.w,
      naturalHeight: dims.h,
      avatar: defaultCropFor(dims.w, dims.h),
    };
  } catch {
    return null;
  }
}

const ACCEPTED = new Set(["image/png", "image/jpeg", "image/webp"]);

export interface ImportResult {
  asset: PortraitAsset;
  /** 被拒文件的原因，接受时为 null。 */
  error: string | null;
}

/**
 * 把选中的文件读成可用的 asset。
 *
 * 拒绝非 png / jpg / webp 的文件，因为规范只认这三种，
 * 而导出器读不了的格式是用户以后得手动重导的图。
 */
export function importPortraitFile(file: File): Promise<ImportResult> {
  if (!ACCEPTED.has(file.type)) {
    return Promise.resolve({
      asset: { dataUrl: "", naturalWidth: 0, naturalHeight: 0, avatar: DEFAULT_AVATAR_CROP },
      error: "只支持 png / jpg / webp",
    });
  }

  return new Promise((resolve) => {
    const reader = new FileReader();
    reader.onerror = () => {
      resolve({
        asset: { dataUrl: "", naturalWidth: 0, naturalHeight: 0, avatar: DEFAULT_AVATAR_CROP },
        error: "读取失败",
      });
    };
    reader.onload = () => {
      const dataUrl = String(reader.result ?? "");
      const img = new Image();
      img.onerror = () => {
        resolve({
          asset: { dataUrl: "", naturalWidth: 0, naturalHeight: 0, avatar: DEFAULT_AVATAR_CROP },
          error: "图片无法解码",
        });
      };
      img.onload = () => {
        // 立绘原样存（上传那张的原 data URL），不缩放、不重编码 —— 导出 .char
        // 带出去的就是上传时原图。解码只为拿自然尺寸，好给头像取景框一个合理默认。
        resolve({
          asset: {
            dataUrl,
            naturalWidth: img.naturalWidth,
            naturalHeight: img.naturalHeight,
            avatar: defaultCropFor(img.naturalWidth, img.naturalHeight),
          },
          error: null,
        });
      };
      img.src = dataUrl;
    };
    reader.readAsDataURL(file);
  });
}

/**
 * 白底抠图：白底/近白底像素的 alpha 置 0（透明），人物保留。
 *
 * 阈值 240（RGB 任一通道 < 240 就保留）——保守，误抠白裙/白发概率低。
 * 边缘柔化：alpha 按"离白度的距离"渐变，避免硬边锯齿。
 * 纯前端 canvas 实现，无新依赖，和立绘 dataUrl 流一致。
 */
// [废案] 白底抠图（阈值 240 算法）——误伤率高，浅色人物 50%+ 像素被误抠。
// 后续改用 flood-fill 版本，写新代码时删除这些注释。
// function stripWhiteBackground(ctx: CanvasRenderingContext2D, w: number, h: number): void {
//   const imgData = ctx.getImageData(0, 0, w, h);
//   const d = imgData.data;
//   const THRESHOLD = 240;
//   const SOFT = 20;
//   for (let i = 0; i < d.length; i += 4) {
//     const r = d[i];
//     const g = d[i + 1];
//     const b = d[i + 2];
//     const dist = Math.sqrt(
//       (255 - r) * (255 - r) + (255 - g) * (255 - g) + (255 - b) * (255 - b),
//     );
//     if (dist >= THRESHOLD + SOFT) continue;
//     if (dist < THRESHOLD) {
//       d[i + 3] = 0;
//     } else {
//       const t = (dist - THRESHOLD) / SOFT;
//       d[i + 3] = Math.min(255, Math.max(0, Math.round(t * 255)));
//     }
//   }
//   ctx.putImageData(imgData, 0, 0);
// }

/**
 * 对已加载的 dataUrl 做白底抠图（非破坏性：原 dataUrl 不动，返回新 dataUrl）。
 * 裁剪器里勾选"白底转透明"时，在保存前把当前立绘 dataUrl 过一遍抠图。
 */
// [废案] stripWhiteFromDataUrl——依赖已注释的 stripWhiteBackground，
// 后续 flood-fill 版本重写时删除。
// export function stripWhiteFromDataUrl(dataUrl: string): Promise<string> {
//   return new Promise((resolve) => {
//     const img = new Image();
//     img.onload = () => {
//       const w = img.naturalWidth;
//       const h = img.naturalHeight;
//       const canvas = document.createElement("canvas");
//       canvas.width = w;
//       canvas.height = h;
//       const ctx = canvas.getContext("2d");
//       if (!ctx) { resolve(dataUrl); return; }
//       ctx.drawImage(img, 0, 0, w, h);
//       stripWhiteBackground(ctx, w, h);
//       resolve(canvas.toDataURL("image/png"));
//     };
//     img.onerror = () => resolve(dataUrl);
//     img.src = dataUrl;
//   });
// }

/** 居中的上方三分之一正方形，夹紧到不越出图片。 */
function defaultCropFor(w: number, h: number): AvatarCrop {
  const size = Math.min(1, Math.max(0.1, Math.min(w, h) / Math.max(w, h)));
  return {
    x: Math.min(1 - size, Math.max(0, (1 - size) / 2)),
    y: 0,
    size,
  };
}

/** 无论拖动做了什么，都把裁剪框夹在图片内且不退化。 */
export function clampCrop(crop: AvatarCrop): AvatarCrop {
  const size = Math.min(1, Math.max(0.05, crop.size));
  return {
    size,
    x: Math.min(1 - size, Math.max(0, crop.x)),
    y: Math.min(1 - size, Math.max(0, crop.y)),
  };
}

/** 按指针位移移动裁剪框，位移用图片盒子的比例表示。 */
export function moveCrop(crop: AvatarCrop, dx: number, dy: number): AvatarCrop {
  return clampCrop({ ...crop, x: crop.x + dx, y: crop.y + dy });
}

/** 围绕裁剪框自身中心缩放，这样拖角手感是锚定的。 */
export function resizeCrop(crop: AvatarCrop, factor: number): AvatarCrop {
  const next = clampCrop({ ...crop, size: crop.size * factor });
  const cx = crop.x + crop.size / 2;
  const cy = crop.y + crop.size / 2;
  return clampCrop({ ...next, x: cx - next.size / 2, y: cy - next.size / 2 });
}

// ── 方形头像渲染（圆头像用 1:1 裁剪框 `avatar`）──────────────────────────

/** 头像方形源区：左上角 + 边长（像素）。 */
export interface AvatarRegion {
  sx: number;
  sy: number;
  s: number;
}

/**
 * 把头像框（图盒子 0..1 的方形 `AvatarCrop`）换算成像素方形源矩形。
 *
 * 头像框在图上是「宽 size*W × 高 size*H」的一块，非方形图里这不是正方形。
 * 要放进圆头像又不拉变形，取这块的较小边、在其内部居中，得到真方形源区。
 * 纯函数，独立于 canvas，方便单测钉住取景数学。
 */
export function avatarRegion(crop: AvatarCrop, W: number, H: number): AvatarRegion {
  const size = Math.min(1, Math.max(0.05, crop.size));
  const rw = size * W;
  const rh = size * H;
  let sx = crop.x * W;
  let sy = crop.y * H;
  const s = Math.min(rw, rh, W, H);
  sx = sx + (rw - s) / 2;
  sy = sy + (rh - s) / 2;
  sx = Math.min(Math.max(0, sx), Math.max(0, W - s));
  sy = Math.min(Math.max(0, sy), Math.max(0, H - s));
  return { sx: Math.round(sx), sy: Math.round(sy), s: Math.round(s) };
}

/**
 * 检测 dataUrl 是不是动图：动图走原图存储，canvas 烘焙会把动画压成第一帧。
 *
 * 判定：APNG（PNG 里出现 acTL）、GIF89a（GIF87a 只有单帧）、WebP 的
 * VP8X 动画位。判不出的格式按静态处理（维持现有烘焙）。
 */
export function isAnimatedImage(dataUrl: string): boolean {
  if (!dataUrl || !dataUrl.startsWith("data:")) return false;
  const base64 = dataUrl.slice(dataUrl.indexOf(",") + 1);
  let bytes: Uint8Array;
  try {
    const bin = atob(base64);
    bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  } catch {
    return false;
  }
  // GIF89a：动图；GIF87a：单帧。
  if (bytes.length > 6 && bytes[0] === 0x47 && bytes[1] === 0x49 && bytes[2] === 0x46) {
    return bytes[4] === 0x39 && bytes[5] === 0x61;
  }
  // WebP：RIFF....WEBP；VP8X 块的 flags 字节（第 17 字节，bit 1）标记动画。
  if (
    bytes.length > 20 &&
    bytes[8] === 0x57 && bytes[9] === 0x45 && bytes[10] === 0x42 && bytes[11] === 0x50
  ) {
    for (let i = 12; i + 4 < Math.min(bytes.length, 64); i++) {
      if (bytes[i] === 0x56 && bytes[i + 1] === 0x50 && bytes[i + 2] === 0x38 && bytes[i + 3] === 0x58) {
        return (bytes[i + 5] & 0x02) !== 0;
      }
    }
    return false;
  }
  // PNG：出现 acTL 即 APNG（规范要求 acTL 在 IDAT 前，这里宽松存在即判）。
  if (bytes.length > 8 && bytes[0] === 0x89 && bytes[1] === 0x50) {
    for (let i = 0; i + 4 < bytes.length; i++) {
      if (
        bytes[i] === 0x61 && bytes[i + 1] === 0x63 &&
        bytes[i + 2] === 0x54 && bytes[i + 3] === 0x4c
      ) {
        return true;
      }
    }
    return false;
  }
  return false;
}

/**
 * 把头像区渲染成 `px × px` 的方形 data URL（圆头像：列表/头图直接用，不变形、
 * 不走 cover 猜）。canvas 不可用（jsdom）或图解码失败时返回 null，调用方回落字母。
 */
export function renderAvatarSquare(asset: { dataUrl: string; avatar: AvatarCrop }, px: number): Promise<string | null> {
  return new Promise((resolve) => {
    if (!asset.dataUrl) {
      resolve(null);
      return;
    }
    const img = new Image();
    img.onload = () => {
      const W = img.naturalWidth || 1;
      const H = img.naturalHeight || 1;
      const canvas = document.createElement("canvas");
      canvas.width = px;
      canvas.height = px;
      const ctx = canvas.getContext("2d");
      if (!ctx) {
        resolve(null);
        return;
      }
      const { sx, sy, s } = avatarRegion(asset.avatar, W, H);
      if (s <= 0) {
        resolve(null);
        return;
      }
      ctx.imageSmoothingEnabled = true;
      ctx.imageSmoothingQuality = "high";
      ctx.drawImage(img, sx, sy, s, s, 0, 0, px, px);
      resolve(canvas.toDataURL("image/png"));
    };
    img.onerror = () => resolve(null);
    img.src = asset.dataUrl;
  });
}

// ── 自由矩形裁剪框（立绘用，宽/高独立）───────────────────────────────────

/** 无论拖动做了什么，都把自由框夹在图内且宽高不退化。 */
export function clampRect(crop: RectCrop): RectCrop {
  const w = Math.min(1, Math.max(0.05, crop.w));
  const h = Math.min(1, Math.max(0.05, crop.h));
  const x = Math.min(1 - w, Math.max(0, crop.x));
  const y = Math.min(1 - h, Math.max(0, crop.y));
  return { x, y, w, h };
}

/** 按指针位移移动自由框，位移用图盒子比例表示。 */
export function moveRect(crop: RectCrop, dx: number, dy: number): RectCrop {
  return clampRect({ ...crop, x: crop.x + dx, y: crop.y + dy });
}

/**
 * 拉右下角自由缩放：宽按水平位移、高按垂直位移各自增减（互不牵连）。
 * dw/dh 是图盒子 0..1 的增量。这是"能裁任意比例"的核心——拖对角线即可改任意 w:h。
 */
export function cornerResizeRect(crop: RectCrop, dw: number, dh: number): RectCrop {
  const w = Math.min(1 - crop.x, Math.max(0.05, crop.w + dw));
  const h = Math.min(1 - crop.y, Math.max(0.05, crop.h + dh));
  return { ...crop, w, h };
}

/**
 * 按目标宽高比 `rw:rh` 生成一个居中、面积≈current 的自由框（立绘预设按钮用）。
 *
 * 图盒子屏幕宽高比 = imgAspect（naturalWidth/naturalHeight）。框要"看起来 rw:rh"，
 * 就得 nw*imgAspect/nh = rw/rh，同时保持 nw*nh ≈ 原面积，解出 nw、nh，居中夹紧。
 */
export function rectForRatio(current: RectCrop, rw: number, rh: number, imgAspect: number): RectCrop {
  const area = current.w * current.h;
  let nw = Math.sqrt((area * rw) / (imgAspect * rh));
  let nh = area / nw;
  nw = Math.min(1, Math.max(0.05, nw));
  nh = Math.min(1, Math.max(0.05, nh));
  const cx = current.x + current.w / 2;
  const cy = current.y + current.h / 2;
  const x = Math.min(1 - nw, Math.max(0, cx - nw / 2));
  const y = Math.min(1 - nh, Math.max(0, cy - nh / 2));
  return { x, y, w: nw, h: nh };
}

/**
 * 把读回来的裁剪框归一化成立绘 `RectCrop`。
 * 老数据里 `crop` 存的是方形 `AvatarCrop {x,y,size}`——补成 `w=h=size`；
 * 新数据是 `{x,y,w,h}` 原样夹紧。没有 / 损坏返回 undefined（立绘整张显示）。
 */
export function normalizeRectCrop(raw: unknown): RectCrop | undefined {
  if (!raw || typeof raw !== "object") return undefined;
  const r = raw as Partial<RectCrop> & { size?: number };
  if (typeof r.w === "number" && typeof r.h === "number") {
    return clampRect({ x: r.x ?? 0, y: r.y ?? 0, w: r.w, h: r.h });
  }
  if (typeof r.size === "number") {
    return clampRect({ x: r.x ?? 0, y: r.y ?? 0, w: r.size, h: r.size });
  }
  return undefined;
}

// ── 立绘本机存储（localStorage）─────────────────────────────────────────
//
// 立绘 / 头像现在落到角色卡目录（见 saveCharacterPortrait）。这里只剩一段
// 迁移用的 localStorage 兜底：早期版本把本机上传的立绘存在浏览器
// `diorama.portrait.<id>`，那些还没落盘的旧数据在打开角色时一次性搬进卡目录。
// 搬完就 clearPortrait 清掉，此后不再读写 localStorage。

/**
 * 把原图按自由矩形裁剪框烤出一张新的 data URL（立绘落盘用）。
 *
 * - `crop` 为 undefined 时原样返回 `asset.dataUrl`（没有裁剪 = 全图）。
 * - 有 crop 时按 0..1 比例算出像素源矩形，画到同尺寸 canvas 上，`toDataURL` 返回。
 * - 图片解码 / canvas 不可用时返回 null，调用方回落到原 dataUrl。
 */
export function bakePortraitCrop(
  asset: PortraitAsset,
  crop: RectCrop | undefined,
): Promise<string | null> {
  if (!crop) {
    return Promise.resolve(asset.dataUrl || null);
  }
  return new Promise((resolve) => {
    if (!asset.dataUrl) {
      resolve(null);
      return;
    }
    const img = new Image();
    img.onload = () => {
      const W = img.naturalWidth || 1;
      const H = img.naturalHeight || 1;
      const sx = Math.round(crop.x * W);
      const sy = Math.round(crop.y * H);
      const sw = Math.max(1, Math.round(crop.w * W));
      const sh = Math.max(1, Math.round(crop.h * H));
      const canvas = document.createElement("canvas");
      canvas.width = sw;
      canvas.height = sh;
      const ctx = canvas.getContext("2d");
      if (!ctx) {
        resolve(null);
        return;
      }
      ctx.imageSmoothingEnabled = true;
      ctx.imageSmoothingQuality = "high";
      ctx.drawImage(img, sx, sy, sw, sh, 0, 0, sw, sh);
      resolve(canvas.toDataURL("image/png"));
    };
    img.onerror = () => resolve(null);
    img.src = asset.dataUrl;
  });
}

function storageKey(characterId: string): string {
  return `diorama.portrait.${characterId}`;
}

/** 读尚未迁移的本机立绘（旧数据）。没有/损坏都返回 null。 */
export function loadPortrait(characterId: string): PortraitAsset | null {
  try {
    const raw = window.localStorage.getItem(storageKey(characterId));
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<PortraitAsset>;
    if (typeof parsed.dataUrl !== "string" || !parsed.avatar) return null;
    return {
      dataUrl: parsed.dataUrl,
      naturalWidth: parsed.naturalWidth ?? 0,
      naturalHeight: parsed.naturalHeight ?? 0,
      avatar: parsed.avatar,
      crop: normalizeRectCrop(parsed.crop),
    };
  } catch {
    return null;
  }
}

/** 清掉本机立绘（迁移完就调它，之后立绘只认卡目录）。 */
export function clearPortrait(characterId: string): void {
  try {
    window.localStorage.removeItem(storageKey(characterId));
  } catch {
    /* 已是不可达的条目，没什么可做 */
  }
}
