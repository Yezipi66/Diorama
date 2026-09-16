//! The write chain, exercised from outside, through the public API only.
//!
//! `dio_llm/tests/hub_wiring.rs` proved the hub composes. This file proves the
//! next thing up: that a *command line* reaches a judgment. Until it existed,
//! every layer was individually correct and nothing had ever run.
//!
//! Written from outside the crate deliberately. If orchestration had gone into
//! the `dio_cli` binary, this file could not exist at all — a `[[bin]]` has no
//! importable API — and the only way to test the chain would have been to spawn
//! a process and scrape stdout.
//!
//! In the default (offline) build the judgment comes from the deterministic
//! stub, so this runs with no network, no model, and no key.

use dio_app::{dispatch, AppError, Backend, JudgeArgs, Settings};
use dio_core::session::CharacterId;
use dio_llm::{Role, StubWriteModel, WriteRequest};

/// The character every test in this file judges for.
///
/// Spelled out rather than defaulted: `judge` no longer invents one, and these
/// tests are the record of what that costs at every call site.
const WHO: &str = "char_00000002";

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// Judge a body through the library seam against a stub model.
///
/// `dispatch(&["judge", ...])` builds its own model from the environment, and
/// under `--features llm-http` that means a real HTTP endpoint — which a test
/// machine does not have running. The write gate is a relay: what it pins is
/// the record/session/window logic, not whether any particular port answers.
/// So the behaviour the command path exercises is reproduced here through the
/// `run_with` seam against the deterministic stub, and is green in both builds
/// without a server. The command path itself is still exercised in the offline
/// build (see `a_command_line_reaches_a_judgment_offline`).
fn judge_with_stub(body: &str, known: &[&str]) -> dio_app::judge::Judged {
    let scope = dio_app::judge::scope_of(dio_app::DEFAULT_SESSION, &CharacterId::new(WHO));
    dio_app::judge::run_with(
        &Role::write(),
        &WriteRequest {
            scope: &scope,
            body,
            known,
        },
        &StubWriteModel::new(),
    )
    .expect("the stub judges")
}

// ---------------------------------------------------------------------------
// The chain
// ---------------------------------------------------------------------------

#[test]
fn a_command_line_reaches_a_judgment() {
    let judged = judge_with_stub("{{char:char_00000002}} 在东京住了三年。", &[]);
    let out = dio_app::judge::render(&judged);
    assert!(out.contains("verdict:"), "{out}");
    assert!(out.contains("categories:"), "{out}");
    assert!(out.contains("backend:"), "{out}");
}

/// The full `dispatch` → `run_judge` → `judge::run` path, in the build that
/// composes a stub by default. Under `--features llm-http` the same path dials
/// a real endpoint, so it is not exercised there — the behaviour it pins is
/// covered above through the seam instead.
#[cfg(not(feature = "llm-http"))]
#[test]
fn a_command_line_reaches_a_judgment_offline() {
    let out = dispatch(&args(&[
        "judge",
        "--character",
        WHO,
        "--body",
        "{{char:char_00000002}} 在东京住了三年。",
    ]))
    .expect("the write gate must run end to end in the offline build");

    assert!(out.contains("verdict:"), "{out}");
    assert!(out.contains("categories:"), "{out}");
    assert!(out.contains("backend:"), "{out}");
}

/// Pinned to the build that ships the stub. The assertion is "the system
/// admits it did not call anybody", which is only true of the offline build —
/// and only honest when the backend label is read from what answered, not
/// from the compiled feature. See [`Backend::from_metadata`].
#[cfg(not(feature = "llm-http"))]
#[test]
fn the_offline_build_admits_it_did_not_call_anybody() {
    let out = dispatch(&args(&[
        "judge",
        "--character",
        WHO,
        "--body",
        "{{char:char_00000002}} 讨厌吃香菜。",
    ]))
    .unwrap();
    assert!(
        out.contains("no request was sent"),
        "a stub judgment that reads like a real one would be worse than no \
         judgment at all: {out}"
    );
}

#[test]
fn the_library_path_and_the_command_path_agree() {
    // The CLI must be a spelling of the library call, not a second
    // implementation that can drift from it. Both paths render the same
    // `Judged` through the same `render`, so what is pinned here is that the
    // library seam and the command path produce identical output — checked
    // against the stub in both builds, so a missing endpoint never makes the
    // agreement unprovable.
    let body = "{{char:char_00000002}} 在东京住了三年。";
    let judged = judge_with_stub(body, &[]);
    let via_lib = dio_app::judge::render(&judged);

    // The command path builds its own model, so it is only comparable here in
    // the build that ships the stub — the same model the seam above used.
    #[cfg(not(feature = "llm-http"))]
    {
        let via_cli = dispatch(&args(&["judge", "--character", WHO, "--body", body])).unwrap();
        assert_eq!(via_cli, via_lib);
    }

    // In the `llm-http` build the library render is still the thing the
    // command path would have to match; touching `via_lib` here keeps it live
    // in both configurations and is the one line whose absence clippy flags.
    #[cfg(feature = "llm-http")]
    let _ = via_lib;
}

#[test]
fn an_already_known_body_is_reported_as_such() {
    let body = "{{char:char_00000002}} 在东京住了三年。";
    let judged = judge_with_stub(body, &[body]);
    let out = dio_app::judge::render(&judged);
    assert!(out.contains("SKIP"), "{out}");
    assert!(out.contains("AlreadyKnown"), "{out}");
}

