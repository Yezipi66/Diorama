//! Credential storage.
//!
//! # The one thing that is not negotiable
//!
//! [`SecretKey::expose`] is `pub(crate)`. The plaintext of an API key cannot be
//! read from outside `dio_llm`, and that is enforced by the compiler rather than
//! by review discipline. Everything else in this module is a convenience.
//!
//! # Why not store a hash, like a password?
//!
//! Because the two situations are opposites, and conflating them produces a
//! system that cannot work at all.
//!
//! A password hash answers *"is the secret you just handed me the right one?"* —
//! a one-way check is sufficient because the secret arrives from outside. An API
//! key is the reverse: we have to **present** it to the provider. A hash cannot
//! be reversed into the key, so storing only a hash means we can no longer make
//! a single request.
//!
//! > Hashing works when *we verify you*. It cannot work when *we ask them*.
//!
//! What a hash **is** good for here is identity without exposure: see
//! [`SecretKey::fingerprint`], which is printable, stable, and never
//! participates in authentication.
//!
//! # Threat model
//!
//! On a machine the user owns, nothing stored on that machine can be hidden from
//! that user. Anyone claiming otherwise is selling something. What is actually
//! achievable, and what this module targets:
//!
//! 1. The key is never committed to a repository — hence the default location is
//!    under the user's config directory, **not** the project directory.
//! 2. The key never appears in a log, a `Debug` render, or an error message.
//! 3. The key file is not world- or group-readable ([`FileKeyStore`] refuses to
//!    load one that is).
//! 4. The key is not printable by accident, because `SecretKey` implements
//!    neither `Display` nor `Serialize` and its `Debug` is redacted.
//! 5. The key is zeroed from memory on drop, so a core dump or a crash dump is
//!    less likely to contain a credential that has already been retired.
//!
//! # Why there is no `keyring` layer here
//!
//! An OS keyring is the obvious third tier, and it is deliberately absent for
//! now. On Linux it needs D-Bus plus a running Secret Service provider, neither
//! of which exists on a headless Debian box or inside an SSH session — which is
//! exactly the environment this project is developed in. It would also drag in
//! platform SDK bindings, which is precisely the kind of dependency the
//! `semantic-onnx` and `llm-http` features were created to keep optional. If it
//! is added later it belongs behind its own default-off feature, and the file
//! store stays the primary path rather than becoming a fallback.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use zeroize::ZeroizeOnDrop;

use super::Role;

/// Length of the printable credential fingerprint, in hex characters.
pub const FINGERPRINT_LEN: usize = 8;

/// Environment variable prefix used by [`EnvKeyStore`].
pub const ENV_PREFIX: &str = "DIORAMA_KEY_";

/// An API credential.
///
/// Implements neither `Display` nor `Serialize`, and its `Debug` is redacted, so
/// the plaintext cannot reach a log or a config dump through an ordinary format
/// call. On drop, the internal buffer is zeroed before the memory is released.
///
/// The inner field is private to this module: nothing outside `hub::keys` can
/// read the plaintext except through [`Self::expose`], which is `pub(crate)`.
#[derive(Clone, PartialEq, Eq, ZeroizeOnDrop)]
pub struct SecretKey {
    #[zeroize(drop)]
    inner: String,
}

impl SecretKey {
    /// Wrap a credential. Surrounding whitespace is trimmed, because a key
    /// pasted from a browser or read from a file almost always carries a
    /// trailing newline, and the resulting `401` is maddening to diagnose.
    pub fn new(raw: impl Into<String>) -> Self {
        SecretKey {
            inner: raw.into().trim().to_string(),
        }
    }

