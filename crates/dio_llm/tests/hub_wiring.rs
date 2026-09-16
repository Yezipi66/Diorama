//! The hub, used the way an orchestrator would use it.
//!
//! # Why this file exists at all
//!
//! `dio_llm`'s own crate docs complain that `apply_gate_decision` has "tests but
//! no callers" — a contract that compiles, is covered, and is wired to nothing.
//! Before this file, the whole crate was in exactly that state: zero `dio_llm`
//! entries in any other `Cargo.toml`, zero `dio_llm::` paths anywhere.
//!
//! Unit tests cannot catch that. Each one reaches inside the module and proves a
//! part behaves; none of them proves the parts *compose* into something a caller
//! can actually hold. So this file is deliberately written from outside the
//! crate, through the public API only, in the order a real caller would use it:
//!
//! 1. build a hub from configuration + a key store,
//! 2. resolve a role to an endpoint,
//! 3. take a concurrency slot,
//! 4. call a model,
//! 5. branch on the failure policy for that role,
//! 6. feed what the failure taught us back in.
//!
//! ⭐ If a future refactor makes the hub awkward to use, this file gets awkward
//! to write, and that is the point. It is the seam's first real customer.

use std::collections::BTreeMap;

use dio_core::memory::CharacterMemoryScope;
use dio_core::session::{CharacterId, SessionId};

use dio_llm::hub::{
    ContextLimit, Endpoint, EnvKeyStore, FailurePolicy, Hub, HubError, LimitSource, ProbeCache,
    Retry, Role, SecretKey,
};
use dio_llm::{StubMode, StubWriteModel, WriteJudgment, WriteModel, WriteModelError, WriteRequest};

fn scope() -> CharacterMemoryScope {
    CharacterMemoryScope::new(
        SessionId::new("S-WIRING"),
        CharacterId::new("char_00000002"),
    )
}

/// A hub shaped like a real deployment: a hosted conversation model, a local
/// memory writer with no credential, and a director.
fn deployment() -> Hub {
    Hub::builder()
        .register(
            Role::chat(),
            Endpoint::new("https://api.example.com/v1", "big-chat-model")
                .with_key(SecretKey::new("sk-chat-secret-value")),
        )
        .register(
            // A local gateway, legitimately unauthenticated.
            Role::write(),
            Endpoint::new("http://127.0.0.1:11434/v1", "qwen3-8b"),
        )
        .register(
            Role::director(),
            Endpoint::new("http://127.0.0.1:11434/v1", "qwen3-1.7b"),
        )
        .build()
        .expect("a structurally valid deployment builds offline")
}

/// The shape an orchestrator actually needs: one call that turns a role name
/// into a judged result, with the hub deciding capacity and the caller deciding
/// what a failure means.
fn judge_through_hub(
    hub: &Hub,
    role: &Role,
    model: &dyn WriteModel,
    body: &str,
) -> Result<WriteJudgment, OrchestrationError> {
    let endpoint = hub.resolve(role).map_err(OrchestrationError::Hub)?;
    let _lease = hub.acquire(role).map_err(OrchestrationError::Hub)?;

    // A real caller would build the backend from `endpoint`; the stub stands in
    // for the transport so this test needs no network.
    let _ = endpoint.model();
    let scope = scope();
    model
        .judge(&WriteRequest {
            scope: &scope,
            body,
            known: &[],
        })
        .map_err(|e| OrchestrationError::Model {
            policy: endpoint.on_failure(),
            retry: dio_llm::hub::retry_advice(&e),
            error: e,
        })
}

#[derive(Debug)]
enum OrchestrationError {
    Hub(HubError),
    Model {
        policy: FailurePolicy,
        retry: Retry,
        error: WriteModelError,
    },
}

#[test]
fn a_role_name_becomes_a_callable_credentialed_backend() {
    let hub = deployment();

    let chat = hub.resolve(&Role::chat()).expect("chat is registered");
    assert_eq!(chat.model(), "big-chat-model");
    assert_eq!(
        chat.chat_completions_url(),
        "https://api.example.com/v1/chat/completions"
    );
    assert!(chat.has_key());

    let write = hub.resolve(&Role::write()).expect("write is registered");
    assert!(
        !write.has_key(),
        "a local gateway must be usable with no credential"
    );

    assert_eq!(
        hub.roles().map(Role::as_str).collect::<Vec<_>>(),
        vec!["chat", "director", "write"],
        "roles enumerate in stable order"
    );
}

