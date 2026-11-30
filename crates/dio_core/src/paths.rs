//! Where the user's own files live on the machine running Diorama.
//!
//! # Why the environment is read here, when everything else is forbidden to
//!
//! `dio_llm`'s backends may not read the environment, and `dio_app/src/config.rs`
//! exists as the one composition root that may: the rule is not that reading is
//! evil, it is that a *behaviour* must not depend on it, or a test passes on one
//! machine and fails on another for reasons nothing in the test mentions.
//!
//! Filesystem layout is the mirror image of that. There is no injected value that
//! can express "this user keeps their dotfiles in a git repo and set
//! `XDG_CONFIG_HOME`", and a program that gets the answer wrong writes the user's
//! memories into the wrong place — permanently, and silently. So one module has
//! to look outward. This is it, and it is the only place in the workspace that
//! resolves a *root* directory.
//!
//! The looking outward is confined to [`Machine`]: one environment lookup and four
//! directory probes, all supplied by the caller, so the compromise is checkable.
//! The function that decides — [`rule`] — has no access to the process, the
//! running executable, or the disk at all, which is what makes every layout rule
//! below testable on every machine identically, including the ones that only fire
//! on Windows or inside a portable package. `cargo test` runs tests as threads of
//! one process, and a test here that called `set_var` to prove a rule would
//! corrupt every other test that reads a path, intermittently, on whichever
//! machine happened to be running them. There is exactly one such test already in
//! this workspace (`dio_app::config`), and it is not having company.
//!
//! # Why a relative path is never returned
//!
//! Five call sites used to build their default as
//! `HOME.unwrap_or_default()` joined to `.diorama/cards`. With `HOME` unset or
//! empty that yields the *relative* path `.diorama/cards`, which the process then
//! creates inside whatever directory it was started from — and on Windows `HOME`
//! routinely is unset, so that is the normal case, not a corner one. A desktop
//! launcher gives a GUI process an unpredictable CWD, so the same code silently
//! means "one world per directory I happened to cd through", and the failure is
//! invisible: an empty store is not an error, it is just a case of amnesia.
//!
//! [`home_dir`] answers that shape of missing `HOME` rather than papering over it:
//! `$USERPROFILE` is tried next, which is another absolute root instead of an empty
//! string, and when neither is set the result is an error naming the variables, not
//! a path. The same bug in a different shape is a literal `~` that nobody expanded —
//! `QueueConfig::default()` shipped `~/.diorama/background_jobs.db` for a while
//! and would have created a directory named `~` in the CWD the first time a caller
//! relied on it. [`adoptable`] rejects both shapes, and an unexpanded `~` is
//! refused even where it would look absolute, because the name of the mistake is
//! worth keeping in the code that prevents it.
//!
//! # Why one flat root can name all three
//!
//! `$DIORAMA_HOME` names one directory, and all three categories answer to it —
//! config, data, and cache are the *same* directory rather than three
//! subdirectories, the shape the legacy `~/.diorama` install always had: the
//! keys, the env overlay, `prompts/`, `probe.json` and the memory store sitting
//! side by side under one root. That is what makes an install movable at all:
//! a layout whose world lives in one directory and whose credentials and derived
//! caches live in three others cannot be carried to another machine, backed up,
//! or deleted on purpose, and "which files are mine" stops having a one-line
//! answer. A layout with two names for the same thing is a layout where two code
//! paths get to drift apart, so there is one flat layout rather than one flat
//! layout plus a tidy XDG-shaped one.
//!
//! # Why adoption is decided by contents, not by the rule
//!
//! The guard that makes the paragraph above survivable. A flat root is a hazard for
//! exactly one category: a user who sets `DIORAMA_HOME` for their data — or whose
//! launcher sets it for them — would otherwise point their keys at a directory that
//! has never held any, and the settings page would open showing no model configured.
//! Nothing was deleted; the files are exactly where they always were; the resolver is
//! looking elsewhere, and no call fails. So config adopts a flat root only when that
//! root already holds [`DEFAULT_KEYS_FILE`] or [`DEFAULT_ENV_FILE`], and otherwise
//! falls through to the XDG answer, which is where those files are.
//!
//! Contents rather than existence is the test, for the reason it always has been in
//! this module: an empty directory is not an install, and a directory an owner has
//! just emptied must not keep claiming a root it no longer holds the files for.
//! [`flat_config_present`] is the config-side half of that idiom, next to
//! [`legacy_install_present`]'s data-side half, and the probes are separate functions
//! from the rule that uses them because "is this a Diorama install" is a fact about a
//! directory, not a branch.
//!
//! # Why a legacy `~/.diorama` outranks the XDG location
//!
//! Because no layout rule may be able to make anybody's world disappear. A rule that
//! preferred `$XDG_DATA_HOME/diorama` would silently hand an existing user an empty
//! memory database on the next launch, and "the app opened and my characters forgot
//! everything" is the one failure this layer cannot be responsible for. So the data
//! root asks the disk whether `$HOME/.diorama` still
//! holds an asset — [`DEFAULT_STORE_FILE`] or a `cards/` directory — and not merely
//! whether the directory exists: existing installs are pinned to where their data
//! actually is, only a machine that has never held Diorama data adopts the XDG
//! layout, and a directory left behind by a migration does not hijack the path it
//! was emptied from.
//!
//! # Why the portable marker ranks where it does
//!
//! A `.portable` file beside the executable, or a `data/` directory beside it, is
//! the packager saying "everything this program writes belongs inside the package".
//! That beats every per-user answer — but not `DIORAMA_HOME`, because a variable
//! the owner typed is an instruction while a directory listing is an inference, and
//! the two must not be confused: the inference has to lose wherever they disagree,
//! exactly as the legacy directory's own claim has to lose to the named root.
//!
//! The marker's root is also the only one here that must be *proven usable* before
//! it is taken. Portable packages land on read-only mounts, in `Program Files`
//! under UAC, and in directories unpacked by another account; a root the process
//! cannot write is not a root, it is the reason the next save fails. So the rule
//! asks "can this directory be created and written" and, on a no, falls back to
//! the per-user answers below — losing portability is a disappointment, inventing
//! a data directory that cannot be written is a broken install.

use std::fmt;
use std::path::{Component, Path, PathBuf};

/// The per-application directory appended to a config, data, or cache root.
pub const APP_DIR: &str = "diorama";

/// Environment variable naming all three roots outright, used verbatim.
///
/// The escape hatch for every layout this module does not anticipate — a
/// container, a second account, a machine where neither the legacy nor the XDG
/// answer is the right one. It names one *flat* root: config, data, and cache are
/// the same directory, the shape `~/.diorama` always had, so that pointing one
/// variable at one directory really does move the whole install.
pub const ENV_HOME_OVERRIDE: &str = "DIORAMA_HOME";

/// The Windows per-user store, tried when no XDG variable names a root.
const ENV_LOCAL_APP_DATA: &str = "LOCALAPPDATA";

/// The database name inside a data root when nothing else names one.
///
/// Lives here rather than beside the store that opens it because
/// [`legacy_install_present`] has to know it: what makes a directory a Diorama
/// install is its contents, and the two facts must not be free to disagree.
pub const DEFAULT_STORE_FILE: &str = "memory.db";

/// The card library's directory name inside a data root. Same reasoning.
pub const DEFAULT_CARDS_DIR: &str = "cards";

/// The key file's name inside a config root.
///
/// Named here for the same reason as the store file: [`flat_config_present`] has
/// to recognise the file the settings page writes, and a resolver that guessed
/// where the credentials live would be a resolver that loses them.
pub const DEFAULT_KEYS_FILE: &str = "keys.toml";

/// The env-overlay file's name inside a config root. Same reasoning.
pub const DEFAULT_ENV_FILE: &str = "env.conf";

