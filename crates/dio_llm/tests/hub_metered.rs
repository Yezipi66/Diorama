//! The quota, proved from outside the crate.
//!
//! `hub_wiring.rs` proves the hub *composes*. This file proves the one property
//! that composition alone did not give us: that the concurrency threshold is
//! **not optional**.
//!
//! Before `Metered`, `resolve()` and `acquire()` were independent public calls.
//! Every test passed, and a caller could still build a working model and never
//! take a slot. The hole was invisible precisely because no test asked "can the
//! quota be skipped?" — so that is what this file asks.
//!
//! Everything here runs in the default offline build, single-threaded. The
//! trick that makes that possible: the probe backend re-enters the hub *from
//! inside* `judge`, so "what does the world look like while a call is in
//! flight?" is answerable without spawning anything.

use std::sync::Mutex;

use dio_core::memory::CharacterMemoryScope;
use dio_core::placeholder::CastNames;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::TurnRecord;

use dio_llm::hub::{retry_advice, Retry};
use dio_llm::{
    Endpoint, Extraction, ExtractionRequest, Hub, HubError, Role, SkipReason, WriteJudgment,
    WriteModel, WriteModelError, WriteModelMetadata, WriteRequest,
};

// ---------------------------------------------------------------------------
// Probe backend
// ---------------------------------------------------------------------------

/// A backend that reports on the hub while it is being called.
struct Probe<'a> {
    hub: &'a Hub,
    role: Role,
    meta: WriteModelMetadata,
    calls: Mutex<usize>,
    /// `in_flight` for the role, sampled inside each `judge`.
    seen_in_flight: Mutex<Vec<usize>>,
    /// Whether a *second* slot could be taken during each `judge`.
    nested_acquire_ok: Mutex<Vec<bool>>,
    fail_with: Option<WriteModelError>,
    panic_on_call: bool,
}

impl<'a> Probe<'a> {
    fn new(hub: &'a Hub, role: Role) -> Self {
        Self {
            hub,
            role,
            meta: WriteModelMetadata {
                provider: "probe".into(),
                model: "probe-1".into(),
                prompt_version: 1,
                vocab_version: 1,
            },
            calls: Mutex::new(0),
            seen_in_flight: Mutex::new(Vec::new()),
            nested_acquire_ok: Mutex::new(Vec::new()),
            fail_with: None,
            panic_on_call: false,
        }
    }

    fn failing(mut self, e: WriteModelError) -> Self {
        self.fail_with = Some(e);
        self
    }

    fn panicking(mut self) -> Self {
        self.panic_on_call = true;
        self
    }

    fn calls(&self) -> usize {
        *self.calls.lock().unwrap()
    }

    /// Everything both calls do: count, sample the hub, re-enter it, then obey
    /// whatever outcome this probe was configured with.
    ///
    /// Shared deliberately. If extraction had its own copy of this, a change
    /// that broke metering on one call could leave the other's assertions
    /// passing, and the file would still look green.
    fn observe(&self) -> Result<(), WriteModelError> {
        *self.calls.lock().unwrap() += 1;
        self.seen_in_flight
            .lock()
            .unwrap()
            .push(self.hub.in_flight(&self.role));
        // Re-entering the hub here is the whole trick: if a slot is genuinely
        // held for the duration of this call, a nested acquire on a role capped
        // at 1 must fail.
        let nested = self.hub.acquire(&self.role);
        self.nested_acquire_ok.lock().unwrap().push(nested.is_ok());
        drop(nested);

        if self.panic_on_call {
            panic!("probe panicking on purpose");
        }
        match &self.fail_with {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }
}

impl WriteModel for Probe<'_> {
    fn metadata(&self) -> &WriteModelMetadata {
        &self.meta
    }

    fn judge(&self, _request: &WriteRequest<'_>) -> Result<WriteJudgment, WriteModelError> {
        self.observe()?;
        Ok(WriteJudgment::skip(SkipReason::NoDurableFact))
    }