#[test]
fn an_unregistered_role_fails_structurally_and_immediately() {
    let hub = deployment();
    let missing = Role::new("translator");
    assert!(matches!(
        hub.resolve(&missing),
        Err(HubError::UnknownRole(_))
    ));
    assert!(matches!(
        hub.acquire(&missing),
        Err(HubError::UnknownRole(_))
    ));
}

#[test]
fn the_full_happy_path_runs_end_to_end() {
    let hub = deployment();
    let model = StubWriteModel::new();

    let judgment = judge_through_hub(
        &hub,
        &Role::write(),
        &model,
        "{{user:U-01}}的猫豆沙掉毛严重,因此{{user:U-01}}每周要吸两次地。",
    )
    .expect("the stub is healthy");

    assert!(judgment.is_record());
    // The slot came back when the lease dropped inside the helper.
    assert_eq!(hub.in_flight(&Role::write()), 0);
}

#[test]
fn background_writing_cannot_starve_the_conversation() {
    let hub = deployment();
    let write = Role::write();

    // DEFAULT_WRITE_CONCURRENCY = 2: one for main thread summary,
    // one for background extraction.
    let _held1 = hub.acquire(&write).expect("first write slot");
    let _held2 = hub.acquire(&write).expect("second write slot");
    assert!(
        matches!(
            hub.acquire(&write),
            Err(HubError::AtCapacity { limit: 2, .. })
        ),
        "the writer's threshold is 2 by default"
    );

    // Chat is completely unaffected by a saturated writer.
    let mut chat_slots = Vec::new();
    for _ in 0..4 {
        chat_slots.push(hub.acquire(&Role::chat()).expect("chat slot"));
    }
    assert_eq!(hub.in_flight(&Role::chat()), 4);
}

#[test]
fn each_role_carries_the_failure_policy_its_caller_must_honour() {
    let hub = deployment();
    let model = StubWriteModel::with_mode(StubMode::Transport);

    // Writing is background: degrade silently, and it is worth retrying.
    match judge_through_hub(&hub, &Role::write(), &model, "body") {
        Err(OrchestrationError::Model { policy, retry, .. }) => {
            assert_eq!(policy, FailurePolicy::Degrade);
            assert_eq!(retry, Retry::AfterBackoff);
        }
        other => panic!("expected a transport failure, got {other:?}"),
    }

    // The conversation is the product: the user must be told.
    match judge_through_hub(&hub, &Role::chat(), &model, "body") {
        Err(OrchestrationError::Model { policy, .. }) => {
            assert_eq!(policy, FailurePolicy::Surface);
        }
        other => panic!("expected a transport failure, got {other:?}"),
    }

    // The director has a deterministic fallback, so it must never surface.
    match judge_through_hub(&hub, &Role::director(), &model, "body") {
        Err(OrchestrationError::Model { policy, .. }) => {
            assert_eq!(policy, FailurePolicy::FallBackToRules);
        }
        other => panic!("expected a transport failure, got {other:?}"),
    }
}

#[test]
fn saturation_is_reported_as_a_hub_failure_not_a_model_failure() {
    // The distinction matters to the caller: a model failure may be worth
    // retrying against the provider, whereas being at capacity is purely local
    // and resolves the moment an in-flight request finishes. Collapsing the two
    // would send a backoff-and-retry loop at a provider that is perfectly fine.
    let hub = deployment();
    let model = StubWriteModel::new();
    // DEFAULT_WRITE_CONCURRENCY = 2
    let _held1 = hub.acquire(&Role::write()).expect("first write slot");
    let _held2 = hub.acquire(&Role::write()).expect("second write slot");

    match judge_through_hub(&hub, &Role::write(), &model, "body") {
        Err(OrchestrationError::Hub(HubError::AtCapacity { role, limit })) => {
            assert_eq!(role, "write");
            assert_eq!(limit, 2);
        }
        other => panic!("expected a capacity failure, got {other:?}"),
    }
}