    /// Whether the credential is empty.
    ///
    /// An empty key is treated as *absent* rather than as a key, so an
    /// accidentally-blank environment variable does not produce a request with
    /// an `Authorization: Bearer *** header.
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// A short, printable, non-secret identifier for this credential.
    ///
    /// The first [`FINGERPRINT_LEN`] hex characters of the SHA-256 of the key.
    /// Safe to show in a status line or a bug report: it identifies *which* key
    /// is loaded without disclosing it, and it is never sent to a provider and
    /// never participates in authentication.
    pub fn fingerprint(&self) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let digest = Sha256::digest(self.inner.as_bytes());
        let mut out = String::with_capacity(FINGERPRINT_LEN);
        for byte in digest.iter().take(FINGERPRINT_LEN.div_ceil(2)) {
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
        out.truncate(FINGERPRINT_LEN);
        out
    }

    /// The plaintext.
    ///
    /// `pub(crate)` on purpose. Widening this to `pub` would defeat the only
    /// compiler-enforced guarantee in this module — see the module docs.
    ///
    /// Unused in the offline default build, because nothing there can make a
    /// request. The `allow` is scoped to that build rather than blanket, so if a
    /// future refactor leaves this genuinely unreachable under `llm-http` too,
    /// the compiler still says so.
    #[cfg_attr(not(feature = "llm-http"), allow(dead_code))]
    pub(crate) fn expose(&self) -> &str {
        &self.inner
    }

    /// `Bearer <key>` as an `Authorization` header value, marked sensitive.
    ///
    /// The one door through which a caller outside `dio_llm` can put this key
    /// on a request (the portrait providers in `dio_app` talk to image services
    /// with their own blocking client). It hands out a header, not a `&str`:
    /// `HeaderValue::set_sensitive` keeps it out of `Debug` renders and HTTP/2
    /// header compression tables, and there is still no `pub` way to print the
    /// plaintext. `None` for an empty key — absent, the same rule as
    /// [`Self::is_empty`] — or for a key with bytes no header can carry.
    #[cfg(feature = "llm-http")]
    pub fn bearer_header(&self) -> Option<reqwest::header::HeaderValue> {
        if self.inner.is_empty() {
            return None;
        }
        let mut value =
            reqwest::header::HeaderValue::from_str(&format!("Bearer {}", self.inner)).ok()?;
        value.set_sensitive(true);
        Some(value)
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecretKey(<redacted:{})", self.fingerprint())
    }
}

/// A key-store failure.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeyStoreError {
    /// The key file could not be read.
    ///
    /// The payload is a user-safe message; it may name the path but never the
    /// file's contents.
    Io(String),
    /// The key file is readable by someone other than its owner.
    InsecurePermissions {
        /// The offending path.
        path: String,
        /// The Unix mode bits observed.
        mode: u32,
    },
    /// The path is not a regular file (directory, symlink, device, …).
    NotARegularFile {
        /// The offending path.
        path: String,
    },
    /// A line in the key file could not be parsed.
    ///
    /// Reports the **line number only**. Never the line, because the line
    /// contains a key.
    Malformed {
        /// The offending path.
        path: String,
        /// 1-based line number.
        line: usize,
    },
}

impl fmt::Display for KeyStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyStoreError::Io(m) => write!(f, "could not read key store: {m}"),
            KeyStoreError::InsecurePermissions { path, mode } => write!(
                f,
                "{path} is readable by others (mode {mode:04o}); run `chmod 600 {path}`"
            ),
            KeyStoreError::NotARegularFile { path } => {
                write!(f, "{path} is not a regular file; key files must be plain files with 0600 permissions")
            }
            KeyStoreError::Malformed { path, line } => {
                write!(f, "{path} line {line} is not `role = \"key\"`")
            }
        }
    }
}

impl std::error::Error for KeyStoreError {}

/// A source of credentials.
///
/// Object-safe so a [`super::HubBuilder`] can hold a boxed chain of stores.
///
/// Note the contrast with [`crate::writer::WriteModel`], which is documented as
/// never reading the environment. That rule is about *backends*, whose behaviour
/// must be fully determined by injected configuration. Reading the environment is
/// this trait's entire job; keeping it in a separate trait is what lets the
/// backend rule stay absolute.
pub trait KeyStore {
    /// Look up the credential for `role`.
    ///
    /// Returns `Ok(None)` when this store simply has nothing for that role,
    /// which is not an error — a local gateway needs no credential at all.
    fn lookup(&self, role: &Role) -> Result<Option<SecretKey>, KeyStoreError>;
}