#[test]
fn the_scope_flags_actually_reach_the_scope() {
    let a = JudgeArgs::parse(&args(&[
        "--body",
        "x",
        "--session",
        "S-42",
        "--character",
        "char_00000003",
    ]))
    .unwrap();
    let scope = dio_app::judge::scope_of(&a.session, &a.character);
    assert_eq!(scope.session().as_str(), "S-42");
    assert_eq!(scope.character().as_str(), "char_00000003");
}

// ---------------------------------------------------------------------------
// The quota is inherited, not re-implemented
// ---------------------------------------------------------------------------

#[test]
fn the_write_role_keeps_its_concurrency_threshold_through_this_layer() {
    // The orchestration layer is exactly the place where somebody would be
    // tempted to widen the threshold to make throughput look better.
    let hub = Settings::default().build_hub().unwrap();
    let ep = hub.resolve(&Role::write()).unwrap();
    assert_eq!(
        ep.max_concurrency(),
        Role::write().default_concurrency(),
        "the write threshold must come from the role table, not from here"
    );
}

#[test]
fn a_saturated_role_is_refused_at_this_layer_too() {
    // Hold every write slot, then judge through the orchestration layer. If
    // this ever succeeds, the layer has found a way around the quota -- which
    // is the exact failure `Hub::meter` was introduced to make impossible.
    let hub = Settings::default().build_hub().unwrap();
    let held: Vec<_> = (0..dio_llm::hub::DEFAULT_WRITE_CONCURRENCY)
        .map(|_| hub.acquire(&Role::write()).expect("slot"))
        .collect();
    assert_eq!(
        hub.in_flight(&Role::write()),
        dio_llm::hub::DEFAULT_WRITE_CONCURRENCY
    );

    let scope = dio_app::judge::scope_of("S-1", &CharacterId::new(WHO));
    let err = match dio_app::judge::run(
        &hub,
        &Role::write(),
        &WriteRequest {
            scope: &scope,
            body: "{{char:char_00000002}} 在东京住了三年。",
            known: &[],
        },
    ) {
        Ok(_) => panic!("every write slot was held; this must not have proceeded"),
        Err(e) => e,
    };
    match &err {
        AppError::Write(e @ dio_llm::WriteModelError::Busy { .. }) => {
            // Degradable, not fatal: the advice says to wait, and says the
            // condition is local, so nobody goes hunting on the provider side.
            let note = dio_app::judge::degradation_note(e);
            assert!(note.contains("retry"), "{note}");
            assert!(note.contains("nothing left this machine"), "{note}");
        }
        other => panic!("expected a local Busy refusal, got {other:?}"),
    }

    drop(held);
    assert_eq!(hub.in_flight(&Role::write()), 0);
}

// ---------------------------------------------------------------------------
// Additive, not disruptive
// ---------------------------------------------------------------------------

#[test]
fn existing_core_commands_are_untouched() {
    for (cmd, needle) in [("hello", "Hello from Diorama"), ("--version", "diorama")] {
        let out = dispatch(&args(&[cmd])).unwrap_or_else(|e| panic!("{cmd}: {e}"));
        assert!(out.contains(needle), "{cmd}: {out}");
    }
}

#[test]
fn an_unknown_command_still_reports_as_an_unknown_command() {
    let err = dispatch(&args(&["frobnicate"])).unwrap_err();
    assert!(matches!(err, AppError::Core(_)), "{err:?}");
    assert!(err.to_string().contains("frobnicate"), "{err}");
}

#[test]
fn help_reaches_both_layers() {
    let out = dispatch(&[]).unwrap();
    assert!(out.contains("USAGE"), "{out}");
    assert!(out.contains("judge"), "{out}");
    assert!(out.contains("hello"), "{out}");
}

// ---------------------------------------------------------------------------
// Provenance
// ---------------------------------------------------------------------------

#[test]
fn a_judgment_reports_the_versions_it_was_produced_under() {
    // A stored memory is only comparable to another if you know which prompt
    // and vocabulary produced it. Surfacing them here is what makes it
    // possible to notice, later, that a corpus spans two prompt versions.
    let judged = judge_with_stub("{{char:char_00000002}} 讨厌吃香菜。", &[]);

    // `backend` is read from the model that answered — the stub — so the
    // provenance is honest in both builds: a stub served this judgment
    // regardless of what feature was compiled in.
    assert_eq!(judged.backend, Backend::Stub);
    assert!(!judged.provider.is_empty());
    assert!(!judged.model.is_empty());
    assert!(dio_app::judge::render(&judged).contains("versions:"));
}

#[test]
fn an_unregistered_role_is_a_hub_error_not_a_silent_default() {
    let hub = Settings::default().build_hub().unwrap();
    let scope = dio_app::judge::scope_of("S-1", &CharacterId::new(WHO));
    let err = match dio_app::judge::run(
        &hub,
        &Role::director(),
        &WriteRequest {
            scope: &scope,
            body: "x",
            known: &[],
        },
    ) {
        Ok(_) => panic!("`director` is not registered by this layer"),
        Err(e) => e,
    };
    assert!(matches!(err, AppError::Hub(_)), "{err:?}");
}
