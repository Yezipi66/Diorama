//! `{{char_00000003:陆迟}}` / `{{user_00000001:旅人}}` references — the
//! projection layer between what a memory *stores* and what anybody is allowed
//! to *see*.
//!
//! A memory body never contains a bare name. It contains identities, with the
//! name written beside them as a display layer:
//!
//! ```text
//! {{char_00000003:陆迟}} 看到 {{char_00000002:苏晚}} 在 {{user_00000001:旅人}} 面前弹了一首歌。
//! ```
//!
//! **The id comes first, and that order is the design.** A Markdown link
//! (`[苏晚](char_00000002)`) would put the snapshot where a model reads first
//! and the identity in a destination attribute; a renamed character would then
//! go on being called by the old name, because the visible text is the part a
//! model copies. Here the id is the identity and the name is a label the cast
//! overwrites at read time, so nothing downstream can be misled by a stale one.
//!
//! That buys three things that a name-in-the-body design cannot have:
//!
//! 1. **Renaming is free.** A character renamed from 苏晚 to 阿澈 does not
//!    require rewriting a single stored byte; the next render simply says 阿澈.
//! 2. **"Which memories mention X" is a substring search**, not a semantic
//!    scan. Every question about the blast radius of removing a character —
//!    preview, cleanup, re-embedding — reduces to looking for that id.
//! 3. **A removed character can degrade gracefully.** The id stops resolving,
//!    and the sentence keeps working: the name written beside the id is still
//!    there, so a character who has left the cast reads as the person they
//!    were rather than as a stranger.
//!
//! # There is exactly one spelling
//!
//! `{{id:名字}}` is the only form this module reads. The older
//! `{{char:ID}}` spelling is **refused**, with a dedicated error that says
//! what to write instead — see [`PlaceholderError::LegacySpelling`].
//!
//! The refusal is deliberate rather than a compatibility gap. The old form
//! carried no name, so a body written in it could only be read by looking the
//! id up in a cast that might no longer hold the character; the new form
//! carries the name beside the id, and that is what lets a body survive the
//! removal of its card. Reading both would mean two grammars, two sets of
//! edge cases, and a store whose bodies mean different things depending on
//! which writer produced them — for no data that still exists to be saved.
//!
//! # Two failures that must not be confused
//!
//! | | when | this module |
//! |---|---|---|
//! | the *text* is malformed — `{{char_0000002:苏晚}}`, `{{char_00000002:` unclosed, `{{ghost:x}}`, `{{char_00000002:}}` | the body was written wrong | **refuses** ([`PlaceholderError`]) |
//! | the text is fine but the *identity* is not on file | the card was torn up | **degrades** (reads as the name written beside the id) |
//!
//! The distinction is the whole design. "When in doubt, refuse" is a rule for
//! *write* gates, where the author is still present to be told. On a *read*
//! path it is the wrong rule: refusing there would make a whole conversation's
//! history unreadable because one card was deleted, which is precisely the
//! outcome storing identities was meant to prevent.
//!
//! # Rendering is one-way
//!
//! Output of [`expand`] must never be fed back into [`scan`]. Rendering is a
//! projection towards a reader, and nothing downstream re-parses it — which is
//! precisely why the name written beside the id needs no validation, and why a
//! name containing braces is somebody's odd taste rather than an injection.
//! Break the one-way rule and that stops being true, so don't.

use std::collections::BTreeMap;
use std::fmt;

use crate::session::{CharacterId, CharacterIdError};

/// Opening delimiter of a placeholder.
const OPEN: &str = "{{";
/// Closing delimiter of a placeholder.
const CLOSE: &str = "}}";
/// The old namespace tag for a character placeholder, `{{char:ID}}`.
const NS_CHAR: &str = "char";
/// The old namespace tag for a user-persona placeholder, `{{user:ID}}`.
const NS_USER: &str = "user";

