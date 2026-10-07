// ⭐ Where a portrait and its avatar crop live.
//
// The `.char` package puts `portrait.png` / `avatar.png` in the archive, and
// `import_char` lands them in the cards directory. The frontend reads them
// from there via `loadPortraitFromCards`, falling back to localStorage for
// backwards compatibility with portraits saved before the cards directory
// existed.

import { invoke } from "@tauri-apps/api/core";
import { CharacterCardData } from "./types";

/** ⭐ A portrait reduced to what the UI needs, plus the crop the avatar uses. */
export interface PortraitAsset {
  /** A data URL. Downscaled on import so localStorage is not the bottleneck. */
  dataUrl: string;
  /** Natural size of the *original* file, kept so the crop survives a re-import. */
  naturalWidth: number;
  naturalHeight: number;
  /**
   * The avatar crop as a fraction of the image's own box, not of the frame.
   * Fractions are what make the crop stable: the frame resizes with the window
   * and with the skin, and a crop recorded in pixels would slide off the face
   * the moment the panel got wider.
   */
  avatar: AvatarCrop;
}

export interface AvatarCrop {
  /** Left edge, 0..1. */
  x: number;
  /** Top edge, 0..1. */
  y: number;
  /** Side length, 0..1. The system fixes the aspect at 1:1, so one number. */
  size: number;
}

/**
 * The default crop: the upper part of the picture, square, centred.
 *
 * Portraits are conventionally head-and-shoulders, so the top third is where a
 * face is; and it is a sane thing to show before the user has cropped at all,
 * rather than a full-body thumbnail that reads as a mistake.
 */
export const DEFAULT_AVATAR_CROP: AvatarCrop = { x: 0.35, y: 0.05, size: 0.3 };

const KEY_PREFIX = "diorama.character.portrait.";

const storageKey = (characterId: string) => `${KEY_PREFIX}${characterId}`;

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
    // A corrupt entry is a missing entry. Storage is a cache of a picture the
    // user can re-import in two clicks; refusing to render the page over it
    // would be the larger loss.
    return null;
  }
}

/**
 * Read a portrait from the cards directory, via the card's
 * `extensions.profile_image_ref`.
 *
 * Returns null when the card has no ref, the file cannot be read, or the
 * backend is unreachable — the caller is expected to fall back to
 * localStorage in that case.
 */
export async function loadPortraitFromCards(
  characterId: string,
  cardsDir: string,
): Promise<PortraitAsset | null> {
  try {
    const card = await invoke<CharacterCardData>("get_character_card", {
      cardsDir,
      characterId,
    });
    const ref = card?.extensions?.profile_image_ref;
    if (!ref || typeof ref !== "string") return null;
    const base64 = await invoke<string>("read_card_image", {
      cardsDir,
      imagePath: ref,
    });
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

export function savePortrait(characterId: string, asset: PortraitAsset): string | null {
  try {
    window.localStorage.setItem(storageKey(characterId), JSON.stringify(asset));
    return null;
  } catch (e) {
    // localStorage is a few megabytes; a 1200px PNG will not fit. Say so
    // instead of failing silently, since the import looked successful.
    return e instanceof Error ? e.message : String(e);
  }
}

export function clearPortrait(characterId: string): void {
  try {
    window.localStorage.removeItem(storageKey(characterId));
  } catch {
    /* nothing to do: the entry is already unreachable */
  }
}

/**
 * The largest edge a stored portrait keeps.
 *
 * The panel is at most ~300 CSS px wide, so 900 (3x for a hidpi display) is
 * already past the point where the extra pixels are visible. Downscaling here
 * rather than at display time is what keeps a photo importable.
 */
const MAX_STORED_EDGE = 900;

const ACCEPTED = new Set(["image/png", "image/jpeg", "image/webp"]);

export interface ImportResult {
  asset: PortraitAsset;
  /** A rejected file's reason, or null when the file was accepted. */
  error: string | null;
}

/**
 * Read a chosen file into a storable asset.
 *
 * Rejects anything that is not png / jpg / webp, because the spec names those
 * three and a format the exporter cannot read is a picture the user has to
 * re-import by hand later.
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
        // PNG keeps its alpha; a webp or jpg has none and this is a no-op for
        // them, so one path serves all three formats.
        ctx?.drawImage(img, 0, 0, w, h);
        resolve({
          asset: {
            dataUrl: canvas.toDataURL(file.type === "image/jpeg" ? "image/jpeg" : "image/png"),
            naturalWidth: img.naturalWidth,
            naturalHeight: img.naturalHeight,
            // A square in the *image's* own proportions. Defaulting to thirds of
            // a 1:4 banner would give a sliver nobody framed on purpose.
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

/** The centred top-third square, clamped so it never leaves the image. */
function defaultCropFor(w: number, h: number): AvatarCrop {
  const size = Math.min(1, Math.max(0.1, Math.min(w, h) / Math.max(w, h)));
  return {
    x: Math.min(1 - size, Math.max(0, (1 - size) / 2)),
    y: 0,
    size,
  };
}

/** Keep a crop inside the image and non-degenerate, whatever the drag did. */
export function clampCrop(crop: AvatarCrop): AvatarCrop {
  const size = Math.min(1, Math.max(0.05, crop.size));
  return {
    size,
    x: Math.min(1 - size, Math.max(0, crop.x)),
    y: Math.min(1 - size, Math.max(0, crop.y)),
  };
}

/** Move a crop by a pointer delta expressed as a fraction of the image box. */
export function moveCrop(crop: AvatarCrop, dx: number, dy: number): AvatarCrop {
  return clampCrop({ ...crop, x: crop.x + dx, y: crop.y + dy });
}

/** Resize about the crop's own centre, so a corner drag feels anchored. */
export function resizeCrop(crop: AvatarCrop, factor: number): AvatarCrop {
  const next = clampCrop({ ...crop, size: crop.size * factor });
  // Re-anchor on the centre the drag was actually holding.
  const cx = crop.x + crop.size / 2;
  const cy = crop.y + crop.size / 2;
  return clampCrop({ ...next, x: cx - next.size / 2, y: cy - next.size / 2 });
}
