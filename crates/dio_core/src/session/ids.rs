//! Identity newtypes and the injected ID source for the B5a session kernel.
//!
//! Every runtime identity is a distinct newtype so a character key can never be
//! confused with a session id, an output-attempt id, a display name, or a
//! narrator marker at the type level. [`CharacterId`] is the real identity
//! boundary for characters; the authoring-time [`crate::character_card::CharacterCard`]
//! now holds a `CharacterId` too, so parsing a card is where a foreign id is
//! rejected; `new` / `try_new` guard construction from anything else, and
//! `as_str` is the way back out.
//!
//! [`ChapterNodeId`] is a **reference-only** newtype: B5a stores a chapter-node
//! id supplied by the future chapter task but never mints one, so it is
//! deliberately absent from [`IdSource`].

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::character_card::CharacterCard;

/// System-generated, stable internal session identity.
///
/// It exists for audit, provenance, management, branching, and future
/// persistence; it is never sent to a Provider merely because it exists.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SessionId(String);

impl SessionId {
    /// Wrap a raw string as a session id (system/persistence use).
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// Borrow the underlying string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// System-generated identity of a single output attempt.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct OutputAttemptId(String);

impl OutputAttemptId {
    /// Wrap a raw string as an output-attempt id.
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// Borrow the underlying string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The Crockford Base32 alphabet used by a character-id body.
///
/// `I`, `L`, `O` and `U` are **absent on purpose**: the first three are visually
/// confusable with `1`/`1`/`0` when an id is read off a screen or dictated, and
/// `U` is excluded so a randomly-shaped body can never spell an obscenity. They
/// are *rejected*, not silently folded onto their look-alikes: a gate that
/// repairs input teaches callers that malformed ids are acceptable, and the two
/// spellings would then have to stay equal forever.
pub const CHARACTER_ID_ALPHABET: &str = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Symbols in a character-id body. 32^8 == 2^40 ids per namespace, which is
/// exactly five bytes, so a body packs into a `u64` by shifting alone.
pub const CHARACTER_ID_BODY_LEN: usize = 8;

/// The largest sequence number a body can spell: `32^8 - 1`.
///
/// Named rather than left implicit inside the encoder, because it is the number
/// an allocator has to check itself against *before* it commits to handing out
/// a number it would then be unable to write down.
pub const CHARACTER_ID_MAX_SEQ: u64 = 32u64.pow(CHARACTER_ID_BODY_LEN as u32) - 1;

/// Why a character id was rejected.
///
/// Every variant carries the offending value. A rejection that does not say
/// *what* was rejected turns the call site into a guessing game, and these ids
/// arrive from files and command lines where the caller cannot see them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CharacterIdError {
    /// No `_` at all, so there is no namespace prefix to check.
    MissingSeparator {
        /// The value as supplied.
        raw: String,
    },
    /// The prefix is neither `char` nor `user`.
    UnknownPrefix {
        /// The value as supplied.
        raw: String,
        /// The prefix that was found, lowercased.
        prefix: String,
    },
    /// The body is not exactly [`CHARACTER_ID_BODY_LEN`] symbols long.
    BadLength {
        /// The value as supplied.
        raw: String,
        /// The body length that was found.
        len: usize,
    },
    /// The body contains a symbol outside [`CHARACTER_ID_ALPHABET`].
    IllegalSymbol {
        /// The value as supplied.
        raw: String,
        /// The first offending symbol, after case normalisation.
        symbol: char,
    },
    /// A sequence number too large for [`CHARACTER_ID_BODY_LEN`] symbols.
    ///
    /// Reachable only through minting. No parsed string can produce it: a body
    /// long enough to hold a larger number fails [`Self::BadLength`] first.
    SequenceExhausted {
        /// The number that could not be spelled.
        seq: u64,
    },
}

impl fmt::Display for CharacterIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingSeparator { raw } => {
                write!(f, "character id {raw:?} has no '_' namespace separator")
            }
            Self::UnknownPrefix { raw, prefix } => write!(
                f,
                "character id {raw:?} has namespace {prefix:?}, expected \"char\" or \"user\""
            ),
            Self::BadLength { raw, len } => write!(
                f,
                "character id {raw:?} has a {len}-symbol body, expected {CHARACTER_ID_BODY_LEN}"
            ),
            Self::IllegalSymbol { raw, symbol } => write!(
                f,
                "character id {raw:?} contains {symbol:?}, which is not in {CHARACTER_ID_ALPHABET}"
            ),
            Self::SequenceExhausted { seq } => write!(
                f,
                "sequence {seq} is past {CHARACTER_ID_MAX_SEQ}, the largest a \
                 {CHARACTER_ID_BODY_LEN}-symbol body can spell"
            ),
        }
    }
}

