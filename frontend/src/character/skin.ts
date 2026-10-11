// ⭐ The skin layer: every customisable point on the card, as CSS variables.
//
// A skin is a set of variable values, never a change to the structure. That is
// the whole reason this is a separate file rather than styling mixed into the
// page: a card that looks wrong gets its colours fixed in one place and no JSX
// moves, and a new skin is a new record here rather than a new component.
//
// The variables the page reads, and nothing else:
//
//   --cc-frame-bg       the container's own fill (under the backdrop)
//   --cc-frame-border   the container's outer frame
//   --cc-frame-width    how thick that frame is
//   --cc-frame-radius   the container's corner radius
//   --cc-frame-texture  the diagonal hatch, at whatever opacity is wanted
//   --cc-accent         the one accent colour, used for the name and the crop
//   --cc-border         the hairlines *inside* the card, deliberately fainter
//                       than the outer frame so the frame stays the frame
//   --cc-portrait-bg    the letterbox fill behind a picture of any ratio
//   --cc-backdrop       the background image of the container
//   --cc-backdrop-blur  how far the backdrop is defocused
//   --cc-backdrop-dim   how far it is darkened
//   --cc-backdrop-sat   its saturation, 0 being a pure silhouette
//   --cc-backdrop-opacity
//
// Blur + dim + partial desaturation is the default because a silhouette only
// holds when the picture is line art: on a finished render it throws away the
// thing that made the picture worth having, and what is left is a black
// cut-out. Blurring keeps the palette and the light, drops the detail, and
// leaves the text legible on top. The pure silhouette is one slider away for
// the line-art people who want it.

export interface CardSkin {
  frameBg: string;
  frameBorder: string;
  frameWidth: string;
  frameRadius: string;
  texture: boolean;
  accent: string;
  innerBorder: string;
  portraitBg: string;

  /** `portrait` uses the character's own picture; `none` leaves it blank. */
  backdropSource: "portrait" | "none";
  blur: number;
  dim: number;
  saturation: number;
  opacity: number;
}

export const DEFAULT_SKIN: CardSkin = {
  frameBg: "#16213e",
  frameBorder: "#2a2a4a",
  frameWidth: "1px",
  frameRadius: "8px",
  texture: true,
  accent: "#64ffda",
  innerBorder: "#2a2a4a",
  portraitBg: "#0f1428",

  backdropSource: "portrait",
  blur: 14,
  dim: 0.55,
  // Not 0: a little colour survives the blur, and a fully grey backdrop reads
  // as a missing image rather than as a deliberate treatment.
  saturation: 0.6,
  opacity: 0.5,
};

const KEY = "diorama.character.skin";

export function loadSkin(): CardSkin {
  try {
    const raw = window.localStorage.getItem(KEY);
    if (!raw) return DEFAULT_SKIN;
    // Merged over the default so a skin saved by an older build still opens:
    // a missing key must not reset the colours the user chose.
    return { ...DEFAULT_SKIN, ...(JSON.parse(raw) as Partial<CardSkin>) };
  } catch {
    return DEFAULT_SKIN;
  }
}

export function saveSkin(skin: CardSkin): void {
  try {
    window.localStorage.setItem(KEY, JSON.stringify(skin));
  } catch {
    // A skin that fails to persist still applies for this session; the page
    // reads from state, not from storage, so nothing on screen is wrong.
  }
}

/** The hatch, as a data URL so it needs no asset and no extra request. */
const TEXTURE =
  "url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='8' height='8'%3E%3Cpath d='M0 8L8 0' stroke='%23ffffff' stroke-opacity='0.045' stroke-width='1'/%3E%3C/svg%3E\")";

/**
 * ⭐ A skin plus a backdrop image, as inline custom properties.
 *
 * The image is passed in rather than read here, because the layer above (the
 * page) knows whether a portrait exists and this file has no business knowing
 * where portraits come from. No portrait means no backdrop at all — a
 * half-empty card is better than a card with a grey rectangle where a person
 * should be.
 */
export function skinVars(
  skin: CardSkin,
  backdropImage: string | null,
): React.CSSProperties {
  return {
    "--cc-frame-bg": skin.frameBg,
    "--cc-frame-border": skin.frameBorder,
    "--cc-frame-width": skin.frameWidth,
    "--cc-frame-radius": skin.frameRadius,
    "--cc-frame-texture": skin.texture ? TEXTURE : "none",
    "--cc-accent": skin.accent,
    "--cc-border": skin.innerBorder,
    "--cc-portrait-bg": skin.portraitBg,
    "--cc-backdrop": backdropImage ? `url("${backdropImage}")` : "none",
    "--cc-backdrop-blur": `${skin.blur}px`,
    "--cc-backdrop-dim": String(skin.dim),
    "--cc-backdrop-sat": String(skin.saturation),
    "--cc-backdrop-opacity": String(skin.opacity),
  } as React.CSSProperties;
}
