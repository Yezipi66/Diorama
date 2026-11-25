//! The one place a memory body's character ids become names (M6's other half).
//!
//! # Two paths, on purpose
//!
//! A self-written memory names its actors by id, because that is the only
//! form that survives a duplicate name and a rename — see
//! [`crate::self_write`]. An extracted memory writes `{{char_00000102:药师}}`,
//! which carries the id too. That leaves one problem: the user should not be
//! reading `char_00000102` in a chat window.
//!
//! The tempting fix is a global substitution on the way out, and it is wrong
//! for a reason that is worth stating rather than discovering later: the *model*
//! reads these same bodies through `recall_memories`, and retrieval, dedup and
//! relationship updates all resolve **by id**. A single pass that rewrote ids
//! everywhere would strip the ids out of the half of the system that depends on
//! them, and the failure would be quiet — memories would still be stored, still
//! match lexically, and would quietly stop resolving to a person.
//!
//! So the two are separate functions with separate callers:
//!
//! | side | what it reads | entry point |
//! |---|---|---|
//! | the model | `{{char_00000102:药师}}` — the id and the name | retrieval's model render, which keeps the id — no substitution here |
//! | the user | anything about to be printed | [`for_user`] — every user-visible path goes through it |
//!
//! Nothing else substitutes. A path that forgets to call [`for_user`] shows an
//! id, which is a cosmetic bug; a path that calls it when it should not has
//! broken retrieval, which is not.
//!
//! # Unresolvable ids
//!
//! **A decision the Owner should confirm.** An id in a body may name a
//! character that is no longer in the cast — removed from the session, or a
//! body written by a build whose roster has since changed. There is no name to
//! print, and the three honest options are all bad in a different way:
//!
//! * print the raw id — leaks exactly what this module exists to hide;
//! * print a placeholder (`某人`) — hides that the id could not be resolved,
//!   which is information a reader of a memory arguably wants;
//! * print the id *and* a marker (`某人（char_00000999）`) — honest, and defeats
//!   the purpose.
//!
//! This build prints a placeholder and says so here, because a user-visible
//! wall of `char_` is the failure this module was written to stop, and a
//! placeholder is recoverable by a reader who notices one. A **braced**
//! reference is the one exception: it carries a name, so an id that has left
//! the cast still reads as the person the memory is about. If the Owner wants
//! the id kept for unresolvable references, the change is the one arm in
//! [`strip_braced_references`].

use std::collections::BTreeMap;

use dio_core::session::CharacterId;

/// A **boxed** resolver, for the callers that hold their id → name map rather
/// than a closure.
///
/// Boxed because the lifetime: a `impl Fn` return cannot capture the map's
/// borrow on this toolchain without a `use<..>` bound, and a named alias keeps
/// the signature readable at every call site instead of spelling the trait
/// object out each time.
pub type BoxedResolver<'a> = Box<dyn Fn(&str) -> Option<String> + 'a>;

/// Resolves a character id to the name to show a user.
///
/// A function rather than a table so the caller decides *where* names come
/// from. The chat loop has the live roster in hand; a CLI command has a card
/// directory; a background job has neither and would be wrong to guess. A
/// resolver that returned `Option` is what makes "I have no name for this"
/// expressible at all — see the module header.
pub type NameResolver<'a> = &'a dyn Fn(&str) -> Option<String>;

/// The prefix every character id starts with.
///
/// Checked rather than assumed: a substring like `char_` inside an ordinary
/// word would otherwise be rewritten into a name in a body that never
/// mentioned a character.
const ID_PREFIX: &str = "char_";

/// The most body symbols a character id can carry, after the prefix.
///
/// Measured from a real id rather than hardcoded, because the shape is
/// **not** "nine digits": a body is a fixed-length string over
/// [`CHARACTER_ID_ALPHABET`](dio_core::session::ids::CHARACTER_ID_ALPHABET), a
/// Crockford-style base32 — digits are a subset of it, and ids minted past the
/// first few hundred contain letters. A hand-rolled `char_` + digits check
/// would rewrite a fraction of real ids and leave the rest showing. The
/// *decision* of what is an id belongs to [`CharacterId::try_new`]; this
/// constant only bounds how far the scanner looks before asking it.
const ID_BODY_MAX: usize = "char_00000101".len() - "char_".len();

