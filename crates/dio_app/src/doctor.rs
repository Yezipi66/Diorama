//! `diorama doctor` — ask every configured endpoint to describe itself.
//!
//! # Why this command exists
//!
//! `dio_llm::hub::probe::probe_endpoint` was written well before anything
//! called it. Its parsing, its credential verdict, and its handling of the 404
//! that plenty of perfectly usable servers answer were all reviewable only
//! inside a test, and its own doc comment names the caller it was written for:
//! a human who asked. This is that asking.
//!
//! # The two questions nothing else can answer
//!
//! First: *which base URL and which credential did this process actually
//! resolve for this role, and which source supplied each of them*. The settings
//! page writes `env.conf`, and for a while only the Tauri side read that file
//! while the child process read the environment — so a mistyped variable name
//! left both halves existing and disagreeing, with an error nowhere. This
//! command prints the file it consulted, then each value with the source that
//! supplied *it* — endpoint and model are two names and get two answers — which
//! is the only version of the truth that matters: the same world reached from
//! the terminal and from the window must resolve to one configuration, and if it
//! does not, this is where the disagreement shows up.
//!
//! Second: *does the model I typed exist at that endpoint*. This is the failure
//! that costs a whole conversation — the host is reachable, the key is right,
//! and every request is still refused because `qwen3:8b` is not what this
//! gateway calls it. `/v1/models` answers that question for one cheap request.
//!
//! # What it never prints
//!
//! A credential, in any form that could be replayed. The only key-derived value
//! here is [`Endpoint::key_fingerprint`], a truncated digest. The base URL is
//! cut at `?` before printing, because a key can legitimately ride in a query
//! string — the same reason `probe_endpoint` refuses to interpolate a URL into
//! its own error messages.

use std::path::{Path, PathBuf};

use dio_core::paths::{self, Category};
use dio_llm::hub::{CredentialCheck, EnvKeyStore, LimitSource, ProbeRecord, ProbeReport};
use dio_llm::{Endpoint, Hub, Role};

use crate::config;
use crate::{AppError, Settings};

/// How many model names one block will print.
///
/// A gateway that advertises four hundred models does not get four hundred
/// lines in a terminal — the count is the useful part past here, and the
/// configured-model check below it still names the one model that matters.
const MAX_LISTED_MODELS: usize = 20;

/// How many leftover files the paths block will name.
///
/// A machine that has been migrated a few times has a dozen `.bak` generations
/// per database; the total and the count are what a human acts on, and the tail
/// of the list is only ever more of the same decision.
const MAX_LISTED_ARTEFACTS: usize = 12;

/// Arguments to `doctor`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DoctorArgs {
    /// Report only this role, when the caller does not want all of them.
    ///
    /// Four roles on one gateway means four identical answers, and the usual
    /// question — "did I configure the director right" — is about one of them.
    pub role: Option<String>,
}

impl DoctorArgs {
    /// Parse `doctor`'s arguments (everything after the subcommand).
    ///
    /// Hand-rolled like every other command here: one optional flag does not
    /// justify an argument-parsing crate.
    pub fn parse(args: &[String]) -> Result<Self, AppError> {
        let mut parsed = DoctorArgs::default();
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--role" => {
                    let value = crate::value_after(args, i, "--role")?;
                    if parsed.role.is_some() {
                        return Err(AppError::Usage(
                            "doctor takes one --role; name a role once".to_owned(),
                        ));
                    }
                    parsed.role = Some(value);
                    i += 2;
                }
                other if other.starts_with('-') => {
                    return Err(AppError::Usage(format!(
                        "unknown option '{other}' for doctor (try --help)"
                    )))
                }
                other => {
                    // Almost always a role typed without its flag, and the fix is
                    // four characters longer than the mistake.
                    return Err(AppError::Usage(format!(
                        "unexpected argument '{other}' for doctor — it takes no positional \
                         arguments; to check one role, write --role {other}"
                    )));
                }
            }
        }
        Ok(parsed)
    }

    /// Whether this role belongs in the report.
    fn selects(&self, role: &Role) -> bool {
        match &self.role {
            None => true,
            Some(wanted) => wanted.eq_ignore_ascii_case(role.as_str()),
        }
    }
}

/// What one role's block concluded, so the summary can count it.
///
/// Six buckets because they are not interchangeable: an endpoint that refuses the
/// credential, an endpoint that has no listing route, and an endpoint that never
/// answered want three different fixes, and a report that merged them would be a
/// report you cannot act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    /// The endpoint answered the listing and the credential survived it.
    Probed,
    /// The endpoint refused the credential (401/403).
    Refused,
    /// The endpoint has no model-listing route — usable, just not verifiable.
    NoListing,
    /// No report at all: the request never returned, or the provider answered
    /// with a server error.
    Silent,
    /// This build links no network stack, so no request was made.
    NotProbed,
    /// The role is not registered, because it was never configured.
    Absent,
}

/// One role's text, plus the status the summary counts.
struct Block {
    text: String,
    status: Status,
}

/// Check every configured role endpoint and render the report.
///
/// Reads the same two sources [`crate::chat`] runs with — `env.conf` first, then
/// the process environment — through [`Settings::from_files`], which is what
/// keeps this command's view identical to the conversation's. The point of the
/// exercise is to report what the *running composition root* resolved; now that
/// the terminal and the window share one lookup, "what the file appears to say"
/// and "what the process uses" are the same question, and this prints the answer
/// with the source next to each value.
pub fn run(args: &DoctorArgs) -> Result<String, AppError> {
    let conf = config::EnvConf::load();
    let settings = Settings::from_lookup(&|name| conf.value(name));
    let hub = settings.build_hub()?;

    let mut out = String::new();
    if let Some(note) = build_note() {
        out.push_str(note);
    }
    out.push_str(&config_block(&conf));

    let mut statuses = Vec::new();
    for role in roles() {
        if !args.selects(&role) {
            continue;
        }
        let block = match hub.resolve(&role) {
            Ok(endpoint) => describe(&role, endpoint, &conf),
            Err(_) => absent(&role),
        };
        statuses.push(block.status);
        out.push_str(&block.text);
    }

    if statuses.is_empty() {
        let wanted = args.role.as_deref().unwrap_or_default();
        return Err(AppError::Usage(format!(
            "doctor knows no role '{wanted}'. This layer configures: {}",
            role_names(&hub)
        )));
    }

    out.push_str(&paths_block());
    out.push_str(&summary(&statuses));
    Ok(out)
}

