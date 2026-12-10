//! Who is looking, made explicit.
//!
//! # NOT WIRED. This module is a draft, not a permission system.
//!
//! Read this before drawing any conclusion from the code or the tests below.
//!
//! **One production caller, and only one:** the 追随 / 寄宿 / 现身 lines
//! (`crate::companion`) ask [`Perspective::can_read_with_counterpart`] before
//! putting a bond label into anybody's prompt. Everything below about the rest
//! of the file still holds for every other method.
//!
//! **No other production code calls anything in this file.** `pub mod perspective;`
//! in `lib.rs` is a module declaration, not a call. `can_read`, `can_read_card`,
//! `can_read_memory`, `card_for` and `explain_refusal` have zero callers. A
//! read path that goes looking for a perspective will not find one, and the
//! compiler will not tell you — nothing is missing because nothing asks.
//!
//! **Multiplayer permission tiers are not implemented.** Not partially, not
//! behind a flag: the second reader does not exist yet, and this file is a
//! description of what its access question will look like.
//!
//! ## What actually enforces permissions today
//!
//! Two real mechanisms, neither of which is this file:
//!
//! 1. **Write paths.** Tools return a marker rather than writing; the marker
//!    carries no owner field, and `parse_*_marker(text, self_id)` rebinds it
//!    from the caller's context. A model that forges marker text still cannot
//!    forge an owner. This is the strong guarantee, and it predates this file.
//! 2. **Read paths.** `observe_target` hands the target's `species` to `observe`
//!    and nothing else — the other card fields are unreachable through the
//!    function's signature, not checked and refused. Structural, not advisory.
//!
//! [`StateReadPolicy`](dio_core::scope) declares the field-level rules. The
//! code below re-derives them; it is a second implementation of a policy that
//! already has one, which is itself a reason not to grow the second copy before
//! the first is known to be needed.
//!
//! ## Why the tests below prove nothing
//!
//! They assert against `StateReadPolicy` — the schema declares what is
//! observable, and this module is checked against that declaration. That is a
//! self-consistent check between a file and the rules it mirrors: it would pass
//! if this module were deleted and rewritten to anything else that consults the
//! same policy. It says nothing about the file being *in effect*.
//!
//! If you are about to build multiplayer on top of this, the first task is to
//! decide whether a perspective parameter is really the right shape, and the
//! second is to make `observe_target` and the read paths take it. Do not read
//! the green tests as that work having been done.
//!
//! # Why this draft exists at all
//!
//! (Why this shape is worth keeping. Not an account of what is built — the
//! notice at the top comes first.)
//!
//! Every read in the system is currently made *as somebody*, and that somebody
//! is not written down anywhere. `get_own_card` reads `ctx.self_id` because the
//! context happens to carry it; `observe_target` refuses that same id for the
//! same unstated reason. The perspective is real — it decides what comes back —
//! but it is inferred from position rather than passed, which means there is no
//! way to *be* a different one.
//!
//! That is fine for one process per reader, and it is the whole problem the
//! moment a second reader exists. A multiplayer server has to answer "who is
//! asking" from a credential, and hand the answer to the same function that
//! today reads it off a struct field.
//!
//! # The one claim this module makes
//!
//! **Privilege is a property of the perspective, not of the identity.** A local
//! user sees everything not because they are `user_…` but because they hold the
//! backend: the Tauri commands, the database file, the card directory. Take the
//! same person through a character's interface and they get the character's
//! view, which is the one `observe_target` already draws. Nothing has to change
//! about who they are; only which door they came through.
//!
//! So there is exactly one parameter, it is passed rather than inferred, and
//! downgrading is substituting a value — not adding a permission check to every
//! call site. The alternative, scattering `if is_admin` through the read paths,
//! is the thing this replaces: it puts the rule where the data is instead of
//! where the reader is, so a new read path is restricted by default only if
//! somebody remembers to restrict it.
//!
//! # The default is today's behaviour — in principle, not in the code
//!
//! [`Perspective::operator`] is the value that would keep today's answers
//! unchanged, and making it the default is the reason this shape is cheap to
//! land. An operator can read anything a character can and more, so
//! parameterising the perspective changes no existing answer.
//!
//! Two claims in the paragraph above are not true of the current tree, and
//! are the reason this file is a draft: the chat loop and the Tauri commands
//! do **not** construct an operator, because they never construct a
//! `Perspective` at all. The property is available; nothing is relying on it
//! yet. [`Perspective::can_read`] is where a restricted perspective would start
//! differing, which is why the field-level policy stays in `dio_core::scope`
//! where it already is and is consulted here rather than duplicated.

