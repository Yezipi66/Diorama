// ⭐ The shapes the character card page renders, and the one list of fields a
// person may edit.
//
// These moved out of App.tsx because the card page is a page now, not a modal
// inside somebody else's file: keeping its types in the shell would leave the
// page unable to be read without reading the whole chat UI first.

/**
 * v2 的开场设定：三个提问角度 + 能否启用 + 过期策略。
 *
 * 删掉的是 `initial_scene_hint`（相遇情境的子集）与
 * `opening_behavior_guidance`（与 cold_start 本身同义，且与
 * `system.response_policy` 抢职责）；它们的文本由 schema 迁移并进
 * `first_meeting_context`。
 *
 * 生命周期计数器（轮次 / 是否仍生效）**不在这里** —— 它在
 * `character_states` 表里，由运行时推进；这张卡只存作者配置。
 */
export interface ColdStartData {
  enabled: boolean;
  relationship_premise?: string | null;
  first_meeting_context?: string | null;
  initial_user_assumption?: string | null;
  /**
   * serde 的外部标记写法：`"Manual"` / `"OnFirstRelationshipMemory"` /
   * `{ "AfterTurns": n }`。界面用点号形式（`manual` / `after_turns:n`）
   * 走 `edit_card_field`，两者由后端互转。
   */
  expiry_policy?: unknown;
}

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
    /** 公开身份：在场众人都知道的头衔或职业。旧卡没有这一项。 */
    public_title?: string;
    /** 称呼：旁人对这个角色的其他叫法。旧卡没有这一项。 */
    aliases?: string[];
  };
  cold_start?: ColdStartData | null;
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
/**
 * 卡上的 serde 写法 → 点号写法（`manual` / `on_first_relationship_memory` /
 * `after_turns:N`）。
 *
 * 卡片 JSON 里 `expiry_policy` 是外部标记枚举（`"Manual"` 或
 * `{ "AfterTurns": 5 }`），而 `edit_card_field` 收的是点号形式。界面只认
 * 后者，转换放在这里，读一次就够。
 */
export function readExpiryPolicy(card: CharacterCardData): string {
  const raw = card.cold_start?.expiry_policy;
  if (typeof raw === "string") {
    if (raw === "OnFirstRelationshipMemory" || raw === "on_first_relationship_memory") {
      return "on_first_relationship_memory";
    }
    return "manual";
  }
  if (raw && typeof raw === "object") {
    const n = (raw as { AfterTurns?: unknown }).AfterTurns;
    if (typeof n === "number") return `after_turns:${n}`;
  }
  return "manual";
}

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
    // 只放旁人都知道的事：导演按这一格认人，内里的秘密写在「核心身份」。
    label: "公开身份",
    path: "core.public_title",
    counterKey: null,
    read: (c) => c.core.public_title ?? "",
    write: (v) => v,
  },
  {
    // 后端认「、」「，」「；」与 "; " 几种分隔。
    label: "称呼",
    path: "core.aliases",
    counterKey: null,
    read: (c) => (c.core.aliases ?? []).join("、"),
    write: (v) => v,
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
  // ── v2：开场设定（cold_start 收窄成三问）───────────────────────────────
  //
  // 三段散文在运行时被无标签拼成一段（`render_cold_start_text`），所以
  // 这里保留三个槽位只是为了**给作者三个提问角度**，不是为了模型。
  // 后端 `set_card_field_value` 允许清空（空串 = 没有这条设定）。
  {
    label: "启用开场设定",
    path: "cold_start.enabled",
    counterKey: null,
    read: (c) => (c.cold_start?.enabled ? "true" : "false"),
    write: (v) => v,
    choices: [
      { value: "true", label: "启用" },
      { value: "false", label: "关闭" },
    ],
  },
  {
    label: "过期策略",
    path: "cold_start.expiry_policy",
    counterKey: null,
    read: readExpiryPolicy,
    write: (v) => v,
  },
  {
    label: "开场·关系前提",
    path: "cold_start.relationship_premise",
    counterKey: null,
    read: (c) => c.cold_start?.relationship_premise ?? "",
    write: (v) => v,
  },
  {
    label: "开场·相遇情境",
    path: "cold_start.first_meeting_context",
    counterKey: null,
    read: (c) => c.cold_start?.first_meeting_context ?? "",
    write: (v) => v,
  },
  {
    label: "开场·玩家预设",
    path: "cold_start.initial_user_assumption",
    counterKey: null,
    read: (c) => c.cold_start?.initial_user_assumption ?? "",
    write: (v) => v,
  },
  // ── adaptive：不是 core，但同样是人可以改的 ────────────────────────────
  {
    label: "默认情绪状态",
    path: "adaptive.default_emotional_state",
    counterKey: null,
    read: (c) => c.adaptive_interface?.default_emotional_state ?? "",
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
