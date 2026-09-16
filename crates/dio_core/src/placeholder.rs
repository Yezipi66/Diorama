//! `{{char:ID}}` / `{{user:ID}}` placeholders — the projection layer between
//! what a memory *stores* and what anybody is allowed to *see*.
//!
//! A memory body never contains a name. It contains identities:
//!
//! ```text
//! {{char:char_00000003}} 看到 {{char:char_00000002}} 在 {{user:user_00000001}} 面前弹了一首歌。
//! ```
//!
//! That is deliberate, and it buys three things that a name-in-the-body design
//! cannot have:
//!
//! 1. **Renaming is free.** A character renamed from 旅人 to 阿澈 does not
//!    require rewriting a single stored byte; the next render simply says 阿澈.
//! 2. **"Which memories mention X" is a substring search**, not a semantic
//!    scan. Every question about the blast radius of removing a character —
//!    preview, cleanup, re-embedding — reduces to looking for that id.
//! 3. **A removed character can degrade gracefully.** The id stops resolving,
//!    and the sentence keeps working (see [`DEFAULT_TOMBSTONE_NAME`]).
//!
//! Until this module existed there was no reader at all: the braces went
//! straight to the model, which is the falsification arm of the `anchor-body`
//! bench (`b3_raw`) running in production by accident rather than by choice.
//!
//! # Two failures that must not be confused
//!
//! | | when | this module |
//! |---|---|---|
//! | the *text* is malformed — `{{char:char_002}}`, `{{char:` unclosed, `{{ghost:x}}` | the body was written wrong | **refuses** ([`PlaceholderError`]) |
//! | the text is fine but the *identity* is not on file | the card was torn up | **degrades** ([`DEFAULT_TOMBSTONE_NAME`]) |
//!
//! The distinction is the whole design. "When in doubt, refuse" is a rule for
//! *write* gates, where the author is still present to be told. On a *read*
//! path it is the wrong rule: refusing there would make a whole conversation's
//! history unreadable because one card was deleted, which is precisely the
//! outcome storing identities was meant to prevent. Historical data does not
//! get a second chance to be written correctly.
//!
//! # Rendering is one-way
//!
//! Output of [`expand`] must never be fed back into [`scan`]. Rendering is a
//! projection towards a reader, and nothing downstream re-parses it — which is
//! precisely why the tombstone wording needs no validation, and why a
//! configured tombstone containing braces is somebody's odd taste rather than
//! an injection. Break the one-way rule and that stops being true, so don't.

use std::fmt;

use crate::session::{CharacterId, CharacterIdError};

/// Opening delimiter of a placeholder.
const OPEN: &str = "{{";
/// Closing delimiter of a placeholder.
const CLOSE: &str = "}}";
/// Namespace tag for a character placeholder.
const NS_CHAR: &str = "char";
/// Namespace tag for a user-persona placeholder.
const NS_USER: &str = "user";

/// What an identity renders as when it is no longer on file, absent any
/// project setting.
///
/// A **default**, not a fixed value: the wording is a matter of genre, and the
/// person who picks it is the one writing the story, not the person compiling
/// the binary. [`expand_with`] takes whatever was configured; [`expand`] falls
/// back to this. Nobody should ever have to rebuild to change a word.
///
/// Why a generic and not the old name: once a card is gone, nothing in the
/// prompt describes that character any more, so a proper noun would be a name
/// with nothing behind it — the model either ignores it or invents a person to
/// fit. "佚名" is true on both levels at once, and says only what is actually
/// known: the name is lost. It claims no relationship, no fate, and no sense
/// through which the scene was witnessed, which a single constant reused
/// everywhere cannot afford to claim. (`一位故人` fails the first test,
/// `一位面目模糊的人` the third — a memory can be something heard.)
pub const DEFAULT_TOMBSTONE_NAME: &str = "一位佚名者";

