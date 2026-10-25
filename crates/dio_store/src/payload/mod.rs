//! Filesystem implementation of the frozen
//! [`VectorPayloadStore`](dio_retrieval::mapping::VectorPayloadStore)
//! contract (B6c2-beta Persistence Slice 2C).
//!
//! SQLite stays authoritative for Memory/Revision state and for semantic mapping
//! metadata; only the vector *bytes* live here, in one file per
//! [`VectorKey`] under a deterministic two-level shard:
//!
//! ```text
//! <payload_root>/<hex[0..2]>/<hex[2..4]>/<hex>
//! ```
//!
//! ## Reserved subdirectories
//!
//! Two names are reserved at the root and can never be confused with a shard,
//! because a shard directory is always exactly two lowercase hex characters:
//!
//! * `staging/` -- temporary files being written, named
//!   `<vector_key_hex>.<pid>.<seq>.tmp`. A published payload never carries an
//!   extension, so a staged file is recognizable by its name alone and no
//!   reader can mistake one for a published payload.
//! * `conflict/` -- incoming bytes that lost a publication conflict, retained
//!   for diagnosis and never read by any normal path.
//!
//! `BINDING` at the root records the absolute database path this directory
//! belongs to (see [`bind_payload_root`]).
//!
//! ## Non-goals
//!
//! No garbage collection, no startup scan, no speculative deletion, and no
//! deletion decided by age or filename. Orphans left by an interrupted
//! publication are unreferenced and invisible to reads; reclaiming them waits
//! for evidence from the working MVP.

use std::fs::{self, File};
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use dio_retrieval::mapping::{
    decode_payload, encode_payload, shard_components, PayloadPublishOutcome, PayloadStoreError,
    SemanticMapping, VectorKey, VectorPayload, VectorPayloadStore,
};

use crate::sqlite::StoreError;

pub mod lifecycle;

pub use lifecycle::{DeletionOutcome, PublishError, PublishOutcome};

/// Reserved root-level directory for in-progress writes.
pub const STAGING_DIR: &str = "staging";

/// Reserved root-level directory for isolated conflicting payloads.
pub const CONFLICT_DIR: &str = "conflict";

/// Root-level marker file recording which database this directory serves.
pub const BINDING_FILE: &str = "BINDING";

/// Suffix appended to the database file name to derive its companion root.
pub const PAYLOAD_ROOT_SUFFIX: &str = ".vectors";

/// The repository-wide deletion gate.
///
/// A coarse repository-level gate is the accepted MVP safety baseline: readers
/// and publishers hold it shared, a deletion holds it exclusively. Acquiring it
/// exclusively therefore both prevents new related operations from starting and
/// waits for active ones to finish, which is exactly the ordering guarantee the
/// deletion sequence needs. Finer target-scoped coordination can replace this
/// once it can be proven safe.
pub type DeletionGate = Arc<RwLock<()>>;

fn backend<E: std::fmt::Display>(e: E) -> PayloadStoreError {
    PayloadStoreError::Backend(e.to_string())
}

fn gate_poisoned() -> PayloadStoreError {
    PayloadStoreError::Backend("deletion gate poisoned".to_string())
}

/// Resolve `path` to an absolute, lexically normalized path **once**.
///
/// The current working directory is consulted here and nowhere else, so a later
/// `chdir` cannot change which file any subsequent I/O touches.
/// [`std::fs::canonicalize`] is deliberately not used: it requires the file to
/// already exist, and `open` must also work for a database that is about to be
/// created.
pub fn resolve_absolute(path: &Path) -> Result<PathBuf, StoreError> {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?
            .join(path)
    };

    let mut out = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                // Only pop a real name; never climb above the root.
                let pops_a_name =
                    matches!(out.components().next_back(), Some(Component::Normal(_)));
                if pops_a_name {
                    out.pop();
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    Ok(out)
}

/// Derive the one deterministic companion payload root for an absolute database
/// path by appending [`PAYLOAD_ROOT_SUFFIX`] to the database **file name**.
///
/// The rule is frozen and depends only on the resolved database path, never on
/// the process working directory. Consequences that must be documented wherever
/// backup or relocation is described:
///
/// 1. SQLite `backup_to()` copies the database only. It does **not** constitute
///    a complete vector-payload backup.
/// 2. Moving the database without its companion directory produces
///    `PayloadMissing` on every affected read -- a rebuildable derived artifact
///    is gone, never an authoritative Memory or Revision.
/// 3. Any future custom payload-root support must arrive as a separate explicit
///    API. `open(path)` semantics must not change silently.
pub fn companion_payload_root(db_absolute: &Path) -> PathBuf {
    let mut name = db_absolute
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(PAYLOAD_ROOT_SUFFIX);
    match db_absolute.parent() {
        Some(parent) => parent.join(name),
        None => PathBuf::from(name),
    }
}