/// The roles `doctor` reports, in report order.
///
/// Named here rather than read off the hub, because a role the hub never heard of
/// is exactly the case worth a line: an unconfigured director is a feature that
/// stopped running, and `Hub::roles()` cannot say so — it does not contain it.
/// The list mirrors what [`Settings::build_hub`] registers, and a test holds them
/// to each other.
fn roles() -> Vec<Role> {
    vec![Role::write(), Role::chat(), Role::director(), Role::state()]
}

/// Every role `doctor` knows, marked with the ones that are actually configured.
fn role_names(hub: &Hub) -> String {
    roles()
        .iter()
        .map(|role| {
            if hub.resolve(role).is_ok() {
                role.to_string()
            } else {
                format!("{role} (unconfigured)")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// One configured role: what was resolved, what supplied it, and what the
/// endpoint said about it.
///
/// The source sits **on each value's own line**, not once per role. An endpoint
/// and a model are set by two different names, and the ordinary configuration
/// splits them — a gateway exported in a shell profile, a model name typed into
/// the settings page. One "source" line under two values would then have to
/// claim something either true about the endpoint and false about the model, or
/// vague about both, and a report that is vague about which half it measured is
/// the failure this command exists to end.
fn describe(role: &Role, endpoint: &Endpoint, conf: &config::EnvConf) -> Block {
    let mut text = format!("{role}\n");
    text.push_str(&format!(
        "  endpoint    {} ({})\n",
        safe_url(endpoint.base_url()),
        source_of(conf, endpoint_var(role))
    ));
    text.push_str(&format!(
        "  model       {} ({})\n",
        endpoint.model(),
        source_of(conf, model_var(role))
    ));
    text.push_str(&format!("  timeout     {:?}\n", endpoint.timeout()));
    text.push_str(&format!("  key         {}\n", key_note(endpoint)));

    let (probe_text, status) = probe_lines(role, endpoint);
    text.push_str(&probe_text);

    Block { text, status }
}

/// The name that sets this role's endpoint.
fn endpoint_var(role: &Role) -> &'static str {
    match role.as_str() {
        "write" => config::ENV_WRITE_ENDPOINT,
        "chat" => config::ENV_CHAT_ENDPOINT,
        "director" => config::ENV_DIRECTOR_ENDPOINT,
        "state" => config::ENV_STATE_ENDPOINT,
        // `Hub::roles()` only ever holds the four above, and `describe` is
        // reached only for a role the hub resolved. A new role has to be added
        // to [`config`] too, so this arm is a mistake rather than a state.
        _ => config::ENV_CHAT_ENDPOINT,
    }
}

/// The name that sets this role's model.
fn model_var(role: &Role) -> &'static str {
    match role.as_str() {
        "write" => config::ENV_WRITE_MODEL,
        "chat" => config::ENV_CHAT_MODEL,
        "director" => config::ENV_DIRECTOR_MODEL,
        "state" => config::ENV_STATE_MODEL,
        _ => config::ENV_CHAT_MODEL,
    }
}

/// Which of the two ambient sources actually supplied one name.
///
/// Printed per role rather than once at the top, because the two are mixed in
/// practice: an endpoint saved in the interface and a model exported in a shell
/// profile is a configuration that works and reports itself as nonsense. With
/// the source on the line, the surprising half is the line you read.
fn source_of(conf: &config::EnvConf, name: &str) -> &'static str {
    if conf
        .entries()
        .iter()
        .any(|(key, value)| key == name && !value.trim().is_empty())
    {
        "env.conf"
    } else if std::env::var(name).is_ok_and(|value| !value.trim().is_empty()) {
        "process env"
    } else {
        "shipped default"
    }
}

/// The settings file this report was built from, and what it held.
///
/// A missing file is normal — a fresh install and a portable run that has never
/// opened the settings page have none — so this says "0 values" rather than
/// sounding like a fault. A file that exists but cannot be read is the one case
/// worth its own line: the settings the user saved are being ignored, and
/// without this they would have to guess that from role lines that look merely
/// wrong.
fn config_block(conf: &config::EnvConf) -> String {
    let mut out = String::from("config\n");
    match conf.location() {
        Some(path) => out.push_str(&format!("  {:<46}\n", path.display())),
        None => out.push_str("  (no config root)\n"),
    }
    if let Some(err) = conf.read_error() {
        out.push_str(&format!(
            "  unreadable: {err} — values saved in the interface are being ignored\n"
        ));
    }
    out.push_str(&format!(
        "  {} values, consulted before the process environment\n\n",
        conf.entries().len()
    ));
    out
}

/// What a role that was never configured costs the session.
///
/// Spelled out per role rather than as one generic "not registered", because the
/// fallback each one loses is different, and that is the part a user cannot infer
/// from an absent line.
fn absent(role: &Role) -> Block {
    let (endpoint_var, model_var, consequence) = match role.as_str() {
        "director" => (
            config::ENV_DIRECTOR_ENDPOINT,
            config::ENV_DIRECTOR_MODEL,
            "the round-robin rules layer is scheduling every turn",
        ),
        "state" => (
            config::ENV_STATE_ENDPOINT,
            config::ENV_STATE_MODEL,
            "state changes come only from /heal and /move",
        ),
        _ => {
            // `write` and `chat` are registered unconditionally by `build_hub`,
            // so this arm is reached only if a role were added there without
            // being added to [`roles`] — a mistake worth a sentence rather than a
            // silent line.
            return Block {
                text: format!("{role}  not registered\n"),
                status: Status::Absent,
            };
        }
    };

    let mut text = format!("{role}  (not configured)\n");
    text.push_str(&format!(
        "  both {endpoint_var} and {model_var} must be set; consequence: {consequence}\n"
    ));
    Block {
        text,
        status: Status::Absent,
    }
}

/// The key half of the block, from the endpoint alone.
///
/// The fingerprint is printed because "which key did it load" is the question a
/// misconfigured role always turns into. The key itself is never printed and
/// never reached: `SecretKey::expose` is crate-private in `dio_llm`, and this
/// layer does not work around that.
fn key_note(endpoint: &Endpoint) -> String {
    match endpoint.key_fingerprint() {
        Some(fingerprint) => format!("present, fingerprint {fingerprint}"),
        None => "none loaded — the endpoint is asked without a credential".to_owned(),
    }
}

/// Ask the endpoint, and render whatever came back.
///
/// The two builds share the renderer and differ only in what they can hand it, so
/// an offline report is the same shape as a networked one rather than a different
/// program's output.
#[cfg(feature = "llm-http")]
fn probe_lines(role: &Role, endpoint: &Endpoint) -> (String, Status) {
    use dio_llm::WriteModelError;

    match dio_llm::hub::probe::probe_endpoint(endpoint) {
        Ok(report) => listing(role, endpoint, &report),
        Err(err) => {
            // The strings inside these variants are user-safe by contract — this
            // endpoint's URL is never among them — and `Display`'s `write model`
            // prefix would describe the wrong thing here, so the reason is taken
            // from the variant rather than formatted from the whole error.
            let reason = match err {
                WriteModelError::Transport(message) => message,
                WriteModelError::Rejected {
                    status: Some(code), ..
                } => format!("HTTP {code}"),
                WriteModelError::Rejected {
                    message,
                    status: None,
                } => message,
                other => other.to_string(),
            };
            (
                format!("  probe       did not answer: {reason}\n"),
                Status::Silent,
            )
        }
    }
}

#[cfg(not(feature = "llm-http"))]
fn probe_lines(role: &Role, endpoint: &Endpoint) -> (String, Status) {
    // The same renderer, fed the only report this build can produce: an endpoint
    // nothing in here is able to describe. `Status::NotProbed` rather than the
    // `NoListing` the report would give, because the reason it is unknown is the
    // build, not the endpoint.
    let report = ProbeReport::unsupported("this build has no network stack (llm-http is off)");
    let (text, _) = listing(role, endpoint, &report);
    (text, Status::NotProbed)
}

/// What the endpoint's self-description added to the block, and what it meant.
fn listing(role: &Role, endpoint: &Endpoint, report: &ProbeReport) -> (String, Status) {
    let status = status_of(report);
    let mut out = format!("  credential  {}\n", verdict(role, report));

    if let Some(reason) = &report.unsupported {
        out.push_str(&format!("  models      not listed — {reason}\n"));
        // Said out loud because "no models" reads like a failure to most people,
        // and an endpoint that cannot describe itself is still a usable one.
        out.push_str("  note        it may work anyway; nothing about it was verified\n");
        return (out, status);
    }

    let models = &report.record.models;
    out.push_str(&format!("  models      {}\n", model_names(models)));

    // No `configured` line when the list is empty: "not in the list" would be a
    // statement about an endpoint that advertised nothing, and the empty list is
    // already on the line above.
    if !models.is_empty() {
        out.push_str(&format!(
            "  configured  {}\n",
            is_offered(endpoint.model(), models)
        ));
    }
    out.push_str(&format!(
        "  context     {}\n",
        context_windows(endpoint.model(), &report.record)
    ));
    (out, status)
}

/// The credential verdict, in the caller's terms.
fn verdict(role: &Role, report: &ProbeReport) -> String {
    if report.unsupported.is_some() {
        // A 404 is answered before the endpoint looks at anything, so the
        // `NotRequired` carried by `ProbeReport::unsupported` is not a statement
        // about auth. Reporting it as one would be the single way this command can
        // be wrong in the direction that matters.
        return "not established — the listing was refused before auth was decided".to_owned();
    }
    match report.credential {
        CredentialCheck::Accepted => "accepted".to_owned(),
        CredentialCheck::Rejected => format!(
            "REJECTED — replace this role's credential ({})",
            EnvKeyStore::var_name(role)
        ),
        CredentialCheck::NotRequired => {
            "not needed — no credential was presented and the endpoint did not ask".to_owned()
        }
    }
}

/// The advertised model list, capped at [`MAX_LISTED_MODELS`] names.
fn model_names(models: &[String]) -> String {
    if models.is_empty() {
        return "0 — the endpoint advertised no models".to_owned();
    }
    if models.len() > MAX_LISTED_MODELS {
        return format!(
            "{} (names suppressed above {MAX_LISTED_MODELS})",
            models.len()
        );
    }
    format!("{}: {}", models.len(), models.join(", "))
}

/// Whether the model this role is configured with actually exists here.
fn is_offered(model: &str, models: &[String]) -> String {
    if models.iter().any(|m| m == model) {
        format!("\"{model}\" is offered by this endpoint")
    } else {
        format!("\"{model}\" is NOT in this endpoint's list — a request naming it will fail")
    }
}

/// The context windows the endpoint volunteered.
///
/// The configured model's own window is the one worth a line; the rest is a
/// count, because a hundred models with windows is a hundred lines of nothing. An
/// empty result is the normal case and is said as the normal case.
fn context_windows(model: &str, record: &ProbeRecord) -> String {
    let own = record.limit_for(model);
    match own.tokens() {
        Some(tokens) => format!("{tokens} tokens for \"{model}\" ({})", source(own.source())),
        None if record.context_windows.is_empty() => {
            "none volunteered — /v1/models does not carry them".to_owned()
        }
        None => {
            let others = record
                .context_windows
                .keys()
                .filter(|id| id.as_str() != model)
                .count();
            format!("none for \"{model}\"; {others} other model(s) did volunteer one")
        }
    }
}

/// Where a discovered window came from.
fn source(limit_source: Option<LimitSource>) -> &'static str {
    match limit_source {
        Some(LimitSource::Probed) => "advertised by the endpoint",
        Some(LimitSource::LearnedFromError) => "learned from a rejection message",
        // A probe of a live endpoint cannot produce this one; handled so the
        // sentence stays true if a cache merge is ever added here.
        Some(LimitSource::UserConfig) => "configured by you",
        None => "unknown",
    }
}

