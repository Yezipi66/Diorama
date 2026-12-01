//! The endpoint registry: one record per gateway, instead of the same URL
//! typed into five lanes.
//!
//! # What this is for
//!
//! `Settings` carries a base URL, a model name and a timeout *per role*. That
//! is the right shape for the runtime and the wrong shape for a human: two
//! providers means the same URL in all five lanes, and moving a gateway means
//! editing five boxes. This module holds the other shape — a list of
//! endpoints, each with a name, a URL, its own credential and the models it
//! offers — and the settings page edits *this*.
//!
//! # Why it is a file and not a `Settings` field
//!
//! Every `Settings` field is one line in `env.conf`; the number of endpoints is
//! the user's to decide. Encoding a list into a shell-env line would mean
//! inventing a format and taking on its escaping bugs, for a file that only the
//! interface writes.
//!
//! # Why JSON, when `keys.toml` and `env.conf` are not
//!
//! Those two are hand-edited, so they are TOML and shell-env — the formats a
//! person expects to type. This one is machine-managed: nothing but the settings
//! page writes it. JSON is what `serde_json` already parses here, and it escapes
//! quotes, backslashes and newlines for free — all three can appear in a URL or
//! a credential, and a hand-rolled writer would be the thing that corrupts the
//! file the moment somebody pastes one.
//!
//! # The registry does not run anything
//!
//! What reaches the conversation is still `env.conf`'s five URLs and models plus
//! `keys.toml`'s five credentials — the path the tests already pin. Saving an
//! endpoint *projects* it onto the lanes bound to it (`project` below), so "one
//! URL typed once" is an editing convenience rather than a second runtime
//! configuration. A gateway that resolves here but not there is a bug in one
//! `apply`, not a divergence between two engines.
//!
//! That also keeps this module free of the "which lane uses which endpoint"
//! question: a lane is bound to an endpoint by its base URL. With one credential
//! per endpoint (the owner's decision, 2026-12-01) two endpoints never share a
//! URL, so the binding is unambiguous without a new field in `env.conf`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use dio_core::paths;

/// The file's name inside the config root.
///
/// Beside `env.conf` and `keys.toml`, from the same `dio_core::paths` answer, so
/// a portable run and a normal install both find the one this process wrote.
pub const FILE: &str = "endpoints.json";

/// The mask the settings page shows in place of a credential.
///
/// Same looking string as the settings page uses for `keys.toml`, on purpose: it
/// is the same promise — the value is on disk, not on screen.
pub const MASK: &str = "••••••••";

/// One gateway.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointEntry {
    /// Stable key. Never shown; the display name is what the user edits.
    pub id: String,
    /// What the user calls this gateway, e.g. "OpenAI 官方".
    pub name: String,
    /// OpenAI-compatible base URL, e.g. `https://api.openai.com/v1`.
    pub base_url: String,
    /// The credential this gateway takes. Empty means "no key", which is the
    /// normal state of a local server.
    #[serde(default)]
    pub api_key: String,
    /// Model identifiers this gateway advertised the last time it was asked.
    ///
    /// A cache, not a claim: it is empty until somebody presses the probe, and
    /// an endpoint that never answers still keeps whatever it advertised
    /// before. Losing it would mean the model picker goes blank whenever the
    /// network does.
    #[serde(default)]
    pub models: Vec<String>,
}

impl EndpointEntry {
    /// Whether a credential is stored. The settings page asks this instead of
    /// parsing the mask.
    #[must_use]
    pub fn key_set(&self) -> bool {
        !self.api_key.trim().is_empty()
    }

    /// What the settings page may see of the credential.
    #[must_use]
    pub fn masked_key(&self) -> Option<&'static str> {
        if self.key_set() {
            Some(MASK)
        } else {
            None
        }
    }
}

/// The whole file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registry {
    /// Format version. `1` today. Kept so a later shape can refuse rather than
    /// silently misread, and so a file from the future is a reported error
    /// instead of a list of endpoints whose fields all defaulted.
    #[serde(default = "current_version")]
    pub version: u32,
    #[serde(default)]
    pub endpoints: Vec<EndpointEntry>,
}