/// The file that says "this executable is inside a portable package".
pub const PORTABLE_MARKER_FILE: &str = ".portable";

/// The directory a portable package keeps its assets in, beside its executable —
/// and the name [`portable_marker_present`] also accepts as a marker, because a
/// package that has been run once always has one.
pub const PORTABLE_DATA_DIR: &str = "data";

/// The legacy install directory's name inside a home.
const LEGACY_DIR: &str = ".diorama";

/// The file [`dir_is_writable`] creates and removes again to answer its question.
const WRITE_PROBE_FILE: &str = ".diorama-write-check";

/// The three standard roots a user asset can belong to.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Category {
    /// Small files the user edits: `keys.toml`, `env.conf`, prompt rewrites.
    Config,
    /// The world itself: memory databases, card libraries, job queues.
    Data,
    /// Disposable derived state, safe to delete: probe caches, chat dumps.
    Cache,
}

impl Category {
    /// The category's name as it appears in a report.
    pub fn label(self) -> &'static str {
        match self {
            Self::Config => "config",
            Self::Data => "data",
            Self::Cache => "cache",
        }
    }

    /// The variables to name when this category has no root, in the order the
    /// resolver tried them.
    ///
    /// Public because a report that says "no data directory" without naming a
    /// knob the reader can set is a dead end — and the resolver's own order is
    /// the thing worth printing.
    ///
    /// `DIORAMA_HOME` heads all three lists, including config's, even though
    /// config only takes it once it holds one of its own files: the reader who
    /// sets it has to be told that this is the knob the resolver looked at first.
    pub fn knobs(self) -> &'static [&'static str] {
        match self {
            Self::Config => &[
                ENV_HOME_OVERRIDE,
                "XDG_CONFIG_HOME",
                ENV_LOCAL_APP_DATA,
                "HOME",
                "USERPROFILE",
            ],
            Self::Data => &[
                ENV_HOME_OVERRIDE,
                "XDG_DATA_HOME",
                ENV_LOCAL_APP_DATA,
                "HOME",
                "USERPROFILE",
            ],
            Self::Cache => &[
                ENV_HOME_OVERRIDE,
                "XDG_CACHE_HOME",
                ENV_LOCAL_APP_DATA,
                "HOME",
                "USERPROFILE",
            ],
        }
    }

    /// The XDG variable that names this category's root.
    fn xdg_var(self) -> &'static str {
        match self {
            Self::Config => "XDG_CONFIG_HOME",
            Self::Data => "XDG_DATA_HOME",
            Self::Cache => "XDG_CACHE_HOME",
        }
    }

    /// The rule that fires when that variable answers.
    fn xdg_rule(self) -> &'static str {
        match self {
            Self::Config => RULE_XDG_CONFIG,
            Self::Data => RULE_XDG_DATA,
            Self::Cache => RULE_XDG_CACHE,
        }
    }

    /// Where this category's files live inside a home directory that no XDG
    /// variable points at.
    fn home_subdir(self) -> &'static str {
        match self {
            Self::Config => ".config",
            Self::Data => ".local/share",
            Self::Cache => ".cache",
        }
    }

    /// The rule that fires for a home-relative root, which has to say which
    /// variable supplied the home: printing `$HOME/.config` on a machine whose
    /// only home came from `$USERPROFILE` would describe a variable nobody set.
    fn home_rule(self, home_var: HomeVar) -> &'static str {
        match (self, home_var) {
            (Self::Config, HomeVar::Home) => RULE_HOME_CONFIG,
            (Self::Data, HomeVar::Home) => RULE_HOME_DATA,
            (Self::Cache, HomeVar::Home) => RULE_HOME_CACHE,
            (Self::Config, HomeVar::UserProfile) => RULE_USERPROFILE_CONFIG,
            (Self::Data, HomeVar::UserProfile) => RULE_USERPROFILE_DATA,
            (Self::Cache, HomeVar::UserProfile) => RULE_USERPROFILE_CACHE,
        }
    }
}

/// No root could be established for a category.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathError {
    /// Neither the standard variables nor a user home yielded an absolute root.
    NoRoot(Category),
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self::NoRoot(category) = self;
        write!(
            f,
            "cannot resolve Diorama's {} directory: no absolute root among {}. \
             Set one of them to an absolute path.",
            category.label(),
            category
                .knobs()
                .iter()
                .map(|k| format!("${k}"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

impl std::error::Error for PathError {}

/// The rule that fired, spelled out so `doctor` can say *why* this root and not
/// another — the root that won, not the whole path, since `APP_DIR` is appended
/// the same way whichever rule won. These are `'static` because they are
/// printed and compared in tests, never constructed at runtime.
const RULE_DIORAMA_HOME: &str = "DIORAMA_HOME";
const RULE_DIORAMA_HOME_CONFIG: &str = "DIORAMA_HOME already holds keys.toml or env.conf";
/// The last stage: the host offers no per-user root at all, so the named one wins
/// by default. Android is the machine this exists for — see [`rule`].
const RULE_DIORAMA_HOME_ONLY: &str = "DIORAMA_HOME (this host offers no other root)";
const RULE_PORTABLE: &str = "portable marker beside the executable";
const RULE_LEGACY_DATA: &str = "$HOME/.diorama still holds assets";
const RULE_XDG_DATA: &str = "XDG_DATA_HOME";
const RULE_HOME_DATA: &str = "$HOME/.local/share";
const RULE_XDG_CONFIG: &str = "XDG_CONFIG_HOME";
const RULE_HOME_CONFIG: &str = "$HOME/.config";
const RULE_XDG_CACHE: &str = "XDG_CACHE_HOME";
const RULE_HOME_CACHE: &str = "$HOME/.cache";
const RULE_USERPROFILE_DATA: &str = "$USERPROFILE/.local/share";
const RULE_USERPROFILE_CONFIG: &str = "$USERPROFILE/.config";
const RULE_USERPROFILE_CACHE: &str = "$USERPROFILE/.cache";
const RULE_LOCALAPPDATA: &str = "$LOCALAPPDATA";

/// One environment lookup, answered by the caller — the process environment is not
/// something the rule function is allowed to reach for.
pub type Env = dyn Fn(&str) -> Option<String>;

/// One directory question, answered by the caller.
///
/// Owned rather than borrowed so a test can hand a different answer to each of the
/// five questions without arranging lifetimes; the real answers are plain function
/// items boxed at no cost worth mentioning.
pub type Probe<'a> = Box<dyn Fn(&Path) -> bool + 'a>;

/// Which variable supplied the user's home directory.
///
/// Kept apart from the path because the resolver prints it: a report that names
/// a variable the reader has never heard of is worse than one that names none.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum HomeVar {
    Home,
    UserProfile,
}

/// Everything the layout rules ask the machine they run on.
///
/// Five questions, every one of them supplied rather than reached for: the
/// environment, where the executable sits, whether a directory holds a legacy
/// install, whether a flat root already holds the user's config, whether a
/// directory is a portable package, and whether a directory can be written. The
/// real answers are the three lines of [`Machine::real`]; a test hands its own,
/// which is what lets a Windows fallback or a read-only USB stick be proved on
/// the machine running the test rather than only on one built like that.
pub struct Machine<'a> {
    /// The process environment, or a test's idea of it.
    pub env: &'a Env,
    /// The directory holding the running executable, when one can be named.
    ///
    /// `None` is the honest answer for a process whose binary has been deleted
    /// mid-run, and for a test with no executable in mind: the portable rule
    /// needs a directory to look at, and without one it does not fire.
    pub exe_dir: Option<PathBuf>,
    /// Is this directory a Diorama install by what it contains?
    pub legacy_install: Probe<'a>,
    /// Does this flat root already hold the user's own config files?
    pub flat_config: Probe<'a>,
    /// Is this the executable's directory of a portable package?
    pub portable_marker: Probe<'a>,
    /// Can this process create and write this directory?
    pub writable: Probe<'a>,
}

impl<'a> Machine<'a> {
    /// The machine this process is actually running on.
    pub fn real() -> Machine<'static> {
        Machine {
            env: &real_env,
            exe_dir: real_exe_dir(),
            legacy_install: Box::new(legacy_install_present),
            flat_config: Box::new(flat_config_present),
            portable_marker: Box::new(portable_marker_present),
            writable: Box::new(dir_is_writable),
        }
    }
}