    fn extract(&self, _request: &ExtractionRequest<'_>) -> Result<Extraction, WriteModelError> {
        self.observe()?;
        Ok(Extraction::empty())
    }

    fn summarize(&self, _turns: &[TurnRecord]) -> Result<String, WriteModelError> {
        self.observe()?;
        Ok("（占位总结）".to_owned())
    }

    /// Calls `observe` like every other method, which is the point of this
    /// fixture: a method added to `WriteModel` that skipped the hub would show
    /// up here as an unmetered call.
    fn role_world(&self, _prompt: &str) -> Result<String, WriteModelError> {
        self.observe()?;
        Ok("（占位立场）".to_owned())
    }
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

fn scope() -> CharacterMemoryScope {
    CharacterMemoryScope::new(SessionId::new("S1"), CharacterId::new("char_00000002"))
}

/// The cast the prompt shows the model.
///
/// A **static**, because the request borrows it: a value built per call
/// could not be handed to a function that returns a borrow of it.
fn names() -> &'static CastNames {
    static NAMES: std::sync::OnceLock<CastNames> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| {
        CastNames::of([
            (CharacterId::new("user_00000001"), "旅人"),
            (CharacterId::new("char_00000002"), "苏晚"),
        ])
    })
}

/// A hub with one role, capped at `limit` concurrent calls.
fn hub_with(role: &Role, limit: Option<usize>) -> Hub {
    Hub::builder()
        .register(
            role.clone(),
            Endpoint::new("http://127.0.0.1:11434/v1", "qwen3:8b").with_concurrency(limit),
        )
        .build()
        .expect("offline hub with no key requirement builds")
}

/// An extraction of an empty segment.
///
/// Empty on purpose: this file is about the quota, and the probe never reads
/// the turns. A fixture that built transcript records would make these tests
/// fail for reasons that have nothing to do with metering.
fn extraction<'a>(scope: &'a CharacterMemoryScope, names: &'a CastNames) -> ExtractionRequest<'a> {
    ExtractionRequest {
        scope,
        turns: &[],
        known: &[],
        card: None,
        marks: &[],
        names,
    }
}