impl std::error::Error for CharacterIdError {}

/// Normalise and validate a raw character key.
///
/// Normalisation is deliberately narrow: the namespace is lowercased and the
/// body is uppercased, and nothing else is touched. Case is the only difference
/// that gets absorbed because it is the only one a human keyboard introduces
/// without changing what was meant; every other deviation is an error.
///
/// Getting this wrong is not a cosmetic problem: `dio_store` compares scopes
/// with SQL `WHERE character = ?`, and that comparison is BINARY (there is no
/// `COLLATE NOCASE` anywhere in the schema). Two spellings of one id would
/// therefore become two memory scopes and split a character's memory in half.
fn canonicalize_character_id(raw: &str) -> Result<String, CharacterIdError> {
    let (prefix, body) = match raw.split_once('_') {
        Some(split) => split,
        None => {
            return Err(CharacterIdError::MissingSeparator {
                raw: raw.to_owned(),
            })
        }
    };

    let prefix = prefix.to_ascii_lowercase();
    if prefix != "char" && prefix != "user" {
        return Err(CharacterIdError::UnknownPrefix {
            raw: raw.to_owned(),
            prefix,
        });
    }

    // Uppercase first so the length and alphabet checks both see the canonical
    // form; `to_ascii_uppercase` leaves non-ASCII alone, which the alphabet
    // check below then rejects.
    let body = body.to_ascii_uppercase();

    let len = body.chars().count();
    if len != CHARACTER_ID_BODY_LEN {
        return Err(CharacterIdError::BadLength {
            raw: raw.to_owned(),
            len,
        });
    }

    if let Some(symbol) = body.chars().find(|c| !CHARACTER_ID_ALPHABET.contains(*c)) {
        return Err(CharacterIdError::IllegalSymbol {
            raw: raw.to_owned(),
            symbol,
        });
    }

    Ok(format!("{prefix}_{body}"))
}

/// The real character identity boundary.
///
/// Read back as `&str` on the way out. The card's `character_id` is now this
/// same type rather than a `String`, so a card cannot carry an id that no
/// constructor here would accept.
///
/// There is deliberately **no** narrator constructor: the narrator is a system
/// speaker with no binding and no turn, and can never be represented as a
/// `CharacterId`.
///
/// The inner value is always canonical: `(char|user)_` followed by
/// [`CHARACTER_ID_BODY_LEN`] symbols from [`CHARACTER_ID_ALPHABET`]. Every way
/// in enforces that, including `Deserialize` — `#[serde(try_from = "String")]`
/// closes the hole that a derived tuple-struct `Deserialize` would otherwise
/// leave open, where an id that no constructor would accept walks in from JSON.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct CharacterId(String);

impl Default for CharacterId {
    /// Placeholder used only when a card body omits the id.
    ///
    /// Identity is the file name / store key, not part of the card body. The
    /// loader re-attaches the authoritative id from the file name, so this
    /// value never escapes a real load path. It is deliberately empty rather
    /// than a plausible-looking `char_...` so that any code that forgets to
    /// re-attach fails loudly instead of addressing a ghost character.
    fn default() -> Self {
        Self(String::new())
    }
}

impl CharacterId {
    /// Validate and normalise a raw character key.
    ///
    /// This is the constructor to reach for when the value came from outside
    /// the process (a file, a command line, a shared card).
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self, CharacterIdError> {
        canonicalize_character_id(raw.as_ref()).map(Self)
    }

    /// Wrap a raw character key, panicking if it is not a valid id.
    ///
    /// Kept infallible because the overwhelming majority of call sites are
    /// tests and fixtures holding literals that are correct by construction;
    /// forcing them all through a `Result` would bury the assertion each test
    /// actually makes. Anything that handles outside input must use
    /// [`Self::try_new`] instead.
    ///
    /// # Panics
    ///
    /// If `raw` is not a valid character id.
    pub fn new(raw: impl Into<String>) -> Self {
        let raw = raw.into();
        match canonicalize_character_id(&raw) {
            Ok(canonical) => Self(canonical),
            Err(error) => panic!("{error}"),
        }
    }