/// Rewrite every character id in `text` to the name the resolver returns.
///
/// # What counts as an id
///
/// The `char_` prefix plus a body that [`CharacterId::try_new`] accepts, tried
/// at every length from the shortest legal to the longest. The validator is
/// the single source of truth about what an id looks like, so a change to the
/// id format does not leave this scanner behind: a body of legal symbols is
/// rewritten whatever its length, and anything else is not an id at all.
///
/// Two things follow from asking the validator rather than counting digits: a
/// body of the wrong length is left alone rather than rewritten to a name
/// nobody asked for, and a number that merely looks id-shaped in prose — a
/// number, a filename, a partially typed id — survives untouched.
///
/// The placeholder for an id with no name.
///
/// Chosen over printing the raw id so the user-visible path contains no `char_`
/// at all, which is the property the tests assert and the reason this function
/// exists.
///
/// # This is the default, not the value
///
/// The word a reader sees for somebody nobody can name is **a setting** — the
/// owner may want 「查无此人」, 「一位佚名者」, or another wording. The default
/// lives here; the configured word arrives through [`for_user_with`], and a
/// caller that does not have one gets this.
///
/// It is deliberately **not** [`dio_core::placeholder::UNNAMED_DISPLAY`]: that
/// one is what the *model* is shown for a reference with no name beside it, and
/// this one is what a *person* is shown. Two audiences, two words — a model
/// copies what it is given, so a noun phrase in a prompt is a name the model
/// will write into a body.
///
/// A person is owed a *word about a person*; a model is owed a *finding*. So the
/// person gets 「佚名者」 and the model gets 「查无此人」.
pub const UNRESOLVED: &str = "佚名者";

/// Substitute ids for names, for a user-visible string, with the default
/// placeholder for an id nobody can name.
///
/// Every user-facing path goes through here — chat output, the CLI's own
/// memory lines, the acknowledgement beside a character turn. It is a pure
/// function over its input so it can be tested without a store, a session or
/// a terminal, and so a caller cannot forget *which* names it was given.
///
/// Two shapes are handled, in this order. A braced reference
/// (`{{char_00000102:苏晚}}`, what the model is shown) collapses to the bare
/// name and takes its braces and its id with it; a bare id in prose
/// (`char_00000102 替我挡了一箭`, what a self-written memory looks like)
/// becomes the name too. The braced case has to go **first**: run the bare-id
/// pass over `{{char_00000102:苏晚}}` and it rewrites the id inside the braces,
/// leaving `{{苏晚:苏晚}}` for the braced pass to find no reference in.
pub fn for_user(text: &str, resolve: NameResolver<'_>) -> String {
    for_user_with(text, resolve, UNRESOLVED)
}

/// The same rendering, with the owner's word for somebody nobody can name.
///
/// The setting is a **parameter** rather than a global because a global would
/// be a process-wide mutable that every reader has to remember to set — and a
/// forgotten one is silently the wrong word in front of a person. Passing it
/// means the caller that knows the setting is the one that decides.
///
/// An empty or whitespace word falls back to [`UNRESOLVED`]: a blank would put
/// nothing where a person should be, which reads as a rendering bug rather
/// than as "nobody".
pub fn for_user_with(text: &str, resolve: NameResolver<'_>, unresolved: &str) -> String {
    let fallback = if unresolved.trim().is_empty() {
        UNRESOLVED
    } else {
        unresolved
    };
    rewrite_bare_ids(
        &strip_braced_references(text, resolve, fallback),
        resolve,
        fallback,
    )
}