/// The names of the cast, keyed by identity.
///
/// A **value**, not a trait object, and that is a deliberate choice rather
/// than a shortcut. The two places that have to carry a cast across a crate
/// boundary — the write-side [`crate::placeholder::NameSource`] consumers and
/// the request types that hold one — are all `Debug + Clone + PartialEq`
/// structs, and a `&dyn NameSource` would take that trait set away from them
/// or force a public trait change to keep it. A `BTreeMap` costs one clone per
/// turn and keeps every derive intact.
///
/// Ordered rather than hashed so that anything derived from a cast — a prompt,
/// a dump, a test — comes out the same way twice.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CastNames {
    names: BTreeMap<CharacterId, String>,
}

impl CastNames {
    /// A cast with nobody in it.
    pub fn empty() -> Self {
        Self::default()
    }

    /// A cast built from `(id, name)` pairs.
    ///
    /// A name that is blank is **not** stored: a blank name is not a name, and
    /// storing one would produce a placeholder whose display is empty — which
    /// is exactly the shape this module refuses to read.
    pub fn of<K, V, I>(entries: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: std::borrow::Borrow<CharacterId>,
        V: Into<String>,
    {
        let mut names = BTreeMap::new();
        for (id, name) in entries {
            let name = name.into();
            if name.trim().is_empty() {
                continue;
            }
            names.insert(id.borrow().clone(), name);
        }
        Self { names }
    }

    /// One identity's name, or `None` when it is not in this cast.
    pub fn get(&self, id: &CharacterId) -> Option<&str> {
        self.names.get(id).map(String::as_str)
    }

    /// How many identities are on file.
    pub fn len(&self) -> usize {
        self.names.len()
    }

    /// Whether the cast holds nobody.
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// The label one identity is written with, or `None` when the cast has
    /// no name for it.
    ///
    /// **No fallback, on purpose.** The earlier shape fell back to the id
    /// itself, and that produced `{{char_00000099:char_00000099}}` — an id
    /// wearing a name's clothes, where the identity and the label are the
    /// same string and the reference says nothing about who it names. A
    /// blank is not an option either: `scan` refuses a reference with an
    /// empty display, so "I have no name" cannot be spelled as an empty
    /// slot.
    ///
    /// So the honest answer is `None`, and the **caller** decides what an
    /// unnamed identity looks like — see [`reference`] for the shape this
    /// crate writes when a reference has to be produced regardless.
    ///
    /// The same lookup as [`Self::get`], named for what the caller is about
    /// to do with it. The difference between the two is the **contract**,
    /// not the data: a lookup may answer "no name", and a label may not
    /// invent one.
    pub fn label_for(&self, id: &CharacterId) -> Option<&str> {
        self.get(id)
    }
}

/// The display written beside an identity the cast has **no name for**.
///
/// # Why a word and not the id
///
/// The id is already on the left of the reference, so writing it on the
/// right as well produced `{{char_00000099:char_00000099}}` — one string
/// standing for two things at once, and a reference that says nothing about
/// who it names. A blank is not available either: [`scan`] refuses a
/// reference whose display is empty.
///
/// # Why this word and not a title
///
/// The reference is read by a **model**, and the model copies what it is
/// shown. A noun phrase — 「一位佚名者」, 「某人」 — reads as a *title*: the
/// model would take 「character 99 is called 一位佚名者」 for the truth and
/// write that phrase into a body, freezing a name nobody chose into
/// permanent memory.
///
/// 「查无此人」 is a **finding**, not a title. A model reading
/// `{{char_00000099:查无此人}}` reads "nobody by this id is on file" rather
/// than "this one is called 查无此人", and if the phrase ever does reach a
/// body it says the thing that is actually true — the cast had no such
/// character — which is also the only thing it can honestly say.
///
/// The wording is the owner's to change (it is a setting, see
/// `dio_app::config::ENV_UNRESOLVED_NAME`): a story about a world where
/// nobody is remembered may want different words, and nobody should have to
/// rebuild to change a word.
///
/// And when the card comes back, the cast wins at read time and the phrase
/// disappears: the name is a display layer, and the display layer is
/// replaceable.
pub const UNNAMED_DISPLAY: &str = "查无此人";

/// Write one identity as a reference, using `label` when the cast has a
/// name for it and [`UNNAMED_DISPLAY`] when it does not.
///
/// The one place the reference is spelled, so that the two rules cannot
/// drift: the id comes first, the display is never empty, and the display
/// is never the id.
pub fn reference(id: &CharacterId, label: Option<&str>) -> String {
    let display = label
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .unwrap_or(UNNAMED_DISPLAY);
    format!("{{{{{}:{}}}}}", id, display)
}

/// Where a name comes from.
///
/// A trait rather than a concrete card library because `dio_core` must not
/// depend on whatever happens to be holding the cast — the filesystem loader
/// lives in `dio_app`, and `dio_core` sits underneath it. Returning `None` is
/// not an error condition; it is the case where the identity is not on file,
/// and it is expected to happen in normal operation.
pub trait NameSource {
    /// The display name for `id`, or `None` if that identity is not on file.
    fn name_of(&self, id: &CharacterId) -> Option<&str>;
}

/// A [`NameSource`] that knows nobody.
///
/// Every identity falls back to the label written beside it. Useful for tests,
/// and as an explicit way to ask "what does this body look like with no cast
/// at all".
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

impl NameSource for CastNames {
    fn name_of(&self, id: &CharacterId) -> Option<&str> {
        self.get(id)
    }
}

/// A body that cannot be read at all.
///
/// Every variant carries `at`, the **byte** offset of the offending `{{` in
/// the body, because "your memory is malformed" without a position is a bug
/// report nobody can act on.
///
/// None of these describe a missing character: an identity that does not
/// resolve is not an error here (see [`Placeholder::display`]).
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
    /// No `:` between the id and the name.
    MissingNamespace {
        /// Byte offset of the opening `{{`.
        at: usize,
        /// What sat between the braces.
        body: String,
    },
    /// An id with nothing beside it: `{{char_00000002:}}`.
    ///
    /// Refused rather than read as a nameless reference because a nameless
    /// reference is indistinguishable, to everything downstream, from one whose
    /// name was lost — and the whole reason the form carries a name is so a
    /// body written today still reads for a character who has since left the
    /// cast. An empty slot would throw that away at write time.
    MissingDisplay {
        /// Byte offset of the opening `{{`.
        at: usize,
        /// The id, which is otherwise well-formed.
        id: CharacterId,
    },
    /// The old spelling: `{{char:char_00000002}}`.
    ///
    /// Its own variant rather than a reuse of [`Self::UnknownNamespace`],
    /// because the diagnosis is completely different and the fix is known: the
    /// left side is a *tag*, the right side is an *id*, and the current form
    /// puts the id first and writes the name beside it. Telling somebody their
    /// namespace is unknown when it is a tag they spelled correctly sends them
    /// looking for a vocabulary problem they do not have.
    LegacySpelling {
        /// Byte offset of the opening `{{`.
        at: usize,
        /// The tag as written, `char` or `user`.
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
                "placeholder at byte {at} has no `id:名字` separator: `{body}`"
            ),
            Self::MissingDisplay { at, id } => write!(
                f,
                "placeholder at byte {at} is `{id}` with no name beside it: \
                 a reference must read `{{{{id:名字}}}}`"
            ),
            Self::LegacySpelling { at, namespace } => write!(
                f,
                "placeholder at byte {at} uses the old `{{{{{namespace}:ID}}}}` spelling: \
                 the current form is `{{{{ID:名字}}}}` — id first, name beside it"
            ),
            Self::BadId { at, raw, source } => {
                write!(
                    f,
                    "placeholder at byte {at} carries an invalid id `{raw}`: {source}"
                )
            }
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
    /// The display name written beside the id.
    ///
    /// A **snapshot, not the truth**. It is what the text said when the text
    /// was written, and a reader that prefers it over the cast is a reader that
    /// cannot follow a rename — the whole reason the id is there. It is kept
    /// so a character who has since left the cast still reads as a name
    /// rather than as a stranger, and so the model's own view is legible.
    ///
    /// Never empty: a reference with nothing beside it is refused by
    /// [`scan`], so every placeholder that exists carries a name.
    pub display: String,
}

