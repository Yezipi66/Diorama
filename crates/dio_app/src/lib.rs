//! Diorama orchestration — where the layers are finally held at once.
//!
//! # Why this crate exists
//!
//! It was forced by the dependency graph, not chosen for tidiness.
//!
//! `dio_llm` depends on `dio_core`, so `dio_core` can never depend on
//! `dio_llm`. But every command the CLI understands is dispatched by
//! `dio_core::dispatch`. That means **the existing dispatcher structurally
//! cannot reach the write gate** — no amount of care inside `dio_core` fixes
//! it, because the arrow points the wrong way.
//!
//! That left two options: put the wiring in the `dio_cli` binary, or make a
//! library for it. A `[[bin]]` target has no importable public API, so anything
//! written there is unreachable from `tests/` and can only be exercised by
//! spawning a process. The project's habit is the opposite — `hub_wiring.rs`
//! exists specifically to prove the pieces compose *from outside, through the
//! public API*. Putting orchestration somewhere that forbids such a test would
//! trade the one check that has repeatedly caught real design problems for one
//! fewer directory.
//!
//! So: orchestration is a library, and `dio_cli` goes back to being what its
//! own doc comment already claims it is — a process shell.
//!
//! ```text
//!   dio_cli  ->  dio_app  ->  dio_llm  ->  dio_core
//!                    \______________________^
//! ```
//!
//! # What it does today
//!
//! Four use cases. [`judge`] is the write gate — deliberately the smallest
//! thing that makes the whole stack run, because the stack had never been run.
//! [`cards`] reads a cast off the disk, and now also adds to one: the number a
//! new character is given has to come from something that remembers the numbers
//! already given out, and that record lives beside the cards. Both halves are
//! here rather than beside the card type because `dio_core` does no file I/O at
//! all and that is worth keeping.
//!
//! [`memory`] adds `remember` and `recall`; [`store`] says where the database
//! is. They arrived late for an embarrassing reason. Until they did, every
//! caller of `SqliteCharacterMemoryRepository::open` in the workspace was a test
//! opening a `tempfile::tempdir()` — so the memory module had never once
//! survived the process that wrote to it. The suite was green and the module
//! was unusable at the same time, and nothing in the suite could tell the
//! difference, because the one question it never asked was whether the file was
//! still there afterwards.
//!
//! Commands not recognised here fall through to [`dio_core::dispatch`], so the
//! existing surface is untouched.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::fmt;

use dio_core::session::CharacterId;