/// One line, per bucket, of what the whole run concluded.
///
/// Without it, four blocks of prose read as "all clear". The counts are the part
/// a user scans, and the last buckets are the reason the summary exists: a report
/// in which nothing was probed must not look like a clean bill of health.
fn summary(statuses: &[Status]) -> String {
    let buckets = [
        (Status::Probed, "probed"),
        (Status::Refused, "refused the credential"),
        (Status::NoListing, "cannot list models"),
        (Status::Silent, "did not answer"),
        (Status::NotProbed, "not probed"),
        (Status::Absent, "not configured"),
    ];
    let parts: Vec<String> = buckets
        .iter()
        .filter_map(|(status, label)| {
            let count = statuses.iter().filter(|s| *s == status).count();
            (count > 0).then(|| format!("{count} {label}"))
        })
        .collect();
    format!("summary:    {}\n", parts.join(", "))
}

/// The filesystem half of the report.
///
/// # Why a probe command prints paths
///
/// A misconfigured endpoint fails loudly on the next request. A misresolved root
/// fails as amnesia: the process opens a different, empty world, reports that
/// world as the user's, and nothing anywhere says a lookup happened. Until one
/// resolver owned this answer, four call sites gave four different ones — so the
/// block prints the rule that fired next to the root, not only the root. "this is
/// your data directory because `$HOME/.diorama` already existed" is the sentence
/// that explains why the XDG layout was not adopted, and it is not derivable from
/// the path alone.
///
/// Three of the rules now print a reason that is a fact about the disk rather than
/// about a variable, and each of them is the one a user needs in front of them: a
/// portable package's root ("this whole install lives beside the executable"), a
/// flat root adopted for config ("`DIORAMA_HOME` already holds your keys, so this is
/// where the settings page reads them"), and its opposite — config resolved to XDG
/// *despite* `DIORAMA_HOME` being set, because the named root holds no keys yet. The
/// first two rows say the layout is deliberate; that pair is the difference between
/// "my keys moved" and "I have not copied them in yet".
///
/// # Read-only, and says so on its own line
///
/// The second half lists what the retired layouts left in the legacy directory.
/// Those are **candidates**: a six-month-old `memory.db.bak-*` may be the only
/// copy of a purged world, and nothing in this command is allowed to decide that.
/// It stats files and writes none — deleting is the owner's judgement, made with
/// the sizes in front of them.
fn paths_block() -> String {
    // One resolution pass for all three rows, so a category missing from the list
    // is missing because it genuinely has no root — not because the environment
    // changed between two reads of it.
    paths_report(&paths::describe(), &stale_lines())
}