/// The per-session payload root for one world (#61).
///
/// Layout:
///
/// ```text
/// <store 同目录>/<store 文件名>.vectors/<session>/
/// ```
///
/// # Why a level per world
///
/// v1 of this module put every world's payload files in one shard tree. That
/// is the same family of mistake as the v9 `map_states` table (#60): the data
/// logically belongs to a world, physically it is mixed in with everyone
/// else's, and removing a world then means querying the database for every
/// revision that session owns, deriving a vector key for each, and deleting
/// files one by one — which fails partway through and leaves orphans that
/// this module explicitly does not collect.
///
/// One directory per world makes deletion one `rm -rf`, atomic and idempotent.
///
/// # `VectorKey` is unchanged
///
/// The key is still derived from `(revision, contract)` only. The directory
/// already isolates the world; folding the session into the key as well would
/// change the path of every already-published file for no gain.
///
/// # Session ids are safe as path components
///
/// The caller must pass a session id that is a single path component with no
/// separators or `..`. `SessionId::new` rejects those at construction; see
/// [`session_payload_root`]'s contract on `session`.
///
/// Derive one world's payload root inside a database's companion root.
///
/// This is a pure path computation — it creates nothing and reads nothing, so
/// a world that has never published a vector still has a well-defined path.
/// That is deliberate: the deletion path needs the path before deciding
/// whether there is anything to delete.
///
/// # Refuses
///
/// `session` must be a single, non-empty path component. The check lives here
/// rather than at every call site because the one way to violate it — a
/// session id containing `/` or `..` — would let a caller name a directory
/// outside this database's companion root, which is exactly the escape this
/// layout exists to prevent. `SessionId::new` already rejects those, so a
/// production session never reaches the error; the guard is for callers that
/// pass raw strings.
pub fn session_payload_root(db_absolute: &Path, session: &str) -> Result<PathBuf, StoreError> {
    // `.` and `..` need their own check even though they contain no
    // separator: `Path::join(".")` is a no-op and `Path::join("..")` climbs,
    // so neither is refused by the separator rule. Everything else that could
    // leave the root — `a/b`, `a\b`, a NUL byte — carries one of those three.
    let invalid = session.is_empty()
        || session.contains('/')
        || session.contains('\\')
        || session.contains('\0')
        || session == "."
        || session == "..";
    if invalid {
        return Err(StoreError::PayloadBinding(format!(
            "session id is not a single path component: {session:?}"
        )));
    }
    Ok(companion_payload_root(db_absolute).join(session))
}

/// Open-time consistency gate binding a payload root to one database path.
///
/// Repairs only the safe and unambiguous conditions; it never guesses, merges
/// conflicting directories, overwrites uncertain data, or deletes anything.
///
/// | Observed state | Action |
/// |---|---|
/// | root absent | create it and write the marker |
/// | marker absent, no published shard present | write the marker |
/// | marker absent, published shards present | refuse -- ambiguous ownership |
/// | marker equals this database path | proceed |
/// | marker names a path that no longer exists | rewrite it (the pair moved together) |
/// | marker names a database that still exists | refuse -- two databases would share one root |
pub fn bind_payload_root(root: &Path, db_absolute: &Path) -> Result<(), StoreError> {
    let recorded_path = db_absolute.to_string_lossy().to_string();

    if !root.exists() {
        fs::create_dir_all(root).map_err(binding)?;
        fs::write(root.join(BINDING_FILE), &recorded_path).map_err(binding)?;
        return Ok(());
    }
    if !root.is_dir() {
        return Err(StoreError::PayloadBinding(
            "companion payload location exists but is not a directory".to_string(),
        ));
    }

    let marker = root.join(BINDING_FILE);
    if !marker.exists() {
        if has_published_shard(root)? {
            return Err(StoreError::PayloadBinding(
                "companion payload directory holds published data but no binding marker"
                    .to_string(),
            ));
        }
        fs::write(&marker, &recorded_path).map_err(binding)?;
        return Ok(());
    }

    let recorded = fs::read_to_string(&marker).map_err(binding)?;
    let recorded = recorded.trim().to_string();
    if recorded == recorded_path {
        return Ok(());
    }
    if Path::new(&recorded).exists() {
        return Err(StoreError::PayloadBinding(
            "companion payload directory is already bound to a different existing database"
                .to_string(),
        ));
    }
    // The previously bound database is gone, so the database and its companion
    // directory were relocated together. That is unambiguous: rebind.
    fs::write(&marker, &recorded_path).map_err(binding)?;
    Ok(())
}

fn binding<E: std::fmt::Display>(e: E) -> StoreError {
    StoreError::PayloadBinding(e.to_string())
}

