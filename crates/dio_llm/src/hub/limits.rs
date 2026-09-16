//! Context-window limits: where they come from, and which source wins.
//!
//! # `Unknown` is a normal state, not a failure
//!
//! There is no way to ask OpenAI or Anthropic how large a model's context window
//! is. `GET /v1/models` returns identifiers and creation timestamps; the window
//! size is documentation, not API. So on a fresh install against a hosted
//! provider, the honest answer is [`ContextLimit::Unknown`], and the system has
//! to keep working anyway.
//!
//! ⭐ The design consequence is the important part: **do not build the context
//! budget on top of this number.** Decide what to send by something we control —
//! "the last N turns", "top-k retrieved memories" — and treat the limit purely as
//! a backstop. A budget that tries to *fill* the window breaks the moment a model
//! is swapped, and it breaks silently.
//!
//! # No registry, on purpose
//!
//! Other tools solve the same problem with a curated table of thousands of
//! models. That is a real, working approach, and it is rejected here for one
//! reason: someone has to keep the table true. Providers rename models, change
//! windows, and ship variants weekly. A stale table is worse than no table,
//! because it is confidently wrong.
//!
//! What is left is self-maintaining:
//!
//! | Rank | Source | Where it comes from |
//! |------|--------|---------------------|
//! | 3 | [`LimitSource::UserConfig`] | the user said so |
//! | 2 | [`LimitSource::LearnedFromError`] | the provider said so, while refusing a request |
//! | 1 | [`LimitSource::Probed`] | the endpoint advertised it |
//! | 0 | [`ContextLimit::Unknown`] | nobody knows yet |
//!
//! # Why `LearnedFromError` outranks `Probed`
//!
//! Because a probe can be confidently wrong in the *dangerous* direction.
//! Ollama's `/api/show` reports the **model's architectural maximum**, not the
//! `num_ctx` the server was actually started with. Trust it and every request
//! sized to that number gets truncated or rejected.
//!
//! An error message, by contrast, is the provider stating the limit it just
//! enforced. It costs one failed request, it is exact, and it is the only tier
//! here that cannot be stale.
//!
//! # Why `UserConfig` outranks everything
//!
//! Not philosophy — a bug report. In another agent, an explicitly configured
//! `context_length` on a custom provider was ignored in favour of a default,
//! and the discrepancy surfaced only as mysterious truncation. Precedence that
//! is merely intended gets broken by the next refactor, so it is encoded in
//! [`LimitSource::rank`] and pinned by a test.

use serde::{Deserialize, Serialize};

/// Sanity bounds for a discovered limit.
///
/// Anything outside this range is a parsing accident (a port number, a
/// timestamp, an HTTP status) rather than a context window, and is discarded.
pub const MIN_PLAUSIBLE_TOKENS: u32 = 256;

/// Upper sanity bound for a discovered limit.
pub const MAX_PLAUSIBLE_TOKENS: u32 = 100_000_000;

/// Where a context limit came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitSource {
    /// The endpoint advertised it (e.g. vLLM's `max_model_len`, Ollama's
    /// `/api/show`). Cheap, but may report an architectural maximum rather than
    /// the limit actually in force.
    Probed,
    /// Extracted from a provider's rejection message. Exact, and costs one
    /// failed request to obtain.
    LearnedFromError,
    /// The user configured it explicitly. Always wins.
    UserConfig,
}

impl LimitSource {
    /// Precedence. Higher wins; see the module docs for the reasoning.
    pub fn rank(self) -> u8 {
        match self {
            LimitSource::Probed => 1,
            LimitSource::LearnedFromError => 2,
            LimitSource::UserConfig => 3,
        }
    }
}

/// The best known context window for an endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ContextLimit {
    /// Nobody knows yet. A supported, expected state — see the module docs.
    #[default]
    Unknown,
    /// A known limit and its provenance.
    Known {
        /// Window size in tokens.
        tokens: u32,
        /// Where the number came from.
        source: LimitSource,
    },
}

impl ContextLimit {
    /// A known limit, if `tokens` is plausible; otherwise
    /// [`ContextLimit::Unknown`].
    pub fn known(tokens: u32, source: LimitSource) -> Self {
        if (MIN_PLAUSIBLE_TOKENS..=MAX_PLAUSIBLE_TOKENS).contains(&tokens) {
            ContextLimit::Known { tokens, source }
        } else {
            ContextLimit::Unknown
        }
    }

    /// The window size, if known.
    pub fn tokens(self) -> Option<u32> {
        match self {
            ContextLimit::Unknown => None,
            ContextLimit::Known { tokens, .. } => Some(tokens),
        }
    }