/// Where a name comes from.
///
/// A trait rather than a concrete card library because `dio_core` must not
/// depend on whatever happens to be holding the cast — the filesystem loader
/// lives in `dio_app`, and `dio_core` sits underneath it. Returning `None` is
/// not an error condition; it is the tombstone case, and it is expected to
/// happen in normal operation.
pub trait NameSource {
    /// The display name for `id`, or `None` if that identity is not on file.
    fn name_of(&self, id: &CharacterId) -> Option<&str>;
}

/// A [`NameSource`] that knows nobody.
///
/// Every identity tombstones. Useful for tests, and as an explicit way to ask
/// "what does this body look like with no cast at all".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoNames;

impl NameSource for NoNames {
    fn name_of(&self, _id: &CharacterId) -> Option<&str> {
        None
    }
}

impl<T: NameSource + ?Sized> NameSource for &T {
    fn name_of(&self, id: &CharacterId) -> Option<&str> {
        (**self).name_of(id)
    }
}

/// A body that cannot be read at all.
///
/// Every variant carries `at`, the **byte** offset of the offending `{{` in
/// the body, because "your memory is malformed" without a position is a bug
/// report nobody can act on.
///
/// None of these describe a missing character: an identity that does not
/// resolve is not an error here (see [`DEFAULT_TOMBSTONE_NAME`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PlaceholderError {
    /// A `{{` with no `}}` after it.
    Unterminated {
        /// Byte offset of the opening `{{`.
        at: usize,
    },
    /// A second `{{` opened before the first one closed.
    ///
    /// Almost always a `}}` that was typed as `}`, and reporting it as nesting
    /// points at the right place; reporting it as "unterminated" would point
    /// at the end of the body.
    Nested {
        /// Byte offset of the outer `{{`.
        at: usize,
    },
    /// No `:` between namespace and id.
    MissingNamespace {
        /// Byte offset of the opening `{{`.
        at: usize,
        /// What sat between the braces.
        body: String,
    },
    /// A namespace other than `char` or `user`.
    UnknownNamespace {
        /// Byte offset of the opening `{{`.
        at: usize,
        /// The namespace as written.
        namespace: String,
    },
    /// The id itself is not a valid [`CharacterId`].
    BadId {
        /// Byte offset of the opening `{{`.
        at: usize,
        /// The id as written.
        raw: String,
        /// Why the id was rejected.
        source: CharacterIdError,
    },
    /// The namespace tag and the id's own prefix disagree.
    ///
    /// `{{user:char_00000002}}` is rejected rather than quietly resolved. The
    /// tag is redundant with the prefix by design, and redundancy is only
    /// worth its keystrokes if disagreement is caught.
    NamespaceMismatch {
        /// Byte offset of the opening `{{`.
        at: usize,
        /// The namespace as written.
        namespace: String,
        /// The id, which spells a different namespace.
        id: CharacterId,
    },
}

impl fmt::Display for PlaceholderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unterminated { at } => {
                write!(
                    f,
                    "placeholder opened at byte {at} is never closed with `}}}}`"
                )
            }
            Self::Nested { at } => write!(
                f,
                "placeholder opened at byte {at} contains another `{{{{` before it closes"
            ),
            Self::MissingNamespace { at, body } => write!(
                f,
                "placeholder at byte {at} has no `namespace:id` separator: `{body}`"
            ),
            Self::UnknownNamespace { at, namespace } => write!(
                f,
                "placeholder at byte {at} uses unknown namespace `{namespace}` \
                 (expected `char` or `user`)"
            ),
            Self::BadId { at, raw, source } => {
                write!(
                    f,
                    "placeholder at byte {at} carries an invalid id `{raw}`: {source}"
                )
            }
            Self::NamespaceMismatch { at, namespace, id } => write!(
                f,
                "placeholder at byte {at} is tagged `{namespace}` but its id `{id}` \
                 belongs to the other namespace"
            ),
        }
    }
}

impl std::error::Error for PlaceholderError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::BadId { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// One placeholder located in a body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placeholder {
    /// Byte offset of the opening `{{`.
    pub start: usize,
    /// Byte offset just past the closing `}}`.
    pub end: usize,
    /// The identity it names.
    pub id: CharacterId,
}

