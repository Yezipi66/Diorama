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

/// What protocol a gateway speaks.
///
/// Text lanes only ever talk to an OpenAI-compatible chat API; the 立绘 lane
/// (image generation) can also talk to ComfyUI or to an SD WebUI (A1111 /
/// Forge). The kind is a property of the *server*, not of the lane, so it lives
/// on the endpoint: one ComfyUI box is ComfyUI whichever lane points at it.
///
/// `openai` is the default because every endpoint that existed before this
/// field was an OpenAI-compatible one, and an `endpoints.json` written then has
/// no `kind` key at all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EndpointKind {
    /// OpenAI-compatible: `/v1/chat/completions` for text, `/v1/images/generations`
    /// for images, `/v1/models` for the catalogue.
    #[default]
    #[serde(rename = "openai")]
    OpenAi,
    /// ComfyUI: `/prompt` + `/history` for images, `/object_info` for checkpoints.
    #[serde(rename = "comfyui")]
    ComfyUi,
    /// Stable Diffusion WebUI (A1111 / Forge): `/sdapi/v1/txt2img`, `/sdapi/v1/sd-models`.
    #[serde(rename = "sdwebui")]
    SdWebUi,
}

impl EndpointKind {
    /// The word `endpoints.json`, `env.conf` and the settings page use.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::ComfyUi => "comfyui",
            Self::SdWebUi => "sdwebui",
        }
    }

    /// Read the word back. Unknown words are `None`, never a silent default:
    /// a typo must not turn a ComfyUI server into an OpenAI one.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        match word.trim().to_ascii_lowercase().as_str() {
            "openai" => Some(Self::OpenAi),
            "comfyui" => Some(Self::ComfyUi),
            "sdwebui" => Some(Self::SdWebUi),
            _ => None,
        }
    }
}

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
    /// The protocol this gateway speaks. Absent in files written before the
    /// 立绘 lane existed, which is exactly the OpenAI-compatible default.
    #[serde(default)]
    pub kind: EndpointKind,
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
    /// 已登记的端点，按用户排的顺序。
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
    /// 读写文件失败；带系统给的原因。
    Io(String),
    /// 文件内容解析失败；带解析器给的原因。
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
                write!(
                    f,
                    "{} 的权限比 0600 宽（其中有密钥），已拒绝读取",
                    p.display()
                )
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
        let text =
            serde_json::to_string_pretty(self).map_err(|e| RegistryError::Io(e.to_string()))?;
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
        next_free_id(|candidate| self.endpoints.iter().any(|e| e.id == candidate))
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
                kind: EndpointKind::OpenAi,
            };
            self.upsert(entry);
            added += 1;
        }
        added
    }

    /// Adopt the pre-lane portrait setting as a ComfyUI endpoint.
    ///
    /// Before the 立绘 lane, `DIORAMA_PORTRAIT_ENDPOINT` held a ComfyUI base URL
    /// typed into the 角色卡 page; ComfyUI was the only image backend there was.
    /// The lane keeps that same `env.conf` key, so the runtime already reads it
    /// — what is missing is an endpoint card for the settings page to bind the
    /// lane to, without which the lane would show as unbound and the next save
    /// would delete the URL.
    ///
    /// Adds one `comfyui` entry when the URL is set and no endpoint serves it
    /// yet; answers whether it added one. A URL some endpoint already serves is
    /// left alone, whatever its kind: the user made that card on purpose.
    /// Idempotent, like [`Self::adopt_legacy`].
    pub fn adopt_legacy_portrait(&mut self, url: &str, key: &str) -> bool {
        if trim_url(url).is_empty() || self.find_by_url(url).is_some() {
            return false;
        }
        let entry = EndpointEntry {
            id: String::new(),
            name: format!("ComfyUI（{}）", name_from_url(url)),
            base_url: trim_url(url),
            api_key: key.trim().to_string(),
            models: Vec::new(),
            kind: EndpointKind::ComfyUi,
        };
        self.upsert(entry);
        true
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

    /// Apply a page submission: the submitted list *is* the new list.
    ///
    /// Every entry the page did not send is gone, which is how deleting works —
    /// the page removes the card and saves; there is no separate delete verb and
    /// therefore no way for the file and the screen to disagree about a gateway.
    ///
    /// Three things are repaired rather than taken literally:
    ///
    /// * A missing id gets one — that is a gateway the user just added. If a
    ///   stored entry already has this URL it *is* that entry (and keeps its id),
    ///   so re-adding a gateway does not create a twin with its own blank
    ///   credential. An id this file does not have is treated the same way: the
    ///   settings page hands over local ids (`new-1`) for rows it created in the
    ///   same submission, and identity is allocated here, not there.
    /// * A credential the page did not submit (empty box, or the mask) keeps the
    ///   one on disk. This is the same rule `save_settings` uses for `keys.toml`,
    ///   and it is why the page may show a mask without being able to overwrite
    ///   the secret with it.
    /// * A blank name falls back to the host, because a nameless row in a list of
    ///   rows cannot be told apart from its neighbours.
    ///
    /// Duplicate URLs are *not* merged here: [`first_duplicate_url`] is checked by
    /// the caller so the user hears which URL it is, instead of the save silently
    /// dropping one of two gateways they typed.
    pub fn merge_submitted(&mut self, submitted: &[EndpointEntry]) {
        let previous = std::mem::take(&mut self.endpoints);
        let mut built: Vec<EndpointEntry> = Vec::with_capacity(submitted.len());
        for raw in submitted {
            let mut entry = raw.clone();
            entry.base_url = trim_url(&entry.base_url);
            entry.name = entry.name.trim().to_string();
            if entry.name.is_empty() {
                entry.name = name_from_url(&entry.base_url);
            }
            let wanted_id = entry.id.trim().to_string();
            let stored = if wanted_id.is_empty() {
                previous
                    .iter()
                    .find(|e| !entry.base_url.is_empty() && trim_url(&e.base_url) == entry.base_url)
            } else {
                previous.iter().find(|e| e.id == wanted_id)
            };
            match stored {
                Some(old) => {
                    entry.id = old.id.clone();
                    if key_not_submitted(&entry.api_key) {
                        entry.api_key = old.api_key.clone();
                    }
                }
                None => {
                    // 这份文件里没有它：界面新加的一行（本地 id 不参与身份），
                    // 或者是一条被删掉又重新加的端点。发新号。
                    entry.id = next_free_id(|candidate| built.iter().any(|e| e.id == candidate));
                }
            }
            if key_not_submitted(&entry.api_key) {
                // No stored value to inherit: nothing is stored.
                entry.api_key.clear();
            }
            entry.models = entry
                .models
                .into_iter()
                .map(|m| m.trim().to_string())
                .filter(|m| !m.is_empty())
                .collect();
            built.push(entry);
        }
        self.endpoints = built;
    }
}

