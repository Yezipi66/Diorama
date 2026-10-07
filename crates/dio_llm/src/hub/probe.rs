//! Endpoint discovery: which models are available, and what they will accept.
//!
//! # Probing is explicit, never automatic
//!
//! Nothing here runs on its own. [`super::HubBuilder::build`] does not probe, and
//! neither does [`super::Hub::resolve`]. A caller asks, or it does not happen.
//!
//! The reason is not the old "never open a socket" rule — an LLM client that
//! refuses the network is useless, and that rule was always about construction
//! and test time. The reasons that survive are narrower and still hold:
//!
//! - Startup must not be able to hang on a socket. A misconfigured host should
//!   produce a structural error in microseconds, not a 20-second stall.
//! - `cargo test` must pass with no egress, so the transport lives behind
//!   `llm-http` and the default build contains no network code at all.
//! - Probing is I/O the user did not ask for. Doing it implicitly on every
//!   launch is a background request against a paid API.
//!
//! # The most valuable thing a probe returns is not the model list
//!
//! It is [`CredentialCheck`]. Listing models is a cheap authenticated request, so
//! a successful probe proves the credential works — which is the question the
//! user actually has when something is misconfigured. The model list is a
//! convenience for filling in a config field.
//!
//! # What a probe can and cannot learn
//!
//! `GET /v1/models` is specified to return identifiers. It does **not** return
//! context windows, and hosted providers do not add them. Some servers do:
//! vLLM includes `max_model_len`, and a few gateways include `context_length`.
//! Those are read opportunistically, and their absence is normal, not a failure.
//!
//! A probed window can also be wrong in the dangerous direction — see
//! [`super::limits`] for why [`super::LimitSource::LearnedFromError`] outranks
//! [`super::LimitSource::Probed`].
//!
//! # Results are cached, and the cache is disposable
//!
//! [`ProbeCache`] persists to `$XDG_CACHE_HOME/diorama/probe.json`. Cache, not
//! config: the program writes only here and never rewrites a file the user hand
//! edited, so "which line did I write and which did the program write?" never
//! becomes a question. Deleting it costs one re-probe.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::limits::{ContextLimit, LimitSource};

/// Whether the endpoint accepted the credential we presented.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialCheck {
    /// No credential was configured, and the endpoint did not ask for one.
    NotRequired,
    /// The endpoint accepted the credential.
    Accepted,
    /// The endpoint rejected the credential (401/403).
    ///
    /// Do not retry this — see [`super::retry_advice`].
    ///
    Rejected,
}

/// What one probe of one endpoint found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeRecord {
    /// Model identifiers the endpoint advertised, in the order returned.
    #[serde(default)]
    pub models: Vec<String>,
    /// Context windows the endpoint volunteered, by model id.
    ///
    /// Usually empty: most providers do not report this. Empty is normal.
    #[serde(default)]
    pub context_windows: BTreeMap<String, u32>,
    /// Windows learned from rejection messages, by model id. Outranks
    /// [`ProbeRecord::context_windows`].
    #[serde(default)]
    pub learned_windows: BTreeMap<String, u32>,
}

impl ProbeRecord {
    /// Best known limit for `model` in this record, applying source precedence.
    pub fn limit_for(&self, model: &str) -> ContextLimit {
        let mut limit = ContextLimit::Unknown;
        if let Some(&tokens) = self.context_windows.get(model) {
            limit.absorb(ContextLimit::known(tokens, LimitSource::Probed));
        }
        if let Some(&tokens) = self.learned_windows.get(model) {
            limit.absorb(ContextLimit::known(tokens, LimitSource::LearnedFromError));
        }
        limit
    }
}

/// The outcome of asking an endpoint to describe itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeReport {
    /// Whether the credential worked. Usually the point of the exercise.
    pub credential: CredentialCheck,
    /// What was discovered.
    pub record: ProbeRecord,
    /// `None` if the endpoint supports discovery.
    ///
    /// `Some(reason)` when it does not — a stub, or a local server without a
    /// model-listing route. **Not an error**: an endpoint that cannot describe
    /// itself is still perfectly usable, so the caller falls back to configured
    /// values and carries on.
    pub unsupported: Option<String>,
}

impl ProbeReport {
    /// A report for an endpoint that cannot describe itself.
    pub fn unsupported(reason: impl Into<String>) -> Self {
        ProbeReport {
            credential: CredentialCheck::NotRequired,
            record: ProbeRecord::default(),
            unsupported: Some(reason.into()),
        }
    }

    /// Whether discovery is supported here.
    pub fn is_supported(&self) -> bool {
        self.unsupported.is_none()
    }
}