    /// Derive the id from a card's `character_id`.
    ///
    /// Infallible, and no longer a conversion: the card's field *is* a
    /// `CharacterId`, so anything that could be rejected was rejected when the
    /// card was parsed. The former `try_from_card` is gone rather than left
    /// returning a permanent `Ok` — a `Result` that can never be `Err` teaches
    /// callers to write error handling that will never run.
    pub fn from_card(card: &CharacterCard) -> Self {
        card.character_id.clone()
    }

    /// Borrow the underlying key (used when matching against `card.character_id`).
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// True when this id lives in the `user_` namespace.
    ///
    /// The player's persona is authored as a card like any other, so it shares
    /// this type; the namespace is what separates them, not a second type.
    pub fn is_user(&self) -> bool {
        self.0.starts_with("user_")
    }

    /// Spell sequence number `seq` as a `char_` id.
    ///
    /// This is the only way to obtain an id that did not already exist
    /// somewhere; every other constructor validates one that arrived from
    /// outside.
    ///
    /// It takes the number rather than choosing it, and that is the whole
    /// design. Which number comes next is a question about a store's entire
    /// history — including the characters that have since been deleted — and
    /// this type can see none of that. Choosing here would mean choosing from
    /// whatever happens to be in front of us, which is exactly how a deleted
    /// character's number gets handed to a stranger along with its memories.
    pub fn from_seq(seq: u64) -> Result<Self, CharacterIdError> {
        Self::spell("char", seq)
    }

    /// Spell sequence number `seq` as a `user_` id.
    ///
    /// The persona draws from the same numbering as the cast rather than a
    /// second one, so no two cards in a directory can differ only by namespace.
    pub fn user_from_seq(seq: u64) -> Result<Self, CharacterIdError> {
        Self::spell("user", seq)
    }

    /// Render `seq` in the id alphabet, zero-padded to a full body.
    fn spell(prefix: &str, seq: u64) -> Result<Self, CharacterIdError> {
        if seq > CHARACTER_ID_MAX_SEQ {
            return Err(CharacterIdError::SequenceExhausted { seq });
        }
        let alphabet: Vec<char> = CHARACTER_ID_ALPHABET.chars().collect();
        let radix = alphabet.len() as u64;
        let mut body = vec!['0'; CHARACTER_ID_BODY_LEN];
        let mut rest = seq;
        for slot in body.iter_mut().rev() {
            *slot = alphabet[(rest % radix) as usize];
            rest /= radix;
        }
        let body: String = body.into_iter().collect();
        Ok(Self(format!("{prefix}_{body}")))
    }

    /// The sequence number this id spells.
    ///
    /// Infallible because the inner value is canonical by construction: exactly
    /// [`CHARACTER_ID_BODY_LEN`] symbols, all of them from
    /// [`CHARACTER_ID_ALPHABET`].
    ///
    /// This is **not** a way to find the next id. It exists so an allocator can
    /// check that its counter has not fallen behind the cards already on disk:
    /// the largest number present is evidence *against* a counter, never a
    /// substitute for one.
    pub fn seq(&self) -> u64 {
        let body = match self.0.split_once('_') {
            Some((_, body)) => body,
            // Unreachable: a canonical id always carries its separator.
            None => return 0,
        };
        let radix = CHARACTER_ID_ALPHABET.chars().count() as u64;
        let mut value = 0u64;
        for symbol in body.chars() {
            let digit = CHARACTER_ID_ALPHABET
                .chars()
                .position(|a| a == symbol)
                .unwrap_or(0) as u64;
            value = value * radix + digit;
        }
        value
    }
}

impl TryFrom<String> for CharacterId {
    type Error = CharacterIdError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        Self::try_new(raw)
    }
}

impl fmt::Display for CharacterId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Reference to a chapter-recording node owned by the future chapter task.
///
/// B5a only *references* this id (as a continuous-recording target); it never
/// creates chapter nodes, which is why [`IdSource`] cannot mint one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ChapterNodeId(String);

impl ChapterNodeId {
    /// Wrap a raw chapter-node id supplied by the chapter task.
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// Borrow the underlying id.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Injected source of system-generated ids.
///
/// The kernel never invents identity inline; it asks an `IdSource`, so ids are
/// system-generated *and* deterministic under test. It mints only the ids B5a
/// owns — sessions and output attempts — and deliberately **not** chapter-node
/// ids (§7 of the plan).
pub trait IdSource {
    /// Produce the next unique session id.
    fn next_session(&mut self) -> SessionId;