/// Noticing a Ctrl-C that arrives while a reply is in flight, where the line
/// editor cannot see it. Always present; it does nothing in a build with no
/// terminal, which is the behaviour that existed before it.
pub mod base64;
pub mod bg_jobs;
pub mod card_apply;
pub mod card_gate;
pub mod card_gen;
pub mod card_gen_handler;
pub mod card_gen_tool;
pub mod card_gen_tools;
pub mod card_pending;
pub mod cards;
pub mod chapter_book;
/// `.char`: one character as one file. An export/import format, deliberately
/// *not* a second storage layout — the cast on disk and the SQLite version chain
/// remain the editing source, and this is the path a character takes to somebody
/// else. The id never travels; it is minted on arrival.
pub mod char_exchange;
/// Mechanical Character Card V1/V2/V3 interchange parsing (JSON, PNG and charx).
pub mod char_interop;
pub mod chat;
/// One conversation, driven inside this process: no child, no pipes, no
/// per-conversation environment. The engine loop is unchanged — this is its
/// reader, its writer, and the outcome mapping a host can branch on.
pub mod chat_session;
pub mod chat_tools;
pub mod companion;
pub mod config;
pub mod director;
pub mod director_cast;
pub mod director_decider;
pub mod director_llm;
pub mod display;
pub mod divergence;
/// `diorama doctor`: ask each configured role endpoint what it actually is. The
/// only caller of `dio_llm`'s endpoint probe, which by its own contract runs when
/// a human asks and never on its own.
pub mod doctor;
/// 「帮我回复」：让对话模型替玩家写一句，填进输入框（不写库、不进对话循环）。
pub mod draft_reply;
pub mod drain;
pub mod dump;
pub mod dump_chat;
/// The endpoint registry: one record per gateway, editable in the settings
/// page, projected onto the five lanes `env.conf` actually carries.
pub mod endpoints;
pub mod extract;
pub mod host_protocol;
/// 图片输入：这次请求带哪些图、怎么读成可发送的样子。
pub mod image_input;
pub mod import_refine;
pub mod instance_edit;
pub mod interrupt;
pub mod judge;
pub mod lane_probe;
pub mod long_term;
pub mod lore;
pub mod lore_ui;
pub mod lorebook_inject;
pub mod map_moves;
pub mod memory;
pub mod memory_merge;
pub mod multi_char;
pub mod note_slot;
/// Who is looking, passed rather than inferred. Nothing reads differently today
/// — the default is the backend's own view — but the question is now answerable,
/// which is what a second reader needs and what this process could not do.
pub mod perspective;
pub mod portrait;
pub mod portrait_lane;
pub mod portrait_openai;
pub mod portrait_sdwebui;
pub mod prompt_templates;
/// 「重写这条回复」：生成几句候选，挑一句替换（只换文案，不动轮次）。
pub mod reply_rewrite;
/// Terminal line editing. Present only in a `rich-input` build; a build without
/// it links no terminal library and reads bytes, which is what every test does.
#[cfg(feature = "rich-input")]
pub mod rich_input;
pub mod role_world_counter;
pub mod role_world_inject;
pub mod role_world_job;
pub mod role_world_prompt;
pub mod role_world_tool;
pub mod round_cancel;
pub mod self_write;
pub mod self_write_counter;
pub mod session;
pub mod state_llm;
pub mod state_llm_http;
pub mod store;
#[cfg(test)]
mod test_http;
pub mod tool_call;
/// 语音一路：角色音色、OpenAI 兼容 `/audio/speech`、音频缓存。
pub mod tts_lane;
pub mod unanswered;
pub mod voice;
pub mod world_activity;
pub mod world_plan;

pub use cards::{create_card_full, CardLibrary, CardLoadError, IdNamespace, LoadedCard, MintError};
pub use chat::{
    run_chat, run_chat_extracting, run_chat_multi_char, run_chat_source, ChatArgs, Leaving,
    LineSource, PipedLines, Spoken,
};
pub use config::Settings;
pub use dump::{Dump, DumpObserver};
pub use extract::{extract_if_due, Extracted, Observer};
pub use judge::{Backend, Judged};
pub use memory::{RecallArgs, RememberArgs};
#[cfg(feature = "rich-input")]
pub use rich_input::RichLines;

