//! Stage 0 of the auto character-card generation system: the importance tier
//! and the field manifest that goes with it.
//!
//! # Why this module exists
//!
//! A card-generation call is not "write whatever you like". The owner's design
//! (`docs/design/CARD-GEN-DESIGN.md` §6) fixes, per importance tier, which card
//! fields are **required**, which are **optional**, and how many elements the
//! two list fields that carry a range may hold. That table is the contract the
//! card LLM is prompted with and the contract its output is validated against,
//! so it lives here once, in `dio_core`, next to [`crate::card_field`] — the
//! module that owns the field spellings.
//!
//! # The table is read two ways, and both are deliberate
//!
//! * `—` in the design table means *optional*, not *forbidden*: a one-shot
//!   character may still carry a personality if the model found one, but the
//!   caller is never forced to. This is why [`FieldManifest::optional`] is the
//!   complement of [`FieldManifest::required`] over [`CARD_FIELD_PATHS`].
//! * `1–2 条` / `3–5 条` are bounds on an *optional* list field, not a
//!   requirement. They are encoded as `min_*` / `max_*` so a validator can
//!   reject a one-shot card with a wall of traits without rejecting a one-shot
//!   card that simply has none.
//!
//! # Not in this module
//!
//! `portrait_prompt` appears in the design table but is **not** a card field:
//! it is a proposal-level field (see `dio_app::card_gen::CardProposal`) and has
//! no spelling in [`CARD_FIELD_PATHS`]. It is therefore represented by the
//! separate [`FieldManifest::portrait_prompt_required`] flag rather than by a
//! path in either list — a manifest that listed it would be naming a path the
//! card schema does not have.

use serde::{Deserialize, Serialize};

use crate::card_field::{CARD_FIELD_PATHS, MACHINE_MAX_LIST_ELEMENTS};

/// How important a character the generation call is asking for.
///
/// A fixed enum rather than a string: the tier decides the field manifest, so a
/// tier that can be spelled two ways would be a tier that can be prompted two
/// ways. The wire form is the same identifier [`Self::as_str`] reports, because
/// it crosses into `meta.json` and into logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Importance {
    /// Appears once and may never appear again.
    OneShot,
    /// Secondary; shows up occasionally.
    Minor,
    /// Important; recurs.
    Major,
    /// The protagonist; the core of the story.
    Protagonist,
}

impl Importance {
    /// The stable, lower-case, ASCII identifier this tier is stored under.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OneShot => "one_shot",
            Self::Minor => "minor",
            Self::Major => "major",
            Self::Protagonist => "protagonist",
        }
    }
}

impl std::fmt::Display for Importance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The field paths a card-generation call must / may fill for one tier.
///
/// `required` and `optional` partition [`CARD_FIELD_PATHS`] exactly: every
/// editable card field is in exactly one of the two lists, so a validator can
/// walk the whole schema without a third "unknown" bucket. The bounds are
/// `0` when a field is optional and unbounded below, and
/// [`MACHINE_MAX_LIST_ELEMENTS`] when it is required (or optional) and bounded
/// only by the machine cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldManifest {
    /// Field paths the card must carry. Spelled exactly as [`CARD_FIELD_PATHS`].
    pub required: Vec<String>,
    /// Field paths the card may carry. Spelled exactly as [`CARD_FIELD_PATHS`].
    pub optional: Vec<String>,
    /// Fewest `core.core_personality` elements the card may carry.
    pub min_personality: usize,
    /// Most `core.core_personality` elements the card may carry.
    pub max_personality: usize,
    /// Fewest `core.role_anchors` elements the card may carry.
    pub min_role_anchors: usize,
    /// Most `core.role_anchors` elements the card may carry.
    pub max_role_anchors: usize,
    /// Whether `portrait_prompt` must be present. Not a card field, so it is a
    /// flag rather than a path in either list.
    pub portrait_prompt_required: bool,
}