/// A disposable on-disk cache of probe results, keyed by endpoint base URL.
///
/// Never contains a credential — only what an endpoint said about itself. The
/// file is written `0600` on Unix anyway, on the principle that a file the
/// program creates should not be more permissive than the one it reads.
#[derive(Debug, Clone, Default)]
pub struct ProbeCache {
    path: PathBuf,
    entries: BTreeMap<String, ProbeRecord>,
    dirty: bool,
}

impl ProbeCache {
    /// The conventional cache path, if a cache/home directory can be found.
    pub fn default_path() -> Option<PathBuf> {
        if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME") {
            if !xdg.is_empty() {
                return Some(PathBuf::from(xdg).join("diorama").join("probe.json"));
            }
        }
        std::env::var_os("HOME").map(|home| {
            PathBuf::from(home)
                .join(".cache")
                .join("diorama")
                .join("probe.json")
        })
    }

    /// Load the cache at `path`.
    ///
    /// A missing **or corrupt** file yields an empty cache rather than an error.
    /// This is a cache: refusing to start because a disposable file got truncated
    /// would be absurd. The cost of being wrong is one re-probe.
    pub fn open(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref().to_path_buf();
        let entries = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<BTreeMap<String, ProbeRecord>>(&text).ok())
            .unwrap_or_default();
        ProbeCache {
            path,
            entries,
            dirty: false,
        }
    }

    /// Load from [`ProbeCache::default_path`], or an in-memory-only cache.
    pub fn open_default() -> Self {
        match ProbeCache::default_path() {
            Some(p) => ProbeCache::open(p),
            None => ProbeCache::default(),
        }
    }

    /// The file this cache is backed by. Empty when memory-only.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether there are unsaved changes.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// The cached record for an endpoint.
    pub fn get(&self, base_url: &str) -> Option<&ProbeRecord> {
        self.entries.get(base_url)
    }

    /// Replace the record for an endpoint.
    pub fn put(&mut self, base_url: impl Into<String>, record: ProbeRecord) {
        self.entries.insert(base_url.into(), record);
        self.dirty = true;
    }

    /// Record a window that a rejection message just taught us.
    ///
    /// This is the self-correcting tier: it costs one failed request and then
    /// never has to be maintained. Returns whether anything was stored —
    /// implausible values are dropped rather than cached.
    pub fn learn_from_error(&mut self, base_url: &str, model: &str, message: &str) -> bool {
        let tokens = match super::limits::limit_from_error_message(message) {
            Some(t) => t,
            None => return false,
        };
        if ContextLimit::known(tokens, LimitSource::LearnedFromError) == ContextLimit::Unknown {
            return false;
        }
        let entry = self.entries.entry(base_url.to_string()).or_default();
        let previous = entry.learned_windows.insert(model.to_string(), tokens);
        let changed = previous != Some(tokens);
        self.dirty |= changed;
        changed
    }

    /// Best cached limit for a model at an endpoint.
    pub fn limit_for(&self, base_url: &str, model: &str) -> ContextLimit {
        self.entries
            .get(base_url)
            .map(|r| r.limit_for(model))
            .unwrap_or(ContextLimit::Unknown)
    }

    /// Endpoints present in the cache, in stable order.
    pub fn endpoints(&self) -> Vec<&str> {
        self.entries.keys().map(|s| s.as_str()).collect()
    }

    /// Serialise the cache to a JSON string.
    pub fn to_json(&self) -> Result<String, CacheError> {
        serde_json::to_string_pretty(&self.entries).map_err(|e| CacheError(e.to_string()))
    }

    /// Write the cache to disk, creating parent directories as needed.
    ///
    /// A memory-only cache (no path) is a silent no-op.
    pub fn save(&mut self) -> Result<(), CacheError> {
        if self.path.as_os_str().is_empty() {
            return Ok(());
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| CacheError(e.to_string()))?;
        }
        let json = self.to_json()?;
        std::fs::write(&self.path, json).map_err(|e| CacheError(e.to_string()))?;
        restrict_permissions(&self.path);
        self.dirty = false;
        Ok(())
    }
}

#[cfg(unix)]
fn restrict_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    // Best effort: failing to tighten a cache file is not worth aborting over.
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path) {}

/// A cache read/write failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheError(String);

impl fmt::Display for CacheError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "probe cache: {}", self.0)
    }
}

impl std::error::Error for CacheError {}