/// Prepare one world's payload root, idempotently.
///
/// Creates the directory if absent and returns the path. No marker file is
/// written, and that is the whole difference from [`bind_payload_root`]:
///
/// * The library-level root's marker exists to answer "which database does
///   this directory serve", because a directory sitting next to two databases
///   is genuinely ambiguous. A session root sits *inside* one database's
///   companion directory, so it cannot be shared across databases — the
///   question the marker answers does not arise.
/// * A marker would be one more file that deleting a world has to remove, for
///   no reader.
///
/// # Why no "refuse if it holds data" branch
///
/// A session root that already holds published shards is the normal
/// second-and-later call: the world published vectors earlier in this run.
/// Refusing here would make a world unable to publish twice.
pub fn bind_session_payload_root(db_absolute: &Path, session: &str) -> Result<PathBuf, StoreError> {
    let root = session_payload_root(db_absolute, session)?;
    if root.exists() && !root.is_dir() {
        return Err(StoreError::PayloadBinding(format!(
            "session payload location exists but is not a directory: {}",
            root.display()
        )));
    }
    fs::create_dir_all(&root).map_err(binding)?;
    Ok(root)
}

/// Whether `root` contains at least one two-hex-character shard directory.
fn has_published_shard(root: &Path) -> Result<bool, StoreError> {
    let entries = fs::read_dir(root).map_err(binding)?;
    for entry in entries {
        let entry = entry.map_err(binding)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.len() == 2 && name.bytes().all(is_lower_hex) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_lower_hex(c: u8) -> bool {
    c.is_ascii_digit() || (b'a'..=b'f').contains(&c)
}

/// A filesystem-backed [`VectorPayloadStore`].
#[derive(Debug)]
/// Filesystem vector-payload storage, bound to a deterministic shard under its
/// root. Cheap to clone (all fields are Arcs / atomics) so a background
/// extraction thread can carry its own handle.
#[derive(Clone)]
pub struct FilesystemVectorPayloadStore {
    root: PathBuf,
    gate: DeletionGate,
    seq: Arc<AtomicU64>,
}

impl FilesystemVectorPayloadStore {
    /// Bind a store to an already-resolved absolute `root`.
    pub(crate) fn new(root: PathBuf, gate: DeletionGate) -> Self {
        Self {
            root,
            gate,
            seq: Arc::new(AtomicU64::new(0)),
        }
    }

    /// The absolute payload root this store writes under.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The deterministic sharded path of one key.
    pub fn payload_path(&self, key: &VectorKey) -> PathBuf {
        let (first, second, hex) = shard_components(key);
        self.root.join(first).join(second).join(hex)
    }

    /// A fresh, explicitly named staging path for one key.
    fn staging_path(&self, key: &VectorKey) -> PathBuf {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        self.root
            .join(STAGING_DIR)
            .join(format!("{}.{pid}.{seq}.tmp", key.to_hex()))
    }

    /// A fresh isolation path for incoming bytes that lost a conflict.
    fn conflict_path(&self, key: &VectorKey) -> PathBuf {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        self.root
            .join(CONFLICT_DIR)
            .join(format!("{}.{pid}.{seq}", key.to_hex()))
    }

    /// Write `bytes` to `path` durably, creating parent directories.
    fn write_durable(path: &Path, bytes: &[u8]) -> Result<(), PayloadStoreError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(backend)?;
        }
        let mut file = File::create(path).map_err(backend)?;
        file.write_all(bytes).map_err(backend)?;
        file.sync_all().map_err(backend)?;
        Ok(())
    }

    /// Best-effort directory fsync so a rename survives a power loss.
    ///
    /// Deliberately ignores failure: not every platform permits opening a
    /// directory, and a failure here does not invalidate the rename that already
    /// succeeded.
    fn sync_dir(path: &Path) {
        if let Ok(dir) = File::open(path) {
            let _ = dir.sync_all();
        }
    }

    /// Retain incoming bytes that lost a conflict, then classify.
    fn isolate_conflict(
        &self,
        key: &VectorKey,
        bytes: &[u8],
    ) -> Result<PayloadPublishOutcome, PayloadStoreError> {
        let isolated = self.conflict_path(key);
        Self::write_durable(&isolated, bytes)?;
        Err(PayloadStoreError::Conflict { key: key.to_hex() })
    }
}

