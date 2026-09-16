//! The write gate, run end to end.
//!
//! This is the first code anywhere that takes a piece of text and returns a
//! judgment by going through the hub. Everything below it existed already; what
//! was missing was something that *holds the pieces at once*.
//!
//! # Which backend answers, and why you are told
//!
//! The default build has no network stack, so [`run`] uses the deterministic
//! stub. With `--features llm-http` it uses the real endpoint. The two produce
//! the same type, which is exactly what makes the offline chain worth running —
//! but it also means output alone cannot tell you whether a socket was opened.
//!
//! That ambiguity is the dangerous part: "I ran the write gate and it said
//! Record" means something very different in the two builds. So [`Judged`]
//! carries [`Backend`], and the renderer always prints it. A result that does
//! not say where it came from is not a result.

use dio_core::memory::CharacterMemoryScope;
use dio_core::session::CharacterId;
use dio_llm::{Hub, Role, WorthVerdict, WriteJudgment, WriteModel, WriteModelError, WriteRequest};

// Only the offline build names the stub. Scoping the import instead of adding
// an `allow(unused_imports)` keeps the dead-code check live in both
// configurations -- the same narrowing the crate already applies to
// `expose_key`.
#[cfg(not(feature = "llm-http"))]
use dio_llm::StubWriteModel;

use crate::AppError;

/// Which implementation produced a judgment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// The offline deterministic stub. No request left this machine.
    Stub,
    /// The real networked backend.
    Http,
}

impl Backend {
    /// The backend compiled into this build.
    ///
    /// Kept for callers that need to know which feature flag is compiled in
    /// without a model in hand — [`Self::from_metadata`] is the path used to
    /// record provenance on a judgment, and is the one that reflects what
    /// actually answered rather than what was compiled.
    pub const fn current() -> Self {
        // `cfg!` rather than two `#[cfg]` blocks: this expands to a plain bool
        // literal, so there is no question about which block ends up being the
        // tail expression after attribute stripping.
        if cfg!(feature = "llm-http") {
            Backend::Http
        } else {
            Backend::Stub
        }
    }

    /// Which backend a model served a request through, read from its metadata.
    ///
    /// ⭐ This is the provenance path used on a [`Judged`]: the backend that
    /// **answered**, not the one that was compiled in. The stub reports
    /// `provider = "stub"` regardless of feature, and the HTTP backend reports
    /// `"openai-compatible"` — so a `llm-http` build that judges through a stub
    /// (a test, a fallback, a future offline mode) is still honestly labelled
    /// `Stub`. This is what keeps the write chain testable without a live
    /// endpoint: the system is a relay, and provenance reports what answered
    /// rather than what was wired up to compile.
    pub fn from_metadata(metadata: &dio_llm::WriteModelMetadata) -> Self {
        if metadata.provider == "stub" {
            Backend::Stub
        } else {
            Backend::Http
        }
    }

    /// A short label for output.
    pub const fn label(self) -> &'static str {
        match self {
            Backend::Stub => "stub (offline build — no request was sent)",
            Backend::Http => "http",
        }
    }
}

/// A judgment plus the provenance needed to interpret it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    /// What the gate decided.
    pub judgment: WriteJudgment,
    /// Which implementation decided it.
    pub backend: Backend,
    /// Provider name as reported by the backend's own metadata.
    pub provider: String,
    /// Model name as reported by the backend's own metadata.
    pub model: String,
    /// Prompt version the backend was built against.
    pub prompt_version: u32,
    /// Vocabulary version the backend was built against.
    pub vocab_version: u32,
}

/// Judge one candidate body through the hub.
///
/// The model handle is built via [`Hub::meter`]/[`Hub::http_write_model`], so
/// the role's concurrency threshold applies to this call. There is deliberately
/// no parameter to opt out.
///
/// The handle is built per call here because the CLI judges one body and exits.
/// A long-running caller should hoist it — building an HTTP client per request
/// throws away the connection pool.
pub fn run(hub: &Hub, role: &Role, request: &WriteRequest<'_>) -> Result<Judged, AppError> {
    #[cfg(feature = "llm-http")]
    let model = hub.http_write_model(role)?;
    #[cfg(not(feature = "llm-http"))]
    let model = hub.meter(role, StubWriteModel::new())?;
    run_with(role, request, &model)
}