/// The report, from a root list and a leftovers section someone else produced.
///
/// Split from [`paths_block`] so a test can hand it any three roots rather than
/// whatever machine it happens to be running on.
fn paths_report(roots: &[(Category, PathBuf, &'static str)], leftovers: &str) -> String {
    let mut out = String::from("paths\n");
    for category in [Category::Config, Category::Data, Category::Cache] {
        let label = category.label();
        match roots.iter().find(|(c, ..)| *c == category) {
            Some((_, root, rule)) => out.push_str(&format!(
                "  {label:<7}  {:<46}  by {rule}\n",
                root.display()
            )),
            None => out.push_str(&format!(
                "  {label:<7}  {}\n",
                paths::PathError::NoRoot(category)
            )),
        }
    }
    out.push_str(leftovers);
    out.push('\n');
    out
}

/// What the retired layouts still hold in the legacy directory.
fn stale_lines() -> String {
    match paths::legacy_data_dir() {
        Some(dir) => {
            // The two are the same directory on the common machine, and the report
            // has to say so: an owner who reads "leftovers in ~/.diorama" and then
            // removes it would be deleting the world they use, not the debris
            // around it.
            let live_is_legacy = paths::data_dir().is_ok_and(|root| root == dir);
            stale_report(&dir, live_is_legacy)
        }
        None => String::from(
            "  legacy directory: none to inspect — this process established no $HOME\n",
        ),
    }
}

/// The leftover report for one directory, largest file first.
fn stale_report(dir: &Path, live_is_legacy: bool) -> String {
    let mut out = format!(
        "\n  leftovers in {} — reported only; this command deletes and moves nothing\n",
        dir.display()
    );
    if live_is_legacy {
        out.push_str(
            "  (this IS the data root in use, so these files sit beside the live store, not away from it)\n",
        );
    }
    if !dir.is_dir() {
        out.push_str("    there is no such directory here\n");
        return out;
    }
    let candidates = stale_candidates(dir);
    if candidates.is_empty() {
        out.push_str(
            "    nothing: no entry here carries a leftover marker (.bak, a retired queue name)\n",
        );
        return out;
    }
    for candidate in candidates.iter().take(MAX_LISTED_ARTEFACTS) {
        out.push_str(&format!(
            "    {:<46} {:>9}   {}\n",
            candidate.file_name(),
            human_size(candidate.size),
            candidate.why
        ));
    }
    let hidden = candidates.len().saturating_sub(MAX_LISTED_ARTEFACTS);
    if hidden > 0 {
        out.push_str(&format!("    ... and {hidden} more of the same kind\n"));
    }
    let total = candidates.iter().map(|c| c.size).sum();
    out.push_str(&format!(
        "    {} candidate(s), {} in total\n",
        candidates.len(),
        human_size(total)
    ));
    out
}

/// One entry worth the owner's judgement, and why it is on the list.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    path: PathBuf,
    size: u64,
    why: &'static str,
}

impl Candidate {
    fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }
}