fn request<'a>(scope: &'a CharacterMemoryScope, body: &'a str) -> WriteRequest<'a> {
    WriteRequest {
        scope,
        body,
        known: &[],
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn a_slot_is_held_for_the_duration_of_a_call_and_released_after() {
    let role = Role::write();
    let hub = hub_with(&role, Some(1));
    let probe = Probe::new(&hub, role.clone());
    let model = hub.meter(&role, probe).expect("role is registered");

    assert_eq!(hub.in_flight(&role), 0, "idle hub holds nothing");

    let sc = scope();
    model.judge(&request(&sc, "body")).expect("probe succeeds");

    assert_eq!(
        model.inner().seen_in_flight.lock().unwrap().as_slice(),
        &[1],
        "exactly one slot must be held while the call is in flight"
    );
    assert_eq!(
        hub.in_flight(&role),
        0,
        "the slot must be back after the call returns"
    );
}

#[test]
fn the_held_slot_is_the_real_thing_and_actually_excludes() {
    // A slot that is counted but does not exclude would satisfy the test above
    // while enforcing nothing. This asserts the exclusion itself.
    let role = Role::write();
    let hub = hub_with(&role, Some(1));
    let model = hub.meter(&role, Probe::new(&hub, role.clone())).unwrap();

    let sc = scope();
    model.judge(&request(&sc, "body")).unwrap();

    assert_eq!(
        model.inner().nested_acquire_ok.lock().unwrap().as_slice(),
        &[false],
        "a second slot must be refused while the first is held"
    );
}

#[test]
fn the_extraction_call_is_metered_exactly_like_the_judging_call() {
    // The hole this whole file exists to close is a route to the backend that
    // skips the quota. A second method on the trait is a second such route, and
    // it is unguarded until something asserts otherwise.
    let role = Role::write();
    let hub = hub_with(&role, Some(1));
    let model = hub.meter(&role, Probe::new(&hub, role.clone())).unwrap();

    let sc = scope();
    model
        .extract(&extraction(&sc, names()))
        .expect("probe succeeds");

    assert_eq!(model.inner().calls(), 1);
    assert_eq!(
        model.inner().seen_in_flight.lock().unwrap().as_slice(),
        &[1],
        "extracting must hold a slot too"
    );
    assert_eq!(
        model.inner().nested_acquire_ok.lock().unwrap().as_slice(),
        &[false],
        "and it must be a slot that actually excludes"
    );
    assert_eq!(
        hub.in_flight(&role),
        0,
        "the slot must be back after the call returns"
    );
}

#[test]
fn a_failing_extraction_still_releases_its_slot() {
    // The leak that matters: an error path that returns without dropping the
    // lease would exhaust the role after `limit` failures and never recover.
    let role = Role::write();
    let hub = hub_with(&role, Some(1));
    let probe = Probe::new(&hub, role.clone()).failing(WriteModelError::NotConfigured);
    let model = hub.meter(&role, probe).unwrap();

    let sc = scope();
    for _ in 0..3 {
        assert!(model.extract(&extraction(&sc, names())).is_err());
    }

    assert_eq!(
        model.inner().calls(),
        3,
        "every attempt reached the backend"
    );
    assert_eq!(hub.in_flight(&role), 0);
}

#[test]
fn an_unlimited_role_never_excludes() {
    let role = Role::new("bulk");
    assert_eq!(role.default_concurrency(), None, "premise of this test");
    let hub = hub_with(&role, None);
    let model = hub.meter(&role, Probe::new(&hub, role.clone())).unwrap();

    let sc = scope();
    model.judge(&request(&sc, "body")).unwrap();

    assert_eq!(
        model.inner().nested_acquire_ok.lock().unwrap().as_slice(),
        &[true],
        "no threshold means no exclusion -- but it is still counted"
    );
    assert_eq!(hub.in_flight(&role), 0);
}

#[test]
fn a_saturated_role_reports_busy_and_never_reaches_the_backend() {
    let role = Role::write();
    let hub = hub_with(&role, Some(1));
    let model = hub.meter(&role, Probe::new(&hub, role.clone())).unwrap();

    // Somebody else is mid-call.
    let outstanding = hub.acquire(&role).expect("first slot is free");

    let sc = scope();
    let err = model
        .judge(&request(&sc, "body"))
        .expect_err("the only slot is taken");

    assert_eq!(
        err,
        WriteModelError::Busy {
            role: "write".into(),
            limit: 1
        }
    );
    assert_eq!(
        model.inner().calls(),
        0,
        "a refused call must not reach the backend at all -- that is the point \
         of metering before delegating, not after"
    );

    drop(outstanding);
    model
        .judge(&request(&sc, "body"))
        .expect("the slot came back on drop");
    assert_eq!(model.inner().calls(), 1);
}

#[test]
fn the_slot_comes_back_when_the_backend_returns_an_error() {
    let role = Role::write();
    let hub = hub_with(&role, Some(1));
    let probe =
        Probe::new(&hub, role.clone()).failing(WriteModelError::Transport("stub transport".into()));
    let model = hub.meter(&role, probe).unwrap();

    let sc = scope();
    model.judge(&request(&sc, "body")).expect_err("probe fails");

    assert_eq!(
        hub.in_flight(&role),
        0,
        "a failed call must not leak capacity"
    );
}

#[test]
fn the_slot_comes_back_when_the_backend_panics() {
    // The `Lease` docs claim release "including during unwind". A claim in a doc
    // comment is not a guarantee, so this executes it: a leaked slot here would
    // wedge the role at capacity for the life of the process.
    let role = Role::write();
    let hub = hub_with(&role, Some(1));
    let model = hub
        .meter(&role, Probe::new(&hub, role.clone()).panicking())
        .unwrap();

    let sc = scope();
    let prior = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = model.judge(&request(&sc, "body"));
    }));
    std::panic::set_hook(prior);

    assert!(outcome.is_err(), "the probe was supposed to panic");
    assert_eq!(
        hub.in_flight(&role),
        0,
        "a panicking request must not permanently leak capacity"
    );
}