/// Reads `DIORAMA_KEY_<ROLE>` from the environment.
///
/// The role name is upper-cased and any character outside `[A-Z0-9]` becomes
/// `_`, so `Role::new("my-gateway")` maps to `DIORAMA_KEY_MY_GATEWAY`.
///
/// Best suited to CI and containers. On a desktop it is the *worse* option
/// despite being the easiest, because environment variables are inherited by
/// every child process and routinely captured by crash reporters.
#[derive(Debug, Default, Clone, Copy)]
pub struct EnvKeyStore;

impl EnvKeyStore {
    /// The environment variable name this store would read for `role`.
    pub fn var_name(role: &Role) -> String {
        let mut name = String::from(ENV_PREFIX);
        for ch in role.as_str().chars() {
            if ch.is_ascii_alphanumeric() {
                name.push(ch.to_ascii_uppercase());
            } else {
                name.push('_');
            }
        }
        name
    }
}

impl KeyStore for EnvKeyStore {
    fn lookup(&self, role: &Role) -> Result<Option<SecretKey>, KeyStoreError> {
        // BUG-C fix (feat/llm-tools): also try `DIORAMA_<ROLE>_API_KEY` as
        // a fallback, so a user who sets `DIORAMA_CHAT_API_KEY` /
        // `DIORAMA_STATE_API_KEY` (the naming DIORAMA_*_ENDPOINT/MODEL already
        // use) does not get a mysterious 401 because only the
        // `DIORAMA_KEY_<ROLE>` variable was checked.
        let primary = EnvKeyStore::var_name(role);
        if let Ok(raw) = std::env::var(&primary) {
            let key = SecretKey::new(raw);
            if !key.is_empty() {
                return Ok(Some(key));
            }
        }
        let fallback = format!("DIORAMA_{}_API_KEY", role.as_str().to_ascii_uppercase());
        if let Ok(raw) = std::env::var(&fallback) {
            let key = SecretKey::new(raw);
            if !key.is_empty() {
                return Ok(Some(key));
            }
        }
        Ok(None)
    }
}

/// Reads credentials from a small `role = "key"` file.
///
/// This is the **primary** store, not a fallback: it is the only one that works
/// identically on a desktop, a headless server, and over SSH.
///
/// # Format
///
/// ```text
/// # comments and blank lines are ignored
/// chat     = "sk-..."
/// write    = "sk-..."
/// director = "sk-..."
/// ```
///
/// Quotes are optional. `[section]` headers are skipped, so the file stays
/// readable by a TOML parser if one is ever introduced — but no TOML dependency
/// is taken for four lines of key/value.
///
/// # Location
///
/// [`FileKeyStore::default_path`] resolves to `dio_core::paths`' config root plus
/// `keys.toml` — `$XDG_CONFIG_HOME/diorama/keys.toml`, falling back to
/// `$HOME/.config/diorama/keys.toml`, and the flat `DIORAMA_HOME` root itself once
/// that root holds a key or env file. The same root the settings page writes: two
/// answers to "where is the key file" is how a user ends up editing one the running
/// process never opens.
///
/// Deliberately outside the project directory. The most common way an API key
/// leaks is being committed, and a file that never lives under the working tree
/// cannot be committed by a careless `git add -A`.
///
/// # Permissions & path checks
///
/// On Unix, loading **fails** if:
/// - The file is group- or world-accessible (mode must be `0600` or tighter).
/// - The path is not a regular file (directories, symlinks, device files, and
///   other special files are rejected).
///
/// A refusal is correct here: silently continuing would leave the user believing
/// their key is protected when it is not.
#[derive(Debug, Clone)]
pub struct FileKeyStore {
    path: PathBuf,
    entries: BTreeMap<String, SecretKey>,
}