/// The leftover entries in `dir`, largest first.
///
/// Read-only by construction: the directory is listed, its entries stat'ed and a
/// snapshot's subdirectory listed in turn, and no file is ever opened. Split out
/// from [`stale_lines`] so a test can point it at a `tempfile` directory instead of
/// the machine running the test.
fn stale_candidates(dir: &Path) -> Vec<Candidate> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            let why = stale_reason(name)?;
            let meta = entry.metadata().ok()?;
            let size = if meta.is_file() {
                meta.len()
            } else if meta.is_dir() && why == BACKUP_REASON {
                // A snapshot of `cards/` is a directory, not a file, and it is the
                // same one decision the owner makes. Its size is the tree's size.
                tree_size(&path)
            } else {
                // The current layout's directories (`cards`, `<stem>.jobs`) are not
                // leftovers, and a loose `-shm`/`-wal` rides with the file beside it.
                return None;
            };
            Some(Candidate { path, size, why })
        })
        .collect::<Vec<_>>();
    found.sort_by(|a, b| {
        b.size
            .cmp(&a.size)
            .then_with(|| a.path.file_name().cmp(&b.path.file_name()))
    });
    found
}

/// Why a `.bak` entry is on the list. Doubles as the gate that lets a *directory*
/// through: a snapshot of `cards/` is a directory, and no live directory matches.
const BACKUP_REASON: &str = "backup copy; the live file is the one without the marker";

/// Why this name is a leftover — or `None` that it is one the layout uses.
///
/// A `.bak` marker is unambiguous: the live file is the one without it, so a
/// backup is either insurance the owner kept on purpose or the debris of a
/// migration that finished, and only they know which.
///
/// The two queue shapes are layout history rather than guesswork. Before #53 every
/// world's jobs shared one database named `<store-stem>.jobs.db`; the per-world
/// layout replaced it with `<store-stem>.jobs/<session>.db`, so a loose `.jobs.db`
/// file at the top level is opened by nothing. `background_jobs.db` is older still:
/// the standalone worker's default before its queue moved beside the store.
fn stale_reason(name: &str) -> Option<&'static str> {
    if name.ends_with("-shm") || name.ends_with("-wal") {
        // SQLite sidecars of whatever they are named after, including of the live
        // store: their owner is the file next to them, not this list.
        return None;
    }
    if name.contains(".bak") {
        return Some(BACKUP_REASON);
    }
    if name.ends_with(".jobs.db") {
        return Some("queue from before #53's per-world layout");
    }
    if name == "background_jobs.db" {
        return Some("queue from the retired standalone-worker default");
    }
    None
}

/// Bytes below `dir`, summed from its files.
///
/// Symlinks are measured, never followed: a data directory that linked back into
/// itself would otherwise turn a read-only report into a recursion.
fn tree_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let meta = std::fs::symlink_metadata(entry.path()).ok()?;
            Some(if meta.is_dir() {
                tree_size(&entry.path())
            } else {
                meta.len()
            })
        })
        .sum()
}

/// A byte count a human can compare.
///
/// The sizes are the whole point of the list — "is this worth my time" is not
/// answerable from `3391488` — and units are binary because these are files on a
/// disk, not packets on a wire.
fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        return format!("{bytes} {}", UNITS[unit]);
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// How a status falls out of a report.
fn status_of(report: &ProbeReport) -> Status {
    if report.unsupported.is_some() {
        Status::NoListing
    } else if report.credential == CredentialCheck::Rejected {
        Status::Refused
    } else {
        Status::Probed
    }
}

/// The base URL with anything after `?` or `#` removed.
///
/// The path stays, because a user needs to see `/v1` versus `/v13` to spot the
/// misconfiguration. The query does not, because that is where a key can sit in a
/// URL that otherwise works.
fn safe_url(base_url: &str) -> &str {
    let cut = base_url.find(['?', '#']).unwrap_or(base_url.len());
    &base_url[..cut]
}

#[cfg(feature = "llm-http")]
fn build_note() -> Option<&'static str> {
    None
}