    /// Produce the next unique output-attempt id.
    fn next_output(&mut self) -> OutputAttemptId;
}

/// Deterministic sequential [`IdSource`] (no `uuid` dependency, reproducible
/// under test). Ids are `"{prefix}S-{n}"` / `"{prefix}O-{n}"`.
#[derive(Debug, Clone, Default)]
pub struct SequentialIds {
    prefix: String,
    session: u64,
    output: u64,
}

impl SequentialIds {
    /// A source with no prefix.
    pub fn new() -> Self {
        Self::default()
    }

    /// A source whose ids are prefixed (useful to keep parent/branch ids
    /// distinct in a deterministic test).
    pub fn with_prefix(prefix: impl Into<String>) -> Self {
        Self {
            prefix: prefix.into(),
            session: 0,
            output: 0,
        }
    }
}

impl IdSource for SequentialIds {
    fn next_session(&mut self) -> SessionId {
        self.session += 1;
        SessionId::new(format!("{}S-{}", self.prefix, self.session))
    }

    fn next_output(&mut self) -> OutputAttemptId {
        self.output += 1;
        OutputAttemptId::new(format!("{}O-{}", self.prefix, self.output))
    }
}

#[cfg(test)]
mod character_id_minting_tests {
    use super::*;

    #[test]
    fn the_alphabet_is_exactly_one_base32_digit_wide() {
        // Everything below assumes a radix of 32. If the alphabet ever loses or
        // gains a symbol, every id already issued changes meaning.
        assert_eq!(CHARACTER_ID_ALPHABET.chars().count(), 32);
        assert_eq!(CHARACTER_ID_MAX_SEQ, 1_099_511_627_775);
    }

    #[test]
    fn a_minted_id_is_one_the_gate_would_have_accepted() {
        // The minter must not be a second, laxer way in.
        for seq in [0, 1, 31, 32, 1023, 1024, CHARACTER_ID_MAX_SEQ] {
            let id = CharacterId::from_seq(seq).expect("within range");
            assert_eq!(CharacterId::try_new(id.as_str()).expect("canonical"), id);
        }
    }

    #[test]
    fn minting_and_reading_back_are_inverses() {
        for seq in [
            0,
            1,
            2,
            31,
            32,
            33,
            1025,
            1519,
            999_999,
            CHARACTER_ID_MAX_SEQ,
        ] {
            assert_eq!(CharacterId::from_seq(seq).expect("within range").seq(), seq);
        }
    }

    #[test]
    fn the_allocator_agrees_with_the_cast_that_was_numbered_by_hand() {
        // The existing cards were numbered before there was an allocator. If
        // the two disagreed, the first minted id would collide on day one.
        assert_eq!(
            CharacterId::from_seq(1).expect("1").as_str(),
            "char_00000001"
        );
        assert_eq!(
            CharacterId::from_seq(2).expect("2").as_str(),
            "char_00000002"
        );
        assert_eq!(
            CharacterId::from_seq(1025).expect("1025").as_str(),
            "char_00000101"
        );
    }

    #[test]
    fn the_persona_draws_from_the_same_numbering() {
        let id = CharacterId::user_from_seq(7).expect("7");
        assert_eq!(id.as_str(), "user_00000007");
        assert!(id.is_user());
        assert_eq!(id.seq(), 7);
    }

    #[test]
    fn the_last_id_is_the_one_made_of_zs() {
        assert_eq!(
            CharacterId::from_seq(CHARACTER_ID_MAX_SEQ)
                .expect("the last one")
                .as_str(),
            "char_ZZZZZZZZ"
        );
    }

    #[test]
    fn a_sequence_past_the_end_is_refused_rather_than_wrapped() {
        // Wrapping would re-issue char_00000000 to somebody, which is the one
        // outcome the entire allocator exists to prevent.
        let error = CharacterId::from_seq(CHARACTER_ID_MAX_SEQ + 1).unwrap_err();
        assert!(
            matches!(error, CharacterIdError::SequenceExhausted { .. }),
            "{error:?}"
        );
        assert!(error.to_string().contains("1099511627775"), "{error}");
    }
}

#[cfg(test)]
mod character_id_validation_tests {
    use super::*;

    #[test]
    fn a_canonical_id_survives_untouched() {
        assert_eq!(CharacterId::new("char_00000001").as_str(), "char_00000001");
    }