/// Resolve a root from the questions a machine answers.
///
/// Nothing here consults the real process, the real executable, or the real disk,
/// which is the point: every rule below is testable on any machine, and the
/// wrappers that do read the world are the six fields of [`Machine::real`].
///
/// An environment variable that is set but empty counts as unset, matching the
/// `filter(|h| !h.is_empty())` idiom the older call sites used: a launcher that
/// exports `XDG_DATA_HOME=""` is saying nothing, not saying "the empty
/// directory".
pub fn resolve_with(category: Category, machine: &Machine) -> Result<PathBuf, PathError> {
    rule(category, machine).map(|(path, _)| path)
}

/// The root, plus the name of the rule that produced it.
///
/// Five stages, and the order is the whole design: an instruction beats an
/// inference, an inference beats a leftover, a leftover beats a default nobody
/// chose, and when the host offers no default at all the instruction is the only
/// thing left standing.
fn rule(category: Category, machine: &Machine) -> Result<(PathBuf, &'static str), PathError> {
    // A root the owner named, used verbatim and flat — one directory for all three
    // categories, because two answers to "where is my install" is two code paths
    // that get to drift.
    if let Some(named) = non_empty(machine.env, ENV_HOME_OVERRIDE).and_then(adoptable) {
        let adopts = match category {
            Category::Data | Category::Cache => true,
            // Load-bearing guard: see the module doc. An empty cache costs nothing
            // and a data root is where the variable plainly says the world is, but
            // pointing config at a root with no keys in it would read as "this user
            // never configured a model" while their keys sit untouched elsewhere.
            Category::Config => (machine.flat_config)(&named),
        };
        if adopts {
            return Ok((
                named,
                if category == Category::Config {
                    RULE_DIORAMA_HOME_CONFIG
                } else {
                    RULE_DIORAMA_HOME
                },
            ));
        }
    }

    // A package that carries its own assets, if it can actually hold them.
    if let Some(root) = portable_root(machine) {
        return Ok((root, RULE_PORTABLE));
    }

    // The data root's own stage: an install that is already here keeps its address.
    // Load-bearing branch — a disk question, and the reason the answer for one user
    // cannot be decided by the environment alone.
    if category == Category::Data {
        if let Some((home, _)) = home_dir(machine.env) {
            let legacy = home.join(LEGACY_DIR);
            if (machine.legacy_install)(&legacy) {
                return Ok((legacy, RULE_LEGACY_DATA));
            }
        }
    }

    // The per-user answers, and — when the host has none — the named root again.
    // See [`lone_named_root`] for why the config guard above may be skipped here
    // and nowhere else.
    user_default(category, machine)
        .or_else(|| lone_named_root(machine))
        .ok_or(PathError::NoRoot(category))
}

/// The named root as the last resort, when the host offers no per-user answer.
///
/// The first stage above refuses a named root for config unless it already holds
/// the user's files, and that guard is load-bearing: it stops a launcher's
/// `DIORAMA_HOME` from pointing the settings page at a directory that never held
/// any keys, which would read as "this user never configured a model" while their
/// keys sat untouched somewhere else.
///
/// Android is the machine where that guard has nothing to protect. There is no
/// `HOME`, no `XDG_*`, no `LOCALAPPDATA` and no `USERPROFILE` in an app's
/// environment — every per-user answer is absent, so the refusal does not fall
/// back to the right directory, it produces `NoRoot` and the app cannot open its
/// own store. The named root is then not hiding anything: it is the only
/// candidate, and the answer "nowhere" is strictly worse than "the directory the
/// host just named".
///
/// Tried *after* [`user_default`], never before, so no desktop layout changes: a
/// machine that answers with `$HOME` or `XDG_CONFIG_HOME` never reaches here.
fn lone_named_root(machine: &Machine) -> Option<(PathBuf, &'static str)> {
    let named = non_empty(machine.env, ENV_HOME_OVERRIDE).and_then(adoptable)?;
    Some((named, RULE_DIORAMA_HOME_ONLY))
}

/// The portable package's root, when this process is inside one it can write.
///
/// Two questions in this order, because they fail differently: the marker says the
/// package *means* to be self-contained, the writability probe says it can be. A
/// read-only mount, a `Program Files` directory under UAC, and an archive unpacked
/// by another account all answer the first yes and the second no — and the honest
/// result then is the per-user default, not a root the next save will fail on.
fn portable_root(machine: &Machine) -> Option<PathBuf> {
    let exe = machine.exe_dir.as_deref()?;
    if !(machine.portable_marker)(exe) {
        return None;
    }
    let root = exe.join(PORTABLE_DATA_DIR);
    (machine.writable)(&root).then_some(root)
}

/// The per-user answers, in the order tried: the category's own XDG variable, then
/// the Windows per-user store, then the home-relative default.
///
/// On a machine that sets nothing this is `$HOME/.config/diorama` for config —
/// exactly where `keys.toml` and `env.conf` have always lived, so a resolver that
/// adopted the layout rules above cannot move anybody's credentials.
fn user_default(category: Category, machine: &Machine) -> Option<(PathBuf, &'static str)> {
    if let Some(xdg) = non_empty(machine.env, category.xdg_var()).and_then(adoptable) {
        return Some((xdg.join(APP_DIR), category.xdg_rule()));
    }
    // Windows sets no XDG variable and does have a per-user store, so the answer
    // there is `%LOCALAPPDATA%\diorama` rather than a POSIX subtree under
    // `C:\Users\me`. Tried on every machine on purpose: an unset variable is no
    // answer, so one code path serves both, and the fallback is testable — and
    // therefore reviewable — where no Windows box is in sight.
    if let Some(local) = non_empty(machine.env, ENV_LOCAL_APP_DATA).and_then(adoptable) {
        return Some((local.join(APP_DIR), RULE_LOCALAPPDATA));
    }
    let (home, home_var) = home_dir(machine.env)?;
    Some((
        home.join(category.home_subdir()).join(APP_DIR),
        category.home_rule(home_var),
    ))
}

fn non_empty(env: &Env, key: &str) -> Option<PathBuf> {
    env(key).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The user's home, from either variable that can name it, and which one did.
///
/// `HOME` first, `USERPROFILE` second. Not gated on the compile target: a machine
/// that sets only one of them gets the same rule either way, and a test can name
/// `USERPROFILE` and watch it work on the Linux box running it.
fn home_dir(env: &Env) -> Option<(PathBuf, HomeVar)> {
    for (key, home_var) in [
        ("HOME", HomeVar::Home),
        ("USERPROFILE", HomeVar::UserProfile),
    ] {
        if let Some(home) = non_empty(env, key).and_then(adoptable) {
            return Some((home, home_var));
        }
    }
    None
}

/// Accept a root only if a process could be told where it is.
///
/// Requiring an absolute path is what stops the CWD-relative default outright:
/// `HOME=""` gets filtered as empty, and `HOME="relative"` is refused here rather
/// than becoming a data directory under the launcher's working directory. The
/// `~` test is strictly weaker than the absoluteness test — an unexpanded tilde
/// is a relative path — and stays because that particular bug shipped once, in
/// `QueueConfig::default`, and the check names it.
fn adoptable(root: PathBuf) -> Option<PathBuf> {
    let unexpanded_tilde = root
        .components()
        .next()
        .is_some_and(|c| c == Component::Normal("~".as_ref()));
    if root.as_os_str().is_empty() || unexpanded_tilde || !root.is_absolute() {
        None
    } else {
        Some(root)
    }
}

fn real_env(key: &str) -> Option<String> {
    std::env::var(key).ok()
}

/// The directory the running executable sits in, when it can be named at all.
fn real_exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.to_path_buf()))
}