/// Failures surfaced by the orchestration layer.
///
/// Not `Clone`: `dio_core::CliError` is not, and widening it here purely to
/// derive a trait this layer never uses would be the tail wagging the dog.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AppError {
    /// A command handled by the core dispatcher failed.
    Core(dio_core::CliError),
    /// The hub could not resolve or admit the requested role.
    Hub(dio_llm::HubError),
    /// The write model failed. Always degradable — see
    /// [`judge::degradation_note`].
    Write(dio_llm::WriteModelError),
    /// A character card, or a directory of them, could not be loaded.
    Cards(cards::CardLoadError),
    /// A new character could not be numbered, or could not be written down.
    Mint(cards::MintError),
    /// The memory store could not be opened, written to, or read.
    ///
    /// Carries a message rather than the typed error: `dio_store::StoreError`
    /// derives neither `PartialEq` nor `Eq`, and widening this enum's derives
    /// to admit it would cost every existing caller its equality checks.
    Memory(String),
    /// A turn could not be assembled from what was recalled.
    Turn(String),
    /// Reading from the terminal, or writing to it, failed.
    ///
    /// Only a command that talks to a live terminal can produce this; every
    /// other command in this layer returns its output as a string and lets the
    /// process shell do the writing. Carries a message for the same reason
    /// [`AppError::Memory`] does: `std::io::Error` is neither `PartialEq` nor
    /// `Eq`, and widening this enum's derives to admit it would cost every
    /// existing caller its equality checks.
    Io(String),
    /// The arguments did not make sense.
    Usage(String),
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppError::Core(e) => write!(f, "{e}"),
            AppError::Hub(e) => write!(f, "{e}"),
            AppError::Write(e) => write!(f, "{e}"),
            AppError::Cards(e) => write!(f, "{e}"),
            AppError::Mint(e) => write!(f, "{e}"),
            AppError::Memory(msg) => write!(f, "{msg}"),
            AppError::Turn(msg) => write!(f, "{msg}"),
            AppError::Io(msg) => write!(f, "{msg}"),
            AppError::Usage(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for AppError {}

impl From<dio_core::CliError> for AppError {
    fn from(e: dio_core::CliError) -> Self {
        AppError::Core(e)
    }
}

impl From<dio_llm::HubError> for AppError {
    fn from(e: dio_llm::HubError) -> Self {
        AppError::Hub(e)
    }
}

impl From<dio_llm::WriteModelError> for AppError {
    fn from(e: dio_llm::WriteModelError) -> Self {
        AppError::Write(e)
    }
}

impl From<cards::CardLoadError> for AppError {
    fn from(e: cards::CardLoadError) -> Self {
        AppError::Cards(e)
    }
}

impl From<cards::MintError> for AppError {
    fn from(e: cards::MintError) -> Self {
        AppError::Mint(e)
    }
}

/// Parsed arguments for the `judge` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JudgeArgs {
    /// The candidate memory body, in placeholder form.
    pub body: String,
    /// Session identifier for the scope.
    pub session: String,
    /// Character whose memory this candidate would be written into.
    ///
    /// Typed rather than `String`, and parsed here rather than deep inside
    /// [`judge::scope_of`], because this is where the value arrives from
    /// outside. A raw string would stay unchecked all the way down to a
    /// `CharacterId::new` that panics on a typo -- which is a crash report
    /// where a usage message belongs.
    pub character: CharacterId,
    /// Bodies already recorded, for `AlreadyKnown` detection.
    pub known: Vec<String>,
}

/// Session used when `--session` is omitted.
pub const DEFAULT_SESSION: &str = "S-CLI";
// There is deliberately no `DEFAULT_CHARACTER`.
//
// There used to be one, spelled `char_000001FF`, so that `judge` would run with
// no flags. It was a character that did not exist, and every judgment made
// without `--character` was filed under it.
//
// That was survivable only for as long as nothing read the scope: no backend
// reads `WriteRequest.scope` today. The moment one does, a default turns "I
// forgot to say who" into "write it into this stranger's memory" -- silently,
// because a well-formed id is indistinguishable from a chosen one once it is
// on disk. And now that ids are issued from a counter (see
// [`cards::mint_character_id`]), a hard-coded id is worse than a placeholder:
// it is a number the allocator can legitimately hand to a real character
// later, at which point they inherit every judgment ever made by accident.
//
// A session id has no such problem -- it names a conversation, not a person --
// so [`DEFAULT_SESSION`] stays.