/// Judge a candidate body against a model the caller supplies.
///
/// ⭐ Split out of [`run`] for the same reason [`dio_app::chat::run_chat_with`]
/// was split out of `run_chat`: [`run`] builds its own model from the hub, and
/// the model the offline build gets is a healthy stub — so the transport path
/// (a dead provider, a malformed reply) had no way to be exercised through the
/// public API, and a `llm-http` build with no server running could not judge at
/// all. Routing the tests through this seam keeps the write chain green in both
/// builds without a live endpoint, which is the same standard the chat side was
/// held to.
///
/// `role` is taken even though this function never dials it: the failure note
/// in [`AppError::Write`] names the role, and deriving it here keeps the seam
/// from drifting away from what [`run`] actually reports.
pub fn run_with<M: WriteModel>(
    _role: &Role,
    request: &WriteRequest<'_>,
    model: &M,
) -> Result<Judged, AppError> {
    // Read metadata before judging: on the error path we still want to say who
    // was asked. "It failed" without "who failed" is not actionable. The
    // metadata is also the source of `backend` — see
    // [`Backend::from_metadata`] for why provenance reports what answered
    // rather than what was compiled.
    let (backend, provider, model_name, prompt_version, vocab_version) = {
        let m = model.metadata();
        (
            Backend::from_metadata(m),
            m.provider.clone(),
            m.model.clone(),
            m.prompt_version,
            m.vocab_version,
        )
    };

    let judgment = model.judge(request)?;

    Ok(Judged {
        judgment,
        backend,
        provider,
        model: model_name,
        prompt_version,
        vocab_version,
    })
}

/// Render a judgment for a terminal.
///
/// A pure function so the wording is testable without running anything.
pub fn render(judged: &Judged) -> String {
    let verdict = match &judged.judgment.verdict {
        WorthVerdict::Record => "RECORD".to_owned(),
        WorthVerdict::Skip(reason) => format!("SKIP    ({reason:?})"),
    };

    let categories = if judged.judgment.categories.is_empty() {
        // Spelled out, because empty is a real answer here and not a failure.
        // A blank line would read as "the field is broken".
        "(none — the model was not confident enough, which is correct behaviour)".to_owned()
    } else {
        judged.judgment.categories.to_storage()
    };

    format!(
        "verdict:    {verdict}\n\
         categories: {categories}\n\
         backend:    {}\n\
         provider:   {} / {}\n\
         versions:   prompt v{} vocab v{}\n",
        judged.backend.label(),
        judged.provider,
        judged.model,
        judged.prompt_version,
        judged.vocab_version,
    )
}

/// The note a variant gets when nobody classified it.
const FALLBACK_NOTE: &str = "the write gate failed; the candidate is dropped for this turn";

/// Map a write-side failure to the advice the caller should act on.
///
/// Every [`WriteModelError`] is degradable: the correct response is to skip the
/// gate for this turn, never to fail the turn. This exists so the CLI can say
/// so out loud instead of leaving a non-zero exit code to be interpreted.
pub fn degradation_note(err: &WriteModelError) -> &'static str {
    match err {
        WriteModelError::Busy { .. } => {
            "the write role is at its concurrency threshold; nothing left this machine \
             and it clears on its own — retry after a short wait"
        }
        WriteModelError::NotConfigured => {
            "no endpoint or credential is configured for this role; the gate is skipped \
             and the turn proceeds unjudged"
        }
        WriteModelError::Transport(_) => {
            "the provider could not be reached; the candidate is dropped for this turn \
             and can be re-observed later"
        }
        // Split by retryability rather than by variant. Before the status was
        // carried this arm told everyone "retrying will not help", which was
        // true of a 401 and false of a 429 — and the reader had no way to tell
        // which one they were holding.
        WriteModelError::Rejected { status, .. } => match status {
            Some(429) => {
                "the provider rate-limited the request; it was retried with backoff and \
                 still refused — the candidate is dropped and can be re-observed later"
            }
            Some(s) if (500..600).contains(s) => {
                "the provider failed on its own side; it was retried with backoff and \
                 still failed — the candidate is dropped and can be re-observed later"
            }
            _ => {
                "the provider refused the request; retrying will not help — check the model \
                 name, the credential, and any rate limit"
            }
        },
        WriteModelError::MalformedReply(_) => {
            "the reply did not parse; the candidate is dropped rather than guessed at"
        }
        WriteModelError::UnknownCategory(_) => {
            "the model produced a word outside the closed vocabulary; rejected rather \
             than dropped silently, because silent drops hide vocabulary drift"
        }
        WriteModelError::TooManyCategories { .. } => {
            "the model produced more categories than the cap allows; rejected rather \
             than truncated"
        }
        // `WriteModelError` is `#[non_exhaustive]` and we are downstream of it,
        // so this arm is not optional -- the compiler requires it and would
        // reject an exhaustive match. That means the compiler CANNOT tell us
        // when a variant is added; a new variant would silently collect this
        // generic sentence instead.
        //
        // The guard is therefore a test, not a lint:
        // `every_current_error_variant_has_its_own_note` constructs every
        // current variant and asserts none of them lands on this string.
        // (An `assert!(false)` here would trip clippy's
        // `assertions_on_constants` and fail the `-D warnings` build, and it
        // would only fire at run time on the one path we cannot reach anyway.)
        _ => FALLBACK_NOTE,
    }
}