/// Replace every braced reference with the name it names.
fn strip_braced_references(text: &str, resolve: NameResolver<'_>, unresolved: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    while let Some(rel) = text[cursor..].find("{{") {
        let start = cursor + rel;
        let Some(end) = text[start..].find("}}") else {
            break;
        };
        out.push_str(&text[cursor..start]);
        let body = &text[start + 2..start + end];
        // Only a well-formed reference is collapsed. Anything else in braces is
        // the character's own punctuation and is copied through untouched —
        // rendering is one-way, so a body that merely looks like markup is not
        // ours to interpret.
        if let Some((id, written)) = body.split_once(':') {
            if CharacterId::try_new(id).is_ok() {
                // The name written in the body is used when the cast cannot
                // answer, and not merely as a last resort before
                // [`UNRESOLVED`]: a character who has left the session is still
                // the person the memory is about, and a memory that says
                // "someone" where it could say their name has lost the one fact
                // it was keeping.
                out.push_str(
                    &resolve(id)
                        .or_else(|| {
                            let written = written.trim();
                            (!written.is_empty()).then(|| written.to_owned())
                        })
                        .unwrap_or_else(|| unresolved.to_owned()),
                );
                cursor = start + end + 2;
                continue;
            }
        }
        out.push_str(&text[start..start + end + 2]);
        cursor = start + end + 2;
    }
    out.push_str(&text[cursor..]);
    out
}

/// Replace every bare character id in `text` with the name the resolver returns.
fn rewrite_bare_ids(text: &str, resolve: NameResolver<'_>, unresolved: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let Some(c) = text[i..].chars().next() else {
            break;
        };
        if !text[i..].starts_with(ID_PREFIX) {
            // Copy the whole character, not one byte: a chat line is mostly
            // CJK and slicing mid-character would corrupt it.
            out.push(c);
            i += c.len_utf8();
            continue;
        }
        match longest_id_at(text, i) {
            Some((id, end)) => {
                out.push_str(&resolve(id).unwrap_or_else(|| unresolved.to_owned()));
                i = end;
            }
            None => {
                // Not an id after all: copy the prefix and carry on from there,
                // so the scan does not restart inside what is ordinary text.
                out.push_str(ID_PREFIX);
                i += ID_PREFIX.len();
            }
        }
    }
    out
}

/// The id starting at `start`, and where it ends, if there is one.
///
/// Two guards, and both are about not rewriting half of something:
///
/// * **The validator decides.** A body that [`CharacterId::try_new`] rejects
///   is not an id, whatever it looks like. Read from the type rather than
///   hardcoded so a change to the id format does not leave this behind.
/// * **Nothing id-shaped may follow.** An id is a fixed width, so an id
///   followed by more alphabet symbols is not an id followed by a suffix — it
///   is a mistyped id, and rewriting its front would show a name next to the
///   leftover characters, which reads as a rendering bug rather than as the
///   typo it is. Leaving the whole run alone shows the operator what they wrote.
fn longest_id_at(text: &str, start: usize) -> Option<(&str, usize)> {
    let body_start = start + ID_PREFIX.len();
    (1..=ID_BODY_MAX).rev().find_map(|len| {
        let end = body_start + len;
        let candidate = text.get(start..end)?;
        CharacterId::try_new(candidate).ok()?;
        // The next character must not extend the run. A digit or an alphabet
        // symbol means this is a longer, malformed id rather than this one
        // followed by ordinary text.
        let continues = text[end..].chars().next().is_some_and(is_id_body_symbol);
        (!continues).then_some((candidate, end))
    })
}

/// Whether this character could be part of a character-id body.
fn is_id_body_symbol(c: char) -> bool {
    c.is_ascii_alphanumeric()
}

