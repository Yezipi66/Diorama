//! The person's entries into a session's card instance.
//!
//! # What lives here
//!
//! A session's [`CardInstance`] moves through exactly three entries: a rebase
//! onto a chain version, a person's manual edit, and the State LLM's long-term
//! evaluation. The evaluation lives in [`crate::card_apply`], because it is the
//! same claim machinery; the two that belong to a person live here.
//!
//! Both entries write the instance and clear the divergence counters of the
//! fields that moved — the shared step in [`crate::card_apply`] — and neither
//! touches the global chain. A person editing their character's card in one
//! conversation does not rewrite the version everybody else is talking to; they
//! move their own copy, and adopting the change globally is the explicit act
//! [`rebase`] provides.
//!
//! # Why a rebase is a distinct entry
//!
//! The chain is the character's one shared history. A session that has drifted
//! off it — through a model's evaluation or a hand edit — needs a way back, and
//! "copy the target version's card over the instance" is that way. It is not
//! the same as an edit: the content comes from the chain, the base version
//! moves to the target, and the derived tag reads the target again.

use dio_core::card_field::{card_field_value, diff_cards, ClaimSource, FieldChangeClaim};
use dio_core::card_revision::{apply_claim, history_of, ApplyWarning, CardRevision};
use dio_core::session::{CardInstance, CharacterId, InstanceTag, SessionId};
use dio_store::SqliteCharacterMemoryRepository;

use crate::card_apply::{clear_divergence_for_fields, working_head, MANUAL_EDIT_SOURCE_MARKER};

/// What a person's edit of one field on a session instance produced.
#[derive(Debug, Clone, PartialEq)]
pub struct InstanceEdit {
    /// The instance after the edit. Its `base_version` is unchanged: a hand
    /// edit is not a rebase, and the gap between the content and the version it
    /// claims provenance from is what [`InstanceTag::Detached`] reports.
    pub instance: CardInstance,
    /// What the field read before, as the instance held it.
    pub before: String,
    /// What it reads now.
    pub after: String,
    /// What the edit costs, for the person who made it. Non-empty for an
    /// identity field, and returned rather than logged because the only reader
    /// who can act on it is the one holding the edit button.
    pub warnings: Vec<ApplyWarning>,
}

/// Move a session's instance onto a chain version.
///
/// The instance's card becomes the target version's card and its `base_version`
/// becomes the target, so [`instance_tag`] reads the target again. The fields
/// that differ between the old instance and the target have their divergence
/// counters cleared — the disagreement they were counting was measured against
/// a card that no longer applies.
///
/// # Errors
///
/// A store that cannot be read or written, a target version this character does
/// not have, or a session that has no instance to rebase. The last is an error
/// rather than a snapshot: taking the first snapshot is the bind path's job,
/// and a rebase cannot invent the provenance a snapshot must carry.
pub fn rebase(
    store: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    character: &CharacterId,
    target_version: u64,
) -> Result<(CardInstance, Vec<String>), String> {
    let history = history_of(store, character).map_err(|e| e.to_string())?;
    let Some(target) = history
        .iter()
        .find(|r| r.version == target_version)
        .cloned()
    else {
        let available: Vec<String> = history.iter().map(|r| format!("v{}", r.version)).collect();
        return Err(format!(
            "角色 {character} 没有版本 v{target_version}（现有版本：{}）",
            if available.is_empty() {
                "无".to_string()
            } else {
                available.join(", ")
            }
        ));
    };
    let instance = store
        .load_card_instance(session, character)?
        .ok_or_else(|| {
            format!(
                "会话 {} 还没有角色 {character} 的卡实例，无法变基",
                session.as_str()
            )
        })?;
    let changed: Vec<String> = diff_cards(&instance.card, &target.card)
        .into_iter()
        .map(|d| d.field)
        .collect();
    let rebased = CardInstance::new(target.version, target.card);
    store.save_card_instance(session, character, &rebased)?;
    clear_divergence_for_fields(store, session, character, &changed)?;
    Ok((rebased, changed))
}