#[test]
fn an_unregistered_role_fails_at_construction_not_at_call_time() {
    let hub = hub_with(&Role::write(), Some(1));
    let ghost = Role::new("director");

    let err = match hub.meter(&ghost, Probe::new(&hub, ghost.clone())) {
        Ok(_) => panic!("`director` was never registered, so this must not resolve"),
        Err(e) => e,
    };

    assert_eq!(err, HubError::UnknownRole("director".into()));
}

#[test]
fn metering_does_not_change_backend_identity() {
    // Two backends are interchangeable iff their metadata agrees. Whether calls
    // are metered is a local scheduling concern that cannot change a single
    // token of output, so it must not leak into identity.
    let role = Role::write();
    let hub = hub_with(&role, Some(1));
    let bare = Probe::new(&hub, role.clone());
    let expected = bare.metadata().clone();

    let model = hub.meter(&role, bare).unwrap();
    assert_eq!(model.metadata(), &expected);
}

#[test]
fn retryability_is_decided_by_status_not_by_variant() {
    // `Busy` never left this machine and clears by itself, so waiting works.
    assert_eq!(
        retry_advice(&WriteModelError::Busy {
            role: "write".into(),
            limit: 1
        }),
        Retry::AfterBackoff
    );
    // A rate limit is the textbook retryable refusal -- behind backoff, which
    // is what separates retrying from hammering.
    assert_eq!(
        retry_advice(&WriteModelError::Rejected {
            status: Some(429),
            message: "HTTP 429".into()
        }),
        Retry::AfterBackoff
    );
    // ...while an auth failure is the textbook terminal one. This pair is the
    // whole reason the status is carried: before it was, both of these were
    // `Rejected(String)` and had to share one answer.
    assert_eq!(
        retry_advice(&WriteModelError::Rejected {
            status: Some(401),
            message: "HTTP 401".into()
        }),
        Retry::Never
    );
    // A refusal with no status behind it -- a stub, or a backend with no wire
    // -- has nothing to reason from, so it stops.
    assert_eq!(
        retry_advice(&WriteModelError::Rejected {
            status: None,
            message: "stub rejection".into()
        }),
        Retry::Never
    );
}

#[test]
fn busy_reports_the_role_and_the_threshold_it_hit() {
    // An operator reading a log needs to know *which* knob to turn.
    let e = WriteModelError::Busy {
        role: "write".into(),
        limit: 4,
    };
    let text = e.to_string();
    assert!(text.contains("write"), "{text}");
    assert!(text.contains('4'), "{text}");
    assert!(
        !text.contains("11434") && !text.contains("http"),
        "user-safe strings never carry an endpoint: {text}"
    );
}

#[test]
fn sequential_calls_reuse_the_same_slot() {
    let role = Role::write();
    let hub = hub_with(&role, Some(1));
    let model = hub.meter(&role, Probe::new(&hub, role.clone())).unwrap();

    let sc = scope();
    for _ in 0..5 {
        model.judge(&request(&sc, "body")).expect("slot recycles");
    }

    assert_eq!(model.inner().calls(), 5);
    assert_eq!(
        model.inner().seen_in_flight.lock().unwrap().as_slice(),
        &[1, 1, 1, 1, 1],
        "a threshold of 1 must permit an unbounded number of *sequential* calls"
    );
    assert_eq!(hub.in_flight(&role), 0);
}