use dio_core::character_card::CharacterCard;
use dio_core::scope::{StateField, StateReadPolicy};
use dio_core::session::CharacterId;

/// Who is asking, and therefore what they are entitled to see.
///
/// The two variants are not "admin" and "not admin". They are **the person
/// holding the backend** and **a character in the story**, and the difference
/// between them is not a privilege level attached to an identity — it is which
/// door they came in by. A local user downgraded to the character interface
/// becomes [`Perspective::Character`] and sees exactly what that character sees,
/// with no change to who they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Perspective {
    /// The person running this machine: reads the cast, the chain, and every
    /// state field directly.
    ///
    /// Named for what it is rather than for what it grants. It is the backend's
    /// own view, so it is available to exactly the code that holds the backend —
    /// and "holds the backend" is the security property, not "is the user".
    Operator,
    /// Somebody in the story, looking at the world from inside it.
    Character {
        /// Whose eyes these are.
        who: CharacterId,
    },
}

impl Default for Perspective {
    /// The operator, which is what every existing caller is.
    ///
    /// The default exists so that adding a perspective to a signature is not a
    /// breaking change at any call site — and it is the *operator* so that
    /// forgetting to pass one cannot accidentally narrow what a caller sees.
    /// The failure mode of the other default would be silent: a read path that
    /// forgot its parameter would return less, and nobody would notice until a
    /// character was mysteriously ignorant.
    fn default() -> Self {
        Self::Operator
    }
}

impl Perspective {
    /// The backend's own view. Reads everything.
    #[must_use]
    pub fn operator() -> Self {
        Self::Operator
    }

    /// A character's view: their own interior in full, others only where
    /// [`StateReadPolicy::Observable`] allows.
    #[must_use]
    pub fn character(who: impl Into<CharacterId>) -> Self {
        Self::Character { who: who.into() }
    }

    /// Whose eyes these are, when there is a character behind them.
    ///
    /// `None` for [`Perspective::Operator`], and that is not an oversight: an
    /// operator is not a participant, so a function that needs a participant to
    /// ask has been handed the wrong perspective and should say so rather than
    /// substitute anybody.
    #[must_use]
    pub fn observer(&self) -> Option<&CharacterId> {
        match self {
            Self::Operator => None,
            Self::Character { who } => Some(who),
        }
    }

    /// Whether this perspective is the backend's.
    #[must_use]
    pub fn is_operator(&self) -> bool {
        matches!(self, Self::Operator)
    }

    /// Whether this perspective may read one field of one character's state.
    ///
    /// The whole permission question, in one function, answered from the
    /// policy that already exists. The operator reads everything because the
    /// policy is about what a *character* may learn about another, and the
    /// operator is not a character — that is the same reason the local user can
    /// read a stranger's card today, and the reason a server must not extend it
    /// to a player by accident.
    ///
    /// A character's own interior is readable by them; everyone else's is
    /// readable only where the policy says `Observable`; `ColdStart` is nobody's
    /// to read through this door at all, because it is the Composer's.
    #[must_use]
    pub fn can_read(&self, subject: &CharacterId, field: StateField) -> bool {
        let Self::Character { who } = self else {
            return true;
        };
        if who == subject {
            return field.is_self_readable();
        }
        field.is_observable()
    }

    /// 当事双方的字段（追随 / 寄宿 / 现身）：主人自己，或这段关系的另一方
    /// （`counterpart`：被追随的玩家、宿主）才读得到；其余字段同 [`Self::can_read`]。
    ///
    /// 另一方是谁是关系数据，静态的 [`StateReadPolicy`] 回答不了，所以由调用方
    /// 递进来。递 `None` 就只剩主人自己 —— 不知道另一方是谁时，安全的一侧是
    /// 谁都不告诉。
    #[must_use]
    pub fn can_read_with_counterpart(
        &self,
        subject: &CharacterId,
        field: StateField,
        counterpart: Option<&CharacterId>,
    ) -> bool {
        if !field.is_parties_only() {
            return self.can_read(subject, field);
        }
        match self {
            Self::Operator => true,
            Self::Character { who } => who == subject || counterpart == Some(who),
        }
    }