/// Parse an OpenAI-compatible `/v1/models` body.
///
/// Split out from the transport so it can be tested with no network at all —
/// which is the whole reason this function exists in the default build while the
/// request that feeds it does not.
///
/// Tolerant on purpose: local gateways vary, and an unrecognised extra field must
/// never cost us the model list.
pub fn parse_models_response(body: &str) -> ProbeRecord {
    let mut record = ProbeRecord::default();
    let value: serde_json::Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(_) => return record,
    };

    // `{"data": [...]}` is the OpenAI shape; a bare array is accepted too
    // because some local servers return one.
    let items = value
        .get("data")
        .and_then(|d| d.as_array())
        .or_else(|| value.as_array());
    let items = match items {
        Some(items) => items,
        None => return record,
    };

    for item in items {
        let id = item
            .get("id")
            .and_then(|v| v.as_str())
            .or_else(|| item.get("name").and_then(|v| v.as_str()));
        let id = match id {
            Some(id) if !id.is_empty() => id.to_string(),
            _ => continue,
        };

        // Volunteered windows, under whichever name this server uses.
        for field in [
            "max_model_len",
            "context_length",
            "max_context_length",
            "context_window",
        ] {
            if let Some(tokens) = item.get(field).and_then(|v| v.as_u64()) {
                if let Ok(tokens) = u32::try_from(tokens) {
                    if ContextLimit::known(tokens, LimitSource::Probed) != ContextLimit::Unknown {
                        record.context_windows.insert(id.clone(), tokens);
                        break;
                    }
                }
            }
        }

        record.models.push(id);
    }

    record
}

/// Ask an endpoint to describe itself.
///
/// Performs network I/O. Call it only when a human asked for it — a "test
/// connection" button, a setup wizard, a `diorama doctor` command — not on every
/// launch.
///
/// A `404`/`405` is reported as [`ProbeReport::unsupported`] rather than an
/// error, because plenty of usable servers simply do not implement the route.
#[cfg(feature = "llm-http")]
pub fn probe_endpoint(
    endpoint: &super::Endpoint,
) -> Result<ProbeReport, crate::writer::WriteModelError> {
    use crate::writer::WriteModelError;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| WriteModelError::Transport(format!("runtime: {e}")))?;

    let client = reqwest::Client::builder()
        .timeout(endpoint.timeout())
        .build()
        .map_err(|_| WriteModelError::Transport("client build failed".to_string()))?;

    let url = endpoint.models_url();
    let key = endpoint.key.as_ref().cloned();
    let had_key = key.is_some();

    runtime.block_on(async move {
        let mut request = client.get(&url);
        if let Some(k) = key {
            request = request.bearer_auth(k.expose());
        }
        let response = request
            .send()
            .await
            // Never interpolate the URL: it can carry a key in a query string.
            .map_err(|e| WriteModelError::Transport(transport_reason(&e)))?;

        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND
            || status == reqwest::StatusCode::METHOD_NOT_ALLOWED
        {
            return Ok(ProbeReport::unsupported(format!(
                "endpoint has no model listing route (HTTP {})",
                status.as_u16()
            )));
        }
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Ok(ProbeReport {
                credential: CredentialCheck::Rejected,
                record: ProbeRecord::default(),
                unsupported: None,
            });
        }
        if !status.is_success() {
            return Err(WriteModelError::Rejected {
                status: Some(status.as_u16()),
                message: format!("HTTP {}", status.as_u16()),
            });
        }

        let body = response
            .text()
            .await
            .map_err(|_| WriteModelError::Transport("could not read response body".to_string()))?;

        Ok(ProbeReport {
            credential: if had_key {
                CredentialCheck::Accepted
            } else {
                CredentialCheck::NotRequired
            },
            record: parse_models_response(&body),
            unsupported: None,
        })
    })
}

