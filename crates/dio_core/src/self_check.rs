//! S2: the pre-speech self-check.
//!
//! # The staleness this exists to remove
//!
//! A character's own words reach their own window immediately — A is told B
//! stabbed it, and the line is in A's context on its very next turn. A's
//! **current health** does not. Health is written by the asynchronous state
//! settlement job, and in a turn-based exchange the next prompt is assembled
//! long before that job has run. So A knows it was stabbed and its health still
//! reads `Normal`, and the two disagree in the one place a reader checks:
//!
//! * A performs as though nothing happened, because the field it would perform
//!   from says nothing happened.
//! * The Director reads the newest health it can get — the stale one — and
//!   sends the wrong character.
//!
//! The obvious fix is a second write: have the character record its own wound
//! the moment it notices. That costs a tool call, a parse, a kernel write and a
//! store write on every reply where something happened, in front of a user who
//! is waiting. It also asks the model to do bookkeeping as a condition of
//! acting, which is precisely the thing that makes a roleplay model stop
//! roleplaying.
//!
//! So the check is **lightweight**: one line in the prompt, and no tool. The
//! character is asked to *carry* what it already knows into how it speaks and
//! acts — which it can do at no cost, because the information is already in its
//! context. The existing `set_own_*` tools are untouched and still used for
//! state that genuinely changed; this only decides whether the character
//! *performs* consistently with what it already knows.
//!
//! # Why "someone else is on stage" is the trigger
//!
//! The condition is deliberately coarse: **any other character sharing this
//! character's scene**. The obvious finer rule — trigger only when the character
//! was named, or addressed, or mentioned — was rejected because it is a
//! string-matching rule over a transcript, and every way it can be wrong fails
//! *silently*:
//!
//! * A nickname is not a name. Scenes run on colloquial address ("Oi. You.")
//!   and a mention parser reading card names finds nothing.
//! * A rename leaves every past mention pointing at a character that no longer
//!   has that spelling.
//! * A character who was merely *witnessed* — walked past, stood next to,
//!   spoken about in the third person — has just as much reason to be favouring
//!   a wound as one who was named.
//!
//! Every one of those misses produces the same outcome: a character that was
//! present, hurt, and performs as though it was not. Perspective isolation has
//! already removed everything the character should not have seen
//! ([`crate::session::position::filter_witness_view`]), so a co-scene character
//! is by construction *something this character legitimately witnessed*. The
//! remaining error is a wasted sentence of self-examination in a scene where
//! nothing happened — cheap, visible, and self-correcting. A missed check is
//! neither. The trade is deliberately made in that direction.
//!
//! # What "lightweight" is pinned to
//!
//! [`pre_speech_self_check`] is a pure function of positions. It reads no
//! state, calls nothing, and returns a line of prompt text or nothing at all.
//! There is no code path from it to a tool call, which is the property the
//! tests in this module and in `dio_app` exist to hold: a check that cost a
//! model call would be a worse version of the thing it replaces.

use std::collections::HashMap;

use crate::session::ids::CharacterId;
use crate::session::position::CharacterPosition;

/// The label this segment carries in a [`crate::render::RenderedInput`].
///
/// A label, not a handle the caller has to thread: the prompt is assembled in
/// several places and the check is offered from one, so the segment identifies
/// itself and a reader of a dumped prompt can see whether it was offered. The
/// label is a Composer-side handle only — it does not reach the model, which
/// sees the text.
pub const PRE_SPEECH_SELF_CHECK_LABEL: &str = "character.pre_speech_self_check";

/// The prompt line itself, or `None` when the check does not apply.
///
/// Bilingual-ready: this string goes into a model prompt, so it is written
/// as instruction with no persona in it, and it names no tool — a line that
/// read "check your state" would be an instruction to call `get_own_state`,
/// which is the cost this whole design exists to avoid. Bilingual because the
/// prompt scaffold around it is, and because the model may be reasoning in
/// either language.
const SELF_CHECK_LINE: &str = "\
Before you answer, take a moment to check yourself against what just happened: \
if anything in it left a mark on your body, your mood, or your standing with \
whoever is here, let that show in how you speak and what you do. You already \
know your own state — you do not need to look anything up to answer this, and \
you should not call a tool just to check. / \
在开口之前，先对照刚发生的事确认一下自己：\
如果其中任何一件事在你身上留下了痕迹——身体、心情，或你与在场之人的关系——\
让你的语气和举动把那痕迹带出来。\
你自己的状态你本来就知道，不必为此去查，也不该为了确认而调用任何工具。";