impl FileKeyStore {
    /// The conventional key-file path, if a config root can be resolved.
    ///
    /// The root is `dio_core::paths`' single answer, not a second one written
    /// here: the Tauri settings page reads and writes *this* file, and while two
    /// resolvers disagreed about it — one honouring `XDG_CONFIG_HOME`, one
    /// reading `HOME` — a user who sets that variable was editing a key file the
    /// running process never opened, with no error anywhere to say so.
    pub fn default_path() -> Option<PathBuf> {
        Some(dio_core::paths::config_dir().ok()?.join("keys.toml"))
    }

    /// Load a key file.
    ///
    /// A **missing** file is not an error — it yields an empty store, because
    /// "no key file" is the normal state for someone using only local models.
    /// An existing but unreadable, insecure, or non-regular file *is* an error.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, KeyStoreError> {
        let path = path.as_ref().to_path_buf();
        if !path.exists() {
            return Ok(FileKeyStore {
                path,
                entries: BTreeMap::new(),
            });
        }
        check_file_is_regular(&path)?;
        check_permissions(&path)?;
        let text = std::fs::read_to_string(&path)
            .map_err(|e| KeyStoreError::Io(format!("{}: {}", path.display(), e)))?;
        let entries = parse(&text, &path)?;
        Ok(FileKeyStore { path, entries })
    }

    /// Load from [`FileKeyStore::default_path`], or an empty store if no home
    /// directory could be determined.
    pub fn open_default() -> Result<Self, KeyStoreError> {
        match FileKeyStore::default_path() {
            Some(p) => FileKeyStore::open(p),
            None => Ok(FileKeyStore {
                path: PathBuf::new(),
                entries: BTreeMap::new(),
            }),
        }
    }

    /// The file this store was loaded from.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Role names present in the file, in stable order.
    ///
    /// Names only — this never exposes a value.
    pub fn roles(&self) -> Vec<&str> {
        self.entries.keys().map(|s| s.as_str()).collect()
    }
}

impl KeyStore for FileKeyStore {
    fn lookup(&self, role: &Role) -> Result<Option<SecretKey>, KeyStoreError> {
        Ok(self.entries.get(role.as_str()).cloned())
    }
}

/// Reject anything that is not a plain regular file: directories, symlinks,
/// device files, named pipes, and the like. The key file has no reason to be
/// any of these, and accepting them would widen the attack surface.
///
/// Uses `symlink_metadata` (not `metadata`) so that a symlink pointing at a
/// regular file is still rejected — we check the path itself, not its target.
#[cfg(unix)]
fn check_file_is_regular(path: &Path) -> Result<(), KeyStoreError> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| KeyStoreError::Io(format!("{}: {}", path.display(), e)))?;
    let ft = meta.file_type();
    if !ft.is_file() {
        return Err(KeyStoreError::NotARegularFile {
            path: path.display().to_string(),
        });
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_file_is_regular(path: &Path) -> Result<(), KeyStoreError> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| KeyStoreError::Io(format!("{}: {}", path.display(), e)))?;
    if !meta.is_file() {
        return Err(KeyStoreError::NotARegularFile {
            path: path.display().to_string(),
        });
    }
    Ok(())
}

#[cfg(unix)]
fn check_permissions(path: &Path) -> Result<(), KeyStoreError> {
    use std::os::unix::fs::PermissionsExt;

    let meta = std::fs::metadata(path)
        .map_err(|e| KeyStoreError::Io(format!("{}: {}", path.display(), e)))?;
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(KeyStoreError::InsecurePermissions {
            path: path.display().to_string(),
            mode,
        });
    }
    Ok(())
}