/// `ep1`, `ep2`, … skipping whatever `taken` says is in use.
fn next_free_id(taken: impl Fn(&str) -> bool) -> String {
    let mut n = 1;
    loop {
        let candidate = format!("ep{n}");
        if !taken(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// A URL without surrounding whitespace or trailing slashes.
fn trim_url(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
}

/// Whether a submitted credential is "not here" rather than a new value.
///
/// Both the empty box and the mask mean the page is not telling us a new
/// credential: the empty box because the user left it alone, the mask because
/// that is all the page ever saw. Writing either one would wipe or corrupt the
/// stored credential.
fn key_not_submitted(submitted: &str) -> bool {
    let trimmed = submitted.trim();
    trimmed.is_empty() || trimmed == MASK
}

// ── The lanes ─────────────────────────────────────────────────────────────

/// Which of the engine's six roles a lane drives: five text lanes and the 立绘
/// (image generation) lane.
///
/// The order here is the order the settings page lists them in; nothing else
/// depends on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    /// The narrator: what the character says to the user.
    Chat,
    /// Memory writing, judging whether a turn is worth remembering.
    Write,
    /// Rules scheduling — who speaks next, and when.
    Director,
    /// End-of-turn state settlement.
    State,
    /// Character-card generation.
    Card,
    /// 立绘: portrait image generation for generated cards. The only lane that
    /// may point at a non-OpenAI endpoint (ComfyUI, SD WebUI), and the only one
    /// for which "unbound" is an everyday state — no image, card text intact.
    Portrait,
    /// 语音：角色台词朗读（OpenAI 兼容 `/audio/speech`）。和立绘一样，没接是
    /// 日常状态：不显示朗读按钮，别的照常。
    Tts,
}

impl Lane {
    /// Every lane, in the order the settings page lists them.
    pub const ALL: [Self; 7] = [
        Self::Chat,
        Self::Write,
        Self::Director,
        Self::State,
        Self::Card,
        Self::Portrait,
        Self::Tts,
    ];

    /// The word `keys.toml` and the settings page use for this role.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Write => "write",
            Self::Director => "director",
            Self::State => "state",
            Self::Card => "card",
            Self::Portrait => "portrait",
            Self::Tts => "tts",
        }
    }

    /// The `env.conf` key holding this lane's base URL.
    #[must_use]
    pub fn env_endpoint(self) -> &'static str {
        match self {
            Self::Chat => "DIORAMA_CHAT_ENDPOINT",
            Self::Write => "DIORAMA_WRITE_ENDPOINT",
            Self::Director => "DIORAMA_DIRECTOR_ENDPOINT",
            Self::State => "DIORAMA_STATE_ENDPOINT",
            Self::Card => "DIORAMA_CARD_ENDPOINT",
            // The same key the pre-lane 角色卡 page wrote, on purpose: an
            // existing install keeps its ComfyUI URL without a migration step.
            Self::Portrait => "DIORAMA_PORTRAIT_ENDPOINT",
            Self::Tts => "DIORAMA_TTS_ENDPOINT",
        }
    }

    /// The `env.conf` key holding this lane's model name.
    #[must_use]
    pub fn env_model(self) -> &'static str {
        match self {
            Self::Chat => "DIORAMA_CHAT_MODEL",
            Self::Write => "DIORAMA_WRITE_MODEL",
            Self::Director => "DIORAMA_DIRECTOR_MODEL",
            Self::State => "DIORAMA_STATE_MODEL",
            Self::Card => "DIORAMA_CARD_MODEL",
            Self::Portrait => "DIORAMA_PORTRAIT_MODEL",
            Self::Tts => "DIORAMA_TTS_MODEL",
        }
    }

    /// The `env.conf` key holding this lane's timeout.
    #[must_use]
    pub fn env_timeout(self) -> &'static str {
        match self {
            Self::Chat => "DIORAMA_CHAT_TIMEOUT_SECS",
            Self::Write => "DIORAMA_WRITE_TIMEOUT_SECS",
            Self::Director => "DIORAMA_DIRECTOR_TIMEOUT_SECS",
            Self::State => "DIORAMA_STATE_TIMEOUT_SECS",
            Self::Card => "DIORAMA_CARD_TIMEOUT_SECS",
            Self::Portrait => "DIORAMA_PORTRAIT_TIMEOUT_SECS",
            Self::Tts => "DIORAMA_TTS_TIMEOUT_SECS",
        }
    }

    /// The `env.conf` key holding the protocol of this lane's endpoint, for the
    /// one lane that has a choice. Text lanes are always OpenAI-compatible and
    /// write no such key.
    #[must_use]
    pub fn env_kind(self) -> Option<&'static str> {
        match self {
            Self::Portrait => Some("DIORAMA_PORTRAIT_KIND"),
            _ => None,
        }
    }

    /// Whether this lane can use an endpoint of `kind`.
    ///
    /// A text lane bound to a ComfyUI box would send chat completions to an
    /// image queue; the 立绘 lane takes any of the three.
    #[must_use]
    pub fn accepts(self, kind: EndpointKind) -> bool {
        match self {
            Self::Portrait => true,
            _ => kind == EndpointKind::OpenAi,
        }
    }

    /// Whether a bound lane needs a model name to run.
    ///
    /// Text lanes always do. The 立绘 lane only does on an OpenAI-compatible
    /// endpoint: a ComfyUI workflow may name its own checkpoint and an SD WebUI
    /// uses whatever checkpoint is loaded when none is given.
    #[must_use]
    pub fn requires_model(self, kind: EndpointKind) -> bool {
        match self {
            Self::Portrait => kind == EndpointKind::OpenAi,
            //  Aurivox 这类服务按 `voice` 选声音，模型名可以不填。
            Self::Tts => false,
            _ => true,
        }
    }

    /// Read a lane from the word the interface sends.
    ///
    /// An unknown word is `None` rather than a fallback lane: a typo that landed
    /// on "chat" would silently point the conversation at the wrong gateway, and
    /// the screen would say it saved.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|lane| lane.id() == word.trim())
    }
}