/// The manifest for one importance tier, per the design table (§6).
///
/// The required lists are written out explicitly and the optional list is the
/// complement over [`CARD_FIELD_PATHS`]. Computing the complement (rather than
/// writing both lists out) is what keeps a newly added card field from silently
/// falling into neither list: a field the schema has and the manifest does not
/// is a field the LLM was never told about.
#[must_use]
pub fn manifest(importance: Importance) -> FieldManifest {
    let required: Vec<&'static str> = match importance {
        Importance::OneShot | Importance::Minor => {
            vec!["core.name", "core.species", "core.core_identity"]
        }
        Importance::Major => vec![
            "core.name",
            "core.species",
            "core.core_identity",
            "core.gender",
            "core.core_personality",
            "core.role_anchors",
            "core.core_principles",
        ],
        //  protagonist：除 adaptive.* 与公开身份、称呼外全部必填。后两格
        //  空着是常态（没有头衔、没有别名），不该让主角卡因此被退回。
        Importance::Protagonist => CARD_FIELD_PATHS
            .iter()
            .copied()
            .filter(|path| {
                !matches!(
                    *path,
                    "adaptive.default_relationship_state"
                        | "adaptive.default_emotional_state"
                        | "core.public_title"
                        | "core.aliases"
                )
            })
            .collect(),
    };

    let optional: Vec<String> = CARD_FIELD_PATHS
        .iter()
        .copied()
        .filter(|path| !required.contains(path))
        .map(str::to_string)
        .collect();

    let (min_personality, max_personality) = match importance {
        Importance::OneShot => (1, 2),
        Importance::Minor => (3, 5),
        Importance::Major | Importance::Protagonist => (1, MACHINE_MAX_LIST_ELEMENTS),
    };
    let (min_role_anchors, max_role_anchors) = match importance {
        Importance::OneShot => (0, MACHINE_MAX_LIST_ELEMENTS),
        Importance::Minor => (1, 2),
        Importance::Major | Importance::Protagonist => (1, MACHINE_MAX_LIST_ELEMENTS),
    };

    FieldManifest {
        required: required.into_iter().map(str::to_string).collect(),
        optional,
        min_personality,
        max_personality,
        min_role_anchors,
        max_role_anchors,
        portrait_prompt_required: matches!(importance, Importance::Protagonist),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has(paths: &[String], field: &str) -> bool {
        paths.iter().any(|p| p == field)
    }

    #[test]
    fn one_shot_requires_only_identity_and_leaves_the_rest_optional() {
        let m = manifest(Importance::OneShot);
        assert_eq!(
            m.required,
            vec![
                "core.name".to_string(),
                "core.species".to_string(),
                "core.core_identity".to_string()
            ]
        );
        assert!(!has(&m.required, "core.gender"));
        assert!(has(&m.optional, "core.gender"));
        assert!(has(&m.optional, "core.core_personality"));
        assert!(has(&m.optional, "core.role_anchors"));
        assert!(has(&m.optional, "core.core_principles"));
        assert!(has(&m.optional, "core.long_term_goals"));
        assert!(has(&m.optional, "cold_start.enabled"));
        assert!(has(&m.optional, "adaptive.default_emotional_state"));
        assert_eq!((m.min_personality, m.max_personality), (1, 2));
        assert!(!m.portrait_prompt_required);
    }

    #[test]
    fn minor_keeps_identity_required_and_bounds_personality() {
        let m = manifest(Importance::Minor);
        assert_eq!(
            m.required,
            vec![
                "core.name".to_string(),
                "core.species".to_string(),
                "core.core_identity".to_string()
            ]
        );
        assert!(has(&m.optional, "core.gender"));
        assert!(has(&m.optional, "core.role_anchors"));
        assert!(has(&m.optional, "core.core_principles"));
        assert!(has(&m.optional, "core.long_term_goals"));
        assert!(has(&m.optional, "cold_start.relationship_premise"));
        assert_eq!((m.min_personality, m.max_personality), (3, 5));
        assert_eq!((m.min_role_anchors, m.max_role_anchors), (1, 2));
        assert!(!m.portrait_prompt_required);
    }

    #[test]
    fn major_requires_gender_personality_anchors_and_principles() {
        let m = manifest(Importance::Major);
        for field in [
            "core.name",
            "core.species",
            "core.core_identity",
            "core.gender",
            "core.core_personality",
            "core.role_anchors",
            "core.core_principles",
        ] {
            assert!(has(&m.required, field), "{field} should be required");
        }
        assert!(has(&m.optional, "core.long_term_goals"));
        assert!(has(&m.optional, "cold_start.enabled"));
        assert!(has(&m.optional, "adaptive.default_relationship_state"));
        assert!(!has(&m.required, "core.long_term_goals"));
        assert!(!has(&m.required, "cold_start.enabled"));
        assert_eq!((m.min_personality, m.max_personality), (1, 16));
        assert!(!m.portrait_prompt_required);
    }

    #[test]
    fn protagonist_requires_everything_but_adaptive_defaults() {
        let m = manifest(Importance::Protagonist);
        assert_eq!(m.optional.len(), 4);
        assert!(has(&m.optional, "core.public_title"));
        assert!(has(&m.optional, "core.aliases"));
        assert!(has(&m.optional, "adaptive.default_relationship_state"));
        assert!(has(&m.optional, "adaptive.default_emotional_state"));
        for field in [
            "core.name",
            "core.species",
            "core.core_identity",
            "core.gender",
            "core.core_personality",
            "core.role_anchors",
            "core.core_principles",
            "core.long_term_goals",
            "cold_start.enabled",
        ] {
            assert!(has(&m.required, field), "{field} should be required");
        }
        assert!(!has(&m.required, "adaptive.default_relationship_state"));
        assert_eq!((m.min_personality, m.max_personality), (1, 16));
        assert!(m.portrait_prompt_required);
    }

    #[test]
    fn every_manifest_path_is_a_real_card_field() {
        for importance in [
            Importance::OneShot,
            Importance::Minor,
            Importance::Major,
            Importance::Protagonist,
        ] {
            let m = manifest(importance);
            for path in m.required.iter().chain(m.optional.iter()) {
                assert!(
                    CARD_FIELD_PATHS.contains(&path.as_str()),
                    "{path} is not in CARD_FIELD_PATHS"
                );
            }
        }
    }

    #[test]
    fn required_and_optional_partition_the_whole_schema() {
        for importance in [
            Importance::OneShot,
            Importance::Minor,
            Importance::Major,
            Importance::Protagonist,
        ] {
            let m = manifest(importance);
            let mut all: Vec<&str> = m
                .required
                .iter()
                .chain(m.optional.iter())
                .map(String::as_str)
                .collect();
            all.sort_unstable();
            let mut schema: Vec<&str> = CARD_FIELD_PATHS.to_vec();
            schema.sort_unstable();
            assert_eq!(
                all, schema,
                "manifest must cover every card field exactly once"
            );
        }
    }

    #[test]
    fn importance_serde_round_trips_as_snake_case() {
        for (tier, wire) in [
            (Importance::OneShot, "one_shot"),
            (Importance::Minor, "minor"),
            (Importance::Major, "major"),
            (Importance::Protagonist, "protagonist"),
        ] {
            let json = serde_json::to_string(&tier).expect("serializes");
            assert_eq!(json, format!("\"{wire}\""));
            let back: Importance = serde_json::from_str(&json).expect("deserializes");
            assert_eq!(back, tier);
        }
    }
}