fn current_version() -> u32 {
    1
}

/// Why the registry could not be read or written.
#[derive(Debug)]
pub enum RegistryError {
    /// No config root could be resolved.
    NoConfigRoot,
    /// The file exists but is not a regular file (a directory, a symlink, …).
    NotAFile(PathBuf),
    /// The file is readable by group or others. Refused rather than loaded: it
    /// holds a credential, and silently continuing would leave the user
    /// believing it is protected.
    InsecurePermissions(PathBuf),
    Io(String),
    Parse(String),
    /// Written by a newer version than this one understands.
    FutureVersion(u32),
}

impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoConfigRoot => write!(f, "配置目录无法确定"),
            Self::NotAFile(p) => write!(f, "{} 不是常规文件", p.display()),
            Self::InsecurePermissions(p) => {
                write!(f, "{} 的权限比 0600 宽（其中有密钥），已拒绝读取", p.display())
            }
            Self::Io(e) => write!(f, "{e}"),
            Self::Parse(e) => write!(f, "端点文件解析失败：{e}"),
            Self::FutureVersion(v) => {
                write!(f, "端点文件版本 {v} 高于本程序支持的 1，已拒绝读取")
            }
        }
    }
}

impl std::error::Error for RegistryError {}

impl Registry {
    /// Where the file lives: the config root plus [`FILE`].
    pub fn path() -> Result<PathBuf, RegistryError> {
        paths::config_dir()
            .map(|dir| dir.join(FILE))
            .map_err(|_| RegistryError::NoConfigRoot)
    }

    /// Read the file.
    ///
    /// A missing file is an empty registry, not an error: a fresh install and a
    /// portable run that never opened the settings page both have none, and
    /// both should show an empty list rather than a complaint.
    pub fn load() -> Result<Self, RegistryError> {
        Self::load_from(&Self::path()?)
    }

    /// Read from an explicit path. The seam tests use.
    pub fn load_from(path: &Path) -> Result<Self, RegistryError> {
        if !path.exists() {
            return Ok(Self {
                version: current_version(),
                endpoints: Vec::new(),
            });
        }
        let meta = std::fs::metadata(path).map_err(|e| RegistryError::Io(e.to_string()))?;
        if !meta.is_file() {
            return Err(RegistryError::NotAFile(path.to_path_buf()));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o077 != 0 {
                return Err(RegistryError::InsecurePermissions(path.to_path_buf()));
            }
        }
        let text = std::fs::read_to_string(path).map_err(|e| RegistryError::Io(e.to_string()))?;
        // An empty file is the state a half-written or freshly touched file is
        // in; treat it as empty rather than as a parse error, so the page can
        // still create the first endpoint.
        if text.trim().is_empty() {
            return Ok(Self {
                version: current_version(),
                endpoints: Vec::new(),
            });
        }
        let parsed: Self =
            serde_json::from_str(&text).map_err(|e| RegistryError::Parse(e.to_string()))?;
        if parsed.version > current_version() {
            return Err(RegistryError::FutureVersion(parsed.version));
        }
        Ok(parsed)
    }

    /// Write the file, atomically and `0600` from the moment it exists.
    ///
    /// Temp file + rename, the same shape `keys.toml`'s writer and the prompt
    /// rewrites use: a crash mid-write leaves the previous file intact instead
    /// of a truncated list of gateways.
    pub fn save(&self) -> Result<(), RegistryError> {
        self.save_to(&Self::path()?)
    }