    /// The provenance, if known.
    pub fn source(self) -> Option<LimitSource> {
        match self {
            ContextLimit::Unknown => None,
            ContextLimit::Known { source, .. } => Some(source),
        }
    }

    /// Precedence rank, `0` for [`ContextLimit::Unknown`].
    pub fn rank(self) -> u8 {
        self.source().map(|s| s.rank()).unwrap_or(0)
    }

    /// Merge `candidate` in, keeping the higher-ranked source.
    ///
    /// Returns whether `self` changed. A same-rank candidate replaces the
    /// current value: two readings from the same tier means the newer one
    /// reflects the current server state (the user re-configured, or a second
    /// rejection reported a different number).
    pub fn absorb(&mut self, candidate: ContextLimit) -> bool {
        if matches!(candidate, ContextLimit::Unknown) {
            return false;
        }
        if candidate.rank() < self.rank() {
            return false;
        }
        if *self == candidate {
            return false;
        }
        *self = candidate;
        true
    }
}

/// Extract the real context limit from a provider's rejection message.
///
/// This is the self-correcting tier: one refused request teaches the exact
/// limit, permanently, with no table to maintain. Returns `None` when the
/// message is not about context length, which is the common case — the caller
/// must treat `None` as "learned nothing", never as an error.
///
/// Recognised shapes (all matched case-insensitively):
///
/// | Provider | Message |
/// |---|---|
/// | OpenAI | `This model's maximum context length is 8192 tokens...` |
/// | Anthropic | `prompt is too long: 250000 tokens > 200000 maximum` |
/// | llama.cpp | `the request exceeds the available context size (n_ctx = 4096)` |
/// | generic | `context window of 32768` |
///
/// Digit groups may be separated by `,` or `_`.
pub fn limit_from_error_message(message: &str) -> Option<u32> {
    let lower = message.to_ascii_lowercase();

    // Ordered most-specific first; the first hit wins.
    let after_markers = [
        "maximum context length is",
        "maximum context length of",
        "maximum context length",
        "max context length is",
        "context length of",
        "context window of",
        "maximum input length is",
        "n_ctx =",
        "n_ctx",
        "max_model_len",
        "context size (",
        "context size is",
    ];
    for marker in after_markers {
        if let Some(found) = int_after(&lower, marker).filter(|n| plausible(*n)) {
            return Some(found);
        }
    }

    // Anthropic puts the limit *before* the word: `... > 200000 maximum`.
    if lower.contains("tokens >") || lower.contains("token >") {
        if let Some(found) = int_before(&lower, "maximum").filter(|n| plausible(*n)) {
            return Some(found);
        }
    }

    None
}

fn plausible(n: u32) -> bool {
    (MIN_PLAUSIBLE_TOKENS..=MAX_PLAUSIBLE_TOKENS).contains(&n)
}

/// First integer appearing after `marker`.
fn int_after(haystack: &str, marker: &str) -> Option<u32> {
    let idx = haystack.find(marker)? + marker.len();
    let rest = &haystack[idx..];
    let bytes = rest.as_bytes();
    let start = bytes.iter().position(|b| b.is_ascii_digit())?;
    // Refuse to jump across a sentence boundary looking for a number: the digits
    // after a full stop belong to a different claim.
    if rest[..start].contains(". ") {
        return None;
    }
    Some(read_int(&bytes[start..]))
}

/// Last integer appearing before `marker`.
fn int_before(haystack: &str, marker: &str) -> Option<u32> {
    let idx = haystack.find(marker)?;
    // Byte-slice first, then take the prefix: `idx` came from `find`, so it is a
    // char boundary, and this skips re-validating UTF-8 over the whole prefix.
    let head = &haystack.as_bytes()[..idx];
    let end = head.iter().rposition(|b| b.is_ascii_digit())? + 1;
    let mut start = end;
    while start > 0 {
        let b = head[start - 1];
        if b.is_ascii_digit() || b == b',' || b == b'_' {
            start -= 1;
        } else {
            break;
        }
    }
    Some(read_int(&head[start..end]))
}