/// Whether `dir` is a legacy data root rather than an empty leftover.
///
/// Contents, not existence. A directory whose assets have been moved away must
/// not keep claiming the data root, or the migration would silently put the app
/// back where it was and open the emptied directory as if it were a world.
pub fn legacy_install_present(dir: &Path) -> bool {
    dir.join(DEFAULT_STORE_FILE).is_file() || dir.join(DEFAULT_CARDS_DIR).is_dir()
}

/// Whether `dir` is already the user's flat config root rather than an empty
/// directory that happens to be named `DIORAMA_HOME`.
///
/// The same contents-not-existence idiom as [`legacy_install_present`], pointed at
/// the other end of the hazard: either of these two files means somebody has been
/// writing credentials here, so adopting the root keeps them readable; their absence
/// means the root has never held config, and the rule falls back to where those
/// files actually are.
pub fn flat_config_present(dir: &Path) -> bool {
    dir.join(DEFAULT_KEYS_FILE).is_file() || dir.join(DEFAULT_ENV_FILE).is_file()
}

/// Whether `dir` is the directory a portable package was unpacked in.
///
/// Either marker is enough. `.portable` is the one a packager writes deliberately,
/// which also says why a `data/` directory alone counts: a package that has been
/// run once has one whether its author remembered the marker file or not, and the
/// assets already living beside the executable are the strongest evidence that they
/// belong there.
pub fn portable_marker_present(dir: &Path) -> bool {
    dir.join(PORTABLE_MARKER_FILE).is_file() || dir.join(PORTABLE_DATA_DIR).is_dir()
}

/// Whether this process can put files in `dir`, creating it when it has to.
///
/// The one probe in this module that writes, and it writes only what it deletes
/// again: being *listable* is not the question — a read-only mount answers that
/// happily — so the only honest test is an attempt. A path that cannot be made,
/// because a component of it is a file or the mount refuses, is reported unwritable
/// rather than half-created.
fn dir_is_writable(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(WRITE_PROBE_FILE);
    let writable = std::fs::File::create(&probe).is_ok();
    let _ = std::fs::remove_file(&probe);
    writable
}

/// The config root: a named flat root that already holds the user's config, else a
/// portable package's `data/`, else `$XDG_CONFIG_HOME/diorama` or
/// `$HOME/.config/diorama`.
pub fn config_dir() -> Result<PathBuf, PathError> {
    let machine = Machine::real();
    resolve_with(Category::Config, &machine)
}

/// `$DIORAMA_HOME`, else a portable package's `data/`, else a `$HOME/.diorama` that
/// still holds assets, else the XDG data root.
pub fn data_dir() -> Result<PathBuf, PathError> {
    let machine = Machine::real();
    resolve_with(Category::Data, &machine)
}

/// The cache root: `$DIORAMA_HOME`, else a portable package's `data/`, else
/// `$XDG_CACHE_HOME/diorama` or `$HOME/.cache/diorama`.
pub fn cache_dir() -> Result<PathBuf, PathError> {
    let machine = Machine::real();
    resolve_with(Category::Cache, &machine)
}

/// The directory the legacy-data rule looks for: `$HOME/.diorama`, when a home is
/// established.
///
/// Reported separately from [`data_dir`] because the two come apart exactly when
/// something is worth telling a human: a machine that has moved to the XDG layout
/// still has its old world sitting here, and a machine that has not uses this
/// directory as its live root. Either way it is a directory to *look at*, and this
/// crate never writes to it behind the rules above.
pub fn legacy_data_dir() -> Option<PathBuf> {
    home_dir(&real_env).map(|(h, _)| h.join(LEGACY_DIR))
}

/// Every root this machine can resolve, with the rule that produced it.
///
/// A category with no root is simply absent: `doctor` prints what exists and
/// names the variables for the rest, rather than inventing a path to display.
pub fn describe() -> Vec<(Category, PathBuf, &'static str)> {
    describe_with(&Machine::real())
}