/// Locate every placeholder in `text`, left to right.
///
/// This is a scanner, not a table of `str::replace` calls. A replacement table
/// can only find spellings somebody already thought of: it silently walks past
/// `{{char:char_002}}`, past an unclosed `{{char:`, past `{{ghost:x}}`. Those
/// are exactly the cases that must not pass, so the reader has to actually
/// parse.
pub fn scan(text: &str) -> Result<Vec<Placeholder>, PlaceholderError> {
    let mut found = Vec::new();
    let mut cursor = 0usize;

    while let Some(rel) = text[cursor..].find(OPEN) {
        let start = cursor + rel;
        let body_start = start + OPEN.len();

        let body_end = match text[body_start..].find(CLOSE) {
            Some(rel_close) => body_start + rel_close,
            None => return Err(PlaceholderError::Unterminated { at: start }),
        };
        let body = &text[body_start..body_end];
        if body.contains(OPEN) {
            return Err(PlaceholderError::Nested { at: start });
        }

        let (namespace, raw) =
            body.split_once(':')
                .ok_or_else(|| PlaceholderError::MissingNamespace {
                    at: start,
                    body: body.to_string(),
                })?;
        if namespace != NS_CHAR && namespace != NS_USER {
            return Err(PlaceholderError::UnknownNamespace {
                at: start,
                namespace: namespace.to_string(),
            });
        }

        let id = CharacterId::try_new(raw).map_err(|source| PlaceholderError::BadId {
            at: start,
            raw: raw.to_string(),
            source,
        })?;
        if id.is_user() != (namespace == NS_USER) {
            return Err(PlaceholderError::NamespaceMismatch {
                at: start,
                namespace: namespace.to_string(),
                id,
            });
        }

        let end = body_end + CLOSE.len();
        found.push(Placeholder { start, end, id });
        cursor = end;
    }

    Ok(found)
}

/// Render `text` for human eyes, tombstoning with [`DEFAULT_TOMBSTONE_NAME`].
///
/// The same rendered string is what goes to the roleplay model *and* what gets
/// embedded for retrieval. One rendering, not two: an embedding model has no
/// idea what `{{char:char_00000002}}` is, so searching for a character by name
/// cannot match a body that never spells one.
pub fn expand<S>(text: &str, names: &S) -> Result<String, PlaceholderError>
where
    S: NameSource + ?Sized,
{
    expand_with(text, names, DEFAULT_TOMBSTONE_NAME)
}

/// Render `text`, tombstoning with a caller-supplied word.
///
/// The seam for a project setting. It exists now, before anything configurable
/// exists, so that adding the setting later touches the place that reads it and
/// nothing else — a rendering call site should not have to change because the
/// wording became editable.
///
/// `tombstone` is used verbatim. Anything is accepted, including the empty
/// string and text containing braces: the value came from whoever is writing
/// the story, the output is read by a language model and by nothing else, and
/// a word that reads badly is a preference rather than a fault. See the
/// module's *Rendering is one-way* note for why this is safe.
pub fn expand_with<S>(text: &str, names: &S, tombstone: &str) -> Result<String, PlaceholderError>
where
    S: NameSource + ?Sized,
{
    let found = scan(text)?;
    let rendered: Vec<&str> = found
        .iter()
        .map(|p| names.name_of(&p.id).unwrap_or(tombstone))
        .collect();
    Ok(substitute(text, &found, &rendered))
}

/// Every identity mentioned in `text`, in order of first appearance, without
/// repeats.
///
/// The count of these is a deletion criterion in its own right: a body that
/// names only the owner, the player, and one third party *is* a memory about
/// that third party, while one that names six people is not, however short it
/// reads.
pub fn participants(text: &str) -> Result<Vec<CharacterId>, PlaceholderError> {
    let mut out: Vec<CharacterId> = Vec::new();
    for placeholder in scan(text)? {
        if !out.contains(&placeholder.id) {
            out.push(placeholder.id);
        }
    }
    Ok(out)
}

/// True when `text` mentions `id`.
pub fn mentions(text: &str, id: &CharacterId) -> Result<bool, PlaceholderError> {
    Ok(scan(text)?.iter().any(|p| p.id == *id))
}