    /// Write to an explicit path. The seam tests use.
    pub fn save_to(&self, path: &Path) -> Result<(), RegistryError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| RegistryError::Io(e.to_string()))?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| RegistryError::Io(e.to_string()))?;
        let tmp = path.with_extension("json.tmp");

        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)
                .map_err(|e| RegistryError::Io(e.to_string()))?;
            use std::io::Write;
            file.write_all(text.as_bytes())
                .map_err(|e| RegistryError::Io(e.to_string()))?;
        }
        #[cfg(not(unix))]
        {
            std::fs::write(&tmp, text.as_bytes()).map_err(|e| RegistryError::Io(e.to_string()))?;
        }
        std::fs::rename(&tmp, path).map_err(|e| RegistryError::Io(e.to_string()))?;
        Ok(())
    }

    /// The entry with this id.
    #[must_use]
    pub fn find(&self, id: &str) -> Option<&EndpointEntry> {
        self.endpoints.iter().find(|e| e.id == id)
    }

    /// The entry serving this base URL.
    ///
    /// Lanes bind to an endpoint by URL (see the module note about one
    /// credential per endpoint making that unambiguous). Trailing slashes are
    /// ignored because both spellings reach the same server and users type
    /// both.
    #[must_use]
    pub fn find_by_url(&self, base_url: &str) -> Option<&EndpointEntry> {
        let want = trim_url(base_url);
        if want.is_empty() {
            return None;
        }
        self.endpoints
            .iter()
            .find(|e| trim_url(&e.base_url) == want)
    }

    /// Insert or replace one entry.
    ///
    /// An empty `id` means "new": the next free one is assigned and returned.
    /// Replacing keeps the id, which is what makes an edit visible to every lane
    /// already bound to that URL.
    pub fn upsert(&mut self, mut entry: EndpointEntry) -> String {
        if entry.id.trim().is_empty() {
            entry.id = self.next_id();
            self.endpoints.push(entry.clone());
            return entry.id;
        }
        match self.endpoints.iter_mut().find(|e| e.id == entry.id) {
            Some(slot) => *slot = entry.clone(),
            None => self.endpoints.push(entry.clone()),
        }
        entry.id
    }

    /// Remove one entry. Answers whether anything was removed.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.endpoints.len();
        self.endpoints.retain(|e| e.id != id);
        self.endpoints.len() != before
    }

    /// `ep1`, `ep2`, … — the smallest number not in use.
    ///
    /// Not a UUID: the id is written into nothing the user reads, and a short
    /// one keeps the file diffable. It is only ever compared for equality.
    fn next_id(&self) -> String {
        let mut n = 1;
        loop {
            let candidate = format!("ep{n}");
            if !self.endpoints.iter().any(|e| e.id == candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    /// Add an endpoint for every base URL in `lanes` that has none yet.
    ///
    /// This is the migration, and it runs on the settings page rather than at
    /// startup: the configuration that exists today is five URLs in
    /// `env.conf`, and the first time somebody opens the connection page they
    /// should see those five collapsed into however many gateways they actually
    /// use — not an empty list with their configuration apparently gone.
    ///
    /// Idempotent: a URL already present is left alone, so opening the page
    /// twice does not double the list. `lanes` is `(base_url, api_key)` in lane
    /// order; the first non-empty key for a URL becomes that endpoint's
    /// credential, because with one credential per endpoint the five copies
    /// were always the same one.
    pub fn adopt_legacy(&mut self, lanes: &[(String, String)]) -> usize {
        let mut added = 0;
        for (url, key) in lanes {
            if trim_url(url).is_empty() || self.find_by_url(url).is_some() {
                continue;
            }
            let entry = EndpointEntry {
                id: String::new(),
                name: name_from_url(url),
                base_url: trim_url(url),
                api_key: key.trim().to_string(),
                models: Vec::new(),
            };
            self.upsert(entry);
            added += 1;
        }
        added
    }

    /// Fill in the credential of an endpoint created by `adopt_legacy` from a
    /// lane that had none at the time.
    ///
    /// Separate from the migration because the two happen at different moments:
    /// the list is built when the page opens, the keys arrive from `keys.toml`
    /// when the page reads them. A no-op when the endpoint already has one.
    pub fn absorb_missing_key(&mut self, base_url: &str, key: &str) -> bool {
        if key.trim().is_empty() {
            return false;
        }
        let want = trim_url(base_url);
        match self
            .endpoints
            .iter_mut()
            .find(|e| trim_url(&e.base_url) == want)
        {
            Some(entry) if !entry.key_set() => {
                entry.api_key = key.trim().to_string();
                true
            }
            _ => false,
        }
    }
}

/// A URL without surrounding whitespace or trailing slashes.
fn trim_url(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
}

/// Ask one gateway which models it offers.
///
/// Network I/O, so it is only ever called from a button — never on startup, never
/// on save. `probe_endpoint` already refuses to put the URL into its own error
/// messages (a key can ride in a query string), and this adds nothing that would
/// undo that: the error is passed through as written.
///
/// An endpoint that answers `404`/`405` is not an error — plenty of usable servers
/// simply do not implement the route — so the answer is an empty list, which the
/// page shows as "这一端没有提供模型列表，请手动填写". A transport failure *is* an
/// error, because that one means the URL or the credential is wrong.
#[cfg(feature = "llm-http")]
pub fn probe_models(base_url: &str, api_key: &str) -> Result<Vec<String>, String> {
    use dio_llm::hub::probe::probe_endpoint;
    use dio_llm::hub::{Endpoint, SecretKey};

    let mut endpoint = Endpoint::new(base_url, "");
    let key = api_key.trim();
    if !key.is_empty() {
        endpoint = endpoint.with_key(SecretKey::new(key));
    }
    let report = probe_endpoint(&endpoint).map_err(|e| e.to_string())?;
    Ok(report.record.models)
}

/// A build with no network stack cannot probe anything.
#[cfg(not(feature = "llm-http"))]
pub fn probe_models(_base_url: &str, _api_key: &str) -> Result<Vec<String>, String> {
    Err("此构建没有网络栈（llm-http 未启用），无法探测模型列表".to_string())
}

/// A readable default name for an endpoint nobody has named yet.
///
/// The host, because that is what distinguishes two gateways in a list and what
/// the user typed to get here. Falls back to the whole string when there is no
/// host to find (a bare port, a path) — an empty name would be worse than an
/// ugly one: it makes the row unclickable in a list of rows.
#[must_use]
pub fn name_from_url(url: &str) -> String {
    let trimmed = url.trim();
    let without_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let host = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(without_scheme)
        .trim();
    if host.is_empty() {
        "未命名端点".to_string()
    } else {
        host.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, url: &str) -> EndpointEntry {
        EndpointEntry {
            id: String::new(),
            name: name.to_string(),
            base_url: url.to_string(),
            api_key: String::new(),
            models: Vec::new(),
        }
    }

    #[test]
    fn a_saved_registry_reads_back_identical() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(FILE);
        let mut reg = Registry::default();
        reg.upsert(EndpointEntry {
            api_key: "sk-secret".into(),
            models: vec!["gpt-4.1".into(), "gpt-4.1-mini".into()],
            ..entry("OpenAI", "https://api.openai.com/v1")
        });
        reg.save_to(&path).expect("save");

        let back = Registry::load_from(&path).expect("load");
        assert_eq!(back, reg);
        assert_eq!(back.endpoints[0].models.len(), 2);
    }

    #[test]
    fn a_missing_file_is_an_empty_registry_not_an_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let reg = Registry::load_from(&dir.path().join("nope.json")).expect("load");
        assert!(reg.endpoints.is_empty());
        assert_eq!(reg.version, 1);
    }

    #[test]
    fn an_empty_file_is_also_empty_rather_than_a_parse_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(FILE);
        std::fs::write(&path, "").expect("write");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
        }
        let reg = Registry::load_from(&path).expect("load");
        assert!(reg.endpoints.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_world_readable_file_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(FILE);
        std::fs::write(&path, "{\"endpoints\":[]}").expect("write");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        match Registry::load_from(&path) {
            Err(RegistryError::InsecurePermissions(_)) => {}
            other => panic!("expected a permissions refusal, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_saved_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(FILE);
        Registry::default().save_to(&path).expect("save");
        let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "持有密钥的文件必须是 0600");
    }

    #[test]
    fn ids_are_assigned_and_reused_without_collision() {
        let mut reg = Registry::default();
        assert_eq!(reg.upsert(entry("A", "https://a/v1")), "ep1");
        assert_eq!(reg.upsert(entry("B", "https://b/v1")), "ep2");
        reg.remove("ep1");
        // The freed number comes back: ids are keys, not history.
        assert_eq!(reg.upsert(entry("C", "https://c/v1")), "ep1");
    }

    #[test]
    fn upsert_by_id_replaces_and_keeps_the_id() {
        let mut reg = Registry::default();
        let id = reg.upsert(entry("A", "https://a/v1"));
        let mut changed = entry("A 改名", "https://a/v1");
        changed.id = id.clone();
        assert_eq!(reg.upsert(changed), id);
        assert_eq!(reg.endpoints.len(), 1);
        assert_eq!(reg.endpoints[0].name, "A 改名");
    }

    #[test]
    fn migration_collapses_five_copies_of_one_url_into_one_endpoint() {
        let mut reg = Registry::default();
        let same = "https://api.openai.com/v1".to_string();
        let lanes = vec![
            (same.clone(), "sk-1".to_string()),
            (same.clone(), "sk-1".to_string()),
            ("".to_string(), "".to_string()),
            ("https://openrouter.ai/api/v1".to_string(), "sk-or".to_string()),
            (same, "sk-1".to_string()),
        ];
        assert_eq!(reg.adopt_legacy(&lanes), 2);
        assert_eq!(reg.endpoints.len(), 2);
        // The key came along, once.
        assert_eq!(reg.find_by_url("https://api.openai.com/v1").unwrap().api_key, "sk-1");
        assert_eq!(reg.find_by_url("https://openrouter.ai/api/v1").unwrap().api_key, "sk-or");
    }

    #[test]
    fn migration_is_idempotent() {
        let mut reg = Registry::default();
        let lanes = vec![("https://a/v1".to_string(), String::new())];
        assert_eq!(reg.adopt_legacy(&lanes), 1);
        assert_eq!(reg.adopt_legacy(&lanes), 0);
        assert_eq!(reg.endpoints.len(), 1);
    }

    #[test]
    fn a_trailing_slash_is_the_same_endpoint() {
        let mut reg = Registry::default();
        reg.upsert(entry("A", "https://a/v1/"));
        assert!(reg.find_by_url("https://a/v1").is_some());
        assert_eq!(reg.adopt_legacy(&[("https://a/v1".into(), String::new())]), 0);
    }

    #[test]
    fn absorb_fills_only_an_empty_credential() {
        let mut reg = Registry::default();
        reg.upsert(entry("A", "https://a/v1"));
        assert!(reg.absorb_missing_key("https://a/v1", "sk-1"));
        assert!(!reg.absorb_missing_key("https://a/v1", "sk-2"));
        assert_eq!(reg.endpoints[0].api_key, "sk-1");
    }

    #[test]
    fn the_mask_is_not_the_key() {
        let mut e = entry("A", "https://a/v1");
        assert_eq!(e.masked_key(), None);
        e.api_key = "sk-real".into();
        assert_eq!(e.masked_key(), Some(MASK));
        assert!(!MASK.contains("sk-real"));
    }

    #[cfg(feature = "llm-http")]
    #[test]
    fn a_closed_port_is_an_error_not_an_empty_catalogue() {
        // 端口 1 上不会有服务。断言的是「连不上要报错」这条路：连不上被当成
        // 「这个端点没有模型列表」，用户会去手填模型，而真正的问题是地址。
        let err = probe_models("http://127.0.0.1:1/v1", "").expect_err("应当失败");
        assert!(!err.trim().is_empty());
    }

    #[test]
    fn names_come_from_the_host() {
        assert_eq!(name_from_url("https://api.openai.com/v1"), "api.openai.com");
        assert_eq!(name_from_url("http://127.0.0.1:11434/v1"), "127.0.0.1:11434");
        assert_eq!(name_from_url("  https://a.example/  "), "a.example");
        assert_eq!(name_from_url(""), "未命名端点");
    }

    #[test]
    fn a_file_from_the_future_is_refused_rather_than_misread() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(FILE);
        std::fs::write(&path, "{\"version\":99,\"endpoints\":[]}").expect("write");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
        }
        match Registry::load_from(&path) {
            Err(RegistryError::FutureVersion(99)) => {}
            other => panic!("expected a version refusal, got {other:?}"),
        }
    }
}