impl JudgeArgs {
    /// Parse `judge`'s arguments (everything after the subcommand).
    ///
    /// Hand-rolled rather than pulling in an argument-parsing crate: this is
    /// four flags, and the workspace's dependency discipline is strict enough
    /// that `rusqlite` is bundled and the ONNX runtime is optional. One
    /// developer-facing subcommand does not justify a new tree of dependencies.
    ///
    /// `--known` repeats rather than taking a delimited list, because memory
    /// bodies are prose and any delimiter chosen would eventually appear inside
    /// one.
    pub fn parse(args: &[String]) -> Result<Self, AppError> {
        let mut body: Option<String> = None;
        let mut session = DEFAULT_SESSION.to_owned();
        let mut character: Option<String> = None;
        let mut known: Vec<String> = Vec::new();

        let mut i = 0;
        while i < args.len() {
            let flag = args[i].as_str();
            match flag {
                "--body" => body = Some(value_after(args, i, "--body")?),
                "--session" => session = value_after(args, i, "--session")?,
                "--character" => character = Some(value_after(args, i, "--character")?),
                "--known" => known.push(value_after(args, i, "--known")?),
                other if other.starts_with('-') => {
                    return Err(AppError::Usage(format!(
                        "unknown option '{other}' for judge (try --help)"
                    )))
                }
                other => {
                    // A bare positional is nearly always an unquoted body whose
                    // spaces split it into several arguments. Saying so is more
                    // useful than "unexpected argument".
                    return Err(AppError::Usage(format!(
                        "unexpected argument '{other}' — did you forget to quote the body?"
                    )));
                }
            }
            i += 2;
        }

        let body =
            body.ok_or_else(|| AppError::Usage("judge requires --body <TEXT>".to_owned()))?;
        if body.trim().is_empty() {
            return Err(AppError::Usage("--body must not be blank".to_owned()));
        }

        // Checked after the body so that a bare `judge` still complains about
        // the thing the caller most obviously forgot.
        let character = character.ok_or_else(|| {
            AppError::Usage(
                "judge requires --character <ID>: a memory has to belong to somebody, \
                 and there is no such thing as a default person"
                    .to_owned(),
            )
        })?;
        // `try_new`, not `new`: this value came off a command line, and a
        // mistyped id is a thing to be told about, not a panic.
        let character = CharacterId::try_new(&character)
            .map_err(|e| AppError::Usage(format!("--character: {e}")))?;

        Ok(JudgeArgs {
            body,
            session,
            character,
            known,
        })
    }
}

/// The argument following the flag at `i`, or a usage error naming the flag.
///
/// A free function rather than a closure: a closure would borrow `i` for the
/// rest of the loop body, and the loop advances `i` at the end of it.
fn value_after(args: &[String], i: usize, what: &str) -> Result<String, AppError> {
    args.get(i + 1)
        .cloned()
        .ok_or_else(|| AppError::Usage(format!("missing value after {what}")))
}