#[test]
fn a_rejected_credential_is_never_retried() {
    let hub = deployment();
    let model = StubWriteModel::with_mode(StubMode::Rejected);

    match judge_through_hub(&hub, &Role::write(), &model, "body") {
        Err(OrchestrationError::Model { retry, error, .. }) => {
            assert_eq!(
                retry,
                Retry::Never,
                "retrying a 401 burns quota and never succeeds"
            );
            assert!(matches!(error, WriteModelError::Rejected { .. }));
        }
        other => panic!("expected a rejection, got {other:?}"),
    }
}

#[test]
fn what_a_failure_teaches_is_fed_back_into_the_hub() {
    let mut hub = deployment();
    let role = Role::write();

    assert_eq!(
        hub.resolve(&role).unwrap().context_limit(),
        ContextLimit::Unknown,
        "Unknown is the honest starting state, not a bug"
    );

    // The provider just told us its real ceiling, in the only place it is ever
    // stated exactly: the rejection message.
    let message = "the request exceeds the available context size (n_ctx = 4096)";
    let mut cache = ProbeCache::default();
    assert!(cache.learn_from_error("http://127.0.0.1:11434/v1", "qwen3-8b", message));

    let learned = cache.limit_for("http://127.0.0.1:11434/v1", "qwen3-8b");
    assert_eq!(learned.tokens(), Some(4096));

    assert!(hub.learn_limit(&role, learned), "the hub took the reading");
    let stored = hub.resolve(&role).unwrap().context_limit();
    assert_eq!(stored.tokens(), Some(4096));
    assert_eq!(stored.source(), Some(LimitSource::LearnedFromError));

    // A later probe reporting the architecture maximum must not overwrite the
    // number the server actually enforced.
    assert!(!hub.learn_limit(&role, ContextLimit::known(131_072, LimitSource::Probed)));
    assert_eq!(
        hub.resolve(&role).unwrap().context_limit().tokens(),
        Some(4096)
    );
}

#[test]
fn an_explicitly_configured_limit_wins_over_everything() {
    // Regression guard for the class of bug where a hand-written
    // `context_length` gets silently replaced by a discovered default.
    let mut hub = Hub::builder()
        .register(
            Role::chat(),
            Endpoint::new("https://api.example.com/v1", "m").with_context_limit(65_536),
        )
        .build()
        .expect("builds");

    assert!(!hub.learn_limit(
        &Role::chat(),
        ContextLimit::known(8_192, LimitSource::Probed)
    ));
    assert!(!hub.learn_limit(
        &Role::chat(),
        ContextLimit::known(8_192, LimitSource::LearnedFromError)
    ));

    let limit = hub.resolve(&Role::chat()).unwrap().context_limit();
    assert_eq!(limit.tokens(), Some(65_536));
    assert_eq!(limit.source(), Some(LimitSource::UserConfig));
}

#[test]
fn a_credential_can_arrive_from_the_environment_at_build_time() {
    // A role name nothing else uses, so parallel tests cannot collide.
    let role = Role::new("wiring-env-probe");
    let var = EnvKeyStore::var_name(&role);
    assert_eq!(var, "DIORAMA_KEY_WIRING_ENV_PROBE");

    std::env::set_var(&var, "  sk-from-the-environment\n");
    let hub = Hub::builder()
        .register(
            role.clone(),
            Endpoint::new("https://api.example.com/v1", "m"),
        )
        .key_store(Box::new(EnvKeyStore))
        .require_keys(true)
        .build()
        .expect("the key store supplies the credential");
    std::env::remove_var(&var);

    let endpoint = hub.resolve(&role).expect("registered");
    assert!(endpoint.has_key());
    assert_eq!(
        endpoint.key_fingerprint().map(|f| f.len()),
        Some(8),
        "a fingerprint is the only key-derived value that may be logged"
    );
}

#[test]
fn a_missing_required_credential_fails_the_build_rather_than_the_request() {
    let role = Role::new("wiring-absent-key");
    std::env::remove_var(EnvKeyStore::var_name(&role));

    let result = Hub::builder()
        .register(role, Endpoint::new("https://api.example.com/v1", "m"))
        .key_store(Box::new(EnvKeyStore))
        .require_keys(true)
        .build();

    assert!(matches!(result, Err(HubError::MissingKey(_))));
}