/// Where one lane points, as the settings page submits it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneBinding {
    /// Which role this binding drives.
    pub lane: Lane,
    /// An endpoint id. Empty — or an id the registry no longer has, which is
    /// what deleting an endpoint while a lane uses it looks like — unbinds the
    /// lane: the runtime registers a lane only when it has both a URL and a
    /// model, so an unbound lane simply does not run.
    pub endpoint_id: String,
    /// The model chosen for this lane out of that endpoint's catalogue.
    pub model: String,
    /// `None` means "no timeout written" — the runtime's default, which is what
    /// an empty box in the settings page means.
    pub timeout_secs: Option<u64>,
}

/// What one save writes to `env.conf` and `keys.toml`.
pub struct Projection {
    /// `(key, value)` pairs for `EnvConf::merge`; `None` deletes the key.
    pub env: Vec<(String, Option<String>)>,
    /// `(lane, credential)`; `None` clears that lane's credential.
    pub keys: Vec<(Lane, Option<String>)>,
}

/// Turn "which lane uses which endpoint" into the two files the engine reads.
///
/// Only the lanes in `bindings` are touched — a lane the page did not submit
/// keeps whatever `env.conf` already says. The page always submits all five, so
/// this only matters for a caller that means to change one lane.
///
/// An unbound lane gets its URL, model and credential removed rather than left
/// pointing at the last gateway: the engine skips a lane with no URL anyway, and
/// leaving the old key behind would mean "no endpoint configured" still has a
/// credential on disk for a server the user just deleted.
#[must_use]
pub fn project(registry: &Registry, bindings: &[LaneBinding]) -> Projection {
    let mut env = Vec::with_capacity(bindings.len() * 3);
    let mut keys = Vec::with_capacity(bindings.len());
    for binding in bindings {
        let lane = binding.lane;
        // An endpoint this lane cannot speak to is no binding at all; the
        // command refuses such a save first (`first_kind_mismatch`), this only
        // keeps `project` honest for any other caller.
        let entry = registry
            .find(&binding.endpoint_id)
            .filter(|e| lane.accepts(e.kind));
        env.push((
            lane.env_endpoint().to_string(),
            entry
                .map(|e| trim_url(&e.base_url))
                .filter(|u| !u.is_empty()),
        ));
        // The model is only meaningful with an endpoint to ask.
        let model = entry.and_then(|_| {
            let trimmed = binding.model.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        });
        env.push((lane.env_model().to_string(), model));
        env.push((
            lane.env_timeout().to_string(),
            binding.timeout_secs.map(|secs| secs.to_string()),
        ));
        if let Some(kind_key) = lane.env_kind() {
            env.push((kind_key.to_string(), entry.map(|e| e.kind.id().to_string())));
        }
        let key = entry
            .map(|e| e.api_key.trim().to_string())
            .filter(|k| !k.is_empty());
        keys.push((lane, key));
    }
    Projection { env, keys }
}