/// Help text: the core dispatcher's, plus the commands this layer adds.
///
/// Composed rather than copied, so a command added in `dio_core` shows up here
/// without anyone remembering to mirror it.
pub fn help_text() -> String {
    let core = dio_core::help_text();
    let extra = format!(
        "\nORCHESTRATION COMMANDS:
  cards <DIR>           Load every *.json card in DIR and list the cast
  cards new <DIR>       Issue the next id in DIR and write a card carrying it
        --name <NAME> --species <TEXT> --identity <TEXT>   all three required
        [--user]              number it in the `user_` namespace: your own
                              persona, from the same counter as the cast
  chat                  Talk to one character, and keep talking
        --cards <DIR>         required; the cast
        --character <ID>      required; who you are talking to
        --user <ID>           required; your own persona card
        [--session <ID>]      default: the story spoken in most recently
        [--new]               start a new story instead of resuming one
        [--window <N>]        past turns shown to the model; default: {win}
        [--store <PATH>]      default: {store}
        [--dump <PATH>]       append what extraction asked and answered
  judge --body <TEXT>   Run the write gate over one candidate memory
        [--session <ID>]      default: {DEFAULT_SESSION}
        --character <ID>      required; whose memory this would become
        [--known <TEXT>]      repeatable; already-recorded bodies
  doctor                Ask each configured role endpoint to describe itself
        [--role <NAME>]       write | chat | director | state; default: all four
        Prints what THIS process resolved — base URL, model, timeout, credential
        fingerprint — and then whether the endpoint lists models, whether the
        configured model is one of them, and any context window it volunteered.
        Reaching an endpoint needs the llm-http feature; without it nothing is
        probed, and the report says so instead of looking like a clean bill of
        health.
  remember              Force-write one memory into the store on disk
        --body <TEXT>         required; the memory, in placeholder form
        --character <ID>      required; whose memory this becomes
        --speaker <ID>        required; who said it — provenance, not ownership
        [--session <ID>]      default: {DEFAULT_SESSION}
        [--key <TEXT>]        idempotency key; derived from the write if omitted
        [--store <PATH>]      default: {store}
  lore                  Replay the world's rules into the next turn
        [--session <ID>]      default: {DEFAULT_SESSION}
  lore set              Write a new version of the world
        --text <TEXT>         the canon; required unless the world already has one
        --rules <TEXT>        true but not widely held; kept when omitted
        --reason <TEXT>       why this version; shown in `lore log`
  lore log              List the version chain, newest first
  lore revert           Restore an earlier version by appending it
        --to <N>             required; the version to restore (0 is the first)
        [--reason <TEXT>]     why
        [--store <PATH>]      default: {store}
  recall                Retrieve scope-bound candidates and render one turn
        --query <TEXT>        required; what is being asked
        --character <ID>      required; whose memory to search
        --cards <DIR>         required; the cast stored ids are read through
        [--session <ID>]      default: {DEFAULT_SESSION}
        [--store <PATH>]      default: {store}

ENVIRONMENT:
  every name below is consulted in `<config root>/env.conf` first and then in
  the process environment, so a value saved in the settings page is what the
  terminal runs with too. `diorama doctor` prints that file and, per role,
  which of the two supplied the endpoint.
  {}    default: {}
  {}       default: {}
  {}   optional, whole seconds
  {}     default: {}
  {}        default: {}
  {}    optional, whole seconds
  {}       on|off (default: off)
  {}   optional; with {}, registers the director role
  {}     optional; with {}, registers the state role
  DIORAMA_KEY_WRITE          credential for the write role (optional)
  DIORAMA_KEY_CHAT           credential for the chat role (optional)
  DIORAMA_KEY_DIRECTOR       credential for the director role (optional)
  DIORAMA_KEY_STATE          credential for the state role (optional)
  DIORAMA_STORE              the memory database; overridden by --store
  DIORAMA_HOME               the data root the default --store is built from

BUILD:
  the default build answers with the offline stub; build with
  `--features llm-http` to reach a real endpoint. `chat` prints the backend
  that actually answered, read off the backend itself, so the two builds can
  never be mistaken for one another.

  thinking models: DIORAMA_CHAT_THINKING is off by default, which asks the
  provider to skip its reasoning trace instead of paying for one on every line
  of dialogue. Turn it on if your provider rejects the request outright. A
  reply is never edited after the fact -- a transcript holds exactly what was
  generated -- so this is the only place the choice can be made.
",
        config::ENV_WRITE_ENDPOINT,
        config::DEFAULT_WRITE_ENDPOINT,
        config::ENV_WRITE_MODEL,
        config::DEFAULT_WRITE_MODEL,
        config::ENV_WRITE_TIMEOUT_SECS,
        config::ENV_CHAT_ENDPOINT,
        config::DEFAULT_CHAT_ENDPOINT,
        config::ENV_CHAT_MODEL,
        config::DEFAULT_CHAT_MODEL,
        config::ENV_CHAT_TIMEOUT_SECS,
        config::ENV_CHAT_THINKING,
        config::ENV_DIRECTOR_ENDPOINT,
        config::ENV_DIRECTOR_MODEL,
        config::ENV_STATE_ENDPOINT,
        config::ENV_STATE_MODEL,
        win = chat::DEFAULT_WINDOW_TURNS,
        store = store_default_hint(),
    );
    format!("{core}{extra}")
}

/// The `--store` default, in the form help text prints.
///
/// Rendered rather than asserted. `default: $HOME/.diorama/memory.db` was a
/// guess about the machine, and on one where `DIORAMA_HOME` is set — or where
/// `HOME` is not — the guess named a database the program would never open.
/// Help that points at the wrong file is how a user ends up writing a world they
/// did not mean to, so when there is no default to name the line says which
/// variables would create one instead of inventing a path.
fn store_default_hint() -> String {
    match dio_core::paths::data_dir() {
        Ok(root) => root.join(store::DEFAULT_STORE_FILE).display().to_string(),
        Err(e) => e.to_string(),
    }
}