/// Apply one field edit a person made to their session's instance.
///
/// The instance counterpart of [`crate::card_apply::apply_manual_edit`], and it
/// goes through the same [`apply_claim`]. What differs is only where the result
/// lands: the chain keeps its history, and the session's copy moves.
///
/// `before` and `base_card_version` are read from the instance **here**, not
/// taken from the caller. A caller-supplied `before` would make the staleness
/// check unfalsifiable — the claim would be checked against whatever it
/// claimed, which always agrees — so a person editing while a model's
/// evaluation lands at the same moment would go undetected.
///
/// # Errors
///
/// The chain's refusal vocabulary, verbatim: a no-op, a stale baseline, a
/// relationship field, a field with no slot. A refusal writes nothing and
/// clears nothing — the counters belong to the field that did not change.
pub fn manual_edit(
    store: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    character: &CharacterId,
    field: &str,
    value: &str,
    reason: &str,
) -> Result<InstanceEdit, String> {
    let instance = store
        .load_card_instance(session, character)?
        .ok_or_else(|| {
            format!(
                "会话 {} 还没有角色 {character} 的卡实例，无法编辑",
                session.as_str()
            )
        })?;
    let before = card_field_value(&instance.card, field)
        .ok_or_else(|| format!("{field} is not a field of a card, so it has no value to edit"))?;
    let claim = FieldChangeClaim {
        character: character.clone(),
        field: field.to_string(),
        before: before.clone(),
        after: value.to_string(),
        reason: reason.to_string(),
        source_turn_ids: vec![MANUAL_EDIT_SOURCE_MARKER.to_string()],
        // Pinned to the instance as read a moment ago. Nothing races this read
        // inside one process, but the check is the same one the chain applies,
        // and a claim that disagrees with the card it names is refused rather
        // than applied to a version it was not written against.
        base_card_version: instance.content_hash.clone(),
        source: ClaimSource::User,
    };
    // A one-element history built from the instance. The revision it produces
    // is discarded — no chain row is written — but `apply_claim` needs a head
    // to check against, and the instance is that head.
    let base_revision = CardRevision {
        character: character.clone(),
        version: instance.base_version,
        parent: None,
        content_hash: instance.content_hash.clone(),
        card: instance.card.clone(),
        diff: Vec::new(),
        reason: String::new(),
        source_turn_ids: Vec::new(),
        recorded_at: 0,
    };
    let applied =
        apply_claim(&[working_head(&base_revision)], &claim, 0).map_err(|e| e.to_string())?;
    let changed: Vec<String> = applied.revision.diff.into_iter().map(|d| d.field).collect();
    let edited = CardInstance::new(instance.base_version, applied.revision.card);
    store.save_card_instance(session, character, &edited)?;
    clear_divergence_for_fields(store, session, character, &changed)?;
    Ok(InstanceEdit {
        instance: edited,
        before,
        after: value.to_string(),
        warnings: applied.warnings,
    })
}

/// The derived version label of an instance, read against the chain.
///
/// A thin wrapper over [`CardInstance::tag`]: the chain revision recorded at
/// the instance's `base_version` is looked up, and the tag is the hash
/// comparison. A base version the chain cannot vouch for reads as
/// [`InstanceTag::Detached`] rather than as an error, because the honest answer
/// to "which version is this" is "none that the chain can vouch for".
///
/// A chain that cannot be read is detached too, and deliberately not an error:
/// the tag is a label for a reader, not a gate for a writer.
#[must_use]
pub fn instance_tag(
    store: &SqliteCharacterMemoryRepository,
    instance: &CardInstance,
) -> InstanceTag {
    let character = &instance.card.character_id;
    let recorded = history_of(store, character).ok().and_then(|history| {
        history
            .into_iter()
            .find(|r| r.version == instance.base_version)
    });
    instance.tag(recorded.as_ref())
}