/// Whether a word is trying to be an id, as opposed to being a tag.
///
/// A prefix test and not a parse, because a parse is exactly what already
/// failed by the time this is consulted. `char_0000002` and `char_abc` are
/// both attempts; `char` and `user` are the old tags and are recognised as
/// such so that the old spelling gets its own diagnosis instead of a
/// confusing one.
fn looks_like_an_id(word: &str) -> bool {
    // With the trailing underscore, and this is the whole reason the function
    // exists: `NS_CHAR` is `"char"` and the id prefix is `"char_"`, so a bare
    // `starts_with(NS_CHAR)` would also match the old tag and would send every
    // old-style body down the malformed-id path instead of the "you wrote the
    // old spelling" path.
    word.starts_with(&format!("{NS_CHAR}_")) || word.starts_with(&format!("{NS_USER}_"))
}

/// Pull every placeholder out of `text`, left to right.
///
/// This is a scanner, not a table of `str::replace` calls. A replacement table
/// can only find spellings somebody already thought of: it silently walks past
/// `{{char_0000002:苏晚}}`, past an unclosed `{{char_00000002:`, past
/// `{{ghost:x}}`. Those are exactly the cases that must not pass, so the
/// reader has to actually parse.
///
/// One spelling is accepted: `{{id:名字}}`. The old `{{char:ID}}` is refused
/// with [`PlaceholderError::LegacySpelling`].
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

        let (raw_id, raw_display) =
            body.split_once(':')
                .ok_or_else(|| PlaceholderError::MissingNamespace {
                    at: start,
                    body: body.to_string(),
                })?;

        // The id comes first, so the left side has to *be* an id. A left side
        // that tries to be one and does not parse is a malformed id, not an
        // unknown word: `{{char_0000002:苏晚}}` is someone typing a
        // seven-digit id, and being told the id is unknown sends them looking
        // for a vocabulary problem they do not have.
        let id = match CharacterId::try_new(raw_id) {
            Ok(id) => id,
            Err(source) => {
                if looks_like_an_id(raw_id) {
                    return Err(PlaceholderError::BadId {
                        at: start,
                        raw: raw_id.to_string(),
                        source,
                    });
                }
                // The old spelling lands here: the left side is the tag
                // `char` or `user`, which is not an id and does not try to be
                // one. It gets its own diagnosis, because the fix is known and
                // completely different from "this id is malformed".
                if raw_id == NS_CHAR || raw_id == NS_USER {
                    return Err(PlaceholderError::LegacySpelling {
                        at: start,
                        namespace: raw_id.to_string(),
                    });
                }
                return Err(PlaceholderError::BadId {
                    at: start,
                    raw: raw_id.to_string(),
                    source,
                });
            }
        };

        let display = raw_display.trim();
        if display.is_empty() {
            return Err(PlaceholderError::MissingDisplay { at: start, id });
        }

        let end = body_end + CLOSE.len();
        found.push(Placeholder {
            start,
            end,
            id,
            display: display.to_string(),
        });
        cursor = end;
    }

    Ok(found)
}