/// Build a scope from CLI-supplied identifiers.
///
/// Trivial, but it is the seam where a future multi-character CLI will grow, so
/// it is named rather than inlined.
///
/// Takes a `CharacterId` rather than a `&str` on purpose. The previous
/// signature accepted any string and ran it through the panicking constructor,
/// which made this the last place a malformed id could get in and the worst
/// place to find out: by then the value has travelled from a command line
/// through argument parsing, and the only report available is a panic. Taking
/// the type moves that check back to the edge, where the caller still knows
/// which flag the value came from.
pub fn scope_of(session: &str, character: &CharacterId) -> CharacterMemoryScope {
    use dio_core::session::SessionId;
    CharacterMemoryScope::new(SessionId::new(session), character.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_llm::SkipReason;

    fn judged(judgment: WriteJudgment) -> Judged {
        Judged {
            judgment,
            backend: Backend::Stub,
            provider: "stub".into(),
            model: "stub-1".into(),
            prompt_version: 1,
            vocab_version: 1,
        }
    }

    #[test]
    fn rendering_always_states_the_backend() {
        // The whole reason `Backend` is carried around.
        let out = render(&judged(WriteJudgment::skip(SkipReason::NoDurableFact)));
        assert!(out.contains("backend:"), "{out}");
        assert!(out.contains("stub"), "{out}");
    }

    #[test]
    fn the_offline_build_says_no_request_was_sent() {
        assert!(
            Backend::Stub.label().contains("no request"),
            "a stub result that reads like a real one is a trap"
        );
    }

    #[test]
    fn an_empty_category_set_is_rendered_as_an_answer_not_a_blank() {
        let out = render(&judged(WriteJudgment::skip(SkipReason::NoDurableFact)));
        assert!(out.contains("none"), "{out}");
        assert!(
            !out.contains("categories: \n"),
            "a blank field reads as breakage: {out}"
        );
    }

    #[test]
    fn a_skip_reason_survives_into_the_output() {
        let out = render(&judged(WriteJudgment::skip(SkipReason::AlreadyKnown)));
        assert!(out.contains("SKIP"), "{out}");
        assert!(out.contains("AlreadyKnown"), "{out}");
    }

    #[test]
    fn busy_is_described_as_self_clearing_and_local() {
        let note = degradation_note(&WriteModelError::Busy {
            role: "write".into(),
            limit: 1,
        });
        assert!(note.contains("retry"), "{note}");
        assert!(
            note.contains("nothing left this machine"),
            "an operator must not go hunting on the provider side: {note}"
        );
    }

    #[test]
    fn a_terminal_rejection_says_so_and_a_retried_one_does_not() {
        // A 401 is worth telling an operator not to wait on.
        let terminal = degradation_note(&WriteModelError::Rejected {
            status: Some(401),
            message: "HTTP 401".into(),
        });
        assert!(terminal.contains("will not help"), "{terminal}");

        // A 429 reaching this function has *already* been retried with backoff
        // in the transport. Repeating "retrying will not help" here would send
        // an operator looking for a bug in the one case where the system did
        // exactly the right thing.
        let limited = degradation_note(&WriteModelError::Rejected {
            status: Some(429),
            message: "HTTP 429".into(),
        });
        assert!(!limited.contains("will not help"), "{limited}");
        assert!(limited.contains("rate-limited"), "{limited}");
    }

    #[test]
    fn every_current_error_variant_has_its_own_note() {
        // Guards against a new variant quietly inheriting the generic fallback.
        let all = [
            WriteModelError::NotConfigured,
            WriteModelError::Transport("x".into()),
            WriteModelError::Rejected {
                status: Some(401),
                message: "x".into(),
            },
            WriteModelError::MalformedReply("x".into()),
            WriteModelError::UnknownCategory("x".into()),
            WriteModelError::TooManyCategories { max: 2, actual: 5 },
            WriteModelError::Busy {
                role: "write".into(),
                limit: 1,
            },
        ];
        let mut seen: Vec<&str> = all.iter().map(degradation_note).collect();
        let before = seen.len();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), before, "two variants share one note");
        assert!(
            !seen.contains(&FALLBACK_NOTE),
            "some variant fell through to the fallback arm"
        );
    }

    #[test]
    fn the_scope_seam_keeps_the_identifiers_it_was_given() {
        let s = scope_of("S-CLI", &CharacterId::new("char_00000002"));
        assert_eq!(s.session().as_str(), "S-CLI");
        assert_eq!(s.character().as_str(), "char_00000002");
    }
}