/// Whether this character should be asked to check itself before speaking.
///
/// `roster` is every bound character's position. `target_position` is `None`
/// when the character's own position is unknown, and the answer is then `None`
/// as well: an unknown scene is not an empty one, and asserting "nobody else is
/// here" from missing data would be the exact silent-miss this trigger exists
/// to avoid.
///
/// The target is excluded from its own roster check by id, not by position: two
/// bindings can legitimately carry equal positions, and a character that counts
/// itself as "someone else on stage" would check itself on every single turn.
#[must_use]
pub fn pre_speech_self_check(
    target: &CharacterId,
    target_position: Option<&CharacterPosition>,
    roster: &HashMap<CharacterId, CharacterPosition>,
) -> Option<String> {
    let mine = target_position?;
    let someone_else_is_here = roster
        .iter()
        .any(|(id, position)| id != target && mine.shares_scene(position));
    someone_else_is_here.then(|| SELF_CHECK_LINE.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(scene: &str) -> CharacterPosition {
        CharacterPosition::new("realm", "zone", scene)
    }

    fn roster(entries: &[(&str, &str)]) -> HashMap<CharacterId, CharacterPosition> {
        entries
            .iter()
            .map(|(id, scene)| (CharacterId::new(*id), at(scene)))
            .collect()
    }

    /// The trigger fires when a co-scene character is present. This is the whole
    /// of S2: the wound is in this character's context and its health field is
    /// stale, so it is asked to carry the difference itself.
    #[test]
    fn a_character_with_someone_else_in_the_scene_is_asked_to_check_itself() {
        let a = CharacterId::new("char_00000101");
        let r = roster(&[("char_00000101", "hall"), ("char_00000102", "hall")]);
        assert!(pre_speech_self_check(&a, Some(&at("hall")), &r).is_some());
    }

    /// Alone on stage, there is nothing to be affected by, and the check would
    /// be a character talking to itself. The plan's acceptance criterion
    /// "A produces no extra actions when no one is relevant" is this assertion.
    #[test]
    fn a_character_alone_is_not_asked_to_check_itself() {
        let a = CharacterId::new("char_00000101");
        let r = roster(&[("char_00000101", "hall")]);
        assert_eq!(pre_speech_self_check(&a, Some(&at("hall")), &r), None);
    }

    /// A different scene is not the same scene. This is the same distinction
    /// [`crate::session::position::filter_witness_view`] draws, and it is drawn
    /// for the same reason: A did not witness what happened in the yard.
    #[test]
    fn a_character_whose_only_others_are_elsewhere_is_not_asked() {
        let a = CharacterId::new("char_00000101");
        let r = roster(&[("char_00000101", "hall"), ("char_00000102", "yard")]);
        assert_eq!(pre_speech_self_check(&a, Some(&at("hall")), &r), None);
    }

    /// A character whose own position is unknown is not told "nobody is here".
    /// Missing data is not an empty room, and this is the one case where the
    /// coarse trigger has to defer rather than fire.
    #[test]
    fn an_unknown_position_defers_rather_than_claiming_an_empty_scene() {
        let a = CharacterId::new("char_00000101");
        let r = roster(&[("char_00000102", "hall")]);
        assert_eq!(pre_speech_self_check(&a, None, &r), None);
    }

    /// A character does not count as someone else. Two bindings at the same
    /// position is legitimate (an actor and their double, a projection), and
    /// without this the check would fire on every turn of a one-character scene
    /// whose binding happens to sit at a shared position.
    #[test]
    fn the_target_is_not_counted_as_another_character() {
        let a = CharacterId::new("char_00000101");
        // The same id carries a second position: a stale or duplicated binding
        // must not turn the target into a bystander.
        let mut r = roster(&[("char_00000101", "hall")]);
        r.insert(CharacterId::new("char_00000101"), at("hall"));
        assert_eq!(pre_speech_self_check(&a, Some(&at("hall")), &r), None);
    }

    /// The check is a prompt line, and the line must not name a tool. This is
    /// the property that keeps S2 lightweight: a check that told the model to
    /// verify itself would cost a call and a parse on every reply, which is the
    /// cost S2 exists to avoid. Asserted over the advertised tool names so a
    /// future rename cannot make this pass by accident.
    #[test]
    fn the_check_line_asks_for_no_tool() {
        let a = CharacterId::new("char_00000101");
        let r = roster(&[("char_00000101", "hall"), ("char_00000102", "hall")]);
        let line = pre_speech_self_check(&a, Some(&at("hall")), &r).expect("check offered");
        for tool in [
            "set_own_state",
            "set_own_relationship",
            "set_own_emotional_state",
            "set_own_personality",
            "set_own_principles",
            "set_own_long_term_goals",
            "get_own_state",
            "get_own_card",
        ] {
            assert!(
                !line.contains(tool),
                "the self-check must not name {tool}; it would read as an instruction to \
                 call it: {line}"
            );
        }
        // Both halves are asserted, not one: the English clause and the
        // Chinese one carry the same instruction, and a future edit that drops
        // one of them leaves a prompt that tells the model two different things
        // about whether it needs to look anything up.
        for clause in ["do not need to look anything up", "不必为此去查"] {
            assert!(
                line.contains(clause),
                "the line must say the character already knows its own state, in both \
                 languages; missing {clause:?}: {line}"
            );
        }
    }
}