/// The header that keeps an offline build from reading as a clean report.
///
/// Not an `Err`: refusing to print the per-role lines would throw away the half of
/// this command that needs no socket, which is precisely the half that catches a
/// mistyped env var. `summary` repeats it as a count, so nobody has to read the
/// paragraph to learn that nothing was established.
#[cfg(not(feature = "llm-http"))]
fn build_note() -> Option<&'static str> {
    Some(
        "this build has no network stack, so no endpoint below was probed — rebuild with\n\
         `--features llm-http` to ask them. What is printed is what this process resolved,\n\
         which is still the useful half when a role is misconfigured.\n\n",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_llm::hub::probe::parse_models_response;

    /// A report for an endpoint that advertised exactly these models.
    fn answer(body: &str, credential: CredentialCheck) -> ProbeReport {
        ProbeReport {
            credential,
            record: parse_models_response(body),
            unsupported: None,
        }
    }

    fn endpoint(base_url: &str, model: &str) -> Endpoint {
        Endpoint::new(base_url, model)
    }

    fn line_items(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// The body of `listing` without the pair it returns.
    fn rendered(role: &Role, endpoint: &Endpoint, report: &ProbeReport) -> String {
        listing(role, endpoint, report).0
    }

    #[test]
    fn a_listing_becomes_models_a_verdict_and_a_window() {
        let report = answer(
            r#"{"data":[{"id":"qwen3:8b","max_model_len":32768},{"id":"phi4"}]}"#,
            CredentialCheck::Accepted,
        );
        let text = rendered(
            &Role::chat(),
            &endpoint("http://127.0.0.1:11434/v1", "qwen3:8b"),
            &report,
        );
        assert!(text.contains("credential  accepted"), "{text}");
        assert!(text.contains("2: qwen3:8b, phi4"), "{text}");
        assert!(text.contains("32768 tokens"), "{text}");
        assert!(text.contains("is offered by this endpoint"), "{text}");
        assert_eq!(status_of(&report), Status::Probed);
    }

    #[test]
    fn a_model_the_endpoint_does_not_have_is_named_as_the_failure_it_is() {
        // The whole reason this command exists: reachable host, good key, and
        // every request refused because the configured name is not the provider's.
        let report = answer(r#"{"data":[{"id":"phi4"}]}"#, CredentialCheck::Accepted);
        let text = rendered(
            &Role::write(),
            &endpoint("http://x/v1", "qwen3:8b"),
            &report,
        );
        assert!(text.contains("NOT in this endpoint's list"), "{text}");
    }

    #[test]
    fn a_missing_listing_route_is_a_sentence_and_not_a_credential_verdict() {
        let report = ProbeReport::unsupported("endpoint has no model listing route (HTTP 404)");
        let text = rendered(&Role::chat(), &endpoint("http://x/v1", "m"), &report);
        assert!(text.contains("not listed"), "{text}");
        assert!(text.contains("HTTP 404"), "{text}");
        // A 404 says nothing about auth, and "accepted" would be the wrong thing
        // to be the one line a user acts on.
        assert!(!text.contains("accepted"), "{text}");
        assert!(text.contains("not established"), "{text}");
        assert_eq!(status_of(&report), Status::NoListing);
    }

    #[test]
    fn a_refused_credential_names_where_to_replace_it() {
        let report = answer(r#"{"data":[]}"#, CredentialCheck::Rejected);
        let text = rendered(&Role::chat(), &endpoint("http://x/v1", "m"), &report);
        assert!(text.contains("REJECTED"), "{text}");
        assert!(text.contains("DIORAMA_KEY_CHAT"), "{text}");
        assert_eq!(status_of(&report), Status::Refused);
    }

    #[test]
    fn an_empty_advertised_list_does_not_become_a_missing_model() {
        let text = rendered(
            &Role::chat(),
            &endpoint("http://x/v1", "m"),
            &answer(r#"{"data":[]}"#, CredentialCheck::NotRequired),
        );
        assert!(text.contains("no models"), "{text}");
        assert!(!text.contains("NOT in this endpoint's list"), "{text}");
    }

    #[test]
    fn a_long_list_gives_the_count_rather_than_the_page() {
        let body = format!(
            "{{\"data\":[{}]}}",
            (0..40)
                .map(|i| format!("{{\"id\":\"m{i}\"}}"))
                .collect::<Vec<_>>()
                .join(",")
        );
        let text = model_names(&parse_models_response(&body).models);
        assert!(text.starts_with("40"), "{text}");
        assert!(text.contains("suppressed"), "{text}");
        assert!(!text.contains("m39"), "{text}");
    }

    #[test]
    fn a_volunteered_window_is_attributed_and_a_silent_one_said_as_normal() {
        let record =
            parse_models_response(r#"{"data":[{"id":"a","context_length":8192},{"id":"b"}]}"#);

        let with = context_windows("a", &record);
        assert!(with.contains("8192 tokens"), "{with}");
        assert!(with.contains("advertised by the endpoint"), "{with}");

        let without = context_windows("b", &record);
        assert!(without.contains("1 other model(s)"), "{without}");

        let nothing = context_windows("b", &ProbeRecord::default());
        assert!(nothing.contains("none volunteered"), "{nothing}");
    }

    #[test]
    fn the_plaintext_of_a_credential_never_appears_in_a_block() {
        const SECRET: &str = "sk-never-print-this-0f3a9c";
        let ep = endpoint("http://127.0.0.1:11434/v1", "qwen3:8b")
            .with_key(dio_llm::hub::SecretKey::new(SECRET));
        let block = describe(
            &Role::chat(),
            &ep,
            &config::EnvConf::from_entries(Vec::new()),
        );
        assert!(!block.text.contains(SECRET), "{}", block.text);
        // The prefix is not printed either — the digest is the only trace.
        assert!(!block.text.contains("sk-never"), "{}", block.text);
        assert!(
            block
                .text
                .contains(&ep.key_fingerprint().expect("a key is attached")),
            "{}",
            block.text
        );
    }

    #[test]
    fn a_query_string_cannot_ride_out_of_the_command_in_a_url() {
        // A gateway whose credential lives in the query string is a working
        // configuration, so the URL is printable only with that part cut off.
        assert_eq!(
            safe_url("https://gw.example.com/v1?api_key=sk-secret"),
            "https://gw.example.com/v1"
        );
        assert_eq!(
            safe_url("https://gw.example.com/v1"),
            "https://gw.example.com/v1"
        );
        assert_eq!(
            safe_url("https://gw.example.com/v1#frag"),
            "https://gw.example.com/v1"
        );
    }

    #[test]
    fn an_unconfigured_role_says_what_it_stopped_doing() {
        let director = absent(&Role::director());
        assert_eq!(director.status, Status::Absent);
        assert!(
            director.text.contains("DIORAMA_DIRECTOR_ENDPOINT"),
            "{}",
            director.text
        );
        assert!(director.text.contains("round-robin"), "{}", director.text);

        let state = absent(&Role::state());
        assert!(state.text.contains("DIORAMA_STATE_MODEL"), "{}", state.text);
        assert!(state.text.contains("/heal"), "{}", state.text);
    }

    #[test]
    fn the_summary_counts_what_was_and_was_not_established() {
        let text = summary(&[
            Status::Probed,
            Status::Refused,
            Status::NotProbed,
            Status::Absent,
        ]);
        assert!(text.contains("1 probed"), "{text}");
        assert!(text.contains("1 refused the credential"), "{text}");
        assert!(text.contains("1 not probed"), "{text}");
        assert!(text.contains("1 not configured"), "{text}");
        // A bucket nobody hit is not printed as a zero.
        assert!(!text.contains("cannot list models"), "{text}");
    }

    #[test]
    fn doctor_takes_one_optional_role_and_nothing_else() {
        let args = DoctorArgs::parse(&line_items(&["--role", "director"])).unwrap();
        assert_eq!(args.role.as_deref(), Some("director"));
        assert!(args.selects(&Role::director()));
        assert!(!args.selects(&Role::chat()));

        assert!(DoctorArgs::default().selects(&Role::state()));
    }

    #[test]
    fn the_role_flag_ignores_case_because_roles_are_typed_by_hand() {
        let args = DoctorArgs::parse(&line_items(&["--role", "CHAT"])).unwrap();
        assert!(args.selects(&Role::chat()));
    }

    #[test]
    fn an_unknown_flag_is_a_usage_error_naming_the_command() {
        let err = DoctorArgs::parse(&line_items(&["--roll", "chat"])).unwrap_err();
        assert!(err.to_string().contains("unknown option"), "{err}");
    }

    #[test]
    fn a_bare_role_name_is_corrected_rather_than_rejected() {
        let err = DoctorArgs::parse(&line_items(&["chat"])).unwrap_err();
        assert!(err.to_string().contains("--role chat"), "{err}");
    }

    #[test]
    fn a_repeated_role_is_refused() {
        let err =
            DoctorArgs::parse(&line_items(&["--role", "chat", "--role", "write"])).unwrap_err();
        assert!(err.to_string().contains("one --role"), "{err}");
    }

    #[test]
    fn a_missing_role_value_is_a_usage_error() {
        let err = DoctorArgs::parse(&line_items(&["--role"])).unwrap_err();
        assert!(err.to_string().contains("missing value"), "{err}");
    }

    #[test]
    fn the_reported_roles_are_the_ones_the_hub_can_register() {
        // `build_hub` registers write and chat always, director and state on
        // demand. `roles()` must not drift ahead of or behind that, or a role gets
        // a line no configuration can fill.
        let hub = Settings::default().build_hub().expect("offline build");
        assert_eq!(roles().len(), 4);
        for role in roles() {
            match (role.as_str(), hub.resolve(&role).is_ok()) {
                ("write", true) | ("chat", true) | ("director", false) | ("state", false) => {}
                (name, configured) => panic!("{name} configured={configured}"),
            }
        }
    }

    /// The command lives on the dispatch path, which is what keeps `dio_cli` a
    /// shell. Gated to the offline build: in the other one this would dial the
    /// default local gateway, and a unit test is not the place for a request.
    #[cfg(not(feature = "llm-http"))]
    #[test]
    fn dispatch_reaches_doctor_and_says_nothing_was_probed() {
        let out =
            crate::dispatch(&line_items(&["doctor", "--role", "chat"])).expect("runs offline");
        assert!(out.contains("chat\n"), "{out}");
        assert!(out.contains("model       "), "{out}");
        assert!(out.contains("not established"), "{out}");
        assert!(out.contains("no network stack"), "{out}");
        assert!(out.contains("1 not probed"), "{out}");
        // One block only, because the flag said so.
        assert!(!out.contains("\nwrite\n"), "{out}");
    }

    #[cfg(not(feature = "llm-http"))]
    #[test]
    fn an_offline_block_is_counted_rather_than_passing_as_probed() {
        let block = describe(
            &Role::write(),
            &endpoint("http://127.0.0.1:1/v1", "m"),
            &config::EnvConf::from_entries(Vec::new()),
        );
        assert_eq!(block.status, Status::NotProbed, "{}", block.text);
        assert!(block.text.contains("llm-http is off"), "{}", block.text);
    }

    #[cfg(feature = "llm-http")]
    #[test]
    fn the_networked_build_does_not_claim_it_cannot_probe() {
        assert!(build_note().is_none());
    }

    /// Loopback only, and nothing listens on port 1, so this is a refused
    /// connection rather than egress. The point is that a dead endpoint is counted
    /// as "did not answer" — never as a probe that passed.
    #[cfg(feature = "llm-http")]
    #[test]
    fn an_endpoint_that_never_answers_is_not_reported_as_probed() {
        let block = describe(
            &Role::write(),
            &endpoint("http://127.0.0.1:1/v1", "m"),
            &config::EnvConf::from_entries(Vec::new()),
        );
        assert_eq!(block.status, Status::Silent, "{}", block.text);
        assert!(block.text.contains("did not answer"), "{}", block.text);
    }

    /// The three roots, each with the rule that chose it.
    ///
    /// The rule is the point of the row: `~/.diorama` and
    /// `$XDG_DATA_HOME/diorama` are both plausible-looking paths, and only the
    /// rule says which of them an owner can delete without losing their world.
    #[test]
    fn every_root_row_names_the_rule_that_chose_it() {
        let roots = vec![
            (
                Category::Config,
                PathBuf::from("/home/tester/.config/diorama"),
                "$HOME/.config",
            ),
            (
                Category::Data,
                PathBuf::from("/home/tester/.diorama"),
                "$HOME/.diorama still holds assets",
            ),
        ];
        let report = paths_report(&roots, "");
        assert!(
            report.contains("/home/tester/.config/diorama") && report.contains("by $HOME/.config"),
            "{report}"
        );
        assert!(
            report.contains("by $HOME/.diorama still holds assets"),
            "the data row must say why the legacy directory was chosen:\n{report}"
        );
        // Cache was not in the list, so its row prints what would produce a root
        // rather than inventing a path this machine never resolved.
        assert!(report.contains("XDG_CACHE_HOME"), "{report}");
    }

    #[test]
    fn a_root_with_no_home_to_build_it_from_says_which_variable_would_help() {
        let report = paths_report(&[], "");
        for knob in ["XDG_CONFIG_HOME", "DIORAMA_HOME", "XDG_CACHE_HOME"] {
            assert!(report.contains(knob), "missing {knob}:\n{report}");
        }
        assert!(!report.contains(" by "), "{report}");
    }

    /// A leftover list is a decision the owner makes, not one this command makes.
    #[test]
    fn the_leftovers_are_labelled_as_not_this_commands_to_delete() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("memory.db.bak-yesterday"), "x").expect("write");

        let report = stale_report(dir.path(), false);
        assert!(report.contains("deletes and moves nothing"), "{report}");
        assert!(report.contains("memory.db.bak-yesterday"), "{report}");
        assert!(
            !report.contains("IS the data root in use"),
            "a directory that is not the live root must not claim to be:\n{report}"
        );
    }

    #[test]
    fn a_legacy_directory_that_is_the_live_root_says_so() {
        // The common case: the legacy-directory rule picked `~/.diorama`, so its
        // `.bak` files sit beside the store the app is using right now. Without this line the
        // report reads as though the whole directory were debris.
        let dir = tempfile::tempdir().expect("tempdir");
        let report = stale_report(dir.path(), true);
        assert!(report.contains("IS the data root in use"), "{report}");
    }

    #[test]
    fn a_directory_that_is_not_there_is_reported_as_absent_rather_than_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("never-existed");
        let report = stale_report(&missing, false);
        assert!(report.contains("no such directory"), "{report}");
    }

    /// What counts as a leftover, and what does not.
    ///
    /// The live store, the live card library and the per-world queue directory are
    /// the current layout and must never appear here; a backup's `-shm`/`-wal`
    /// sidecars belong to the backup and would otherwise be counted as three files
    /// instead of one decision. A `.bak` card library is a directory, so the
    /// directory case has to be in the list or the largest snapshot goes unreported.
    #[test]
    fn the_live_layout_is_never_a_cleanup_candidate() {
        let dir = tempfile::tempdir().expect("tempdir");
        let write = |name: &str, bytes: usize| {
            std::fs::write(dir.path().join(name), "x".repeat(bytes)).expect("write");
        };
        write("memory.db", 4096);
        std::fs::create_dir_all(dir.path().join("memory.jobs")).expect("jobs dir");
        std::fs::write(dir.path().join("memory.jobs/session_00000001.db"), "x")
            .expect("live queue");
        std::fs::create_dir_all(dir.path().join("cards")).expect("cards dir");
        std::fs::write(dir.path().join("cards/hero.json"), "x".repeat(9000)).expect("live card");
        write("memory.db.bak-20261018", 2048);
        write("memory.db.bak-20261018-wal", 1024);
        std::fs::create_dir_all(dir.path().join("cards.bak-20261018")).expect("snapshot dir");
        std::fs::write(
            dir.path().join("cards.bak-20261018/hero.json"),
            "x".repeat(1024),
        )
        .expect("snapshot card");
        std::fs::write(
            dir.path().join("cards.bak-20261018/scene.json"),
            "x".repeat(512),
        )
        .expect("snapshot card 2");
        write("memory.jobs.db", 512);
        write("background_jobs.db", 256);

        let found = stale_candidates(dir.path());
        let names = found.iter().map(|c| c.file_name()).collect::<Vec<_>>();
        assert_eq!(
            names,
            vec![
                "memory.db.bak-20261018",
                "cards.bak-20261018",
                "memory.jobs.db",
                "background_jobs.db",
            ],
            "largest first, and nothing the current layout writes"
        );
        let snapshot = found
            .iter()
            .find(|c| c.file_name() == "cards.bak-20261018")
            .expect("snapshot dir is on the list");
        assert_eq!(
            snapshot.size, 1536,
            "a directory is priced by what is inside it, not by its own inode"
        );
    }

    #[test]
    fn sizes_are_printed_in_units_a_human_can_act_on() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(2048), "2.0 KiB");
        assert_eq!(human_size(3_391_488), "3.2 MiB");
        assert_eq!(human_size(5 * 1024 * 1024 * 1024), "5.0 GiB");
    }

    /// The paths block is part of the report a user reads to decide what to trust,
    /// so it has to be on the dispatch path — and it must not need an endpoint.
    #[cfg(not(feature = "llm-http"))]
    #[test]
    fn the_offline_report_still_prints_the_resolved_roots() {
        let out =
            crate::dispatch(&line_items(&["doctor", "--role", "chat"])).expect("runs offline");
        assert!(out.contains("paths"), "{out}");
        // Which half appears depends on whether this machine has a home at all;
        // what must never happen is a report that says nothing about paths.
        assert!(
            out.contains("leftovers in") || out.contains("no $HOME"),
            "{out}"
        );
    }

    /// Each value prints the source that supplied *it*, not the one that
    /// supplied its neighbour.
    ///
    /// The live case that found this: an `env.conf` holding only
    /// `DIORAMA_CHAT_MODEL` printed `model proof-chat-model` two lines above
    /// `source shipped default`, because the single source line was asked about
    /// the endpoint name. A report contradicting itself at that distance is the
    /// failure mode this command exists to end, and the ordinary configuration
    /// produces it — a gateway exported in a shell profile, a model typed into
    /// the settings page.
    #[test]
    fn each_value_reports_the_source_that_supplied_it() {
        let conf = config::EnvConf::from_entries(vec![(
            config::ENV_CHAT_MODEL.to_owned(),
            "proof-chat-model".to_owned(),
        )]);
        let block = describe(
            &Role::chat(),
            &endpoint("http://127.0.0.1:11434/v1", "proof-chat-model"),
            &conf,
        );
        assert!(
            block
                .text
                .contains("model       proof-chat-model (env.conf)"),
            "{}",
            block.text
        );
        // The endpoint name is nowhere in the file, so the file gets no credit
        // for it — whatever the process environment happens to hold.
        assert!(
            !block
                .text
                .contains("endpoint    http://127.0.0.1:11434/v1 (env.conf)"),
            "{}",
            block.text
        );

        // The mirror image: an endpoint saved by the interface, a model that was
        // not, must not put the file's name on the model's line either.
        let conf = config::EnvConf::from_entries(vec![(
            config::ENV_CHAT_ENDPOINT.to_owned(),
            "https://gateway.example/v1".to_owned(),
        )]);
        let block = describe(
            &Role::chat(),
            &endpoint("https://gateway.example/v1", "m"),
            &conf,
        );
        assert!(
            block
                .text
                .contains("endpoint    https://gateway.example/v1 (env.conf)"),
            "{}",
            block.text
        );
        assert!(
            !block.text.contains("model       m (env.conf)"),
            "{}",
            block.text
        );
    }

    /// The file the report was built from is named in the report.
    ///
    /// A blank line for "no `env.conf`" would be indistinguishable from a file
    /// that exists and holds nothing useful, and the two have different fixes.
    #[test]
    fn the_config_block_names_the_file_and_counts_what_it_held() {
        let conf = config::EnvConf::from_entries(vec![(
            config::ENV_CHAT_MODEL.to_owned(),
            "m".to_owned(),
        )]);
        let block = config_block(&conf);
        assert!(block.starts_with("config\n"), "{block}");
        assert!(block.contains("1 value"), "{block}");
        assert!(
            block.contains("consulted before the process environment"),
            "{block}"
        );
    }
}