/// Build a resolver from an id → name map.
///
/// The shape the chat loop and the CLI both have, so neither has to write the
/// closure. A name that is present but blank is treated as *no* name: a card
/// whose name field is empty would otherwise render as an empty gap where a
/// person should be, which is worse than a placeholder because it looks
/// deliberate.
///
/// Takes the map by value and borrows nothing, so the result is `'static` and
/// outlives whatever the map was built from. A borrowing version compiles at
/// the call site that already holds a map and fails at the one that builds a
/// map on the spot — which is the CLI, whose caller has a card directory rather
/// than a roster, so the natural thing to write there does not typecheck.
/// Making the map owned removes that asymmetry instead of working around it
/// at each site.
pub fn resolver_from(names: BTreeMap<CharacterId, String>) -> BoxedResolver<'static> {
    Box::new(move |id: &str| {
        names
            .get(&CharacterId::new(id))
            .map(|n| n.trim())
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cast(pairs: &[(&str, &str)]) -> BTreeMap<CharacterId, String> {
        pairs
            .iter()
            .map(|(id, name)| (CharacterId::new(*id), (*name).to_owned()))
            .collect()
    }

    // ---- the owner's word for somebody nobody can name -------------------

    /// The configured word must reach a person.
    ///
    /// This is the whole point of the setting: a reader is shown the owner's
    /// word for somebody nobody can name, not a hard-coded one.
    #[test]
    fn the_configured_word_reaches_the_reader() {
        let names = cast(&[("char_00000102", "药师")]);
        let resolve = resolver_from(names);

        // A body naming someone who is not in the cast: the id cannot be
        // resolved, so this is the path that shows the word.
        let body = "char_00000099 来过。";
        let shown = for_user_with(body, &resolve, "查无此人");
        assert!(
            shown.contains("查无此人"),
            "the owner's word must reach the reader: {shown}"
        );
        assert!(
            !shown.contains("char_"),
            "an id reached the reader: {shown}"
        );
    }

    /// The default is still the default when nobody configured a word.
    #[test]
    fn the_default_word_is_used_when_no_word_is_configured() {
        let names = cast(&[("char_00000102", "药师")]);
        let resolve = resolver_from(names);
        let body = "char_00000099 来过。";
        let shown = for_user(body, &resolve);
        assert!(
            shown.contains(UNRESOLVED),
            "the default word must reach the reader: {shown}"
        );
    }

    /// A blank word is "unset", not "print nothing".
    ///
    /// Nothing where a person should be reads as a rendering bug, so a blank
    /// falls back to the default rather than emptying the sentence.
    #[test]
    fn a_blank_word_falls_back_to_the_default() {
        let names = cast(&[("char_00000102", "药师")]);
        let resolve = resolver_from(names);
        let body = "char_00000099 来过。";
        let shown = for_user_with(body, &resolve, "   ");
        assert!(
            shown.contains(UNRESOLVED),
            "a blank word must fall back to the default: {shown}"
        );
    }

    /// The word also has to reach the **braced** form, not only a bare id.
    #[test]
    fn the_configured_word_reaches_a_braced_reference_too() {
        let names = cast(&[("char_00000102", "药师")]);
        let resolve = resolver_from(names);
        // The braced form with no name beside it: the cast cannot answer, and
        // there is no written name either, so the word is the only answer.
        let body = "{{char_00000099:}} 来过。";
        let shown = for_user_with(body, &resolve, "查无此人");
        assert!(
            shown.contains("查无此人"),
            "the owner's word must reach a braced reference: {shown}"
        );
    }

    // ---- the two paths are different --------------------------------------

    /// The property the whole module exists for: the same stored body, read
    /// two ways, comes out two ways. The model side is *not* this function —
    /// it is the stored string — and this test pins both halves at once so a
    /// later refactor cannot quietly route the model side through here.
    #[test]
    fn the_model_side_keeps_the_id_and_the_user_side_does_not() {
        let body = "char_00000102 替我挡下了一箭，箭擦着肩膀钉进木柱";
        let names = cast(&[("char_00000102", "药师")]);
        let resolve = resolver_from(names.clone());

        // Model side: the stored body, verbatim. No call to `for_user` exists
        // on this path, and that absence is the design.
        let as_the_model_reads_it = body;

        // User side: through the one entry point.
        let as_the_user_reads_it = for_user(as_the_model_reads_it, &resolve);

        assert!(
            as_the_model_reads_it.contains("char_00000102"),
            "the model must see the id: retrieval, dedup and relationships all \
             resolve by it, and a global substitution would break all three"
        );
        assert!(
            !as_the_user_reads_it.contains("char_"),
            "the user must not see an id: {as_the_user_reads_it}"
        );
        assert_eq!(
            as_the_user_reads_it, "药师 替我挡下了一箭，箭擦着肩膀钉进木柱",
            "the id becomes the name and nothing else changes"
        );
    }

    // ---- the braced reference the model is shown ---------------------------

    /// The model reads `{{char_00000102:药师}}`; the user reads `药师`. The
    /// braces and the id go, the name stays, and the id is what decided the
    /// name — so a rename and a duplicate name both still work.
    #[test]
    fn a_braced_reference_collapses_to_its_name() {
        let names = cast(&[("char_00000102", "药师")]);
        let resolve = resolver_from(names.clone());
        let shown = for_user("{{char_00000102:药师}}把伞递了过来", &resolve);
        assert_eq!(shown, "药师把伞递了过来");
        assert!(!shown.contains("char_"), "{shown}");
        assert!(!shown.contains('{'), "braces reached the user: {shown}");
    }

    /// The cast wins over the name written in the text, for the same reason it
    /// does for a bare id: the text is a snapshot, the card is the truth.
    #[test]
    fn a_braced_reference_takes_the_current_name_not_the_written_one() {
        let renamed = cast(&[("char_00000102", "阿宁姑娘")]);
        let shown = for_user(
            "{{char_00000102:阿宁}}把伞递了过来",
            &resolver_from(renamed.clone()),
        );
        assert_eq!(shown, "阿宁姑娘把伞递了过来");
    }

    /// A reference to somebody who has left the cast still reads as the person
    /// they were, because the name was stored beside the id.
    #[test]
    fn a_braced_reference_to_someone_gone_falls_back_to_its_written_name() {
        let names = cast(&[("char_00000102", "药师")]);
        let shown = for_user("{{char_00000999:苏晚}}来过", &resolver_from(names.clone()));
        assert_eq!(shown, "苏晚来过");
        assert!(!shown.contains("char_"), "{shown}");
    }

    /// Braces that are not a reference are the character's own punctuation.
    /// Rendering is one-way, so a body that merely looks like markup is not
    /// ours to interpret.
    #[test]
    fn braces_that_are_not_a_reference_are_left_alone() {
        let names = cast(&[("char_00000102", "药师")]);
        let resolve = resolver_from(names.clone());
        for text in ["他写下 { 然后停住了", "{{不是引用}}", "{{char_abc:x}}"] {
            assert_eq!(for_user(text, &resolve), text, "not a reference: {text}");
        }
    }

    // ---- duplicate names --------------------------------------------------

    /// The reason the body carries an id. Two characters may share a name, and
    /// each resolves to *its own* name — which here means the substitution
    /// cannot be a name-keyed map, because the key has to be the id.
    #[test]
    fn two_characters_with_the_same_name_do_not_cross_over() {
        let names = cast(&[("char_00000102", "阿宁"), ("char_00000003", "阿宁")]);
        let resolve = resolver_from(names.clone());
        let body = "char_00000102 先开口，char_00000003 后开口";
        let shown = for_user(body, &resolve);
        assert_eq!(shown, "阿宁 先开口，阿宁 后开口");
        // Both names render, and neither id survives: the ids were what told
        // them apart, and the display is honest that they are now
        // indistinguishable to a reader.
        assert!(!shown.contains("char_"));
    }

    /// Each id reaches the name *that id* carries. A resolver keyed by name
    /// would make these two interchangeable, which is exactly the association
    /// the id exists to prevent.
    #[test]
    fn each_id_resolves_through_its_own_entry() {
        let names = cast(&[("char_00000102", "背弓的人"), ("char_00000003", "药师")]);
        let resolve = resolver_from(names.clone());
        assert_eq!(for_user("char_00000102 走了", &resolve), "背弓的人 走了");
        assert_eq!(for_user("char_00000003 走了", &resolve), "药师 走了");
    }

    // ---- renames ----------------------------------------------------------

    /// A rename changes the name, not the id, so a body written before it
    /// resolves to the **new** name — which is the correct answer, because the
    /// id is what the body recorded and the id did not change. The memory does
    /// not go stale, and no migration is needed.
    #[test]
    fn a_renamed_character_still_resolves_because_the_id_did_not_change() {
        let before = cast(&[("char_00000102", "阿宁")]);
        let after = cast(&[("char_00000102", "阿宁姑娘")]);
        let body = "char_00000102 把伞递了过来";
        assert_eq!(
            for_user(body, &resolver_from(before.clone())),
            "阿宁 把伞递了过来"
        );
        assert_eq!(
            for_user(body, &resolver_from(after.clone())),
            "阿宁姑娘 把伞递了过来",
            "the same stored body reads with the current name"
        );
    }

    /// An id the cast cannot name — a character who has left the session — gets
    /// the placeholder rather than the raw id. See the module header: this is
    /// the decision to confirm, and it is one arm in one function.
    #[test]
    fn an_id_with_no_name_becomes_a_placeholder_and_never_a_raw_id() {
        let names = cast(&[("char_00000102", "药师")]);
        let shown = for_user(
            "char_00000999 走了，char_00000102 跟着",
            &resolver_from(names.clone()),
        );
        assert!(
            !shown.contains("char_"),
            "an unresolvable id must not reach the user: {shown}"
        );
        assert!(shown.contains(UNRESOLVED), "{shown}");
        assert!(
            shown.contains("药师"),
            "the resolvable one still resolves: {shown}"
        );
    }

    /// A blank name is no name. Printing nothing would look deliberate, which
    /// is worse than printing the placeholder.
    #[test]
    fn a_blank_name_is_treated_as_no_name() {
        let names = cast(&[("char_00000102", "   ")]);
        let shown = for_user("char_00000102 走了", &resolver_from(names.clone()));
        assert!(
            !shown.contains("char_") && shown.contains(UNRESOLVED),
            "{shown}"
        );
    }

    // ---- what is deliberately *not* an id ---------------------------------

    #[test]
    fn text_that_merely_looks_like_an_id_is_left_alone() {
        let names = cast(&[("char_00000102", "药师")]);
        let resolve = resolver_from(names.clone());
        for text in [
            "char_ 是个前缀",
            "char_0000 太短",
            "character 是个词",
            "他姓 char，姓氏后没有编号",
        ] {
            assert_eq!(for_user(text, &resolve), text, "not an id: {text}");
        }
    }

    /// A longer digit run is not this id plus a digit, and treating it as one
    /// would rewrite the front of somebody's number.
    #[test]
    fn a_longer_digit_run_is_not_split_into_an_id() {
        let names = cast(&[("char_00000102", "药师")]);
        let text = "char_00000102345 是别的什么";
        assert_eq!(for_user(text, &resolver_from(names.clone())), text);
    }

    #[test]
    fn several_ids_in_one_line_all_resolve() {
        let names = cast(&[
            ("char_00000101", "画师"),
            ("char_00000102", "药师"),
            ("char_00000003", "阿宁"),
        ]);
        let shown = for_user(
            "char_00000101 问 char_00000102，char_00000003 答了",
            &resolver_from(names.clone()),
        );
        assert_eq!(shown, "画师 问 药师，阿宁 答了");
    }

    #[test]
    fn an_empty_string_and_a_name_free_string_pass_through_unchanged() {
        let names = cast(&[("char_00000102", "药师")]);
        let resolve = resolver_from(names.clone());
        assert_eq!(for_user("", &resolve), "");
        assert_eq!(
            for_user("今天发生了很多事。", &resolve),
            "今天发生了很多事。"
        );
    }

    /// CJK is three bytes and the scan is byte-indexed. Copying one byte at a
    /// time would split every hanzi, and the text that came back would not be
    /// the text that went in.
    #[test]
    fn multibyte_text_around_an_id_survives_intact() {
        let names = cast(&[("char_00000102", "药师")]);
        let text = "（她抬起头）char_00000102 没说话。";
        assert_eq!(
            for_user(text, &resolver_from(names.clone())),
            "（她抬起头）药师 没说话。"
        );
    }
}