/// `text` with every placeholder removed.
///
/// Used to measure how much of a body is prose rather than identity. Measuring
/// the raw string instead would measure the *cast size*: a placeholder is 22
/// bytes, so the same sentence "grows" by 22 for every additional participant,
/// and a length threshold applied to it would really be counting people.
pub fn strip(text: &str) -> Result<String, PlaceholderError> {
    let found = scan(text)?;
    let blanks = vec![""; found.len()];
    Ok(substitute(text, &found, &blanks))
}

/// Number of `char`s left after [`strip`] — the prose length of a body.
pub fn stripped_len(text: &str) -> Result<usize, PlaceholderError> {
    Ok(strip(text)?.chars().count())
}

/// Shared rewrite loop: copy the gaps, drop in one replacement per placeholder.
///
/// Takes the replacements already chosen rather than a closure, so that the
/// only difference between rendering and stripping is what was put in the
/// slice — the walk over the text itself has exactly one implementation.
///
/// # Panics
///
/// If `replacements` is not the same length as `found`. Both are produced
/// together inside this module.
fn substitute(text: &str, found: &[Placeholder], replacements: &[&str]) -> String {
    assert_eq!(
        found.len(),
        replacements.len(),
        "one replacement per placeholder"
    );
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for (placeholder, replacement) in found.iter().zip(replacements) {
        out.push_str(&text[cursor..placeholder.start]);
        out.push_str(replacement);
        cursor = placeholder.end;
    }
    out.push_str(&text[cursor..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// A cast built from literals.
    struct Cast(BTreeMap<CharacterId, String>);

    impl Cast {
        fn of(entries: &[(&str, &str)]) -> Self {
            Self(
                entries
                    .iter()
                    .map(|(id, name)| (CharacterId::new(*id), (*name).to_string()))
                    .collect(),
            )
        }
    }

    impl NameSource for Cast {
        fn name_of(&self, id: &CharacterId) -> Option<&str> {
            self.0.get(id).map(String::as_str)
        }
    }

    fn suwan() -> Cast {
        Cast::of(&[
            ("char_00000002", "苏晚"),
            ("char_00000003", "陆迟"),
            ("user_00000001", "旅人"),
        ])
    }

    // -----------------------------------------------------------------
    // Rendering
    // -----------------------------------------------------------------

    #[test]
    fn an_identity_renders_as_its_name() {
        let out = expand("{{char:char_00000002}} 在东京住了三年。", &suwan()).unwrap();
        assert_eq!(out, "苏晚 在东京住了三年。");
    }

    #[test]
    fn every_participant_in_a_crowded_body_is_rendered() {
        let out = expand(
            "{{char:char_00000003}} 看到 {{char:char_00000002}} 在 {{user:user_00000001}} 面前弹了一首歌。",
            &suwan(),
        )
        .unwrap();
        assert_eq!(out, "陆迟 看到 苏晚 在 旅人 面前弹了一首歌。");
    }

    #[test]
    fn a_body_with_no_placeholders_is_returned_unchanged() {
        let text = "天气很好。";
        assert_eq!(expand(text, &suwan()).unwrap(), text);
    }

    #[test]
    fn the_same_identity_twice_renders_twice() {
        let out = expand(
            "{{char:char_00000002}} 说 {{char:char_00000002}} 不去。",
            &suwan(),
        )
        .unwrap();
        assert_eq!(out, "苏晚 说 苏晚 不去。");
    }

    #[test]
    fn a_lowercase_body_is_normalised_before_lookup() {
        // `CharacterId` absorbs case; the placeholder reader must go through it
        // rather than matching the literal text, or `char_0000000a` and
        // `char_0000000A` would be two different people.
        let cast = Cast::of(&[("char_0000000A", "阿澈")]);
        assert_eq!(expand("{{char:char_0000000a}}", &cast).unwrap(), "阿澈");
    }

    // -----------------------------------------------------------------
    // The tombstone: a missing identity is not an error
    // -----------------------------------------------------------------

    #[test]
    fn an_identity_that_is_no_longer_on_file_degrades_instead_of_failing() {
        // The card was torn up. The memory belongs to somebody else and must
        // survive: refusing here would delete a bystander's history as a side
        // effect of an author-level decision about a different character.
        let out = expand(
            "{{char:char_00000003}} 看到 {{char:char_00000002}} 在 {{user:user_00000001}} 面前弹了一首歌。",
            &Cast::of(&[("char_00000003", "陆迟"), ("user_00000001", "旅人")]),
        )
        .unwrap();
        assert_eq!(
            out,
            format!("陆迟 看到 {DEFAULT_TOMBSTONE_NAME} 在 旅人 面前弹了一首歌。")
        );
    }

    #[test]
    fn the_tombstone_never_leaks_the_machinery_into_the_story() {
        let out = expand("{{char:char_00000009}} 弹了一首歌。", &NoNames).unwrap();
        assert!(!out.contains('{'), "{out}");
        assert!(!out.contains("char_"), "{out}");
        assert!(!out.contains("unknown"), "{out}");
        assert!(!out.contains("deleted"), "{out}");
    }

    #[test]
    fn a_configured_tombstone_replaces_the_default() {
        // The wording is genre, not engineering. Changing it must never mean
        // rebuilding, so the value arrives as an argument.
        let out = expand_with(
            "{{char:char_00000009}} 弹了一首歌。",
            &NoNames,
            "一位无名氏",
        )
        .unwrap();
        assert_eq!(out, "一位无名氏 弹了一首歌。");
    }

    #[test]
    fn a_configured_tombstone_is_used_verbatim_and_never_judged() {
        // Deliberately not validated. Whatever is configured goes through as
        // written, because the output is read by a language model and by
        // nothing else — rendering is one-way, so nothing downstream will ever
        // try to parse these braces back.
        let out = expand_with("{{char:char_00000009}} 弹了一首歌。", &NoNames, "{{?}}").unwrap();
        assert_eq!(out, "{{?}} 弹了一首歌。");
    }

    #[test]
    fn an_empty_tombstone_erases_rather_than_fails() {
        // Reads poorly; that is the configurer's business, not an error.
        let out = expand_with("{{char:char_00000009}}弹了一首歌。", &NoNames, "").unwrap();
        assert_eq!(out, "弹了一首歌。");
    }

    // -----------------------------------------------------------------
    // Malformed text: refused, with a position
    // -----------------------------------------------------------------

    #[test]
    fn an_unclosed_placeholder_is_refused() {
        assert_eq!(
            expand("{{char:char_00000002 在东京。", &suwan()).unwrap_err(),
            PlaceholderError::Unterminated { at: 0 }
        );
    }

    #[test]
    fn a_short_id_is_refused_rather_than_rendered_as_a_stranger() {
        // One digit short. A replacement table would walk straight past this
        // and ship the braces to the model.
        let err = expand("甲 {{char:char_0000002}} 乙", &suwan()).unwrap_err();
        match err {
            PlaceholderError::BadId { raw, .. } => assert_eq!(raw, "char_0000002"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_old_dialect_is_refused() {
        // `CH-SUWAN` was the spelling before ids were validated. A body still
        // carrying it is a body that predates the gate.
        assert!(matches!(
            expand("{{char:CH-SUWAN}} 怕打雷。", &suwan()).unwrap_err(),
            PlaceholderError::BadId { .. }
        ));
    }

    #[test]
    fn an_unknown_namespace_is_refused() {
        assert_eq!(
            expand("{{ghost:char_00000002}}", &suwan()).unwrap_err(),
            PlaceholderError::UnknownNamespace {
                at: 0,
                namespace: "ghost".to_string(),
            }
        );
    }

    #[test]
    fn a_placeholder_without_a_namespace_is_refused() {
        assert!(matches!(
            expand("{{char_00000002}}", &suwan()).unwrap_err(),
            PlaceholderError::MissingNamespace { .. }
        ));
    }

    #[test]
    fn a_namespace_that_contradicts_its_id_is_refused() {
        assert!(matches!(
            expand("{{user:char_00000002}}", &suwan()).unwrap_err(),
            PlaceholderError::NamespaceMismatch { .. }
        ));
        assert!(matches!(
            expand("{{char:user_00000001}}", &suwan()).unwrap_err(),
            PlaceholderError::NamespaceMismatch { .. }
        ));
    }

    #[test]
    fn a_dropped_closing_brace_is_reported_as_nesting_at_the_first_opener() {
        // `}` instead of `}}`. Blaming the *second* placeholder, or calling the
        // whole body unterminated, would send the reader to the wrong place.
        let err = expand(
            "{{char:char_00000002} 看到 {{char:char_00000003}}",
            &suwan(),
        )
        .unwrap_err();
        assert_eq!(err, PlaceholderError::Nested { at: 0 });
    }

    #[test]
    fn a_single_brace_is_ordinary_text() {
        let out = expand("他写下 { 然后停住了。", &suwan()).unwrap();
        assert_eq!(out, "他写下 { 然后停住了。");
    }

    #[test]
    fn the_reported_offset_points_at_the_opening_braces() {
        let text = "苏晚说：{{char:bad}}";
        let at = match expand(text, &suwan()).unwrap_err() {
            PlaceholderError::BadId { at, .. } => at,
            other => panic!("{other:?}"),
        };
        assert_eq!(&text[at..at + 2], "{{");
    }

    // -----------------------------------------------------------------
    // Reading a body without rendering it
    // -----------------------------------------------------------------

    #[test]
    fn participants_are_listed_once_each_in_order() {
        let ids = participants(
            "{{char:char_00000003}} 和 {{char:char_00000002}} 又见到 {{char:char_00000003}}。",
        )
        .unwrap();
        assert_eq!(
            ids,
            vec![
                CharacterId::new("char_00000003"),
                CharacterId::new("char_00000002")
            ]
        );
    }

    #[test]
    fn mentions_answers_without_a_cast() {
        let text = "{{char:char_00000003}} 看到 {{char:char_00000002}}。";
        assert!(mentions(text, &CharacterId::new("char_00000002")).unwrap());
        assert!(!mentions(text, &CharacterId::new("char_00000009")).unwrap());
    }

    #[test]
    fn stripping_measures_prose_not_cast_size() {
        // The point of stripping: these two bodies carry the same amount of
        // writing, but the raw lengths differ by a whole placeholder, so a
        // threshold on the raw string would be counting people.
        let one = "{{char:char_00000002}} 弹了一首歌。";
        let two = "{{char:char_00000003}} 看到 {{char:char_00000002}} 弹了一首歌。";
        assert!(two.len() - one.len() > 22);
        assert_eq!(stripped_len(one).unwrap(), " 弹了一首歌。".chars().count());
        assert_eq!(
            stripped_len(two).unwrap(),
            " 看到  弹了一首歌。".chars().count()
        );
    }

    #[test]
    fn a_crowded_body_is_short_prose_and_a_long_cast() {
        // Exactly the shape a length rule alone would throw away: a six-person
        // scene whose prose is fourteen characters, because everybody in it is
        // an identity rather than a word. The more people a memory is about,
        // the shorter it measures. `participants` is what keeps it alive.
        let text = "{{char:char_00000003}}看到{{char:char_00000002}}和\
                    {{char:char_00000004}}、{{char:char_00000005}}、{{char:char_00000006}}在\
                    {{user:user_00000001}}面前弹了一首歌。";
        assert_eq!(
            stripped_len(text).unwrap(),
            "看到和、、在面前弹了一首歌。".chars().count()
        );
        assert!(stripped_len(text).unwrap() * 5 < text.chars().count());
        assert_eq!(participants(text).unwrap().len(), 6);
    }

    #[test]
    fn reading_a_body_refuses_the_same_text_rendering_would_refuse() {
        // `participants` and `strip` run on stored bodies, often far from any
        // cast. They must not become a quiet back door around the text gate.
        assert!(participants("{{char:CH-SUWAN}}").is_err());
        assert!(strip("{{char:").is_err());
        assert!(stripped_len("{{ghost:x}}").is_err());
    }
}