/// The first binding whose endpoint speaks a protocol its lane cannot use.
///
/// Answers `(lane, endpoint name)` so the command can say which pair it is —
/// a text lane pointed at a ComfyUI server, say — instead of saving a lane
/// that would silently not run.
#[must_use]
pub fn first_kind_mismatch(
    registry: &Registry,
    bindings: &[LaneBinding],
) -> Option<(Lane, String)> {
    bindings.iter().find_map(|binding| {
        let entry = registry.find(&binding.endpoint_id)?;
        (!binding.lane.accepts(entry.kind)).then(|| (binding.lane, entry.name.clone()))
    })
}

/// What a lane's submitted endpoint reference resolves to after the merge.
///
/// Three cases, and the distinction matters because a wrong answer here is a
/// lane silently pointing at a gateway nobody chose:
///
/// * `""` — the lane is not bound. It must stay unbound, so it is not matched
///   against anything (`""` is also what a not-yet-saved row's id looks like in
///   some submissions).
/// * an id the registry has — that entry.
/// * anything else — the page's local id for a row it created in this same
///   submission (the settings page writes `new-1`, `new-2`, …). It is resolved
///   through that row's base URL, which the merge has by now given a real id.
///
/// An unresolvable reference becomes `""`: a lane pointing at an endpoint that
/// does not exist is unbound, which is what the runtime does anyway.
#[must_use]
pub fn resolve_binding_id(registry: &Registry, submitted: &[EndpointEntry], raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if registry.find(trimmed).is_some() {
        return trimmed.to_string();
    }
    submitted
        .iter()
        .find(|entry| entry.id.trim() == trimmed)
        .and_then(|entry| registry.find_by_url(&entry.base_url))
        .map(|entry| entry.id.clone())
        .unwrap_or_default()
}