/// Render `text` for a reader that wants a **name** — the user, or the
/// embedding index.
///
/// The same rendered string is what gets embedded for retrieval, and — through
/// [`crate::display`]'s user-side pass — what a person reads. One rendering, not
/// two: an embedding model has no
/// idea what `{{char_00000002:苏晚}}` is, so searching for a character by name
/// cannot match a body that never spells one.
///
/// The model does **not** read this. It reads [`expand_for_model`], which
/// keeps the id. This function is for readers that resolve nothing by id.
pub fn expand<S>(text: &str, names: &S) -> Result<String, PlaceholderError>
where
    S: NameSource + ?Sized,
{
    let found = scan(text)?;
    let rendered: Vec<&str> = found.iter().map(|p| resolve_name(p, names)).collect();
    Ok(substitute(text, &found, &rendered))
}

/// Render `text` the way the **model** reads it: `{{char_00000002:苏晚}}`.
///
/// This is the one rendering the LLM sees, and the id comes first on
/// purpose. The name is the display layer — it is in the text so a reference
/// reads as a person, and it is written next to the id rather than instead of
/// it, so a rename is corrected by the cast at read time and two characters
/// who happen to share a name never collapse into one reference.
///
/// The alternative — `[苏晚](char_00000002)`, a Markdown link — puts the
/// snapshot in the position a reader looks at first and the identity in a
/// destination attribute, which is exactly backwards: a renamed character would
/// go on being called by the old name, because the visible text is the part a
/// model copies.
pub fn expand_for_model<S>(text: &str, names: &S) -> Result<String, PlaceholderError>
where
    S: NameSource + ?Sized,
{
    let found = scan(text)?;
    let rendered: Vec<String> = found
        .iter()
        .map(|p| format!("{{{{{}:{}}}}}", p.id, resolve_name(p, names)))
        .collect();
    let rendered: Vec<&str> = rendered.iter().map(String::as_str).collect();
    Ok(substitute(text, &found, &rendered))
}

