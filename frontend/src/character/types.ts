// ⭐ The shapes the character card page renders, and the one list of fields a
// person may edit.
//
// These moved out of App.tsx because the card page is a page now, not a modal
// inside somebody else's file: keeping its types in the shell would leave the
// page unable to be read without reading the whole chat UI first.

export interface CharacterCardData {
  schema_version: string;
  character_id: string;
  core: {
    name: string;
    species: string;
    core_identity: string;
    core_personality: string[];
    core_principles: string[];
    role_anchors: string[];
    long_term_goals?: string[];
    /**
     * ⭐ Always present as a lowercase wire form (`"female"`, `"male"`,
     * `"neutral"`, `"unspecified"`) — the backend has no
     * `skip_serializing_if`, so a card that never set it still serialises as
     * `"unspecified"`. Typed as optional only so a payload cached from before
     * the field existed does not read as a type error.
     */
    gender?: "female" | "male" | "neutral" | "unspecified";
  };
  cold_start: any;
  adaptive_interface: any;
  extensions: any;
}

/** ⭐ What one manual card edit produced, as the backend reports it. */
export interface CardEditResult {
  version: number;
  content_hash: string;
  before: string;
  after: string;
  warnings: { field: string; message: string }[];
}

/** One card field as the divergence counter stores it, plus its card path. */
export interface CardFieldSpec {
  label: string;
  path: string;
  /** The counter key. Null for a field nothing observes. */
  counterKey: string | null;
  read: (card: CharacterCardData) => string;
  write: (typed: string) => string;
  /**
   * ⭐ The accepted values, when the field has a closed vocabulary.
   *
   * A free-text box for a field the backend will refuse is a textbox that only
   * exists to be wrong: the user types `femlae`, the save fails, and the field
   * silently keeps whatever it had. With a list the invalid value cannot be
   * expressed, so the error path is not needed at all.
   */
  choices?: { value: string; label: string }[];
}

/**
 * ⭐ The card fields a person may edit.
 *
 * An explicit list rather than a switch on the path at three call sites, because
 * the read (a string array) and the write (one `"; "`-joined string) are the only
 * two places that know a list is a list — and the backend round-trips through
 * exactly that separator. Getting it wrong in one direction silently corrupts
 * the field: writing `"a, b"` and reading it back as one element named "a, b".
 *
 * Relationship fields are deliberately absent. The backend refuses them for
 * every source, and offering an input that can only fail would teach the user
 * that this screen is unreliable.
 */
export const CARD_FIELDS: CardFieldSpec[] = [
  {
    label: "姓名",
    path: "core.name",
    counterKey: null,
    read: (c) => c.core.name,
    write: (v) => v,
  },
  {
    label: "物种",
    path: "core.species",
    counterKey: null,
    read: (c) => c.core.species,
    write: (v) => v,
  },
  {
    label: "性别",
    path: "core.gender",
    counterKey: null,
    // ⭐ Only read by the silence line, and only when the model produced no
    // text — so an unset value is a real state rather than a missing one, and
    // the option is offered rather than defaulted. The labels say what each one
    // means for the text that gets written, because "中性" and "未指定" are the
    // same word in a dropdown and not the same thing.
    read: (c) => c.core.gender ?? "unspecified",
    write: (v) => v,
    choices: [
      { value: "unspecified", label: "未指定（用 TA）" },
      { value: "female", label: "女（用 她）" },
      { value: "male", label: "男（用 他）" },
      { value: "neutral", label: "中性（用 TA）" },
    ],
  },
  {
    label: "核心身份",
    path: "core.core_identity",
    counterKey: "core_identity",
    read: (c) => c.core.core_identity,
    write: (v) => v,
  },
  {
    label: "性格特征",
    path: "core.core_personality",
    counterKey: "core_personality",
    read: (c) => c.core.core_personality.join("; "),
    write: (v) => v,
  },
  {
    label: "核心原则",
    path: "core.core_principles",
    counterKey: "core_principles",
    read: (c) => c.core.core_principles.join("; "),
    write: (v) => v,
  },
  {
    label: "角色定位",
    path: "core.role_anchors",
    counterKey: "role_anchors",
    read: (c) => c.core.role_anchors.join("; "),
    write: (v) => v,
  },
  {
    label: "长期目标",
    path: "core.long_term_goals",
    counterKey: "long_term_goals",
    // Optional on the card, so absent reads as an em dash rather than
    // "undefined" pasted into a text input the user may then save back.
    read: (c) => (c.core.long_term_goals ?? []).join("; "),
    write: (v) => v,
  },
];

/** A field with no observed streak shows a dash instead of a count. */
export const DASH = "—";

export interface DivergenceCount {
  character: string;
  field: string;
  count: number;
}

export interface CardFieldChange {
  field: string;
  before: string | null;
  after: string | null;
}

export interface CardVersionView {
  version: number;
  parent: number | null;
  content_hash: string;
  reason: string;
  source_turn_ids: string[];
  recorded_at: number;
  changes: CardFieldChange[];
  is_head: boolean;
}

/** Return type of the `get_portrait_hue` command. */
export interface PortraitHue {
  /** 0-360, or null when extraction fails or no portrait exists. */
  hue: number | null;
}