/// The first base URL that appears twice in a submission.
///
/// Two endpoints sharing a URL would make "which lane uses which" ambiguous:
/// lanes bind by URL (`Registry::find_by_url`), and the owner's rule is one
/// credential per endpoint. The command refuses the save instead of picking one.
#[must_use]
pub fn first_duplicate_url(submitted: &[EndpointEntry]) -> Option<String> {
    let mut seen: Vec<String> = Vec::with_capacity(submitted.len());
    for entry in submitted {
        let url = trim_url(&entry.base_url);
        if url.is_empty() {
            continue;
        }
        if seen.contains(&url) {
            return Some(url);
        }
        seen.push(url);
    }
    None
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

/// 决策模型清单：`GET {base}/models?output_modalities=decisions`。
///
/// 这是 OpenRouter 按模态过滤清单的官方参数——决策模型不走 chat/completions，
/// 普通的 `/v1/models` 清单里扫不到它们。别的 OpenAI 兼容服务多半不认识这个
/// 参数：返回的清单可能是普通对话模型，选择器里只提示、不硬猜；端点不支持
/// 时（404/405）当没有清单，前端回退到手填。
#[cfg(feature = "llm-http")]
pub fn probe_decision_models(base_url: &str, api_key: &str) -> Result<Vec<String>, String> {
    let root = base_url.trim().trim_end_matches('/');
    if root.is_empty() {
        return Err("先填接口地址，再获取决策模型列表".to_string());
    }
    let url = format!("{root}/models?output_modalities=decisions");
    let mut request = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?
        .get(&url);
    let key = api_key.trim();
    if !key.is_empty() {
        request = request.header(reqwest::header::AUTHORIZATION, format!("Bearer {key}"));
    }
    let response = request.send().map_err(|e| e.to_string())?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::METHOD_NOT_ALLOWED
    {
        return Ok(Vec::new());
    }
    if !status.is_success() {
        let text = response.text().unwrap_or_default();
        let snippet: String = text.chars().take(200).collect();
        return Err(format!("决策模型清单 HTTP {}：{snippet}", status.as_u16()));
    }
    let value: serde_json::Value = response.json().map_err(|e| e.to_string())?;
    let Some(items) = value.get("data").and_then(|data| data.as_array()) else {
        return Ok(Vec::new());
    };
    let mut models: Vec<String> = items
        .iter()
        .filter_map(|m| m.get("id").and_then(|id| id.as_str()).map(str::to_owned))
        .collect();
    models.sort();
    Ok(models)
}

/// A build with no network stack cannot probe anything.
#[cfg(not(feature = "llm-http"))]
pub fn probe_decision_models(_base_url: &str, _api_key: &str) -> Result<Vec<String>, String> {
    Err("此构建没有网络栈（llm-http 未启用），无法探测决策模型列表".to_string())
}

/// Ask one gateway which models it offers, in its own protocol.
///
/// * `openai` — `/v1/models`, through [`probe_models`].
/// * `comfyui` — the checkpoint list `CheckpointLoaderSimple` advertises in
///   `/object_info`: the values the built-in workflow's `{{ckpt_name}}` takes.
/// * `sdwebui` — `/sdapi/v1/sd-models`, the titles `sd_model_checkpoint` takes.
///
/// Same contract as [`probe_models`]: a route the server does not have is an
/// empty list, a transport failure is an error.
#[cfg(feature = "llm-http")]
pub fn probe_models_of_kind(
    kind: EndpointKind,
    base_url: &str,
    api_key: &str,
) -> Result<Vec<String>, String> {
    match kind {
        EndpointKind::OpenAi => probe_models(base_url, api_key),
        EndpointKind::ComfyUi => crate::portrait_lane::probe_comfyui_checkpoints(base_url, api_key),
        EndpointKind::SdWebUi => crate::portrait_lane::probe_sdwebui_models(base_url, api_key),
    }
}

/// A build with no network stack cannot probe anything.
#[cfg(not(feature = "llm-http"))]
pub fn probe_models_of_kind(
    _kind: EndpointKind,
    base_url: &str,
    api_key: &str,
) -> Result<Vec<String>, String> {
    probe_models(base_url, api_key)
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
            kind: EndpointKind::OpenAi,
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
            (
                "https://openrouter.ai/api/v1".to_string(),
                "sk-or".to_string(),
            ),
            (same, "sk-1".to_string()),
        ];
        assert_eq!(reg.adopt_legacy(&lanes), 2);
        assert_eq!(reg.endpoints.len(), 2);
        // The key came along, once.
        assert_eq!(
            reg.find_by_url("https://api.openai.com/v1")
                .unwrap()
                .api_key,
            "sk-1"
        );
        assert_eq!(
            reg.find_by_url("https://openrouter.ai/api/v1")
                .unwrap()
                .api_key,
            "sk-or"
        );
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
        assert_eq!(
            reg.adopt_legacy(&[("https://a/v1".into(), String::new())]),
            0
        );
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
        assert_eq!(
            name_from_url("http://127.0.0.1:11434/v1"),
            "127.0.0.1:11434"
        );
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

    // ── 五路投影 ──────────────────────────────────────────────────────────

    fn registry_with(entries: &[(&str, &str, &str)]) -> Registry {
        let mut reg = Registry::default();
        for (name, url, key) in entries {
            reg.upsert(EndpointEntry {
                api_key: (*key).to_string(),
                ..entry(name, url)
            });
        }
        reg
    }

    fn env_of<'a>(projection: &'a Projection, key: &str) -> Option<&'a Option<String>> {
        projection
            .env
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    #[test]
    fn a_bound_lane_gets_the_endpoint_url_the_model_and_its_credential() {
        let reg = registry_with(&[("OpenAI", "https://api.openai.com/v1/", "sk-secret")]);
        let projection = project(
            &reg,
            &[LaneBinding {
                lane: Lane::Chat,
                endpoint_id: "ep1".into(),
                model: " gpt-4.1 ".into(),
                timeout_secs: Some(120),
            }],
        );

        assert_eq!(
            env_of(&projection, "DIORAMA_CHAT_ENDPOINT"),
            Some(&Some("https://api.openai.com/v1".to_string())),
            "尾斜杠要去掉，模型名要去掉两边空白"
        );
        assert_eq!(
            env_of(&projection, "DIORAMA_CHAT_MODEL"),
            Some(&Some("gpt-4.1".to_string()))
        );
        assert_eq!(
            env_of(&projection, "DIORAMA_CHAT_TIMEOUT_SECS"),
            Some(&Some("120".to_string()))
        );
        assert_eq!(
            projection.keys,
            vec![(Lane::Chat, Some("sk-secret".to_string()))],
            "一条端点一条密钥：密钥跟着端点走"
        );
    }

    #[test]
    fn an_unbound_lane_loses_its_url_model_and_credential() {
        let reg = Registry::default();
        let projection = project(
            &reg,
            &[LaneBinding {
                lane: Lane::Director,
                endpoint_id: String::new(),
                model: "gpt-4.1".into(),
                timeout_secs: None,
            }],
        );

        // `None` 是删键，不是空串：空串会被读成一个地址，删键才是「没有配置」。
        assert_eq!(
            env_of(&projection, "DIORAMA_DIRECTOR_ENDPOINT"),
            Some(&None)
        );
        assert_eq!(
            env_of(&projection, "DIORAMA_DIRECTOR_MODEL"),
            Some(&None),
            "没有端点，模型名也不该留着"
        );
        assert_eq!(projection.keys, vec![(Lane::Director, None)]);
    }

    #[test]
    fn projecting_one_lane_leaves_the_other_four_untouched() {
        let reg = registry_with(&[("Local", "http://127.0.0.1:11434/v1", "")]);
        let projection = project(
            &reg,
            &[LaneBinding {
                lane: Lane::State,
                endpoint_id: "ep1".into(),
                model: "qwen3".into(),
                timeout_secs: None,
            }],
        );

        assert_eq!(projection.env.len(), 3, "只提交了一路，就只写这一路");
        assert!(
            projection.env.iter().all(|(k, _)| k.contains("STATE")),
            "别的路的键一个都不写，否则保存连接会把没显示的页改掉"
        );
        assert_eq!(
            projection.keys,
            vec![(Lane::State, None)],
            "本地服务没有密钥，清成「没有」而不是留一个空串"
        );
    }

    #[test]
    fn a_lane_pointing_at_a_deleted_endpoint_is_unbound() {
        let mut reg = registry_with(&[("OpenAI", "https://api.openai.com/v1", "sk-secret")]);
        reg.merge_submitted(&[]); // 页面上删掉唯一的卡片
        assert!(reg.endpoints.is_empty());

        // 页面仍提交着那条 id（同一帧里删卡片又保存）。
        let projection = project(
            &reg,
            &[LaneBinding {
                lane: Lane::Write,
                endpoint_id: "ep1".into(),
                model: "gpt-4.1".into(),
                timeout_secs: None,
            }],
        );
        assert_eq!(env_of(&projection, "DIORAMA_WRITE_ENDPOINT"), Some(&None));
        assert_eq!(projection.keys, vec![(Lane::Write, None)]);
    }

    #[test]
    fn a_masked_credential_keeps_the_stored_one_and_a_typed_one_replaces_it() {
        let mut reg = registry_with(&[("OpenAI", "https://api.openai.com/v1", "sk-old")]);

        // 页面只看得见掩码，原样交回来不能把密钥写成 ••••••••。
        reg.merge_submitted(&[EndpointEntry {
            api_key: MASK.to_string(),
            ..entry("OpenAI", "https://api.openai.com/v1")
        }]);
        // 上面那条没带 id，会按 URL 认回 ep1。
        assert_eq!(reg.endpoints[0].id, "ep1");
        assert_eq!(reg.endpoints[0].api_key, "sk-old");

        // 空框同样表示「没改」。
        reg.merge_submitted(&[EndpointEntry {
            id: "ep1".into(),
            ..entry("OpenAI", "https://api.openai.com/v1")
        }]);
        assert_eq!(reg.endpoints[0].api_key, "sk-old");

        // 填了新值就换掉。
        reg.merge_submitted(&[EndpointEntry {
            id: "ep1".into(),
            api_key: "sk-new".into(),
            ..entry("OpenAI", "https://api.openai.com/v1")
        }]);
        assert_eq!(reg.endpoints[0].api_key, "sk-new");
    }

    #[test]
    fn a_new_row_with_a_known_url_is_that_endpoint_not_a_twin() {
        let mut reg = registry_with(&[("OpenAI", "https://api.openai.com/v1/", "sk-old")]);
        reg.merge_submitted(&[EndpointEntry {
            api_key: MASK.to_string(),
            ..entry("", "https://api.openai.com/v1")
        }]);

        assert_eq!(reg.endpoints.len(), 1, "同一个网关不该记两条");
        assert_eq!(reg.endpoints[0].id, "ep1", "沿用原 id，绑在它上面的路还在");
        assert_eq!(reg.endpoints[0].api_key, "sk-old");
        assert_eq!(
            reg.endpoints[0].name, "api.openai.com",
            "没填名字时按 host 起名，否则列表里两行分不出来"
        );
    }

    #[test]
    fn a_brand_new_row_gets_the_next_free_id() {
        let mut reg = registry_with(&[("A", "https://a.example/v1", "")]);
        reg.merge_submitted(&[
            EndpointEntry {
                id: "ep1".into(),
                ..entry("A", "https://a.example/v1")
            },
            entry("B", "https://b.example/v1"),
            entry("C", "https://c.example/v1"),
        ]);

        let ids: Vec<&str> = reg.endpoints.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["ep1", "ep2", "ep3"]);
        assert_eq!(reg.endpoints[2].name, "C");
    }

    #[test]
    fn a_lane_can_reference_a_row_the_same_submission_just_created() {
        let mut reg = Registry::default();
        let submitted = vec![EndpointEntry {
            id: "new-1".into(),
            ..entry("B 网关", "https://b.example/v1")
        }];
        reg.merge_submitted(&submitted);

        // 提交时的本地 id 换成后端发的正式 id。
        assert_eq!(
            resolve_binding_id(&reg, &submitted, "new-1"),
            "ep1",
            "本地临时 id 要按接口地址换成正式 id，否则同一帧里新建 + 绑定会丢"
        );
        // 已知 id 原样返回。
        assert_eq!(resolve_binding_id(&reg, &submitted, "ep1"), "ep1");
        // 空串是「不启用」，不能被当成新卡片认领。
        assert_eq!(
            resolve_binding_id(&reg, &submitted, ""),
            "",
            "空 id 不是任何一条端点"
        );
        // 对不上的引用 = 没绑，而不是绑到第一条上。
        assert_eq!(resolve_binding_id(&reg, &submitted, "ep9"), "");
    }

    #[test]
    fn two_rows_with_the_same_url_are_reported_rather_than_merged() {
        let submitted = [
            entry("A", "https://a.example/v1/"),
            entry("B", "https://b.example/v1"),
            entry("A again", "https://a.example/v1"),
        ];
        assert_eq!(
            first_duplicate_url(&submitted),
            Some("https://a.example/v1".to_string()),
            "尾斜杠不同也是同一个地址"
        );
        assert_eq!(
            first_duplicate_url(&submitted[..2]),
            None,
            "两条不同地址不算重复"
        );
    }

    // ── 立绘一路与端点类型 ────────────────────────────────────────────────

    #[test]
    fn a_file_without_kind_reads_as_openai() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(FILE);
        std::fs::write(
            &path,
            r#"{"version":1,"endpoints":[{"id":"ep1","name":"A","base_url":"https://a.example/v1"}]}"#,
        )
        .expect("write");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
        }
        let reg = Registry::load_from(&path).expect("load");
        assert_eq!(reg.endpoints[0].kind, EndpointKind::OpenAi);
    }

    #[test]
    fn the_kind_round_trips_as_its_lowercase_word() {
        let mut reg = Registry::default();
        reg.upsert(EndpointEntry {
            kind: EndpointKind::SdWebUi,
            ..entry("Forge", "http://127.0.0.1:7860")
        });
        let text = serde_json::to_string(&reg).expect("json");
        assert!(text.contains(r#""kind":"sdwebui""#), "{text}");
        let back: Registry = serde_json::from_str(&text).expect("parse");
        assert_eq!(back, reg);
        for kind in [
            EndpointKind::OpenAi,
            EndpointKind::ComfyUi,
            EndpointKind::SdWebUi,
        ] {
            assert_eq!(EndpointKind::parse(kind.id()), Some(kind));
        }
        assert_eq!(
            EndpointKind::parse("comfy"),
            None,
            "打错的词不能落成默认类型"
        );
    }

    #[test]
    fn the_portrait_lane_projects_url_model_kind_and_key() {
        let mut reg = Registry::default();
        reg.upsert(EndpointEntry {
            kind: EndpointKind::ComfyUi,
            api_key: "tok".into(),
            ..entry("ComfyUI", "http://127.0.0.1:8188/")
        });
        let projection = project(
            &reg,
            &[LaneBinding {
                lane: Lane::Portrait,
                endpoint_id: "ep1".into(),
                model: "sdxl.safetensors".into(),
                timeout_secs: Some(300),
            }],
        );
        assert_eq!(
            env_of(&projection, "DIORAMA_PORTRAIT_ENDPOINT"),
            Some(&Some("http://127.0.0.1:8188".to_string()))
        );
        assert_eq!(
            env_of(&projection, "DIORAMA_PORTRAIT_MODEL"),
            Some(&Some("sdxl.safetensors".to_string()))
        );
        assert_eq!(
            env_of(&projection, "DIORAMA_PORTRAIT_KIND"),
            Some(&Some("comfyui".to_string()))
        );
        assert_eq!(
            env_of(&projection, "DIORAMA_PORTRAIT_TIMEOUT_SECS"),
            Some(&Some("300".to_string()))
        );
        assert_eq!(
            projection.keys,
            vec![(Lane::Portrait, Some("tok".to_string()))]
        );
    }

    #[test]
    fn an_unbound_portrait_lane_clears_its_kind_too() {
        let projection = project(
            &Registry::default(),
            &[LaneBinding {
                lane: Lane::Portrait,
                endpoint_id: String::new(),
                model: String::new(),
                timeout_secs: None,
            }],
        );
        assert_eq!(
            env_of(&projection, "DIORAMA_PORTRAIT_ENDPOINT"),
            Some(&None)
        );
        assert_eq!(env_of(&projection, "DIORAMA_PORTRAIT_KIND"), Some(&None));
        assert_eq!(projection.keys, vec![(Lane::Portrait, None)]);
    }

    #[test]
    fn text_lanes_write_no_kind_and_refuse_image_servers() {
        let mut reg = Registry::default();
        reg.upsert(EndpointEntry {
            kind: EndpointKind::ComfyUi,
            ..entry("ComfyUI", "http://127.0.0.1:8188")
        });
        let bindings = [LaneBinding {
            lane: Lane::Chat,
            endpoint_id: "ep1".into(),
            model: "x".into(),
            timeout_secs: None,
        }];
        assert_eq!(
            first_kind_mismatch(&reg, &bindings),
            Some((Lane::Chat, "ComfyUI".to_string()))
        );
        let projection = project(&reg, &bindings);
        assert!(env_of(&projection, "DIORAMA_PORTRAIT_KIND").is_none());
        assert_eq!(
            env_of(&projection, "DIORAMA_CHAT_ENDPOINT"),
            Some(&None),
            "对话一路指向图像服务等于没绑"
        );
    }

    #[test]
    fn the_portrait_lane_accepts_every_kind_and_needs_a_model_only_on_openai() {
        for kind in [
            EndpointKind::OpenAi,
            EndpointKind::ComfyUi,
            EndpointKind::SdWebUi,
        ] {
            assert!(Lane::Portrait.accepts(kind));
        }
        assert!(Lane::Portrait.requires_model(EndpointKind::OpenAi));
        assert!(!Lane::Portrait.requires_model(EndpointKind::ComfyUi));
        assert!(!Lane::Portrait.requires_model(EndpointKind::SdWebUi));
        assert!(Lane::Card.requires_model(EndpointKind::OpenAi));
        assert_eq!(Lane::parse("portrait"), Some(Lane::Portrait));
        assert_eq!(Lane::ALL.len(), 7);
    }

    #[test]
    fn the_old_portrait_url_becomes_a_comfyui_endpoint_once() {
        let mut reg = registry_with(&[("OpenAI", "https://api.openai.com/v1", "sk")]);
        assert!(reg.adopt_legacy_portrait("http://127.0.0.1:8188/", ""));
        assert!(
            !reg.adopt_legacy_portrait("http://127.0.0.1:8188", ""),
            "幂等"
        );
        assert!(!reg.adopt_legacy_portrait("  ", ""), "空地址不收");
        assert_eq!(reg.endpoints.len(), 2);
        let comfy = reg.find_by_url("http://127.0.0.1:8188").expect("adopted");
        assert_eq!(comfy.kind, EndpointKind::ComfyUi);
        assert_eq!(comfy.base_url, "http://127.0.0.1:8188");
        assert!(comfy.name.contains("ComfyUI"), "{}", comfy.name);
        // 已有端点占着这个地址：不改它的类型，也不再添一条。
        assert!(!reg.adopt_legacy_portrait("https://api.openai.com/v1", ""));
        assert_eq!(
            reg.find_by_url("https://api.openai.com/v1").map(|e| e.kind),
            Some(EndpointKind::OpenAi)
        );
    }

    #[test]
    fn a_submitted_kind_survives_the_merge() {
        let mut reg = Registry::default();
        reg.merge_submitted(&[EndpointEntry {
            id: "new-1".into(),
            kind: EndpointKind::SdWebUi,
            ..entry("Forge", "http://127.0.0.1:7860")
        }]);
        assert_eq!(reg.endpoints[0].kind, EndpointKind::SdWebUi);
    }
}
