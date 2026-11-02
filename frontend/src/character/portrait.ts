// 立绘与头像裁剪的工具函数。
//
// 立绘来源是后端：get_character_card 的 extensions.profile_image_ref 指向
// 卡片目录里的文件，read_card_image 读出字节。图不落在浏览器存储里。

import { getCharacterCard, readCardImage } from "../api";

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
   * 立绘裁剪框（任意比例），"截取立绘"时记录，显示立绘背景时按它裁。
   * 可选：老数据没有它，立绘就整张显示（contain）。
   * 非破坏性——原 dataUrl 不动，随时能重新裁。
   */
  crop?: AvatarCrop;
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
 * 默认裁剪框：图片上方、正方形、居中。
 *
 * 立绘一般是头肩构图，上三分之一是人脸所在；在用户还没裁剪之前，
 * 显示这个是合理的，而不是一张读起来像错误的全身缩略图。
 */
export const DEFAULT_AVATAR_CROP: AvatarCrop = { x: 0.35, y: 0.05, size: 0.3 };

/**
 * 从卡片目录读立绘，经由卡片的 extensions.profile_image_ref。
 *
 * 卡片没有 ref、文件读不出、后端不可达时返回 null。
 */
export async function loadPortraitFromCards(
  characterId: string,
  cardsDir?: string,
): Promise<PortraitAsset | null> {
  try {
    const card = await getCharacterCard(characterId, cardsDir);
    const ref = (card as { extensions?: { profile_image_ref?: string } })?.extensions
      ?.profile_image_ref;
    if (!ref || typeof ref !== "string") return null;
    const base64 = await readCardImage(ref);
    if (!base64) return null;
    const ext = ref.toLowerCase().split(".").pop();
    const mime =
      ext === "png"
        ? "image/png"
        : ext === "jpg" || ext === "jpeg"
          ? "image/jpeg"
          : ext === "webp"
            ? "image/webp"
            : "image/png";
    const dataUrl = `data:${mime};base64,${base64}`;
    return new Promise((resolve) => {
      const img = new Image();
      img.onload = () => {
        resolve({
          dataUrl,
          naturalWidth: img.naturalWidth,
          naturalHeight: img.naturalHeight,
          avatar: defaultCropFor(img.naturalWidth, img.naturalHeight),
        });
      };
      img.onerror = () => resolve(null);
      img.src = dataUrl;
    });
  } catch {
    return null;
  }
}

/**
 * 存储立绘保留的最大边长。
 *
 * 面板最宽约 300 CSS px，所以 900（hidpi 下的 3 倍）已经超过肉眼可见的
 * 上限。在这里而不是显示时缩放，是一张照片能被导入的原因。
 */
const MAX_STORED_EDGE = 1600;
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
        const scale = Math.min(
          1,
          MAX_STORED_EDGE / Math.max(img.naturalWidth, img.naturalHeight),
        );
        const w = Math.max(1, Math.round(img.naturalWidth * scale));
        const h = Math.max(1, Math.round(img.naturalHeight * scale));
        const canvas = document.createElement("canvas");
        canvas.width = w;
        canvas.height = h;
        const ctx = canvas.getContext("2d");
        if (!ctx) {
          resolve({
            asset: { dataUrl: "", naturalWidth: 0, naturalHeight: 0, avatar: DEFAULT_AVATAR_CROP },
            error: "画布不可用",
          });
          return;
        }
        // PNG 保留 alpha；webp 或 jpg 没有 alpha，这对它们是 no-op，
        // 所以一条路径服务三种格式。
        ctx.drawImage(img, 0, 0, w, h);
        // [废案] 白底抠图（阈值算法误伤率高，浅色人物 50%+ 像素被误抠，
        // 已废弃。后续改用 flood-fill 版本，写新代码时去掉这些注释。
        // if (opts?.stripWhiteBg) {
        //   stripWhiteBackground(ctx, w, h);
        // }
        const outMime = file.type === "image/jpeg" ? "image/jpeg" : "image/png";
        resolve({
          asset: {
            dataUrl: canvas.toDataURL(outMime),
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

// ── 立绘本机存储（localStorage）─────────────────────────────────────────
//
// 卡片目录里的立绘只读（后端没有写图命令），所以本地上传的立绘先存
// localStorage，并按角色 id 键。显示时优先卡片目录，其次本机。
// 局限如实记：换机器不跟；一张大图可能超配额，savePortrait 把原因交回。

function storageKey(characterId: string): string {
  return `diorama.portrait.${characterId}`;
}

/** 读本机立绘。没有/损坏都返回 null。 */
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
    };
  } catch {
    return null;
  }
}

/** 存本机立绘；成功返回 null，失败返回原因（通常是配额）。 */
export function savePortrait(characterId: string, asset: PortraitAsset): string | null {
  try {
    window.localStorage.setItem(storageKey(characterId), JSON.stringify(asset));
    return null;
  } catch (e) {
    return e instanceof Error ? e.message : String(e);
  }
}

/** 清掉本机立绘。 */
export function clearPortrait(characterId: string): void {
  try {
    window.localStorage.removeItem(storageKey(characterId));
  } catch {
    /* 已是不可达的条目，没什么可做 */
  }
}