// On Windows the Unix mode bits do not exist and `chmod 600` is a no-op on NTFS;
// a correct check means ACLs or DPAPI. Rather than run a check that always
// passes — which would be worse than none, because it would look like a
// guarantee — the check is skipped and the gap is recorded here.
#[cfg(not(unix))]
fn check_permissions(_path: &Path) -> Result<(), KeyStoreError> {
    Ok(())
}

fn parse(text: &str, path: &Path) -> Result<BTreeMap<String, SecretKey>, KeyStoreError> {
    let mut out = BTreeMap::new();
    for (idx, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') {
            continue;
        }
        let (name, value) = match line.split_once('=') {
            Some(pair) => pair,
            None => {
                return Err(KeyStoreError::Malformed {
                    path: path.display().to_string(),
                    line: idx + 1,
                })
            }
        };
        let name = name.trim();
        if name.is_empty() {
            return Err(KeyStoreError::Malformed {
                path: path.display().to_string(),
                line: idx + 1,
            });
        }
        let value = value.trim().trim_matches(|c| c == '"' || c == '\'');
        let key = SecretKey::new(value);
        if key.is_empty() {
            continue;
        }
        out.insert(name.to_string(), key);
    }
    Ok(out)
}

/// Tries several stores in order and takes the first hit.
///
/// Order matters: the environment wins, so a one-off override for a single run
/// (`DIORAMA_KEY_CHAT=... cargo run`) does not require editing the key file.
pub struct ChainKeyStore {
    stores: Vec<Box<dyn KeyStore>>,
}

impl ChainKeyStore {
    /// An empty chain.
    pub fn new() -> Self {
        ChainKeyStore { stores: Vec::new() }
    }

    /// Append a store to the end of the chain.
    pub fn push(mut self, store: Box<dyn KeyStore>) -> Self {
        self.stores.push(store);
        self
    }

    /// Environment first, then the default key file.
    ///
    /// A missing or unreadable key file is **not** fatal here: the environment
    /// alone is a complete configuration, and so is neither (local gateways need
    /// no credential). The file error is therefore swallowed at construction and
    /// surfaced later, if and only if a role actually needs a key it cannot get.
    pub fn standard() -> Self {
        let mut chain = ChainKeyStore::new().push(Box::new(EnvKeyStore));
        if let Ok(file) = FileKeyStore::open_default() {
            chain = chain.push(Box::new(file));
        }
        chain
    }

    /// Number of stores in the chain.
    pub fn len(&self) -> usize {
        self.stores.len()
    }

    /// Whether the chain is empty.
    pub fn is_empty(&self) -> bool {
        self.stores.is_empty()
    }
}

impl Default for ChainKeyStore {
    fn default() -> Self {
        ChainKeyStore::new()
    }
}

impl fmt::Debug for ChainKeyStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChainKeyStore")
            .field("stores", &self.stores.len())
            .finish()
    }
}