/// Read a digit run, ignoring `,` and `_`, saturating rather than overflowing.
fn read_int(bytes: &[u8]) -> u32 {
    let mut value: u64 = 0;
    for &b in bytes {
        if b == b',' || b == b'_' {
            continue;
        }
        if !b.is_ascii_digit() {
            break;
        }
        value = value.saturating_mul(10).saturating_add(u64::from(b - b'0'));
        if value > u64::from(u32::MAX) {
            return u32::MAX;
        }
    }
    value as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_configuration_beats_every_discovered_source() {
        let mut limit = ContextLimit::known(128_000, LimitSource::UserConfig);

        assert!(!limit.absorb(ContextLimit::known(8_192, LimitSource::Probed)));
        assert!(!limit.absorb(ContextLimit::known(8_192, LimitSource::LearnedFromError)));
        assert_eq!(limit.tokens(), Some(128_000));
    }

    #[test]
    fn an_error_derived_limit_beats_a_probe_because_probes_over_report() {
        // Ollama's /api/show reports the architectural maximum, not the num_ctx
        // the server is actually running with.
        let mut limit = ContextLimit::known(131_072, LimitSource::Probed);
        assert!(limit.absorb(ContextLimit::known(4_096, LimitSource::LearnedFromError)));
        assert_eq!(limit.tokens(), Some(4_096));
        assert_eq!(limit.source(), Some(LimitSource::LearnedFromError));
    }

    #[test]
    fn anything_beats_unknown_and_unknown_never_erases() {
        let mut limit = ContextLimit::Unknown;
        assert_eq!(limit.rank(), 0);
        assert!(limit.absorb(ContextLimit::known(4_096, LimitSource::Probed)));
        assert!(!limit.absorb(ContextLimit::Unknown));
        assert_eq!(limit.tokens(), Some(4_096));
    }

    #[test]
    fn a_same_rank_reading_replaces_but_an_identical_one_reports_no_change() {
        let mut limit = ContextLimit::known(4_096, LimitSource::Probed);
        assert!(!limit.absorb(ContextLimit::known(4_096, LimitSource::Probed)));
        assert!(limit.absorb(ContextLimit::known(8_192, LimitSource::Probed)));
        assert_eq!(limit.tokens(), Some(8_192));
    }

    #[test]
    fn implausible_numbers_are_refused_rather_than_stored() {
        assert_eq!(
            ContextLimit::known(0, LimitSource::Probed),
            ContextLimit::Unknown
        );
        assert_eq!(
            ContextLimit::known(8, LimitSource::Probed),
            ContextLimit::Unknown
        );
        assert_eq!(
            ContextLimit::known(u32::MAX, LimitSource::Probed),
            ContextLimit::Unknown
        );
    }

    #[test]
    fn openai_rejection_teaches_the_limit() {
        let msg = "This model's maximum context length is 8192 tokens. \
                   However, your messages resulted in 9001 tokens.";
        assert_eq!(limit_from_error_message(msg), Some(8192));
    }

    #[test]
    fn anthropic_rejection_teaches_the_limit() {
        let msg = "prompt is too long: 250000 tokens > 200000 maximum";
        assert_eq!(limit_from_error_message(msg), Some(200_000));
    }

    #[test]
    fn llama_cpp_rejection_teaches_the_limit() {
        let msg = "the request exceeds the available context size (n_ctx = 4096)";
        assert_eq!(limit_from_error_message(msg), Some(4096));
    }

    #[test]
    fn separators_inside_the_number_are_tolerated() {
        assert_eq!(
            limit_from_error_message("maximum context length is 32,768 tokens"),
            Some(32_768)
        );
        assert_eq!(
            limit_from_error_message("context window of 1_048_576"),
            Some(1_048_576)
        );
    }

    #[test]
    fn case_does_not_matter() {
        assert_eq!(
            limit_from_error_message("MAXIMUM CONTEXT LENGTH IS 16384 TOKENS"),
            Some(16_384)
        );
    }

    #[test]
    fn unrelated_failures_teach_nothing_rather_than_guessing() {
        assert_eq!(limit_from_error_message("401 Unauthorized"), None);
        assert_eq!(limit_from_error_message("connection refused"), None);
        assert_eq!(limit_from_error_message(""), None);
        assert_eq!(
            limit_from_error_message("rate limit exceeded, retry after 30 seconds"),
            None
        );
        // A port number must never be mistaken for a window.
        assert_eq!(
            limit_from_error_message("failed to connect to 127.0.0.1:11434"),
            None
        );
    }

    #[test]
    fn an_implausibly_small_number_is_not_accepted_as_a_window() {
        assert_eq!(
            limit_from_error_message("maximum context length is 4"),
            None
        );
    }

    #[test]
    fn the_serialised_form_round_trips() {
        let limit = ContextLimit::known(8_192, LimitSource::LearnedFromError);
        let json = serde_json::to_string(&limit).expect("serialises");
        let back: ContextLimit = serde_json::from_str(&json).expect("deserialises");
        assert_eq!(limit, back);

        let unknown: ContextLimit =
            serde_json::from_str(&serde_json::to_string(&ContextLimit::Unknown).unwrap()).unwrap();
        assert_eq!(unknown, ContextLimit::Unknown);
    }
}