    #[test]
    fn the_user_namespace_is_accepted() {
        let id = CharacterId::new("user_00000001");
        assert_eq!(id.as_str(), "user_00000001");
        assert!(id.is_user());
    }

    #[test]
    fn a_character_id_is_not_a_user_id() {
        assert!(!CharacterId::new("char_00000001").is_user());
    }

    #[test]
    fn the_body_is_normalised_to_upper_case() {
        assert_eq!(CharacterId::new("char_0000000a").as_str(), "char_0000000A");
    }

    #[test]
    fn the_namespace_is_normalised_to_lower_case() {
        assert_eq!(CharacterId::new("CHAR_0000000A").as_str(), "char_0000000A");
    }

    #[test]
    fn case_variants_of_one_id_are_the_same_id() {
        // The property that matters: `dio_store` scopes memory with a BINARY
        // SQL comparison, so if these two ever differed a character's memory
        // would silently split in half.
        assert_eq!(
            CharacterId::new("char_0000000a"),
            CharacterId::new("CHAR_0000000A")
        );
    }

    #[test]
    fn the_four_ambiguous_symbols_are_rejected_not_repaired() {
        for raw in [
            "char_I0000000",
            "char_L0000000",
            "char_O0000000",
            "char_U0000000",
        ] {
            let error = CharacterId::try_new(raw).unwrap_err();
            assert!(
                matches!(error, CharacterIdError::IllegalSymbol { .. }),
                "{raw} should be rejected, got {error:?}"
            );
        }
    }

    #[test]
    fn a_short_body_is_rejected() {
        let error = CharacterId::try_new("char_0001").unwrap_err();
        assert!(matches!(error, CharacterIdError::BadLength { len: 4, .. }));
    }

    #[test]
    fn a_long_body_is_rejected() {
        let error = CharacterId::try_new("char_000000001").unwrap_err();
        assert!(matches!(error, CharacterIdError::BadLength { len: 9, .. }));
    }

    #[test]
    fn an_unknown_namespace_is_rejected() {
        let error = CharacterId::try_new("npc_00000001").unwrap_err();
        assert!(matches!(error, CharacterIdError::UnknownPrefix { .. }));
    }

    #[test]
    fn a_value_without_a_separator_is_rejected() {
        let error = CharacterId::try_new("char00000001").unwrap_err();
        assert!(matches!(error, CharacterIdError::MissingSeparator { .. }));
    }

    #[test]
    fn the_legacy_dialects_are_all_rejected() {
        // The four shapes that were in the tree before the spec landed. They
        // are listed by name so a future reader can tell that their rejection
        // is intended rather than incidental.
        for raw in ["CH-SUWAN", "CH-DEFAULT", "alice", "char_test"] {
            assert!(
                CharacterId::try_new(raw).is_err(),
                "{raw} must not be accepted"
            );
        }
    }

    #[test]
    fn a_non_ascii_body_is_rejected() {
        let error = CharacterId::try_new("char_0000000中").unwrap_err();
        assert!(matches!(error, CharacterIdError::IllegalSymbol { .. }));
    }

    #[test]
    #[should_panic(expected = "not in 0123456789ABCDEFGHJKMNPQRSTVWXYZ")]
    fn the_infallible_constructor_panics_rather_than_storing_junk() {
        let _ = CharacterId::new("char_IIIIIIII");
    }

    #[test]
    fn deserialization_normalises_the_same_way_construction_does() {
        let id: CharacterId = serde_json::from_str("\"CHAR_0000000a\"").unwrap();
        assert_eq!(id.as_str(), "char_0000000A");
    }

    #[test]
    fn deserialization_rejects_what_the_constructor_rejects() {
        // The hole a derived tuple-struct `Deserialize` would leave open: an
        // id that no constructor accepts, walking in from stored JSON.
        let parsed = serde_json::from_str::<CharacterId>("\"CH-SUWAN\"");
        assert!(parsed.is_err(), "serde must not bypass the gate");
    }

    #[test]
    fn serialization_round_trips_through_the_gate() {
        let id = CharacterId::new("char_0000000A");
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, "\"char_0000000A\"");
        assert_eq!(serde_json::from_str::<CharacterId>(&json).unwrap(), id);
    }

    #[test]
    fn display_shows_the_canonical_form() {
        assert_eq!(
            CharacterId::new("CHAR_0000000a").to_string(),
            "char_0000000A"
        );
    }
}