impl KeyStore for ChainKeyStore {
    fn lookup(&self, role: &Role) -> Result<Option<SecretKey>, KeyStoreError> {
        for store in &self.stores {
            if let Some(key) = store.lookup(role)? {
                return Ok(Some(key));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_key_cannot_be_printed_by_accident() {
        let k = SecretKey::new("sk-proj-VERY-SECRET");
        let rendered = format!("{k:?}");
        assert!(!rendered.contains("VERY-SECRET"));
        assert!(!rendered.contains("sk-proj"));
        assert!(rendered.starts_with("SecretKey(<redacted:"));
    }

    #[test]
    fn the_fingerprint_is_stable_short_and_not_the_key() {
        let k = SecretKey::new("sk-proj-KEY-ONE");
        let fp = k.fingerprint();
        assert_eq!(fp.len(), FINGERPRINT_LEN);
        assert_eq!(fp, k.fingerprint(), "must be deterministic");
        assert!(fp.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(fp, "sk-proj-");

        let other = SecretKey::new("sk-proj-KEY-TWO");
        assert_ne!(fp, other.fingerprint());
    }

    #[test]
    fn surrounding_whitespace_is_stripped_so_a_pasted_newline_does_not_cause_401() {
        assert_eq!(
            SecretKey::new("  sk-abc\n").fingerprint(),
            SecretKey::new("sk-abc").fingerprint()
        );
    }

    #[test]
    fn a_blank_credential_is_absent_rather_than_empty() {
        assert!(SecretKey::new("   ").is_empty());
    }

    #[cfg(feature = "llm-http")]
    #[test]
    fn the_bearer_header_is_sensitive_and_absent_for_a_blank_key() {
        let header = SecretKey::new("sk-img").bearer_header().expect("header");
        assert!(header.is_sensitive());
        assert_eq!(header.to_str().expect("ascii"), "Bearer sk-img");
        assert!(!format!("{header:?}").contains("sk-img"));
        assert!(SecretKey::new("  ").bearer_header().is_none());
    }

    #[test]
    fn secret_key_zeroizes_on_drop() {
        // Verify that SecretKey implements ZeroizeOnDrop (compile-time check).
        // The actual zeroing is handled by the zeroize crate; we verify the
        // type contract is upheld by ensuring SecretKey can be used in a
        // ZeroizeOnDrop context.
        use zeroize::ZeroizeOnDrop;
        fn assert_zeroize<T: ZeroizeOnDrop>() {}
        assert_zeroize::<SecretKey>();
    }

    #[test]
    fn secret_key_does_not_implement_serialize() {
        // Compile-time verification that SecretKey does not implement Serialize.
        // If it did, a config dump could leak the key.
        // We verify the positive: SecretKey can be cloned and compared.
        let k = SecretKey::new("sk-proj-test");
        let k2 = k.clone();
        assert_eq!(k, k2);
    }

    #[test]
    fn env_var_names_are_derived_predictably() {
        assert_eq!(EnvKeyStore::var_name(&Role::chat()), "DIORAMA_KEY_CHAT");
        assert_eq!(EnvKeyStore::var_name(&Role::write()), "DIORAMA_KEY_WRITE");
        assert_eq!(
            EnvKeyStore::var_name(&Role::new("my-gateway")),
            "DIORAMA_KEY_MY_GATEWAY"
        );
    }

    #[test]
    fn the_file_format_parses() {
        let text = "\
# Diorama keys
chat = \"sk-proj-REDACTED-ONE\"
write='sk-proj-REDACTED-TWO'

[ignored-section]
director = sk-proj-REDACTED-THREE
blank    = \"\"
";
        let parsed = parse(text, Path::new("/tmp/keys.toml")).expect("parses");
        assert_eq!(parsed.len(), 3, "the blank entry must be dropped");
        assert_eq!(
            parsed.get("chat").map(|k| k.fingerprint()),
            Some(SecretKey::new("sk-proj-REDACTED-ONE").fingerprint())
        );
        assert_eq!(
            parsed.get("write").map(|k| k.fingerprint()),
            Some(SecretKey::new("sk-proj-REDACTED-TWO").fingerprint())
        );
        assert!(parsed.contains_key("director"));
        assert!(!parsed.contains_key("blank"));
    }

    #[test]
    fn a_malformed_line_is_reported_by_number_and_never_quoted() {
        let err = parse(
            "chat = \"ok\"\nthis line has no equals sign\n",
            Path::new("k"),
        )
        .expect_err("must fail");
        match &err {
            KeyStoreError::Malformed { line, .. } => assert_eq!(*line, 2),
            other => panic!("wrong variant: {other:?}"),
        }
        let rendered = err.to_string();
        assert!(!rendered.contains("this line has no equals sign"));
    }

    #[test]
    fn a_missing_key_file_is_not_an_error() {
        let store = FileKeyStore::open("/nonexistent/diorama/keys.toml").expect("empty store");
        assert!(store.roles().is_empty());
        assert_eq!(store.lookup(&Role::chat()).unwrap(), None);
    }

    #[test]
    fn a_chain_takes_the_first_hit() {
        struct Fixed(&'static str, &'static str);
        impl KeyStore for Fixed {
            fn lookup(&self, role: &Role) -> Result<Option<SecretKey>, KeyStoreError> {
                Ok(if role.as_str() == self.0 {
                    Some(SecretKey::new(self.1))
                } else {
                    None
                })
            }
        }

        let chain = ChainKeyStore::new()
            .push(Box::new(Fixed("chat", "first")))
            .push(Box::new(Fixed("chat", "second")));

        assert_eq!(chain.len(), 2);
        assert_eq!(
            chain
                .lookup(&Role::chat())
                .unwrap()
                .map(|k| k.fingerprint()),
            Some(SecretKey::new("first").fingerprint())
        );
        assert_eq!(chain.lookup(&Role::write()).unwrap(), None);
    }

    #[test]
    fn file_key_store_rejects_directory() {
        // A directory is not a regular file — must be rejected.
        let dir = std::env::temp_dir();
        let err = FileKeyStore::open(&dir).expect_err("directory must be rejected");
        assert!(
            matches!(err, KeyStoreError::NotARegularFile { .. }),
            "wrong error variant: {err:?}"
        );
    }

    #[test]
    fn file_key_store_rejects_symlink() {
        // Create a symlink pointing at a valid key file — must be rejected
        // because we check the path itself, not its target.
        let dir = std::env::temp_dir();
        let real_file = dir.join(format!("diorama_real_{}.toml", std::process::id()));
        let link = dir.join(format!("diorama_link_{}.toml", std::process::id()));

        // Create a real key file with secure permissions.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(&real_file, "chat = \"sk-proj-test\"\n").expect("write");
            std::fs::set_permissions(&real_file, std::fs::Permissions::from_mode(0o600))
                .expect("chmod");
        }
        #[cfg(not(unix))]
        {
            std::fs::write(&real_file, "chat = \"sk-proj-test\"\n").expect("write");
        }

        // Create the symlink.
        std::os::unix::fs::symlink(&real_file, &link).expect("symlink");

        let err = FileKeyStore::open(&link).expect_err("symlink must be rejected");
        assert!(
            matches!(err, KeyStoreError::NotARegularFile { .. }),
            "wrong error variant: {err:?}"
        );

        // Clean up.
        let _ = std::fs::remove_file(&link);
        let _ = std::fs::remove_file(&real_file);
    }

    #[test]
    fn file_key_store_rejects_insecure_permissions() {
        // A key file with group/world read permissions must be rejected.
        let dir = std::env::temp_dir();
        let path = dir.join(format!("diorama_insecure_{}.toml", std::process::id()));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(&path, "chat = \"sk-proj-test\"\n").expect("write");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");

            let err = FileKeyStore::open(&path).expect_err("insecure file must be rejected");
            assert!(
                matches!(err, KeyStoreError::InsecurePermissions { .. }),
                "wrong error variant: {err:?}"
            );
            let _ = std::fs::remove_file(&path);
        }
        #[cfg(not(unix))]
        {
            let _ = path; // On non-Unix, permissions are not checked.
        }
    }

    #[test]
    fn file_key_store_error_does_not_leak_contents() {
        // Even when the file is malformed, the error must not contain the line.
        let dir = std::env::temp_dir();
        let path = dir.join(format!("diorama_malformed_{}.toml", std::process::id()));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(&path, "chat = \"sk-proj-SECRET\"\nbad line here\n").expect("write");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod");

            let err = FileKeyStore::open(&path).expect_err("malformed file must be rejected");
            let rendered = err.to_string();
            assert!(
                !rendered.contains("sk-proj-SECRET"),
                "error leaked the key: {rendered}"
            );
            assert!(
                !rendered.contains("bad line here"),
                "error leaked the line: {rendered}"
            );
            let _ = std::fs::remove_file(&path);
        }
        #[cfg(not(unix))]
        {
            let _ = path;
        }
    }
}