/// The name one placeholder reads as: the cast's answer first, then the name
/// written beside the id.
///
/// The order is the whole point. The cast wins so a rename propagates to
/// every body written before it; the written name is the second choice so a
/// character who has since left the cast still reads as a person instead of as
/// a stranger — which is the whole reason the form carries a name.
///
/// One lifetime for both inputs, because the answer may borrow from either:
/// the cast's name, or the name written in the text. Giving the placeholder
/// its own shorter lifetime is what the borrow checker asks for and what makes
/// this impossible.
fn resolve_name<'a, S>(p: &'a Placeholder, names: &'a S) -> &'a str
where
    S: NameSource + ?Sized,
{
    names
        .name_of(&p.id)
        .filter(|n| !n.trim().is_empty())
        .unwrap_or(&p.display)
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
        let out = expand("{{char_00000002:苏晚}} 在东京住了三年。", &suwan()).unwrap();
        assert_eq!(out, "苏晚 在东京住了三年。");
    }

    #[test]
    fn every_participant_in_a_crowded_body_is_rendered() {
        let out = expand(
            "{{char_00000003:陆迟}} 看到 {{char_00000002:苏晚}} 在 \
             {{user_00000001:旅人}} 面前弹了一首歌。",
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
            "{{char_00000002:苏晚}} 说 {{char_00000002:苏晚}} 不去。",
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
        assert_eq!(expand("{{char_0000000a:阿澈}}", &cast).unwrap(), "阿澈");
    }

    // -----------------------------------------------------------------
    // A missing identity degrades: the name written beside the id stands
    // -----------------------------------------------------------------

    #[test]
    fn an_identity_that_is_no_longer_on_file_degrades_instead_of_failing() {
        // The card was torn up. The memory belongs to somebody else and must
        // survive: refusing here would delete a bystander's history as a side
        // effect of an author-level decision about a different character.
        // The name written beside the id is what keeps it legible.
        let out = expand(
            "{{char_00000003:陆迟}} 看到 {{char_00000002:苏晚}} 在 \
             {{user_00000001:旅人}} 面前弹了一首歌。",
            &Cast::of(&[("char_00000003", "陆迟"), ("user_00000001", "旅人")]),
        )
        .unwrap();
        assert_eq!(out, "陆迟 看到 苏晚 在 旅人 面前弹了一首歌。");
    }

    #[test]
    fn a_character_who_left_the_cast_still_reads_as_the_name_they_had() {
        // The stored name is exactly what makes this possible, and it is why
        // the form carries a name: a removed character is not a stranger.
        let out = expand("{{char_00000009:苏晚}} 弹了一首歌。", &NoNames).unwrap();
        assert_eq!(out, "苏晚 弹了一首歌。");
    }

    #[test]
    fn a_degraded_identity_never_leaks_the_machinery_into_the_story() {
        let out = expand("{{char_00000009:苏晚}} 弹了一首歌。", &NoNames).unwrap();
        assert!(!out.contains('{'), "{out}");
        assert!(!out.contains("char_"), "{out}");
        assert!(!out.contains("unknown"), "{out}");
        assert!(!out.contains("deleted"), "{out}");
    }

    // -----------------------------------------------------------------
    // The one spelling: `{{id:名字}}`
    // -----------------------------------------------------------------

    #[test]
    fn the_form_carries_the_id_and_the_name() {
        let out = expand_for_model("{{char_00000002:苏晚}} 在东京住了三年。", &suwan()).unwrap();
        assert_eq!(out, "{{char_00000002:苏晚}} 在东京住了三年。");
    }

    /// A rename must reach every body written before it. The name in the
    /// text is a snapshot; the cast is the truth, and the cast wins.
    #[test]
    fn a_rename_corrects_a_stale_name_in_a_stored_body() {
        let out = expand_for_model("{{char_00000002:苏晚}}来了。", &suwan()).unwrap();
        assert_eq!(out, "{{char_00000002:苏晚}}来了。");

        let renamed = Cast::of(&[("char_00000002", "阿澈")]);
        let out = expand_for_model("{{char_00000002:苏晚}}来了。", &renamed).unwrap();
        assert_eq!(
            out, "{{char_00000002:阿澈}}来了。",
            "the stored name is a snapshot; the cast is the truth"
        );
    }

    /// Two characters, one name. The name is the display layer, so it cannot be
    /// what a reference resolves on.
    #[test]
    fn two_characters_who_share_a_name_stay_two_references() {
        let cast = Cast::of(&[("char_00000002", "无名"), ("char_00000003", "无名")]);
        let out =
            expand_for_model("{{char_00000002:无名}}和{{char_00000003:无名}}", &cast).unwrap();
        assert_eq!(out, "{{char_00000002:无名}}和{{char_00000003:无名}}");
        assert_eq!(participants(&out).unwrap().len(), 2);
    }

    #[test]
    fn a_user_persona_uses_the_same_form() {
        let out = expand_for_model("{{user_00000001:旅人}}在。", &suwan()).unwrap();
        assert_eq!(out, "{{user_00000001:旅人}}在。");
        assert_eq!(
            participants(&out).unwrap(),
            vec![CharacterId::new("user_00000001")]
        );
    }

    #[test]
    fn an_id_with_no_name_beside_it_is_refused() {
        assert!(matches!(
            expand_for_model("{{char_00000002:}}来了。", &suwan()).unwrap_err(),
            PlaceholderError::MissingDisplay { .. }
        ));
    }

    /// The old spelling is **refused**, with a diagnosis that names the fix.
    ///
    /// This is the whole point of the change: there is one spelling, and a
    /// body written in the other one is a body that cannot be read.
    #[test]
    fn the_old_spelling_is_refused_with_the_current_one_named() {
        let err = expand_for_model("{{char:char_00000002}}来了。", &suwan()).unwrap_err();
        assert_eq!(
            err,
            PlaceholderError::LegacySpelling {
                at: 0,
                namespace: "char".to_string(),
            }
        );
        // The message says what to write instead, because a refusal nobody can
        // act on is a dead end.
        let text = err.to_string();
        assert!(text.contains("{{ID:名字}}"), "{text}");
        assert!(text.contains("char"), "{text}");
    }

    #[test]
    fn the_old_spelling_is_refused_for_a_user_persona_too() {
        let err = expand_for_model("{{user:user_00000001}}在。", &suwan()).unwrap_err();
        match err {
            PlaceholderError::LegacySpelling { at, namespace } => {
                assert_eq!(at, 0);
                assert_eq!(namespace, "user");
            }
            other => panic!("{other:?}"),
        }
    }

    /// A left side that tries to be an id and is not one is reported as a bad
    /// id. `char_abc` is someone typing a name where the number goes; being
    /// told the id is unknown would send them looking for a vocabulary problem
    /// they do not have.
    #[test]
    fn the_form_does_not_relax_the_id_gate() {
        assert!(matches!(
            expand_for_model("{{char_abc:苏晚}}", &suwan()).unwrap_err(),
            PlaceholderError::BadId { .. }
        ));
        assert!(matches!(
            expand_for_model("{{char_0000002:苏晚}}", &suwan()).unwrap_err(),
            PlaceholderError::BadId { .. }
        ));
        // And a word that was never an id attempt is still a bad id, so the
        // better diagnosis above did not swallow the older one.
        assert!(matches!(
            expand_for_model("{{monster:苏晚}}", &suwan()).unwrap_err(),
            PlaceholderError::BadId { .. }
        ));
    }

    // -----------------------------------------------------------------
    // Malformed text: refused, with a position
    // -----------------------------------------------------------------

    #[test]
    fn an_unclosed_placeholder_is_refused() {
        assert_eq!(
            expand("{{char_00000002:苏晚 在东京。", &suwan()).unwrap_err(),
            PlaceholderError::Unterminated { at: 0 }
        );
    }

    #[test]
    fn a_short_id_is_refused_rather_than_rendered_as_a_stranger() {
        // One digit short. A replacement table would walk straight past this
        // and ship the braces to the model.
        let err = expand("甲 {{char_0000002:苏晚}} 乙", &suwan()).unwrap_err();
        match err {
            PlaceholderError::BadId { raw, .. } => assert_eq!(raw, "char_0000002"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_left_side_that_is_not_an_id_at_all_is_refused() {
        // `CH-SUWAN` was the spelling before ids were validated. There is no
        // such thing as a display that is an old id — the display is a name and
        // may be any text — but a *left* side that is not an id is a body that
        // predates the gate.
        assert!(matches!(
            expand("{{CH-SUWAN:苏晚}} 怕打雷。", &suwan()).unwrap_err(),
            PlaceholderError::BadId { .. }
        ));
    }

    #[test]
    fn a_placeholder_without_a_separator_is_refused() {
        assert!(matches!(
            expand("{{char_00000002}}", &suwan()).unwrap_err(),
            PlaceholderError::MissingNamespace { .. }
        ));
    }

    #[test]
    fn a_dropped_closing_brace_is_reported_as_nesting_at_the_first_opener() {
        // `}` instead of `}}`. Blaming the *second* placeholder, or calling the
        // whole body unterminated, would send the reader to the wrong place.
        let err = expand(
            "{{char_00000002:苏晚} 看到 {{char_00000003:陆迟}}",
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
        let text = "苏晚说：{{char_0000002:苏晚}}";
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
            "{{char_00000003:陆迟}} 和 {{char_00000002:苏晚}} 又见到 \
             {{char_00000003:陆迟}}。",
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
        let text = "{{char_00000003:陆迟}} 看到 {{char_00000002:苏晚}}。";
        assert!(mentions(text, &CharacterId::new("char_00000002")).unwrap());
        assert!(!mentions(text, &CharacterId::new("char_00000009")).unwrap());
    }

    #[test]
    fn stripping_measures_prose_not_cast_size() {
        // The point of stripping: these two bodies carry the same amount of
        // writing, but the raw lengths differ by a whole placeholder, so a
        // threshold on the raw string would be counting people.
        let one = "{{char_00000002:苏晚}} 弹了一首歌。";
        let two = "{{char_00000003:陆迟}} 看到 {{char_00000002:苏晚}} 弹了一首歌。";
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
        let text = "{{char_00000003:陆迟}}看到{{char_00000002:苏晚}}和\
                    {{char_00000004:丙}}、{{char_00000005:丁}}、{{char_00000006:戊}}在\
                    {{user_00000001:旅人}}面前弹了一首歌。";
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
        assert!(participants("{{CH-SUWAN:苏晚}}").is_err());
        assert!(strip("{{char_00000002:").is_err());
        assert!(stripped_len("{{ghost:x}}").is_err());
    }

    #[test]
    fn the_old_spelling_is_refused_on_the_reading_paths_too() {
        // `participants` and `strip` are the paths that run over a stored body
        // with no cast in hand. If they read the old spelling, a body written
        // before the change would still be half-alive on exactly the paths
        // that were supposed to have one grammar.
        assert!(matches!(
            participants("{{char:char_00000002}}").unwrap_err(),
            PlaceholderError::LegacySpelling { .. }
        ));
        assert!(matches!(
            strip("{{user:user_00000001}}").unwrap_err(),
            PlaceholderError::LegacySpelling { .. }
        ));
    }

    // -----------------------------------------------------------------
    // `CastNames`: the value that carries a cast across a crate boundary
    // -----------------------------------------------------------------

    #[test]
    fn a_cast_names_lookup_is_by_identity() {
        let cast = CastNames::of([
            (CharacterId::new("char_00000002"), "苏晚"),
            (CharacterId::new("user_00000001"), "旅人"),
        ]);
        assert_eq!(cast.get(&CharacterId::new("char_00000002")), Some("苏晚"));
        assert_eq!(cast.get(&CharacterId::new("char_00000009")), None);
        assert_eq!(cast.len(), 2);
        assert!(!cast.is_empty());
    }

    #[test]
    fn a_cast_names_never_stores_a_blank_name() {
        // A blank name is not a name, and storing one would produce a
        // placeholder whose display is empty — the shape the reader refuses.
        let cast = CastNames::of([
            (CharacterId::new("char_00000002"), "  "),
            (CharacterId::new("char_00000003"), "陆迟"),
        ]);
        assert_eq!(cast.get(&CharacterId::new("char_00000002")), None);
        assert_eq!(cast.len(), 1);
    }

    #[test]
    fn a_cast_names_label_is_the_name_when_the_cast_has_one() {
        let cast = CastNames::of([(CharacterId::new("char_00000002"), "苏晚")]);
        assert_eq!(
            cast.label_for(&CharacterId::new("char_00000002")),
            Some("苏晚")
        );
    }

    /// The bug this is the fix for: the fallback used to be the id itself,
    /// and an id wearing a name's clothes says nothing about who it names.
    #[test]
    fn a_cast_names_label_is_none_when_the_cast_has_no_name() {
        let cast = CastNames::of([(CharacterId::new("char_00000002"), "苏晚")]);
        assert_eq!(cast.label_for(&CharacterId::new("char_00000009")), None);
    }

    // -----------------------------------------------------------------
    // `reference`: the one place the shape is spelled
    // -----------------------------------------------------------------

    #[test]
    fn a_reference_carries_the_id_and_the_name() {
        let id = CharacterId::new("char_00000002");
        assert_eq!(reference(&id, Some("苏晚")), "{{char_00000002:苏晚}}");
    }

    /// The shape that must never come back: an id on both sides of the
    /// colon, where the identity and the label are the same string.
    #[test]
    fn an_identity_with_no_name_is_written_as_a_state_and_not_as_the_id() {
        let id = CharacterId::new("char_00000099");
        let out = reference(&id, None);
        assert_ne!(out, "{{char_00000099:char_00000099}}");
        assert!(!out.contains("char_00000099:char_"), "{out}");
    }

    /// An empty display is the shape `scan` refuses, so a reference must
    /// never be written with one — not even when the cast's name is blank.
    #[test]
    fn a_reference_never_carries_an_empty_display() {
        let id = CharacterId::new("char_00000099");
        for label in [None, Some(""), Some("   ")] {
            let out = reference(&id, label);
            assert!(scan(&out).is_ok(), "{out}");
            let found = scan(&out).expect("the reference reads");
            assert!(!found[0].display.is_empty(), "{out}");
        }
    }

    /// A name the cast holds is not disturbed by the fallback: the state
    /// word is for identities nobody can name, not for everybody.
    #[test]
    fn a_named_identity_does_not_become_unnamed() {
        let id = CharacterId::new("char_00000002");
        assert!(!reference(&id, Some("苏晚")).contains(UNNAMED_DISPLAY));
    }
}