/// [`describe`] with the machine injected, for tests and for `doctor`.
pub fn describe_with(machine: &Machine) -> Vec<(Category, PathBuf, &'static str)> {
    [Category::Config, Category::Data, Category::Cache]
        .into_iter()
        .filter_map(|category| {
            rule(category, machine)
                .ok()
                .map(|(path, fired)| (category, path, fired))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CATEGORIES: [Category; 3] = [Category::Config, Category::Data, Category::Cache];

    /// A stand-in process environment: anything unlisted is unset.
    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect::<Vec<_>>();
        move |key| {
            pairs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.to_string())
        }
    }

    /// A stand-in disk: only `existing` answers yes, whatever the question was.
    fn only_existing<'a>(existing: &str) -> Probe<'a> {
        let existing = PathBuf::from(existing);
        Box::new(move |path| path == existing)
    }

    /// Nothing on this disk is an install, a config root, or a portable package.
    fn nothing_here<'a>() -> Probe<'a> {
        Box::new(|_: &Path| false)
    }

    /// Everything on this disk answers yes, including a directory the rules only
    /// imagined: used where a test is about *which* rule fires, not about what a
    /// probe says.
    fn anything_here<'a>() -> Probe<'a> {
        Box::new(|_: &Path| true)
    }

    /// A machine that can write wherever it is pointed.
    fn writable_here<'a>() -> Probe<'a> {
        Box::new(|_: &Path| true)
    }

    /// A machine that can write nowhere — the read-only stick, the protected
    /// program directory.
    fn writable_nowhere<'a>() -> Probe<'a> {
        Box::new(|_: &Path| false)
    }

    /// A machine whose portable question is already answered: no executable in
    /// mind, so the marker rule cannot fire and the environment alone decides.
    fn plain<'a>(env: &'a Env, legacy_install: Probe<'a>) -> Machine<'a> {
        Machine {
            env,
            exe_dir: None,
            legacy_install,
            flat_config: nothing_here(),
            portable_marker: nothing_here(),
            writable: writable_here(),
        }
    }

    /// The same, for the tests that are about the named flat root: the question
    /// there is what that root holds, so it gets answered explicitly.
    fn named_root<'a>(env: &'a Env, flat_config: Probe<'a>) -> Machine<'a> {
        Machine {
            flat_config,
            ..plain(env, nothing_here())
        }
    }

    /// A machine that is a portable package rooted beside `exe_dir`.
    fn package<'a>(
        env: &'a Env,
        exe_dir: &str,
        legacy_install: Probe<'a>,
        flat_config: Probe<'a>,
        writable: Probe<'a>,
    ) -> Machine<'a> {
        Machine {
            env,
            exe_dir: Some(PathBuf::from(exe_dir)),
            legacy_install,
            flat_config,
            portable_marker: only_existing(exe_dir),
            writable,
        }
    }

    /// Every category's root, in one place: a rule that unifies the roots is a
    /// rule about all three, and testing them one at a time is how they drift.
    fn roots(machine: &Machine) -> Vec<(Category, PathBuf, &'static str)> {
        CATEGORIES
            .into_iter()
            .map(|category| {
                let (path, fired) = rule(category, machine).expect("resolves on these inputs");
                (category, path, fired)
            })
            .collect()
    }

    /// One category's root from a [`roots`] list, so an assertion can name the
    /// category it is about instead of trusting a vector index.
    fn root(machine: &Machine, wanted: Category) -> (PathBuf, &'static str) {
        roots(machine)
            .into_iter()
            .find(|(category, ..)| *category == wanted)
            .map(|(_, path, fired)| (path, fired))
            .expect("resolves on these inputs")
    }

    const HOME: &str = "/home/tester";

    #[test]
    fn the_data_override_beats_every_other_rule() {
        let env = env_of(&[
            ("DIORAMA_HOME", "/mnt/worlds"),
            ("XDG_DATA_HOME", "/xdg/share"),
            ("HOME", HOME),
        ]);
        // Even where a legacy directory exists, the named root wins: an owner who
        // sets the variable is telling us where the world is.
        let got = resolve_with(
            Category::Data,
            &plain(&env, only_existing(&format!("{HOME}/.diorama"))),
        )
        .expect("resolves");
        assert_eq!(got, PathBuf::from("/mnt/worlds"));
    }

    #[test]
    fn the_override_is_used_verbatim_and_not_appended_to() {
        let env = env_of(&[("DIORAMA_HOME", "/srv/diorama-data")]);
        let has_config = only_existing("/srv/diorama-data");
        let got = resolve_with(Category::Data, &named_root(&env, has_config)).expect("resolves");
        assert_eq!(got, PathBuf::from("/srv/diorama-data"));
        assert!(!got.ends_with(APP_DIR), "{got:?}");
    }

    /// The point of the flat root: one variable, one directory, three categories.
    /// A named root that only moved the data would leave the keys behind, which is
    /// the half-migration this module exists to make impossible.
    #[test]
    fn one_named_root_holds_all_three_categories_in_the_same_directory() {
        let env = env_of(&[("DIORAMA_HOME", "/srv/worlds"), ("HOME", HOME)]);
        let has_config = only_existing("/srv/worlds");
        let m = named_root(&env, has_config);
        for category in CATEGORIES {
            let (path, fired) = root(&m, category);
            assert_eq!(path, PathBuf::from("/srv/worlds"), "{category:?}");
            assert!(
                !path.ends_with(APP_DIR),
                "{category:?} got a subdirectory appended to a flat root: {path:?}"
            );
            assert_ne!(fired, RULE_PORTABLE, "{category:?}");
        }
    }

    /// The guard, both halves: a flat root that holds the user's files is adopted
    /// for config, and one that does not is refused — because the failure mode of
    /// getting this wrong is a settings page that says "no model configured" while
    /// the credentials sit unread where they always were.
    #[test]
    fn config_adopts_a_named_root_only_once_it_holds_the_users_files() {
        let env = env_of(&[("DIORAMA_HOME", "/mnt/worlds"), ("HOME", HOME)]);

        let (path, fired) =
            rule(Category::Config, &named_root(&env, nothing_here())).expect("resolves");
        assert_eq!(
            path,
            PathBuf::from(format!("{HOME}/.config/diorama")),
            "a root with nothing in it must not take the config away"
        );
        assert_eq!(fired, RULE_HOME_CONFIG);

        let adopted = only_existing("/mnt/worlds");
        let (path, fired) = rule(Category::Config, &named_root(&env, adopted)).expect("resolves");
        assert_eq!(path, PathBuf::from("/mnt/worlds"));
        assert_eq!(fired, RULE_DIORAMA_HOME_CONFIG, "{fired}");
    }

    /// The last stage exists because of the machine with no per-user answers at
    /// all. An app on Android has no `HOME`, no `XDG_*`, no `LOCALAPPDATA` and no
    /// `USERPROFILE`; without this the resolver does not fall back to the right
    /// directory, it answers `NoRoot` and the app cannot open its own store —
    /// which on a phone reads as 「读取角色列表失败」 on a screen with nothing else
    /// on it.
    ///
    /// Note the probe: the root holds nothing yet, which is exactly the state of a
    /// first launch, and exactly the case the config guard refuses one stage above.
    #[test]
    fn a_named_root_is_the_answer_when_the_host_offers_nothing_else() {
        let env = env_of(&[("DIORAMA_HOME", "/data/user/0/app/files/diorama")]);
        let m = named_root(&env, nothing_here());
        for category in CATEGORIES {
            let (path, fired) = rule(category, &m).expect("a host with no per-user root");
            assert_eq!(
                path,
                PathBuf::from("/data/user/0/app/files/diorama"),
                "{category:?}"
            );
            // Data and cache take it at the first stage; only config is held back
            // by the "already holds the user's files" guard, so only config is the
            // category this rule exists for.
            let expected = if category == Category::Config {
                RULE_DIORAMA_HOME_ONLY
            } else {
                RULE_DIORAMA_HOME
            };
            assert_eq!(fired, expected, "{category:?}");
        }
    }

    /// …and it stays the *last* stage. A machine that can answer per user keeps the
    /// layout it has always had, so this rule cannot move anybody's files.
    #[test]
    fn the_last_stage_only_fires_when_nothing_else_answers() {
        let env = env_of(&[("DIORAMA_HOME", "/mnt/worlds"), ("HOME", HOME)]);
        let m = named_root(&env, nothing_here());

        let (_, fired) = rule(Category::Data, &m).expect("data");
        assert_ne!(fired, RULE_DIORAMA_HOME_ONLY, "{fired}");

        let (path, fired) = rule(Category::Config, &m).expect("config");
        assert_eq!(path, PathBuf::from(format!("{HOME}/.config/diorama")));
        assert_ne!(fired, RULE_DIORAMA_HOME_ONLY, "{fired}");
    }

    /// Cache is the category where an empty root costs nothing but a cold probe
    /// cache, so it takes the named root without being asked twice — and waiting
    /// for a file to appear there would just mean never unifying the layout.
    #[test]
    fn cache_and_data_take_a_named_root_without_waiting_for_a_file_in_it() {
        let env = env_of(&[("DIORAMA_HOME", "/mnt/worlds"), ("HOME", HOME)]);
        let m = named_root(&env, nothing_here());
        for category in [Category::Data, Category::Cache] {
            assert_eq!(
                resolve_with(category, &m).expect("resolves"),
                PathBuf::from("/mnt/worlds"),
                "{category:?}"
            );
        }
    }

    #[test]
    fn an_existing_legacy_directory_outranks_the_xdg_root() {
        let env = env_of(&[("HOME", HOME), ("XDG_DATA_HOME", "/xdg/share")]);
        let got = resolve_with(
            Category::Data,
            &plain(&env, only_existing(&format!("{HOME}/.diorama"))),
        )
        .expect("resolves");
        assert_eq!(
            got,
            PathBuf::from(format!("{HOME}/.diorama")),
            "an existing install's world must never be orphaned by a layout change"
        );
    }

    #[test]
    fn a_fresh_machine_adopts_the_xdg_root() {
        let env = env_of(&[("HOME", HOME), ("XDG_DATA_HOME", "/xdg/share")]);
        let got = resolve_with(Category::Data, &plain(&env, nothing_here())).expect("resolves");
        assert_eq!(got, PathBuf::from("/xdg/share/diorama"));
    }

    #[test]
    fn a_fresh_machine_without_xdg_lands_in_local_share() {
        let env = env_of(&[("HOME", HOME)]);
        let got = resolve_with(Category::Data, &plain(&env, nothing_here())).expect("resolves");
        assert_eq!(got, PathBuf::from(format!("{HOME}/.local/share/diorama")));
    }

    #[test]
    fn the_legacy_directory_is_the_only_one_that_needs_the_disk() {
        // A legacy *file* where the directory would be is not an install; the
        // caller's probe decides, and a false probe result moves the answer.
        let env = env_of(&[("HOME", HOME)]);
        assert_eq!(
            resolve_with(
                Category::Data,
                &plain(&env, only_existing("/somewhere/else"))
            )
            .expect("resolves"),
            PathBuf::from(format!("{HOME}/.local/share/diorama"))
        );
    }

    #[test]
    fn config_and_cache_ignoring_xdg_match_where_the_files_already_are() {
        let env = env_of(&[("HOME", HOME)]);
        assert_eq!(
            resolve_with(Category::Config, &plain(&env, nothing_here())).expect("config"),
            PathBuf::from(format!("{HOME}/.config/diorama"))
        );
        assert_eq!(
            resolve_with(Category::Cache, &plain(&env, nothing_here())).expect("cache"),
            PathBuf::from(format!("{HOME}/.cache/diorama"))
        );
    }

    #[test]
    fn config_and_cache_follow_the_xdg_variables_when_set() {
        let env = env_of(&[
            ("HOME", HOME),
            ("XDG_CONFIG_HOME", "/dotfiles/config"),
            ("XDG_CACHE_HOME", "/scratch/cache"),
        ]);
        assert_eq!(
            resolve_with(Category::Config, &plain(&env, nothing_here())).expect("config"),
            PathBuf::from("/dotfiles/config/diorama")
        );
        assert_eq!(
            resolve_with(Category::Cache, &plain(&env, nothing_here())).expect("cache"),
            PathBuf::from("/scratch/cache/diorama")
        );
    }

    #[test]
    fn a_variable_that_is_set_but_empty_counts_as_unset() {
        let env = env_of(&[
            ("HOME", HOME),
            ("USERPROFILE", ""),
            ("LOCALAPPDATA", ""),
            ("XDG_CONFIG_HOME", ""),
            ("XDG_CACHE_HOME", ""),
            ("XDG_DATA_HOME", ""),
            ("DIORAMA_HOME", ""),
        ]);
        assert_eq!(
            resolve_with(Category::Config, &plain(&env, nothing_here())).expect("config"),
            PathBuf::from(format!("{HOME}/.config/diorama"))
        );
        assert_eq!(
            resolve_with(Category::Cache, &plain(&env, nothing_here())).expect("cache"),
            PathBuf::from(format!("{HOME}/.cache/diorama"))
        );
        assert_eq!(
            resolve_with(Category::Data, &plain(&env, nothing_here())).expect("data"),
            PathBuf::from(format!("{HOME}/.local/share/diorama"))
        );
    }

    #[test]
    fn a_home_that_is_set_but_empty_is_no_home_at_all() {
        let env = env_of(&[("HOME", ""), ("XDG_CONFIG_HOME", "/elsewhere")]);
        assert_eq!(
            resolve_with(Category::Config, &plain(&env, nothing_here()))
                .expect("xdg still answers"),
            PathBuf::from("/elsewhere/diorama")
        );
        assert_eq!(
            resolve_with(Category::Data, &plain(&env, nothing_here())),
            Err(PathError::NoRoot(Category::Data))
        );
    }

    /// Windows sets `USERPROFILE`, not `HOME`, and a launcher can clear the latter
    /// from an environment that still has a perfectly usable home. The fallback has
    /// to be another absolute root rather than no root at all.
    ///
    /// The paths are spelled POSIX-style because [`adoptable`] asks `is_absolute()`
    /// of the machine running the test, and `C:` is only absolute on Windows. What
    /// is under proof is which *variable* supplied the home and which rule the
    /// report names — the same proof either way.
    #[test]
    fn userprofile_names_a_home_when_home_does_not() {
        let env = env_of(&[("USERPROFILE", "/Users/me")]);
        for category in CATEGORIES {
            let (path, fired) = root(&plain(&env, nothing_here()), category);
            assert!(path.is_absolute(), "{category:?}: {path:?}");
            assert!(
                path.starts_with("/Users/me"),
                "{category:?} ignored the only home on the machine: {path:?}"
            );
            assert_eq!(
                fired,
                category.home_rule(HomeVar::UserProfile),
                "{category:?} named a variable nobody set"
            );
        }
        assert_eq!(
            resolve_with(Category::Config, &plain(&env, nothing_here())).expect("config"),
            PathBuf::from("/Users/me/.config/diorama")
        );
        // A legacy install is just as reachable through the other variable: the
        // home is the home, whichever name it arrived under.
        assert_eq!(
            resolve_with(
                Category::Data,
                &plain(&env, only_existing("/Users/me/.diorama"))
            )
            .expect("data"),
            PathBuf::from("/Users/me/.diorama")
        );
    }

    /// `%LOCALAPPDATA%` is the per-user store on Windows and there is no XDG
    /// tradition to consult first; landing in `/Users/me/.local/share` because a
    /// POSIX default was the only one written down would be absurd.
    #[test]
    fn localappdata_is_the_windows_default_ahead_of_the_posix_subtrees() {
        let env = env_of(&[
            ("LOCALAPPDATA", "/Users/me/AppData/Local"),
            ("USERPROFILE", "/Users/me"),
        ]);
        for category in CATEGORIES {
            let (path, fired) = root(&plain(&env, nothing_here()), category);
            assert_eq!(
                path,
                PathBuf::from("/Users/me/AppData/Local/diorama"),
                "{category:?}"
            );
            assert_eq!(fired, RULE_LOCALAPPDATA, "{category:?}");
        }
    }

    #[test]
    fn an_xdg_variable_outranks_localappdata_when_both_are_set() {
        let env = env_of(&[
            ("HOME", HOME),
            ("XDG_CONFIG_HOME", "/dotfiles/config"),
            ("LOCALAPPDATA", "/Users/me/AppData/Local"),
        ]);
        assert_eq!(
            resolve_with(Category::Config, &plain(&env, nothing_here())).expect("config"),
            PathBuf::from("/dotfiles/config/diorama")
        );
    }

    #[test]
    fn no_home_at_all_is_an_error_for_every_category() {
        let env = env_of(&[]);
        for category in CATEGORIES {
            assert_eq!(
                resolve_with(category, &plain(&env, only_existing("/anything"))),
                Err(PathError::NoRoot(category)),
                "{category:?}"
            );
        }
    }

    #[test]
    fn the_message_names_a_variable_the_user_can_actually_set() {
        let env = env_of(&[]);
        let data = resolve_with(Category::Data, &plain(&env, nothing_here())).unwrap_err();
        assert!(data.to_string().contains(ENV_HOME_OVERRIDE), "{data}");
        assert!(data.to_string().contains("XDG_DATA_HOME"), "{data}");
        let config = resolve_with(Category::Config, &plain(&env, nothing_here())).unwrap_err();
        assert!(config.to_string().contains("XDG_CONFIG_HOME"), "{config}");
        assert!(config.to_string().contains(ENV_HOME_OVERRIDE), "{config}");
        assert!(resolve_with(Category::Cache, &plain(&env, nothing_here()))
            .unwrap_err()
            .to_string()
            .contains("XDG_CACHE_HOME"));
        // A machine with no `HOME` still has a home if it has a `USERPROFILE`, so
        // the dead end has to name both.
        assert!(data.to_string().contains("USERPROFILE"), "{data}");
        assert!(data.to_string().contains("LOCALAPPDATA"), "{data}");
    }

    #[test]
    fn every_category_offers_the_named_root_as_its_first_knob() {
        // The order is the resolver's own, so a reader of the error message reads
        // it in the order that would actually change the answer.
        for category in CATEGORIES {
            assert_eq!(category.knobs()[0], ENV_HOME_OVERRIDE, "{category:?}");
            assert!(
                category.knobs().contains(&"USERPROFILE"),
                "{category:?} has no Windows home to name"
            );
        }
    }

    /// The whole point of the module, held against every input at once: no
    /// combination of a real-ish environment and a missing `HOME` may produce a
    /// path that a launcher's working directory would have to complete.
    ///
    /// Swept over three machines rather than one, because each of them is the only
    /// one that reaches some branches: an ordinary machine, a portable package that
    /// can be written (which short-circuits everything below it), and one that
    /// cannot — the case that has to fall back through the whole per-user chain.
    #[test]
    fn no_environment_of_any_shape_yields_a_relative_or_homeless_root() {
        let values = ["", ".", "relative/dir", "~", "~/diorama", "/abs/dir"];
        let mut cases = Vec::new();
        for home in values {
            for xdg in values {
                cases.push((home, xdg));
            }
        }
        for (home, xdg) in cases {
            let env = env_of(&[
                ("HOME", home),
                ("USERPROFILE", home),
                ("XDG_CONFIG_HOME", xdg),
                ("XDG_CACHE_HOME", xdg),
                ("XDG_DATA_HOME", xdg),
                ("LOCALAPPDATA", xdg),
                (ENV_HOME_OVERRIDE, xdg),
            ]);
            // Every content probe answers yes, so the adoption guard cannot hide a
            // relative path from this sweep.
            let machines = [
                (
                    "ordinary",
                    Machine {
                        flat_config: anything_here(),
                        ..plain(&env, anything_here())
                    },
                ),
                (
                    "writable package",
                    package(
                        &env,
                        "/abs/dir/bin",
                        anything_here(),
                        anything_here(),
                        writable_here(),
                    ),
                ),
                (
                    "read-only package",
                    package(
                        &env,
                        "/abs/dir/bin",
                        anything_here(),
                        anything_here(),
                        writable_nowhere(),
                    ),
                ),
            ];
            for (shape, machine) in machines {
                for category in CATEGORIES {
                    match resolve_with(category, &machine) {
                        Ok(path) => {
                            assert!(path.is_absolute(), "{shape} {home:?}/{xdg:?} -> {path:?}");
                            assert_ne!(path, PathBuf::from(""), "{shape} {home:?}/{xdg:?}");
                            assert!(
                                !path.starts_with("~"),
                                "an unexpanded tilde reached the caller: {shape} {path:?}"
                            );
                        }
                        Err(PathError::NoRoot(found)) => assert_eq!(found, category),
                    }
                }
            }
        }
    }

    #[test]
    fn a_relative_data_override_falls_through_instead_of_trusting_the_cwd() {
        let env = env_of(&[("HOME", HOME), ("DIORAMA_HOME", "data-here")]);
        let got = resolve_with(Category::Data, &plain(&env, nothing_here())).expect("resolves");
        assert_eq!(got, PathBuf::from(format!("{HOME}/.local/share/diorama")));
        assert_eq!(
            resolve_with(Category::Config, &named_root(&env, anything_here())).expect("config"),
            PathBuf::from(format!("{HOME}/.config/diorama")),
            "a relative named root is refused for config too, not just for data"
        );
    }

    // The portable rule. Everything the packager's layout depends on is answered by
    // a stand-in here, so a Linux test run proves the Windows install's path too —
    // nobody has to build a portable package to check the rule.

    #[test]
    fn a_portable_marker_moves_all_three_roots_into_the_package() {
        let env = env_of(&[("HOME", HOME), ("XDG_CONFIG_HOME", "/dotfiles/config")]);
        let m = package(
            &env,
            "/app/bin",
            nothing_here(),
            nothing_here(),
            writable_here(),
        );
        for (category, path, fired) in roots(&m) {
            assert_eq!(path, PathBuf::from("/app/bin/data"), "{category:?}");
            assert_eq!(fired, RULE_PORTABLE, "{category:?}");
            assert!(
                path.starts_with("/app/bin"),
                "{category:?} left the package: {path:?}"
            );
        }
    }

    /// Config is the one category a portable package cannot be trusted to have set
    /// up yet, and it still goes inside: the marker came from whoever assembled the
    /// package, which is an instruction, and a fresh package has no credentials to
    /// lose. This is the difference from `DIORAMA_HOME`, where the root was named by
    /// somebody who may well already have keys elsewhere.
    #[test]
    fn a_portable_package_holds_config_even_before_the_first_key_is_written() {
        let env = env_of(&[("HOME", HOME)]);
        let m = package(
            &env,
            "/app/bin",
            nothing_here(),
            nothing_here(),
            writable_here(),
        );
        let (path, fired) = rule(Category::Config, &m).expect("resolves");
        assert_eq!(path, PathBuf::from("/app/bin/data"));
        assert_eq!(fired, RULE_PORTABLE);
    }

    #[test]
    fn an_unwritable_portable_root_falls_back_to_the_user_directories() {
        let env = env_of(&[("HOME", HOME), ("XDG_CONFIG_HOME", "/dotfiles/config")]);
        let m = package(
            &env,
            "/media/usb/diorama",
            nothing_here(),
            nothing_here(),
            writable_nowhere(),
        );
        for (category, expected) in [
            (Category::Config, PathBuf::from("/dotfiles/config/diorama")),
            (
                Category::Data,
                PathBuf::from(format!("{HOME}/.local/share/diorama")),
            ),
            (
                Category::Cache,
                PathBuf::from(format!("{HOME}/.cache/diorama")),
            ),
        ] {
            let (path, fired) = root(&m, category);
            assert_eq!(path, expected, "{category:?}");
            assert_ne!(fired, RULE_PORTABLE, "an unusable root is not a root");
        }
        assert_eq!(root(&m, Category::Config).1, RULE_XDG_CONFIG);
    }

    /// Explicit beats inferred: an owner who set `DIORAMA_HOME` is answering the
    /// question, while a directory listing beside an executable is only guessing at
    /// it, and the guess has to lose wherever the two disagree.
    #[test]
    fn a_named_root_outranks_the_portable_marker() {
        let env = env_of(&[("DIORAMA_HOME", "/srv/diorama"), ("HOME", HOME)]);
        let m = Machine {
            exe_dir: Some(PathBuf::from("/app/bin")),
            portable_marker: anything_here(),
            ..named_root(&env, anything_here())
        };
        for category in CATEGORIES {
            let (path, fired) = root(&m, category);
            assert_ne!(path, PathBuf::from("/app/bin/data"), "{category:?}");
            assert!(
                path.starts_with("/srv/diorama"),
                "{category:?} preferred the marker over the named root: {path:?}"
            );
            assert_ne!(fired, RULE_PORTABLE, "{category:?}");
        }
    }

    #[test]
    fn a_package_with_no_marker_is_an_ordinary_install() {
        let env = env_of(&[("HOME", HOME)]);
        let m = Machine {
            exe_dir: Some(PathBuf::from("/usr/bin")),
            ..plain(&env, nothing_here())
        };
        assert_eq!(
            resolve_with(Category::Data, &m).expect("resolves"),
            PathBuf::from(format!("{HOME}/.local/share/diorama"))
        );
    }

    /// A legacy install inside a portable package: the data is already where the
    /// owner keeps it, and the marker beside the executable is the other half of the
    /// same answer, so the two must not fight.
    #[test]
    fn a_portable_package_and_a_legacy_directory_agree_on_the_package() {
        let env = env_of(&[("HOME", HOME)]);
        let m = package(
            &env,
            "/app/bin",
            only_existing(&format!("{HOME}/.diorama")),
            nothing_here(),
            writable_here(),
        );
        assert_eq!(
            resolve_with(Category::Data, &m).expect("resolves"),
            PathBuf::from("/app/bin/data"),
            "the marker says where the package lives; a leftover home directory does not outrank it"
        );
    }

    #[test]
    fn describe_says_which_rule_fired_for_each_root() {
        let env = env_of(&[("HOME", HOME), ("XDG_CONFIG_HOME", "/dotfiles/config")]);
        let report = describe_with(&plain(&env, only_existing(&format!("{HOME}/.diorama"))));
        let pairs = report
            .into_iter()
            .map(|(category, path, rule)| (category, path.to_str().unwrap().to_owned(), rule))
            .collect::<Vec<_>>();
        assert_eq!(
            pairs,
            vec![
                (
                    Category::Config,
                    "/dotfiles/config/diorama".to_owned(),
                    "XDG_CONFIG_HOME"
                ),
                (
                    Category::Data,
                    format!("{HOME}/.diorama"),
                    "$HOME/.diorama still holds assets"
                ),
                (
                    Category::Cache,
                    format!("{HOME}/.cache/diorama"),
                    "$HOME/.cache"
                ),
            ]
        );
    }

    #[test]
    fn describe_names_the_portable_rule_when_the_package_decided() {
        let env = env_of(&[("HOME", HOME)]);
        let m = package(
            &env,
            "/app/bin",
            nothing_here(),
            nothing_here(),
            writable_here(),
        );
        let report = describe_with(&m);
        assert_eq!(report.len(), 3);
        for (category, path, fired) in &report {
            // A reader of the report has to be able to see that this is the package
            // row, not a variable row: no environment value produced this answer.
            assert_eq!(*fired, RULE_PORTABLE, "{category:?}");
            assert_eq!(path, &PathBuf::from("/app/bin/data"), "{category:?}");
        }
    }

    #[test]
    fn describe_says_the_named_root_was_adopted_by_its_contents() {
        let env = env_of(&[("DIORAMA_HOME", "/srv/diorama"), ("HOME", HOME)]);
        let rows = describe_with(&named_root(&env, only_existing("/srv/diorama")));
        let config = rows
            .iter()
            .find(|(category, ..)| *category == Category::Config)
            .expect("config resolved");
        assert_eq!(config.2, RULE_DIORAMA_HOME_CONFIG);
        assert!(
            config.2.contains("keys.toml") && config.2.contains("env.conf"),
            "the report has to name the files that made the adoption safe: {}",
            config.2
        );
    }

    #[test]
    fn describe_omits_a_root_it_could_not_establish() {
        let env = env_of(&[("XDG_CACHE_HOME", "/scratch")]);
        let report = describe_with(&plain(&env, nothing_here()));
        assert_eq!(
            report.into_iter().map(|(c, ..)| c).collect::<Vec<_>>(),
            vec![Category::Cache],
            "a machine with no HOME and no config variable has no config root to print"
        );
    }

    #[test]
    fn the_three_wrappers_agree_with_the_pure_core_on_this_machine() {
        // The real-environment wrappers get no logic of their own, so the only
        // thing to assert is that they still answer with something a caller can
        // use: absolute, or an error naming a variable.
        for (name, got) in [
            ("config", config_dir()),
            ("data", data_dir()),
            ("cache", cache_dir()),
        ] {
            match got {
                Ok(path) => assert!(path.is_absolute(), "{name} resolved to {path:?}"),
                Err(e) => assert!(e.to_string().contains('$'), "{name}: {e}"),
            }
        }
    }

    /// A throwaway directory under the system temp dir, removed on drop.
    ///
    /// The content probes and the writability probe need one: they are the rules
    /// that ask the real disk, and so the ones a stand-in closure cannot answer.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("dio-core-paths-{}-{unique}", std::process::id()));
            std::fs::create_dir_all(&path).expect("scratch directory");
            Scratch(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_emptied_legacy_directory_stops_claiming_the_data_root() {
        let scratch = Scratch::new();

        // The state a migration leaves behind: the directory is there, its assets
        // are not. Accepting this as an install would undo the move.
        assert!(
            !legacy_install_present(scratch.path()),
            "an empty leftover must not hijack the path it was emptied from"
        );

        std::fs::create_dir(scratch.path().join(DEFAULT_CARDS_DIR)).expect("cards directory");
        assert!(
            legacy_install_present(scratch.path()),
            "a card library is an install, even before the first memory is written"
        );

        std::fs::remove_dir(scratch.path().join(DEFAULT_CARDS_DIR)).expect("remove cards");
        std::fs::write(scratch.path().join(DEFAULT_STORE_FILE), b"").expect("store file");
        assert!(
            legacy_install_present(scratch.path()),
            "the database alone is enough to count"
        );
    }

    #[test]
    fn a_flat_root_counts_as_config_only_when_it_holds_a_config_file() {
        let scratch = Scratch::new();
        assert!(
            !flat_config_present(scratch.path()),
            "an empty root — or a root holding only a world — has no credentials to adopt"
        );

        // A directory where a file is expected is not the user's key file.
        std::fs::create_dir(scratch.path().join(DEFAULT_KEYS_FILE)).expect("keys directory");
        assert!(
            !flat_config_present(scratch.path()),
            "a directory named keys.toml is not a key file"
        );
        std::fs::remove_dir(scratch.path().join(DEFAULT_KEYS_FILE)).expect("remove it");

        std::fs::write(scratch.path().join(DEFAULT_ENV_FILE), b"").expect("env file");
        assert!(
            flat_config_present(scratch.path()),
            "the env overlay alone means this root is already somebody's config"
        );

        std::fs::write(scratch.path().join(DEFAULT_KEYS_FILE), b"").expect("keys file");
        assert!(flat_config_present(scratch.path()));
    }

    #[test]
    fn a_portable_package_is_recognised_by_either_marker() {
        let scratch = Scratch::new();
        assert!(
            !portable_marker_present(scratch.path()),
            "an ordinary build directory is not a package"
        );

        std::fs::create_dir(scratch.path().join(PORTABLE_DATA_DIR)).expect("data directory");
        assert!(
            portable_marker_present(scratch.path()),
            "assets already beside the executable are the evidence"
        );

        std::fs::remove_dir(scratch.path().join(PORTABLE_DATA_DIR)).expect("remove data");
        std::fs::write(scratch.path().join(PORTABLE_MARKER_FILE), b"").expect("marker file");
        assert!(
            portable_marker_present(scratch.path()),
            "the marker alone must work, before the package has ever been run"
        );

        // A directory named `data` where a file is expected, and vice versa, are
        // both refusals: the marker says a package is here, not that something
        // happens to share the name.
        let wrong = Scratch::new();
        std::fs::create_dir(wrong.path().join(PORTABLE_MARKER_FILE)).expect("marker directory");
        assert!(!portable_marker_present(wrong.path()));
        std::fs::write(wrong.path().join(PORTABLE_DATA_DIR), b"").expect("data file");
        assert!(!portable_marker_present(wrong.path()));
    }

    #[test]
    fn the_writability_probe_creates_what_it_can_and_refuses_what_it_cannot() {
        let scratch = Scratch::new();

        // A package's `data/` that has not been unpacked yet: creating it is the
        // point, so a missing root is not a refusal.
        let nested = scratch.path().join("newer").join(PORTABLE_DATA_DIR);
        assert!(
            dir_is_writable(&nested),
            "the rule must be able to make the root"
        );
        assert!(nested.is_dir(), "and the root is left in place to be used");

        // A parent that exists as a *file*: no amount of trying creates this one,
        // and the answer has to be "not writable" rather than a panic or a half-made
        // directory.
        std::fs::write(scratch.path().join("afile"), b"x").expect("file");
        assert!(
            !dir_is_writable(&scratch.path().join("afile").join("data")),
            "a path through a file is not a root"
        );

        // The probe deletes what it writes: a check that leaves debris behind would
        // be the resolver creating files in the user's root for no reason.
        assert!(
            !scratch.path().join(WRITE_PROBE_FILE).exists(),
            "the write probe left its file behind"
        );
    }
}