#[test]
fn no_credential_can_escape_through_a_debug_or_display_string() {
    let secret = "sk-this-exact-string-must-never-appear";
    let hub = Hub::builder()
        .register(
            Role::chat(),
            Endpoint::new("https://api.example.com/v1", "m").with_key(SecretKey::new(secret)),
        )
        .build()
        .expect("builds");

    let rendered = format!("{hub:?}");
    assert!(
        !rendered.contains(secret),
        "the hub's Debug output leaked a credential"
    );

    let endpoint = hub.resolve(&Role::chat()).unwrap();
    assert!(!format!("{endpoint:?}").contains(secret));
    assert!(!format!("{:?}", endpoint.key_fingerprint()).contains(secret));
}

#[test]
fn the_hub_stays_usable_when_nothing_is_known_about_the_limits() {
    // `Unknown` must be an ordinary operating state, not a blocked one: with no
    // registry and no successful probe, this is the common case.
    let hub = deployment();
    let model = StubWriteModel::new();

    for role in [Role::chat(), Role::write(), Role::director()] {
        assert_eq!(
            hub.resolve(&role).unwrap().context_limit(),
            ContextLimit::Unknown
        );
        assert!(judge_through_hub(&hub, &role, &model, "durable fact 事实").is_ok());
    }
}

#[test]
fn thresholds_are_configuration_not_a_fixed_table() {
    let hub = Hub::builder()
        .register(
            Role::write(),
            Endpoint::new("https://api.example.com/v1", "m").with_concurrency(Some(3)),
        )
        .register(
            Role::new("bulk-import"),
            Endpoint::new("https://api.example.com/v1", "m").with_concurrency(None),
        )
        .build()
        .expect("builds");

    let write = Role::write();
    let mut held: Vec<_> = (0..3)
        .map(|_| hub.acquire(&write).expect("explicit threshold of 3"))
        .collect();
    assert!(hub.acquire(&write).is_err());
    held.clear();
    assert!(hub.acquire(&write).is_ok());

    // An unlimited role really is unlimited.
    let bulk = Role::new("bulk-import");
    let _many: Vec<_> = (0..32)
        .map(|_| hub.acquire(&bulk).expect("unlimited"))
        .collect();
    assert_eq!(hub.in_flight(&bulk), 32);
}

#[test]
fn probe_results_survive_a_round_trip_through_the_cache_file() {
    let mut path = std::env::temp_dir();
    path.push(format!("diorama_hub_wiring_{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);

    let mut cache = ProbeCache::open(&path);
    assert!(cache.endpoints().is_empty(), "a missing cache is empty");

    cache.put(
        "https://api.example.com/v1",
        dio_llm::hub::probe::parse_models_response(
            r#"{"data":[{"id":"m","max_model_len":32768}]}"#,
        ),
    );
    assert!(cache.is_dirty());
    cache.save().expect("writes");
    assert!(!cache.is_dirty());

    let reloaded = ProbeCache::open(&path);
    assert_eq!(reloaded.endpoints(), vec!["https://api.example.com/v1"]);
    assert_eq!(
        reloaded.limit_for("https://api.example.com/v1", "m"),
        ContextLimit::known(32_768, LimitSource::Probed)
    );

    let _ = std::fs::remove_file(&path);
}

#[test]
fn thresholds_and_policies_survive_an_arbitrary_role_name() {
    // Roles are open by construction; a deployment-defined role must be a
    // first-class citizen, not a degraded one.
    let role = Role::new("summarizer");
    let hub = Hub::builder()
        .register(
            role.clone(),
            Endpoint::new("https://api.example.com/v1", "m")
                .with_concurrency(Some(2))
                .with_failure_policy(FailurePolicy::Surface),
        )
        .build()
        .expect("builds");

    let endpoint = hub.resolve(&role).expect("registered");
    assert_eq!(endpoint.max_concurrency(), Some(2));
    assert_eq!(endpoint.on_failure(), FailurePolicy::Surface);

    let mut thresholds = BTreeMap::new();
    thresholds.insert(role.as_str().to_string(), endpoint.max_concurrency());
    assert_eq!(thresholds["summarizer"], Some(2));
}