/// A short, key-free description of a transport failure.
#[cfg(feature = "llm-http")]
fn transport_reason(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "timed out".to_string()
    } else if e.is_connect() {
        "could not connect".to_string()
    } else if e.is_decode() {
        "malformed response".to_string()
    } else {
        "request failed".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_openai_shape_parses_and_yields_no_windows() {
        // The realistic hosted-provider case: identifiers only.
        let body = r#"{
            "object": "list",
            "data": [
                {"id": "gpt-4o", "object": "model", "created": 1715367049},
                {"id": "gpt-4o-mini", "object": "model", "created": 1721172741}
            ]
        }"#;
        let record = parse_models_response(body);
        assert_eq!(record.models, vec!["gpt-4o", "gpt-4o-mini"]);
        assert!(
            record.context_windows.is_empty(),
            "hosted providers do not report windows; empty must be normal"
        );
        assert_eq!(record.limit_for("gpt-4o"), ContextLimit::Unknown);
    }

    #[test]
    fn a_server_that_volunteers_a_window_is_read_opportunistically() {
        let body = r#"{"data":[{"id":"qwen3-8b","max_model_len":32768}]}"#;
        let record = parse_models_response(body);
        assert_eq!(record.context_windows.get("qwen3-8b"), Some(&32768));
        assert_eq!(
            record.limit_for("qwen3-8b"),
            ContextLimit::known(32768, LimitSource::Probed)
        );
    }

    #[test]
    fn alternate_window_field_names_are_accepted() {
        for field in [
            "max_model_len",
            "context_length",
            "max_context_length",
            "context_window",
        ] {
            let body = format!(r#"{{"data":[{{"id":"m","{field}":8192}}]}}"#);
            assert_eq!(
                parse_models_response(&body).context_windows.get("m"),
                Some(&8192),
                "field {field} should be read"
            );
        }
    }

    #[test]
    fn a_bare_array_is_accepted_because_local_servers_return_one() {
        let record = parse_models_response(r#"[{"id":"llama3"},{"name":"phi4"}]"#);
        assert_eq!(record.models, vec!["llama3", "phi4"]);
    }

    #[test]
    fn garbage_yields_an_empty_record_rather_than_an_error() {
        assert_eq!(parse_models_response("not json"), ProbeRecord::default());
        assert_eq!(parse_models_response(""), ProbeRecord::default());
        assert_eq!(parse_models_response("{}"), ProbeRecord::default());
        assert_eq!(
            parse_models_response(r#"{"data":[{"no_id":1}]}"#),
            ProbeRecord::default()
        );
    }

    #[test]
    fn an_implausible_advertised_window_is_ignored() {
        let record = parse_models_response(r#"{"data":[{"id":"m","max_model_len":1}]}"#);
        assert!(record.context_windows.is_empty());
        assert_eq!(record.models, vec!["m"]);
    }

    #[test]
    fn a_learned_window_outranks_an_advertised_one() {
        let mut cache = ProbeCache::default();
        cache.put(
            "http://localhost/v1",
            parse_models_response(r#"{"data":[{"id":"m","max_model_len":131072}]}"#),
        );
        assert_eq!(
            cache.limit_for("http://localhost/v1", "m").source(),
            Some(LimitSource::Probed)
        );

        let learned = cache.learn_from_error(
            "http://localhost/v1",
            "m",
            "the request exceeds the available context size (n_ctx = 4096)",
        );
        assert!(learned);
        let limit = cache.limit_for("http://localhost/v1", "m");
        assert_eq!(limit.tokens(), Some(4096));
        assert_eq!(limit.source(), Some(LimitSource::LearnedFromError));
    }

    #[test]
    fn an_unrelated_failure_teaches_the_cache_nothing() {
        let mut cache = ProbeCache::default();
        assert!(!cache.learn_from_error("http://x/v1", "m", "401 Unauthorized"));
        assert!(!cache.is_dirty());
        assert_eq!(cache.limit_for("http://x/v1", "m"), ContextLimit::Unknown);
    }

    #[test]
    fn the_cache_round_trips_through_json() {
        let mut cache = ProbeCache::default();
        cache.put(
            "http://localhost/v1",
            parse_models_response(r#"{"data":[{"id":"m","max_model_len":8192}]}"#),
        );
        cache.learn_from_error("http://localhost/v1", "m", "maximum context length is 4096");

        let json = cache.to_json().expect("serialises");
        let restored: BTreeMap<String, ProbeRecord> =
            serde_json::from_str(&json).expect("deserialises");
        assert_eq!(restored.len(), 1);
        let record = &restored["http://localhost/v1"];
        assert_eq!(record.limit_for("m").tokens(), Some(4096));
    }

    #[test]
    fn a_corrupt_cache_file_is_treated_as_empty_not_fatal() {
        let mut path = std::env::temp_dir();
        path.push(format!("diorama_probe_corrupt_{}.json", std::process::id()));
        std::fs::write(&path, "{ this is not json").expect("write fixture");

        let cache = ProbeCache::open(&path);
        assert!(cache.endpoints().is_empty());

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_memory_only_cache_saves_without_touching_the_filesystem() {
        let mut cache = ProbeCache::default();
        cache.put("http://x/v1", ProbeRecord::default());
        assert!(cache.path().as_os_str().is_empty());
        assert!(cache.save().is_ok());
    }

    #[test]
    fn an_unsupported_report_is_not_an_error() {
        let report = ProbeReport::unsupported("stub backend");
        assert!(!report.is_supported());
        assert_eq!(report.credential, CredentialCheck::NotRequired);
        assert!(report.record.models.is_empty());
    }
}