/// Dispatch a command line.
///
/// Handles the orchestration commands and delegates everything else to
/// [`dio_core::dispatch`], so this layer is additive: no existing command
/// changes behaviour by being routed through it.
///
/// Pure in the same sense `dio_core::dispatch` is — it returns the text to
/// print instead of printing — except that `judge` performs the I/O its whole
/// purpose is to perform.
pub fn dispatch(args: &[String]) -> Result<String, AppError> {
    match args.first().map(String::as_str) {
        // Intercepted so the added commands are discoverable; every other
        // core command falls straight through.
        None | Some("-h") | Some("--help") | Some("help") => Ok(help_text()),
        Some("cards") => run_cards(&args[1..]),
        // Named here even though it cannot run here. `chat` reads while it
        // runs, and this function returns one finished string, so it is driven
        // from the process shell instead. Falling through would have sent it to
        // `dio_core::dispatch`, which would answer "unknown command" about a
        // command that exists -- the least useful thing it could say.
        Some("chat") => Err(AppError::Usage(
            "chat is interactive, so it does not go through dispatch: run it from \
             the command line, or call dio_app::chat::run_chat"
                .to_owned(),
        )),
        Some("judge") => run_judge(&JudgeArgs::parse(&args[1..])?),
        // The one command here that reaches the network, and the only place
        // `dio_llm`'s probe is called in production. Kept on this path rather than
        // intercepted in the CLI shell so the shell stays a shell.
        Some("doctor") => doctor::run(&doctor::DoctorArgs::parse(&args[1..])?),
        Some("remember") => memory::run_remember(&RememberArgs::parse(&args[1..])?),
        Some("recall") => memory::run_recall(&RecallArgs::parse(&args[1..])?),
        // feat/worldview: the plan's fallback for a conversation that stopped
        // behaving as if this world exists. Not a viewer — the world is a
        // document the author wrote and has in the file they typed it into.
        Some("lore") => lore::run_lore(&lore::LoreArgs::parse(&args[1..])?),
        _ => dio_core::dispatch(args).map_err(AppError::from),
    }
}

/// Execute the `cards` use case: load a directory and list what is in it.
///
/// There is deliberately no default directory. A cast lives wherever its
/// author put it, and guessing would mean the command sometimes reports an
/// empty cast for a path the caller never named.
fn run_cards(args: &[String]) -> Result<String, AppError> {
    match args.first().map(String::as_str) {
        Some("new") => run_cards_new(&args[1..]),
        _ => run_cards_list(args),
    }
}

/// List a directory's cast.
fn run_cards_list(args: &[String]) -> Result<String, AppError> {
    let dir = match args {
        [dir] => dir,
        _ => {
            return Err(AppError::Usage(
                "cards takes exactly one directory: cards <DIR>".to_owned(),
            ))
        }
    };
    let library = cards::CardLibrary::load_dir(dir)?;
    Ok(cards::render(&library))
}