impl VectorPayloadStore for FilesystemVectorPayloadStore {
    fn publish_payload(
        &self,
        mapping: &SemanticMapping,
        vector: &[f32],
    ) -> Result<PayloadPublishOutcome, PayloadStoreError> {
        // Shared gate: publication is a "related operation" that a deletion must
        // wait for, but publications never block each other.
        let _guard = self.gate.read().map_err(|_| gate_poisoned())?;

        // Step 1 -- encode and validate before any file exists. A non-finite
        // element or a length that disagrees with the mapping is refused here,
        // so a rejected vector never reaches the filesystem at all.
        let identity = mapping.payload_identity();
        let bytes = encode_payload(&identity, mapping.dimension(), vector)?;

        let key = mapping.key();
        let target = self.payload_path(key);

        // Step 2 -- idempotence and conflict classification against what is
        // already published. The existing file is never opened for writing.
        if target.exists() {
            let existing = fs::read(&target).map_err(backend)?;
            if existing == bytes {
                // The requested state already holds. No physical rewrite.
                return Ok(PayloadPublishOutcome::AlreadyPublished);
            }
            // Different (or unreadable) content. Preserve what is published,
            // retain the incoming bytes in the isolated diagnostic area, and do
            // not let the caller commit a mapping for them.
            return self.isolate_conflict(key, &bytes);
        }

        // Step 3 -- stage, then validate the bytes that were actually written,
        // then publish atomically. Validating the staged file rather than the
        // in-memory buffer is the point: it catches a short or corrupted write
        // before anything becomes visible.
        let staged = self.staging_path(key);
        Self::write_durable(&staged, &bytes)?;
        let written = fs::read(&staged).map_err(backend)?;
        if let Err(e) = decode_payload(&written, &mapping.contract_id().0, mapping.dimension()) {
            let _ = fs::remove_file(&staged);
            return Err(PayloadStoreError::Invalid(e));
        }

        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(backend)?;
        }
        // A concurrent publisher may have won the race between the existence
        // check and here. `rename` would silently overwrite, so re-check and
        // classify instead of clobbering a published result.
        if target.exists() {
            let existing = fs::read(&target).map_err(backend)?;
            let _ = fs::remove_file(&staged);
            if existing == bytes {
                return Ok(PayloadPublishOutcome::AlreadyPublished);
            }
            return self.isolate_conflict(key, &bytes);
        }
        fs::rename(&staged, &target).map_err(backend)?;
        if let Some(parent) = target.parent() {
            Self::sync_dir(parent);
        }
        Ok(PayloadPublishOutcome::Published)
    }

    fn load_payload(&self, mapping: &SemanticMapping) -> Result<VectorPayload, PayloadStoreError> {
        let _guard = self.gate.read().map_err(|_| gate_poisoned())?;
        let key = mapping.key();
        let path = self.payload_path(key);
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // A mapping without its file: a rebuildable derived artifact is
                // absent. This says nothing about the authoritative Memory or
                // Revision, and it must never lead to deleting either.
                return Err(PayloadStoreError::PayloadMissing { key: key.to_hex() });
            }
            Err(e) => return Err(backend(e)),
        };
        decode_payload(&bytes, &mapping.contract_id().0, mapping.dimension())
            .map_err(PayloadStoreError::Invalid)
    }

    fn has_payload(&self, key: &VectorKey) -> Result<bool, PayloadStoreError> {
        let _guard = self.gate.read().map_err(|_| gate_poisoned())?;
        Ok(self.payload_path(key).is_file())
    }

    fn delete_payload(&self, key: &VectorKey) -> Result<(), PayloadStoreError> {
        // No gate acquisition here: the caller already holds the exclusive gate
        // for the whole ordered deletion sequence, and re-entering an `RwLock`
        // would deadlock.
        match fs::remove_file(self.payload_path(key)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(backend(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_paths_are_normalized_without_touching_the_filesystem() {
        let resolved = resolve_absolute(Path::new("/a/b/../c/./d.sqlite")).unwrap();
        assert_eq!(resolved, PathBuf::from("/a/c/d.sqlite"));
    }

    #[test]
    fn relative_paths_resolve_against_the_working_directory_once() {
        let cwd = std::env::current_dir().unwrap();
        let resolved = resolve_absolute(Path::new("store.sqlite")).unwrap();
        assert_eq!(resolved, cwd.join("store.sqlite"));
        assert!(resolved.is_absolute());
    }

    #[test]
    fn parent_components_never_climb_above_the_root() {
        let resolved = resolve_absolute(Path::new("/../../x")).unwrap();
        assert_eq!(resolved, PathBuf::from("/x"));
    }

    #[test]
    fn companion_root_is_a_deterministic_sibling_of_the_database_file() {
        let root = companion_payload_root(Path::new("/data/profile/store.sqlite"));
        assert_eq!(root, PathBuf::from("/data/profile/store.sqlite.vectors"));
        assert_eq!(
            root,
            companion_payload_root(Path::new("/data/profile/store.sqlite"))
        );
    }

    #[test]
    fn reserved_directory_names_can_never_be_mistaken_for_a_shard() {
        for reserved in [STAGING_DIR, CONFLICT_DIR, BINDING_FILE] {
            let looks_like_a_shard = reserved.len() == 2 && reserved.bytes().all(is_lower_hex);
            assert!(
                !looks_like_a_shard,
                "reserved name {reserved} collides with the two-hex shard rule"
            );
        }
    }
}