    /// Whether this perspective may read somebody's card at all.
    ///
    /// Separate from [`Self::can_read`] because a card is not a state field and
    /// the two have always had different answers: `get_own_card` returns a whole
    /// card, and `observe_target` deliberately has no path to anybody's. An
    /// operator may read any card — that is the audit surface, and it is why the
    /// operator is the backend's view and not a character's.
    #[must_use]
    pub fn can_read_card(&self, subject: &CharacterId) -> bool {
        let Self::Character { who } = self else {
            return true;
        };
        who == subject
    }

    /// Whether this perspective may read one character's memory.
    ///
    /// A memory is the most interior thing there is: it is what happened, in
    /// the order it happened, to somebody. There is no `Observable` reading of
    /// one, so the answer is the owner or nobody.
    #[must_use]
    pub fn can_read_memory(&self, subject: &CharacterId) -> bool {
        match self {
            Self::Operator => true,
            Self::Character { who } => who == subject,
        }
    }

    /// The card as this perspective would receive it, or `None` if it may not
    /// have one at all.
    ///
    /// Returned as an `Option` rather than a redacted card on purpose. A
    /// partially-redacted card is a card whose *shape* still leaks: the field
    /// set is the schema, so a reader can tell "this character has no goals" from
    /// "this reader may not see goals". Refusing the whole card is the only
    /// answer that does not distinguish those two.
    #[must_use]
    pub fn card_for<'a>(
        &self,
        subject: &CharacterId,
        card: &'a CharacterCard,
    ) -> Option<&'a CharacterCard> {
        self.can_read_card(subject).then_some(card)
    }

    /// The policy that governs one field, for a caller that wants to report the
    /// reason rather than just the verdict.
    #[must_use]
    pub fn policy_for(field: StateField) -> StateReadPolicy {
        field.read_policy()
    }

    /// A one-line description of what this perspective can reach, for a refusal
    /// a model has to act on.
    ///
    /// Bilingual-ready: a model that is told why in one language and
    /// corrected in another is being asked to do two things, and the second one
    /// is guess.
    #[must_use]
    pub fn explain_refusal(&self, subject: &CharacterId) -> String {
        match self {
            Self::Operator => format!("{subject} 对本机视图始终可读"),
            Self::Character { who } => format!(
                "你只能读自己的内在（你是 {who}）；想看别人请用 observe_target，它只给出对方可被观察到的部分。 \
                 You may read only your own interior (you are {who}); to perceive another, use \
                 observe_target, which returns only what is externally observable."
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_core::scope::StateField;

    // Every test in this module checks that this file agrees with
    // `StateReadPolicy` — the schema's own declaration. That is a
    // self-consistency check, not a proof of anything being enforced: these
    // tests would still pass if the module were deleted and rewritten to any
    // other implementation consulting the same policy. Nothing here exercises
    // a real read path, because no read path calls this file. See the notice
    // at the top of the module.

    fn someone() -> CharacterId {
        CharacterId::new("char_00000001")
    }

    fn other() -> CharacterId {
        CharacterId::new("char_00000002")
    }

    /// The default is the operator, and an operator reads everything.
    ///
    /// This is the load-bearing property of the whole change: parameterising the
    /// perspective must not change one existing answer, and this is the test
    /// that says so for the broadest case.
    #[test]
    fn the_default_perspective_reads_exactly_as_before() {
        let view = Perspective::default();
        assert!(view.is_operator());
        for field in StateField::ROSTER {
            assert!(view.can_read(&someone(), field), "{field:?} was refused");
            assert!(view.can_read(&other(), field), "{field:?} was refused");
        }
        assert!(view.can_read_card(&other()));
        assert!(view.can_read_memory(&other()));
        assert_eq!(view.observer(), None);
    }

    #[test]
    fn a_character_reads_its_own_interior_in_full() {
        let view = Perspective::character(someone());
        for field in StateField::ROSTER {
            if field.is_self_readable() {
                assert!(view.can_read(&someone(), field), "{field:?} was refused");
            }
        }
    }

    /// A character reads *only* what the policy calls observable.
    ///
    /// Asserted against the policy itself rather than against a hand-written
    /// list, so a field that changes category in `dio_core::scope` cannot leave
    /// a stale expectation here.
    #[test]
    fn a_character_reads_others_only_where_the_policy_allows() {
        let view = Perspective::character(someone());
        for field in StateField::ROSTER {
            let allowed = field.read_policy() == StateReadPolicy::Observable;
            assert_eq!(
                view.can_read(&other(), field),
                allowed,
                "{field:?} disagreed with its own read policy"
            );
        }
    }

    /// Cold start is the Composer's, so it is nobody's through this door.
    #[test]
    fn cold_start_is_not_a_character_read_at_all() {
        let view = Perspective::character(someone());
        assert!(!view.can_read(&someone(), StateField::ColdStart));
        assert!(!view.can_read(&other(), StateField::ColdStart));
    }

    /// Nobody else's card, ever, through a character's perspective.
    #[test]
    fn a_character_cannot_read_another_card() {
        let view = Perspective::character(someone());
        assert!(view.can_read_card(&someone()));
        assert!(!view.can_read_card(&other()));
    }

    /// A refused card is refused whole, not handed over with holes in it.
    ///
    /// The distinction is the reason this returns an `Option`: a card with
    /// `core_personality` stripped still has the field, so a reader can tell "no
    /// personality" from "not allowed to see one". Only `None` says the second
    /// without also implying the first.
    #[test]
    fn a_refused_card_is_none_rather_than_a_redacted_one() {
        let dir = tempfile::tempdir().expect("temp dir");
        let created = crate::cards::create_card(dir.path(), "有内心", "人类", "一个角色")
            .expect("card created");
        let mine = created.card.character_id.clone();
        let view = Perspective::character(mine.clone());
        assert!(view.card_for(&mine, &created.card).is_some());
        assert!(
            view.card_for(&other(), &created.card).is_none(),
            "a stranger's card must not come back in pieces"
        );
    }

    #[test]
    fn a_memory_is_the_owners_or_nobodys() {
        let view = Perspective::character(someone());
        assert!(view.can_read_memory(&someone()));
        assert!(!view.can_read_memory(&other()));
        assert!(Perspective::operator().can_read_memory(&other()));
    }

    /// The downgrade is a substitution, not a code change.
    ///
    /// The same person, through the character door, gets the character's view.
    /// This is the whole product claim in one test: privilege follows the
    /// interface, not the identity.
    #[test]
    fn swapping_the_perspective_is_the_whole_downgrade() {
        let operator = Perspective::operator();
        let downgraded = Perspective::character(someone());
        assert_ne!(operator, downgraded);
        assert!(operator.can_read_card(&other()));
        assert!(!downgraded.can_read_card(&other()));
    }

    #[test]
    fn a_refusal_says_why_in_both_languages() {
        let view = Perspective::character(someone());
        let text = view.explain_refusal(&other());
        assert!(text.contains(&someone().to_string()), "{text}");
        assert!(text.contains("observe_target"), "{text}");
    }

    /// 追随 / 寄宿 / 现身只有当事双方读得到：第三个角色（B）一律读不到，哪怕
    /// 它就站在旁边；主人与另一方读得到；不知道另一方时只剩主人。
    #[test]
    fn a_bond_is_readable_by_its_two_parties_only() {
        let follower = someone();
        let player = CharacterId::new("user_00000001");
        let bystander = other();
        for field in [
            StateField::Following,
            StateField::Residence,
            StateField::Manifest,
        ] {
            assert!(field.is_parties_only(), "{field:?}");
            assert!(
                Perspective::character(follower.clone()).can_read_with_counterpart(
                    &follower,
                    field,
                    Some(&player)
                )
            );
            assert!(
                Perspective::character(player.clone()).can_read_with_counterpart(
                    &follower,
                    field,
                    Some(&player)
                )
            );
            assert!(
                !Perspective::character(bystander.clone()).can_read_with_counterpart(
                    &follower,
                    field,
                    Some(&player)
                ),
                "{field:?} leaked to a third character"
            );
            assert!(!Perspective::character(bystander.clone()).can_read(&follower, field));
            assert!(!Perspective::character(player.clone())
                .can_read_with_counterpart(&follower, field, None));
            assert!(Perspective::operator().can_read_with_counterpart(&follower, field, None));
        }
    }
}