/// Issue the next id in a directory and write a card carrying it.
///
/// Every field is required. The alternative — filling in a species and an
/// identity so the command is shorter — would put a character in the cast that
/// nobody wrote, which is the same mistake as a placeholder id.
///
/// The checks happen in this order for a reason: nothing reaches
/// [`cards::create_card_in`] until the arguments are complete, so a mistyped
/// command cannot burn an id on its way to failing.
///
/// `--user` writes the author's own persona instead of a cast member. Same
/// command, same fields, same counter; only the id's prefix differs. `chat`
/// requires one, because every turn is filed under whoever spoke it.
fn run_cards_new(args: &[String]) -> Result<String, AppError> {
    let mut dir: Option<String> = None;
    let mut name: Option<String> = None;
    let mut species: Option<String> = None;
    let mut identity: Option<String> = None;
    // Cast unless told otherwise: the common case by far is writing somebody
    // for the story, and there is one persona per author.
    let mut namespace = cards::IdNamespace::Cast;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            // A switch, not a flag with a value, so it advances by one where
            // every other option here advances by two.
            "--user" => {
                namespace = cards::IdNamespace::User;
                i += 1;
            }
            "--name" => {
                name = Some(value_after(args, i, "--name")?);
                i += 2;
            }
            "--species" => {
                species = Some(value_after(args, i, "--species")?);
                i += 2;
            }
            "--identity" => {
                identity = Some(value_after(args, i, "--identity")?);
                i += 2;
            }
            other if other.starts_with('-') => {
                return Err(AppError::Usage(format!(
                    "unknown option '{other}' for cards new (try --help)"
                )))
            }
            other => {
                if dir.is_some() {
                    return Err(AppError::Usage(format!(
                        "cards new takes one directory, and already had one before '{other}'"
                    )));
                }
                dir = Some(other.to_owned());
                i += 1;
            }
        }
    }

    let dir = dir.ok_or_else(|| {
        AppError::Usage("cards new requires a directory: cards new <DIR> ...".to_owned())
    })?;
    let name = required(name, "--name")?;
    let species = required(species, "--species")?;
    let identity = required(identity, "--identity")?;

    let loaded = cards::create_card_in(&dir, namespace, &name, &species, &identity)?;
    Ok(format!(
        "{}  {}  ({})\n",
        loaded.card.character_id,
        loaded.card.core.name,
        loaded.path.display()
    ))
}

/// A required flag's value, or a usage error naming the flag that is missing.
fn required(value: Option<String>, what: &str) -> Result<String, AppError> {
    match value {
        Some(v) if !v.trim().is_empty() => Ok(v),
        Some(_) => Err(AppError::Usage(format!("{what} must not be blank"))),
        None => Err(AppError::Usage(format!("cards new requires {what} <TEXT>"))),
    }
}

/// Execute the `judge` use case and render the result.
fn run_judge(args: &JudgeArgs) -> Result<String, AppError> {
    let hub = Settings::from_files().build_hub()?;
    let scope = judge::scope_of(&args.session, &args.character);
    let known: Vec<&str> = args.known.iter().map(String::as_str).collect();

    let request = dio_llm::WriteRequest {
        scope: &scope,
        body: &args.body,
        known: &known,
    };

    match judge::run(&hub, &dio_llm::Role::write(), &request) {
        Ok(judged) => Ok(judge::render(&judged)),
        Err(AppError::Write(e)) => {
            // A write-gate failure is degradable by contract, so it is reported
            // as an outcome rather than raised as a process failure. Exiting
            // non-zero here would teach a caller to treat "the memory writer
            // was busy" as "the turn failed".
            Ok(format!(
                "verdict:    UNJUDGED\nreason:     {e}\nwhat now:   {}\n",
                judge::degradation_note(&e)
            ))
        }
        Err(other) => Err(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn judge_args_need_a_body() {
        let err = JudgeArgs::parse(&[]).unwrap_err();
        assert!(matches!(err, AppError::Usage(_)), "{err:?}");
        assert!(err.to_string().contains("--body"), "{err}");
    }

    #[test]
    fn a_blank_body_is_rejected_before_any_request() {
        // Sending whitespace to a model costs a round trip to be told nothing.
        let err = JudgeArgs::parse(&args(&["--body", "   "])).unwrap_err();
        assert!(err.to_string().contains("blank"), "{err}");
    }

    fn judge_args(items: &[&str]) -> Vec<String> {
        let mut all = vec!["--character".to_string(), "char_00000002".to_string()];
        all.extend(items.iter().map(|s| s.to_string()));
        all
    }

    #[test]
    fn the_session_still_has_a_default_but_the_character_does_not() {
        // A session id names a conversation, so inventing one costs nothing. A
        // character id names a person, and inventing one files a memory under
        // somebody who was never chosen.
        let a = JudgeArgs::parse(&judge_args(&["--body", "x"])).unwrap();
        assert_eq!(a.session, DEFAULT_SESSION);
        assert_eq!(a.character.as_str(), "char_00000002");
        assert!(a.known.is_empty());
    }

    #[test]
    fn judge_refuses_to_pick_a_character_for_you() {
        let err = JudgeArgs::parse(&args(&["--body", "x"])).unwrap_err();
        assert!(matches!(err, AppError::Usage(_)), "{err:?}");
        assert!(err.to_string().contains("--character"), "{err}");
    }

    #[test]
    fn a_mistyped_character_is_a_usage_error_not_a_panic() {
        // The old `scope_of` reached `CharacterId::new`, which panics. A typo
        // on a command line deserves a sentence, not a backtrace.
        let err = JudgeArgs::parse(&args(&["--body", "x", "--character", "CH-LUCHI"])).unwrap_err();
        assert!(matches!(err, AppError::Usage(_)), "{err:?}");
        assert!(err.to_string().contains("--character"), "{err}");
    }

    #[test]
    fn known_accumulates_across_repeats() {
        let a = JudgeArgs::parse(&judge_args(&[
            "--body", "x", "--known", "a b", "--known", "c d",
        ]))
        .unwrap();
        assert_eq!(a.known, vec!["a b".to_string(), "c d".to_string()]);
    }

    #[test]
    fn a_missing_flag_value_is_a_usage_error_not_a_panic() {
        let err = JudgeArgs::parse(&args(&["--body"])).unwrap_err();
        assert!(err.to_string().contains("missing value"), "{err}");
    }

    #[test]
    fn an_unquoted_body_gets_a_pointed_message() {
        let err = JudgeArgs::parse(&args(&["--body", "hello", "world"])).unwrap_err();
        assert!(err.to_string().contains("quote"), "{err}");
    }

    #[test]
    fn unknown_options_do_not_silently_become_the_body() {
        let err = JudgeArgs::parse(&args(&["--boddy", "x"])).unwrap_err();
        assert!(err.to_string().contains("unknown option"), "{err}");
    }

    #[test]
    fn core_commands_still_work_through_this_layer() {
        let out = dispatch(&args(&["hello"])).expect("delegation");
        assert!(out.contains("Hello from Diorama"), "{out}");
    }

    #[test]
    fn core_errors_survive_delegation_with_their_type_intact() {
        let err = dispatch(&args(&["frobnicate"])).unwrap_err();
        match err {
            AppError::Core(dio_core::CliError::UnknownCommand(c)) => assert_eq!(c, "frobnicate"),
            other => panic!("expected the core error to pass through, got {other:?}"),
        }
    }

    #[test]
    fn help_lists_both_layers() {
        let h = help_text();
        assert!(h.contains("hello"), "core commands missing: {h}");
        assert!(h.contains("judge"), "orchestration commands missing: {h}");
        assert!(h.contains("DIORAMA_WRITE_ENDPOINT"), "{h}");
    }

    /// A command nobody can find is a command that does not exist.
    ///
    /// The two director/state names ride along because they are the ones that
    /// were only ever reachable as string literals, and the settings page and the
    /// child process have to agree on them character for character.
    #[test]
    fn help_lists_the_doctor_command_and_the_roles_it_checks() {
        let h = help_text();
        assert!(h.contains("doctor"), "the doctor command is missing: {h}");
        assert!(h.contains("DIORAMA_DIRECTOR_ENDPOINT"), "{h}");
        assert!(h.contains("DIORAMA_DIRECTOR_MODEL"), "{h}");
        assert!(h.contains("DIORAMA_STATE_ENDPOINT"), "{h}");
        assert!(h.contains("DIORAMA_STATE_MODEL"), "{h}");
    }

    #[test]
    fn help_says_which_backend_this_build_uses() {
        // Someone reading --help in the default build must not go looking for
        // why their local model was never contacted.
        assert!(help_text().contains("llm-http"), "{}", help_text());
    }
}
pub mod slash;
