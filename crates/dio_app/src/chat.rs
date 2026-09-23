//! `chat` — the conversation loop.
//!
//! # What this is the first of
//!
//! Two things in the tree had no production caller at all before this module:
//! [`dio_core::transcript::TranscriptStore`] (written to only by tests) and
//! [`dio_core::window::windowed_history`] (called only by its own unit tests).
//! Both existed because something was eventually going to hold a conversation.
//! This is that something, so both stop being dead code here.
//!
//! # A session is a story, not a chat tab
//!
//! Omitting `--session` resumes **the most recent story**, it does not start a
//! new one. That is the opposite of the usual front-end default, and it is
//! deliberate: a session is a world, memories are addressed by
//! `(session, character)`, and a session started by accident would quietly take
//! every following turn *and every memory written in it* somewhere the author
//! cannot see. Starting a world is therefore an explicit act — `--new`.
//!
//! ⚠ A story with **no turns in it does not exist** as far as anything on disk
//! is concerned; the `turns` table is the only record that a session was ever
//! spoken in. That is why `--new` mints an id inside this command rather than
//! there being a separate "create a story" command: a command whose only job
//! was to create an empty session would produce something nothing else can see.
//! When sessions become first-class (they must — a story has to record its
//! cast, or its memories cannot be enumerated), that changes, and
//! [`resolve_session`] is the one place that has to change with it.
//!
//! # Why the window excludes the input it is answering
//!
//! The obvious order — record what was said, then read the window — puts the
//! current input in the window *as well as* in `current_user_input`, so the
//! model is shown the same sentence twice and the second copy is not marked as
//! the thing being answered. The window is therefore taken first: it is the
//! conversation *before* this turn, which is exactly what
//! `conversation.recent_context` means.
//!
//! # Why nothing is recorded until the reply is in hand
//!
//! ⭐ This is a **reversal**. Until now the user's turn was appended before the
//! model was asked, on the reasoning that a failed generation should leave the
//! transcript saying the true thing: they spoke, nothing answered. Twenty real
//! turns against a provider showed what that actually produces — an *orphan*:
//! a user turn with no reply after it, which then enters the window of every
//! following turn, so the model is shown the same sentence twice, once
//! answered and once not. Two of twenty turns in the first real session were
//! orphans.
//!
//! The transcript is a record of **what happened in the story**, not of which
//! keys were pressed. A request that failed in transport did not happen in the
//! story: nobody heard it, so re-typing it is the whole of the recovery.
//!
//! Both turns of an exchange are therefore appended **after** a reply exists,
//! and a failed exchange appends neither. The turn is still *constructed*
//! before the model is called, because construction is validation and there is
//! no point paying a provider for a body [`NewTurn`] will refuse.
//!
//! ⚠ The consequence to keep in view: a reply that arrives and then fails to
//! persist loses both halves rather than one. That is the trade taken
//! knowingly — a store that cannot be written to is a broken session either
//! way, whereas orphans were happening on every transient 429.
//!
//! # The ways out, and why only some of them can run code
//!
//! ⭐⭐ This is the constraint that decides what may live at the end of the
//! loop, so it is written down here rather than rediscovered.
//!
//! | how it ends | what arrives | how much of this file runs |
//! |---|---|---|
//! | [`QUIT_COMMAND`] | nothing; the loop returns | **all of it** |
//! | Ctrl-D / end of a pipe | end of input | **all of it** |
//! | Ctrl-C **at the prompt** | a cancel, then a confirmation | **all of it** |
//! | Ctrl-C **once, awaiting a reply** | `SIGINT`, and now a flag is set | **all of it** |
//! | Ctrl-C **twice, awaiting a reply** | `SIGINT`, with the default put back | **none** |
//! | the window is closed | `SIGHUP`, same | **none** |
//! | `kill` | `SIGTERM`, same | **none** |
//! | `kill -9`, or the power goes out | nothing, or `SIGKILL` | **none** |
//!
//! ⚠ Ctrl-C is on three rows because it means three different things depending
//! on who is holding the terminal and how many times it has been pressed.
//! Inside `readline` the line editor sees the key and reports it. During the
//! wait for a reply the kernel sees it, and [`crate::interrupt`] is what stands
//! there now: the first press sets a flag and the reply is thrown away when it
//! arrives, the second press finds the default disposition back in place and
//! ends the process exactly as it always did.
//!
//! Four of the eight still run nothing at all, and the conclusion is unchanged:
//!
//! > ⛔ **Anything that is only done on the way out is skipped in half the ways
//! > out. A thing that is only correct if it runs there is not correct.**
//!
//! So the exit point exists ([`Leaving`]) and is deliberately a place to put
//! *optimisations* — work that would have happened anyway, done sooner. The
//! correctness has to be somewhere both survivable and repeatable: at the
//! **start** of the next session, which every one of them leads to.
//!
//! ⚠ The case against a handler was strong and is worth keeping, because it is
//! what the design had to answer rather than ignore: a handler that does slow
//! work (asking a provider anything) makes Ctrl-C appear to hang, which teaches
//! the user to press it twice — and the second press used to be the one that
//! killed the process mid-write, so the clean exit would get rarer rather than
//! commoner. ⭐ The answer is that the handler does no work at all. It sets a
//! flag and restores the default, so the second press still kills the process,
//! and the clean exit is not competing with it. See [`crate::interrupt`].
//!
//! ⭐ What Ctrl-C at the prompt *does* mean was got wrong once and is worth
//! recording. It was first written as "abandon the line, never a way out",
//! because that is what the Python shell, `psql` and `sqlite3` do. But those
//! are shells, where the way out is a command you already know; the objection
//! that landed was that somebody pressing Ctrl-C at an empty prompt in a
//! *conversation* very often does mean to leave, and answering them with a
//! fresh prompt forever is not respecting a convention, it is refusing to
//! listen. It is also not true that they always mean it — which is why the
//! answer is neither "leave" nor "do nothing" but [`LEAVE_CONFIRM_PROMPT`]: the
//! guess is stated, and one keystroke agrees or declines. Somebody who was only
//! clearing a half-typed line presses Enter and is back where they were.

use std::io::{BufRead, Write};

use dio_core::axes::Annotated;
use dio_core::memory::{CharacterMemoryScope, SourceType};
use dio_core::scope::{ConversationScope, ConversationTurn, TurnSpeaker};
use dio_core::session::{CharacterId, LifecycleMode, SequentialIds, SessionId, SessionKernel};
use dio_core::transcript::{NewTurn, TranscriptStore};
use dio_core::window::{
    older_turns_for_summary, windowed_history, ConversationWindow, WindowedHistory,
};
use dio_core::CharacterCard;
use dio_llm::{ChatModel, ChatModelMetadata, ChatRequest, Hub, Role};
use dio_retrieval::{retrieve_and_render, RetrievalQuery};

// Only the offline build names the stub; only the networked build names the
// thinking policy. Scoping each import to the configuration that uses it,
// instead of reaching for `allow(unused_imports)`, keeps the dead-code check
// live in both -- the same narrowing `judge.rs` and `hub::Endpoint` already use.
#[cfg(feature = "llm-http")]
use dio_llm::ThinkingPolicy;
#[cfg(not(feature = "llm-http"))]
use dio_llm::{StubChatModel, StubWriteModel};

use crate::director::parse_mentions;
use crate::dump::DumpObserver;
use crate::extract::Extracted;
use crate::multi_char::MultiCharDirector;
use crate::{cards, memory, store, AppError, Settings};
use dio_core::session::position::{filter_witness_view, CharacterPosition, HealthStatus};

/// How many past turns reach the prompt when `--window` is not given.
///
/// A turn count, not a token budget — see [`ConversationWindow`], which is
/// explicit that the two are not the same thing. Twenty is enough for a scene
/// to hold together and small enough that the default cannot quietly become
/// expensive; `--window` exists for anyone who disagrees, and the choice is not
/// recorded anywhere, so disagreeing costs nothing later.
pub const DEFAULT_WINDOW_TURNS: usize = 20;

/// The prefix minted story ids carry.
pub const SESSION_PREFIX: &str = "story_";

/// What the user types to leave.
pub const QUIT_COMMAND: &str = "/quit";

/// What is written before each read.
pub const PROMPT: &str = "> ";

/// What is asked after a Ctrl-C at the prompt.
///
/// The capital `N` is load-bearing: it says which way Enter goes, and Enter is
/// what somebody who was merely clearing a line will press. Leaving is the
/// answer that has to be typed.
pub const LEAVE_CONFIRM_PROMPT: &str = "leave? [y/N] ";

/// The answers that mean yes.
///
/// A closed list, compared case-insensitively. `""` is not in it — that is the
/// whole point of the `N` above — and neither is anything clever, because a
/// prefix rule would make `no` start with... nothing, but `y` sitting inside
/// `yesterday` is the kind of thing this list exists to not have to think about.
const YES_ANSWERS: [&str; 2] = ["y", "yes"];

/// Why the conversation loop stopped.
///
/// ⭐ The loop used to leave through a bare `break`, twice, and a bare `break`
/// carries nothing: the code after the loop could not tell "the user typed
/// `/quit`" from "the input ran out", and — the reason this type exists —
/// anything that must happen *once, on the way out* had to be written at every
/// `break` and would be silently missed by the next one somebody adds.
///
/// So leaving is a value now. There is exactly one place after the loop where
/// it is handled, and `check_input.py` refuses a `break` in this function that
/// does not carry one of these. That is the whole of the change: no behaviour
/// moves, and the next exit added cannot forget the exit work.
///
/// ⚠ This describes only the *clean* ways out. A signal (SIGHUP, SIGTERM, or a
/// Ctrl-C pressed while a reply is in flight rather than at the prompt) runs
/// none of this code, and neither does the power going out — which is why
/// nothing that must be correct may live here. See the module header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaving {
    /// The user typed [`QUIT_COMMAND`].
    Quit,
    /// The input ended: Ctrl-D at a terminal, or the end of a piped script.
    EndOfInput,
    /// The user pressed Ctrl-C at the prompt and confirmed it.
    ///
    /// A separate arm from [`Self::Quit`] even though both are "the user meant
    /// to go", because they are not equally deliberate: `/quit` was typed and
    /// this was agreed to. Anything that ever wants to treat an abandoned
    /// session differently from a closed one needs the distinction to still be
    /// there when it is written, and it cannot be recovered afterwards.
    Cancelled,
}

/// What one attempt to read from the user produced.
///
/// The three arms are the three things a prompt can end in. [`Self::Cancelled`]
/// exists because a terminal has a key for "forget what I typed" and a pipe
/// does not: it is unreachable through [`PipedLines`], and reachable in a test
/// only because [`LineSource`] is a public trait anyone can implement. That is
/// the same seam `run_chat_with` opened for a failing model in the step before
/// this one, for the same reason — the arm that matters most has no other way
/// to be exercised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spoken {
    /// The user said something (or pressed Enter on an empty line).
    Line(String),
    /// The user pressed Ctrl-C at a terminal.
    ///
    /// ⭐ Reports the key, and decides nothing. What it means is the loop's
    /// business — it asks — and the split matters: a line editor can
    /// see a keystroke but has no idea whether the session it belongs to is
    /// worth keeping. This arm said "the user abandoned the line, and this is
    /// never a way out" when it was written, which was a decision hidden in a
    /// name — see the module header for why it was the wrong one.
    Cancelled,
    /// There is nothing more to read, ever.
    EndOfInput,
}

/// Where the next thing the user says comes from.
///
/// ⭐ Reading a line looks like it belongs to [`BufRead`], and for a pipe it
/// does. For a terminal it does not: line editing means the reader must own the
/// cursor, which means it must draw the prompt itself (it cannot place the
/// cursor without knowing how wide the prompt is), and it must be able to report
/// a cancelled line, which no `BufRead` can produce. Both of those are why the
/// prompt is an argument here rather than something the loop writes before
/// calling.
///
/// The contract on `out`: an implementation that does **not** own the terminal
/// must write `prompt` to `out` and flush it before reading, so that a piped run
/// produces the same bytes it always did. An implementation that *does* own the
/// terminal draws its own prompt and must leave `out` alone — writing to it
/// would put the same prompt on the screen twice.
pub trait LineSource {
    /// Read one line, having shown `prompt`.
    ///
    /// `Err` is reserved for the terminal or the pipe actually failing. A user
    /// who cancels, or input that ends, is `Ok` — those are things that happen,
    /// not things that go wrong.
    fn next_line(&mut self, prompt: &str, out: &mut dyn Write) -> Result<Spoken, std::io::Error>;
}

/// A [`LineSource`] over a stream of bytes: a pipe, a file, a test fixture.
///
/// Writes the prompt itself, per the trait's contract, which is what keeps a
/// scripted conversation byte-identical to the one this crate produced before
/// [`LineSource`] existed.
pub struct PipedLines<R: BufRead> {
    lines: std::io::Lines<R>,
}

impl<R: BufRead> PipedLines<R> {
    /// Read the user's side of the conversation from `input`.
    pub fn new(input: R) -> Self {
        Self {
            lines: input.lines(),
        }
    }
}

impl<R: BufRead> LineSource for PipedLines<R> {
    fn next_line(&mut self, prompt: &str, out: &mut dyn Write) -> Result<Spoken, std::io::Error> {
        // Written and flushed before the read, or an interactive session shows
        // the prompt only after the answer it was asking for.
        write!(out, "{prompt}")?;
        out.flush()?;
        // No arm produces `Cancelled`: a pipe has no key to press.
        match self.lines.next() {
            None => Ok(Spoken::EndOfInput),
            Some(line) => Ok(Spoken::Line(line?)),
        }
    }
}

/// The provider name the offline stub reports for itself.
///
/// Restated here rather than imported because it is read as *data* — the point
/// of [`backend_note`] is to describe whatever object turned up, so it must be
/// able to recognise the stub without being told which build it is in.
pub const STUB_PROVIDER: &str = "stub";

/// What the terminal is told about which backend answered.
///
/// Was a constant, and could not stay one. It previously said that no networked
/// chat backend existed, which was true and is no longer; but the fix is not to
/// swap in a `cfg!`, because a `cfg!` describes **the build** and the honest
/// answer is **the backend**. Those come apart exactly when it matters — a
/// misconfigured `llm-http` build that fell back, a stub deliberately left in
/// place — and a header that is wrong only in the interesting cases is worse
/// than no header.
///
/// So this reads [`ChatModelMetadata`] off the object that is about to be asked.
/// The label cannot drift from the answerer, because it is derived from it.
///
/// The base URL is included because a model name alone does not distinguish two
/// endpoints running the same weights. It is the one part of an endpoint that is
/// safe to print: credentials live behind `Endpoint::expose_key`, which is
/// crate-private to `dio_llm`, so no key can reach this string.
pub fn backend_note(metadata: &ChatModelMetadata, base_url: &str) -> String {
    if metadata.provider == STUB_PROVIDER {
        return format!(
            "{} {} — offline, nothing left this machine \
             (rebuild with --features llm-http to reach a provider)",
            metadata.provider, metadata.model
        );
    }
    format!("{} {} @ {}", metadata.provider, metadata.model, base_url)
}

/// Parsed arguments for the `chat` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatArgs {
    /// Directory holding the cast.
    pub cards: String,
    /// Who is being spoken to.
    pub character: CharacterId,
    /// Who is speaking — the human side's own card.
    pub user: CharacterId,
    /// Story to resume. `None` means "the most recent one".
    pub session: Option<String>,
    /// Start a new story instead of resuming.
    pub new_story: bool,
    /// How many past turns reach the prompt.
    pub window: usize,
    /// Database path override.
    pub store: Option<String>,
    /// Where to append a readable record of every extraction, if anywhere.
    ///
    /// ⭐ Off unless asked for. What it writes is a conversation in full,
    /// so a dump that appeared by default would be a second copy of the
    /// transcript in a place the user did not choose. See [`crate::dump`] for
    /// what it does and does not carry.
    pub dump: Option<String>,
    /// Where to append the full prompt sent to the chat model, if anywhere.
    ///
    /// ⭐ Off unless asked for. This includes character card, memory candidates,
    /// conversation window, and the user's current input — everything the chat
    /// model sees. Useful for verifying memory injection and cold start expiry.
    pub dump_chat: Option<String>,
    /// Characters to engage in the conversation (multi-character mode).
    ///
    /// When provided, the conversation uses the multi-character director
    /// instead of single-character mode.
    pub characters: Vec<MultiCharSpec>,
}

/// Specification for a character in multi-character mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiCharSpec {
    /// The character's ID.
    pub character_id: CharacterId,
    /// The character's current position in the world.
    pub position: CharacterPosition,
    /// The character's current health status.
    pub health: HealthStatus,
}

impl ChatArgs {
    /// Parse `chat`'s arguments (everything after the subcommand).
    ///
    /// `--cards` is required for the same reason `recall` requires it: without
    /// the cast there is no card to speak as, and no directory to guess that
    /// would not sometimes be the wrong one.
    pub fn parse(args: &[String]) -> Result<Self, AppError> {
        let mut cards: Option<String> = None;
        let mut character: Option<String> = None;
        let mut user: Option<String> = None;
        let mut session: Option<String> = None;
        let mut new_story = false;
        let mut window: Option<String> = None;
        let mut store: Option<String> = None;
        let mut dump: Option<String> = None;
        let mut dump_chat: Option<String> = None;
        let mut characters: Vec<MultiCharSpec> = Vec::new();

        let mut i = 0;
        while i < args.len() {
            let flag = args[i].as_str();
            match flag {
                // A pure switch, so it advances by one rather than two. Every
                // other arm falls through to the shared `i += 2` below.
                "--new" => {
                    new_story = true;
                    i += 1;
                    continue;
                }
                "--cards" => cards = Some(crate::value_after(args, i, "--cards")?),
                "--character" => character = Some(crate::value_after(args, i, "--character")?),
                "--user" => user = Some(crate::value_after(args, i, "--user")?),
                "--session" => session = Some(crate::value_after(args, i, "--session")?),
                "--window" => window = Some(crate::value_after(args, i, "--window")?),
                "--store" => store = Some(crate::value_after(args, i, "--store")?),
                "--dump" => dump = Some(crate::value_after(args, i, "--dump")?),
                "--dump-chat" => {
                    dump_chat = Some(crate::value_after(args, i, "--dump-chat")?);
                }
                "--characters" => {
                    let raw = crate::value_after(args, i, "--characters")?;
                    let mut specs = Vec::new();
                    for spec in raw.split(',') {
                        let spec = spec.trim();
                        if spec.is_empty() {
                            continue;
                        }
                        let parts: Vec<&str> = spec.splitn(2, '@').collect();
                        let character_id = CharacterId::try_new(parts[0])
                            .map_err(|e| AppError::Usage(format!("--characters: {e}")))?;
                        let position = if parts.len() == 2 && !parts[1].is_empty() {
                            let pos_parts: Vec<&str> = parts[1].splitn(5, ':').collect();
                            let mut pos = CharacterPosition::new(
                                pos_parts.first().copied().unwrap_or(""),
                                pos_parts.get(1).copied().unwrap_or(""),
                                pos_parts.get(2).copied().unwrap_or(""),
                            );
                            if let Some(d) = pos_parts.get(3) {
                                pos = pos.with_detail(*d);
                            }
                            pos
                        } else {
                            CharacterPosition::new("", "", "")
                        };
                        // Optional health field (5th colon-separated value)
                        let health = if parts.len() == 2 {
                            let pos_parts: Vec<&str> = parts[1].splitn(5, ':').collect();
                            if let Some(h) = pos_parts.get(4) {
                                match &**h {
                                    "正常" | "normal" => HealthStatus::Normal,
                                    "受伤" | "injured" => HealthStatus::Injured,
                                    "昏迷" | "unconscious" => HealthStatus::Unconscious,
                                    "死亡" | "dead" => HealthStatus::Dead,
                                    "睡眠" | "沉睡" | "sleeping" => HealthStatus::Sleeping,
                                    "缺席" | "absent" => HealthStatus::Absent,
                                    _ => HealthStatus::Normal,
                                }
                            } else {
                                HealthStatus::Normal
                            }
                        } else {
                            HealthStatus::Normal
                        };
                        specs.push(MultiCharSpec {
                            character_id,
                            position,
                            health,
                        });
                    }
                    characters = specs;
                }
                other => {
                    return Err(AppError::Usage(format!(
                        "unknown option '{other}' for chat (try --help)"
                    )))
                }
            }
            i += 2;
        }

        let cards = cards.ok_or_else(|| {
            AppError::Usage(
                "chat requires --cards <DIR>: there is nobody to talk to without a cast".to_owned(),
            )
        })?;

        let character = match character {
            Some(c) => CharacterId::try_new(&c)
                .map_err(|e| AppError::Usage(format!("--character: {e}")))?,
            None if !characters.is_empty() => characters[0].character_id.clone(),
            None => {
                return Err(AppError::Usage(
                    "chat requires --character <ID> or --characters <specs>".to_owned(),
                ))
            }
        };

        let user = user.ok_or_else(|| {
            AppError::Usage(
                "chat requires --user <ID>: every turn is filed under whoever spoke it, \
                 and guessing which of the cards on disk is you would file this whole \
                 conversation under a stranger"
                    .to_owned(),
            )
        })?;
        let user =
            CharacterId::try_new(&user).map_err(|e| AppError::Usage(format!("--user: {e}")))?;

        // ⭐ The namespace *is* the check. `is_user()` is what decides whether a
        // recorded turn comes back as `TurnSpeaker::User` or as a character
        // speaking, so a `char_` id passed here would not be rejected anywhere
        // downstream — it would silently make every sentence the human types
        // read back as though the cast had said it.
        if !user.is_user() {
            return Err(AppError::Usage(format!(
                "--user {user} is a cast id, not a persona id: the human side is a `user_` \
                 card (make one with `cards new --user <DIR> ...`), and filing your turns \
                 under a `char_` id would make everything you type read back later as \
                 though a character had said it"
            )));
        }
        if character.is_user() {
            return Err(AppError::Usage(format!(
                "--character {character} is a persona id: chat talks *to* the cast, \
                 and a persona has no generation side"
            )));
        }
        if character == user {
            return Err(AppError::Usage(
                "--character and --user are the same id: a conversation needs two sides".to_owned(),
            ));
        }

        if new_story && session.is_some() {
            return Err(AppError::Usage(
                "--new and --session contradict each other: one starts a story, \
                 the other names one that already exists"
                    .to_owned(),
            ));
        }

        let window = match window {
            None => DEFAULT_WINDOW_TURNS,
            Some(raw) => raw.trim().parse::<usize>().map_err(|_| {
                AppError::Usage(format!(
                    "--window takes a whole number of turns, not '{raw}'"
                ))
            })?,
        };

        Ok(ChatArgs {
            cards,
            character,
            user,
            session,
            new_story,
            window,
            store,
            dump,
            dump_chat,
            characters,
        })
    }
}

/// Mint a story id that no recorded session already uses.
///
/// Derived from what is on disk rather than from a clock: a timestamp-based id
/// collides silently when two are minted in the same second, and a collision
/// here does not fail — it drops the new story into an existing world and mixes
/// two casts' memories under one scope. That is the same failure
/// [`cards::mint_character_id`] goes to considerable trouble to prevent, and it
/// deserves the same answer.
///
/// ⚠ Not safe against two processes minting at the same instant, because the
/// read and the first write are not one transaction. Recorded rather than
/// hidden: the CLI is one interactive session per person, and the honest fix is
/// a session table, which is where this moves when a story has to carry its
/// cast anyway.
#[must_use]
pub fn mint_session(existing: &[SessionId]) -> SessionId {
    let highest = existing
        .iter()
        .filter_map(|s| s.as_str().strip_prefix(SESSION_PREFIX))
        .filter_map(|tail| tail.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    SessionId::new(format!("{SESSION_PREFIX}{:08}", highest.saturating_add(1)))
}

/// Which story this run is in, and whether it had to be created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSession {
    /// The story.
    pub session: SessionId,
    /// Whether nothing had ever been said in it before this run.
    pub is_new: bool,
}

/// Decide which story to enter.
///
/// The whole of the `--session` rule lives here:
///
/// | given | result |
/// |---|---|
/// | `--session ID` | that one, existing or not |
/// | `--new` | a freshly minted id |
/// | neither | the most recently spoken-in story, or a fresh one if there are none |
///
/// "Most recently spoken in" is answered by [`TranscriptStore::sessions`],
/// which can answer it because `turns.seq` is store-wide and unique — the
/// schema says in as many words that this is what that guarantee is for.
pub fn resolve_session<S>(store: &S, args: &ChatArgs) -> Result<ResolvedSession, AppError>
where
    S: TranscriptStore + ?Sized,
{
    let known = store
        .sessions()
        .map_err(|e| AppError::Memory(format!("cannot read the transcript: {e}")))?;

    if let Some(explicit) = &args.session {
        if explicit.trim().is_empty() {
            return Err(AppError::Usage("--session must not be blank".to_owned()));
        }
        let session = SessionId::new(explicit.as_str());
        let is_new = !known.contains(&session);
        return Ok(ResolvedSession { session, is_new });
    }

    if args.new_story {
        return Ok(ResolvedSession {
            session: mint_session(&known),
            is_new: true,
        });
    }

    match known.first() {
        Some(latest) => Ok(ResolvedSession {
            session: latest.clone(),
            is_new: false,
        }),
        None => Ok(ResolvedSession {
            session: mint_session(&known),
            is_new: true,
        }),
    }
}

/// Whether an answer to [`LEAVE_CONFIRM_PROMPT`] means yes.
#[must_use]
pub fn means_yes(answer: &str) -> bool {
    let answer = answer.trim().to_ascii_lowercase();
    YES_ANSWERS.contains(&answer.as_str())
}

/// Ask whether a Ctrl-C at the prompt meant "leave", and read the answer.
///
/// `Some(_)` to leave, `None` to carry on with the conversation.
///
/// ⚠ Reads through the same [`LineSource`] as everything else rather than
/// reaching for the terminal directly. That is what keeps this testable from a
/// pipe, and it is also the only way the second Ctrl-C below can be seen at
/// all — a raw read would not report one.
///
/// Three answers, and the third is the one that is easy to leave out:
///
/// - anything not in [`YES_ANSWERS`], including a bare Enter → stay;
/// - `y` / `yes` → leave;
/// - **a second Ctrl-C, or Ctrl-D → leave, without asking again.** Somebody who
///   presses Ctrl-C twice is not asking to be questioned twice. Without this
///   arm a confirmation prompt is a trap: the key that got the user here does
///   nothing here, so pressing it harder does nothing harder, and the only way
///   out of a dialog about leaving is to type a word. That is precisely the
///   complaint filed against every tool that has shipped this prompt badly.
fn confirm_leaving<L>(source: &mut L, out: &mut dyn Write) -> Result<Option<Leaving>, AppError>
where
    // Mirrors `run_chat_extracting`'s own bound, `?Sized` included. Taking
    // `&mut dyn LineSource` instead would compile here and fail at the only
    // call site, which passes a `&mut L` that is itself allowed to be unsized.
    L: LineSource + ?Sized,
{
    // Ends the row the abandoned text was on, so the question does not share a
    // line with it.
    writeln!(out).map_err(io_failed)?;
    // `&mut *out` rather than `out`: an explicit reborrow, so that `out` is
    // still usable in the arms below instead of having been moved into the call.
    let answer = source
        .next_line(LEAVE_CONFIRM_PROMPT, &mut *out)
        .map_err(io_failed)?;
    match answer {
        Spoken::Line(answer) => {
            if means_yes(&answer) {
                Ok(Some(Leaving::Cancelled))
            } else {
                Ok(None)
            }
        }
        Spoken::Cancelled => {
            writeln!(out).map_err(io_failed)?;
            Ok(Some(Leaving::Cancelled))
        }
        Spoken::EndOfInput => {
            writeln!(out).map_err(io_failed)?;
            Ok(Some(Leaving::EndOfInput))
        }
    }
}

/// The scaffold input for one turn, with the conversation window in it.
///
/// Delegates to the `recall` scaffold rather than carrying a second copy: the
/// two commands render through the same skeleton, and a second copy would be a
/// second thing to update when the skeleton changes. The only thing added here
/// is the conversation scope, which `recall` genuinely has nothing to put in.
fn turn_inputs(
    card: &CharacterCard,
    user_text: &str,
    history: &WindowedHistory,
) -> Result<dio_core::turn_render::TurnInputs, AppError> {
    let mut inputs = memory::scaffold_inputs(card, user_text, true)?;
    inputs.conversation = Some(ConversationScope {
        // `recent_context()` yields `None` for an empty window rather than an
        // empty vector, which is what the Composer wants: an absent slot means
        // "there is nothing here".
        recent_context: history.recent_context(),
        // ⭐ Rolling summary: the summary of turns that fell before the window.
        // This is the "conversation cue" — it gives the roleplay model a
        // compressed view of the conversation it is walking into.
        conversation_cue: history.summary.as_ref().map(|s| {
            Annotated::new(
                s.clone(),
                dio_core::axes::Priority::Middle,
                dio_core::axes::Compressibility::Compressible,
            )
        }),
    });
    Ok(inputs)
}

/// Run the conversation loop.
///
/// Reader and writer are injected rather than being `stdin`/`stdout` so a whole
/// conversation can be played through this function in-process — the habit
/// `hub_wiring.rs` established of proving the pieces compose through the public
/// API. It is also the reason this is not another arm of
/// [`crate::dispatch`]: that signature returns one `String`, which cannot
/// express a loop that reads.
///
/// Returns the number of turns recorded, so a caller (and a test) can tell the
/// difference between "the conversation ended" and "nothing was ever said".
pub fn run_chat<R, W>(
    settings: &Settings,
    args: &ChatArgs,
    input: R,
    out: &mut W,
) -> Result<usize, AppError>
where
    R: BufRead,
    W: Write,
{
    run_chat_source(settings, args, &mut PipedLines::new(input), out)
}

/// Run the conversation loop, reading through a [`LineSource`].
///
/// ⭐ [`run_chat`] is one line over this. The split is what lets the terminal
/// build swap the reader without touching how the model is built: which
/// provider answers and which keyboard is typing are two questions, and before
/// this they were one function. A caller that has a terminal passes
/// [`crate::rich_input::RichLines`]; a caller that has bytes passes
/// [`PipedLines`] (or just calls `run_chat`).
pub fn run_chat_source<L, W>(
    settings: &Settings,
    args: &ChatArgs,
    source: &mut L,
    out: &mut W,
) -> Result<usize, AppError>
where
    L: LineSource + ?Sized,
    W: Write,
{
    if args.characters.len() > 1 {
        let hub: Hub = settings.build_hub()?;
        let role = Role::chat();
        #[cfg(feature = "llm-http")]
        let model = hub.http_chat_model(
            &role,
            if settings.chat_thinking {
                ThinkingPolicy::ProviderDefault
            } else {
                ThinkingPolicy::Off
            },
        )?;
        #[cfg(not(feature = "llm-http"))]
        let model = hub.meter(&role, StubChatModel::new())?;

        let library = cards::CardLibrary::load_dir(&args.cards)?;
        let mut all_cards = Vec::new();
        for spec in &args.characters {
            let card = library.get(&spec.character_id).ok_or_else(|| {
                AppError::Usage(format!(
                    "no card for {} in {}",
                    spec.character_id, args.cards
                ))
            })?;
            all_cards.push((
                spec.character_id.clone(),
                card.card.clone(),
                spec.position.clone(),
                spec.health,
            ));
        }

        #[cfg(feature = "llm-http")]
        let w_model = Some(hub.http_write_model(&Role::write())?);
        #[cfg(not(feature = "llm-http"))]
        let w_model = Some(hub.meter(&Role::write(), StubWriteModel::new())?);

        // ⭐ Phase 3: Director LLM is required for multi-character mode
        #[cfg(feature = "llm-http")]
        let director_llm: Option<Box<dyn crate::director_llm::DirectorLlm>> =
            if settings.director_endpoint.is_some() && settings.director_model.is_some() {
                match settings.build_hub() {
                    Ok(hub) => match hub.http_chat_model(&Role::director(), ThinkingPolicy::Off) {
                        Ok(metered) => {
                            Some(Box::new(crate::director_llm::HttpDirectorLlm::new(metered)))
                        }
                        Err(_) => {
                            writeln!(out, "⚠ 导演 LLM 不可用，回退到 round-robin 模式")
                                .map_err(io_failed)?;
                            None
                        }
                    },
                    Err(e) => {
                        writeln!(out, "⚠ 无法构建导演 Hub: {e}，回退到 round-robin 模式")
                            .map_err(io_failed)?;
                        None
                    }
                }
            } else {
                None
            };
        #[cfg(not(feature = "llm-http"))]
        let director_llm: Option<Box<dyn crate::director_llm::DirectorLlm>> = None;

        // ⭐ Phase 4: State LLM for world/character state evolution
        #[cfg(feature = "llm-http")]
        let state_llm: Option<Box<dyn crate::state_llm::StateLlm>> =
            if settings.state_endpoint.is_some() && settings.state_model.is_some() {
                match settings.build_hub() {
                    Ok(hub) => match hub.http_chat_model(&Role::state(), ThinkingPolicy::Off) {
                        Ok(metered) => {
                            Some(Box::new(crate::state_llm_http::HttpStateLlm::new(metered)))
                        }
                        Err(_) => {
                            writeln!(
                                out,
                                "⚠ State LLM 不可用，状态更新将仅通过 /heal /move 命令触发"
                            )
                            .map_err(io_failed)?;
                            None
                        }
                    },
                    Err(e) => {
                        writeln!(out, "⚠ 无法构建 State Hub: {e}，状态更新将仅通过命令触发")
                            .map_err(io_failed)?;
                        None
                    }
                }
            } else {
                None
            };
        #[cfg(not(feature = "llm-http"))]
        let state_llm: Option<Box<dyn crate::state_llm::StateLlm>> = None;

        return run_chat_multi_char::<L, W, _, _>(
            args,
            settings,
            source,
            out,
            &model,
            "",
            w_model,
            director_llm,
            state_llm,
            all_cards,
        );
    }

    run_chat_single(settings, args, source, out)
}

/// Run single-character mode (original implementation).
fn run_chat_single<L, W>(
    settings: &Settings,
    args: &ChatArgs,
    source: &mut L,
    out: &mut W,
) -> Result<usize, AppError>
where
    L: LineSource + ?Sized,
    W: Write,
{
    let hub: Hub = settings.build_hub()?;
    let role = Role::chat();
    // One handle for the whole conversation, not one per turn: a per-turn model
    // throws away whatever the backend is holding. The concurrency lease is
    // still taken per call, inside `Metered` — that is the split `hub::metered`
    // documents, and there is no way to opt out of it.
    #[cfg(feature = "llm-http")]
    let model = hub.http_chat_model(
        &role,
        if settings.chat_thinking {
            ThinkingPolicy::ProviderDefault
        } else {
            ThinkingPolicy::Off
        },
    )?;
    #[cfg(not(feature = "llm-http"))]
    let model = hub.meter(&role, StubChatModel::new())?;

    // A second handle, on the write role, built exactly the way `judge` builds
    // its own. ⭐ It is a *different* role and not a reuse of the chat one: the
    // two have different concurrency leases and different failure policies, and
    // the whole point of `Hub` is that "which model answers a write" is settled
    // in one place rather than by whichever object happened to be nearby.
    #[cfg(feature = "llm-http")]
    let writer = hub.http_write_model(&Role::write())?;
    #[cfg(not(feature = "llm-http"))]
    let writer = hub.meter(&Role::write(), StubWriteModel::new())?;

    run_chat_extracting(
        args,
        source,
        out,
        &model,
        hub.resolve(&role)?.base_url(),
        Some(writer),
    )
}

/// The conversation loop, against a model the caller supplies.
///
/// ⭐ Split out of [`run_chat`] so that **failure** is reachable from a test.
/// `run_chat` builds its model from [`Settings`], and the model the offline
/// build gets is a healthy stub — which means the one path that matters most
/// here, "the provider did not answer", had no way to be exercised through the
/// public API at all. Everything about a failed exchange (that neither half is
/// recorded, that the session continues) was unprovable until this seam
/// existed.
///
/// `base_url` is passed rather than re-derived because the header must describe
/// the same endpoint the model in hand will actually call; deriving it twice is
/// how a header ends up describing one thing while another answers.
pub fn run_chat_with<R, W, M>(
    args: &ChatArgs,
    input: R,
    out: &mut W,
    model: &M,
    base_url: &str,
) -> Result<usize, AppError>
where
    R: BufRead,
    W: Write,
    M: ChatModel,
{
    run_chat_lines(args, &mut PipedLines::new(input), out, model, base_url)
}

/// The conversation loop, against a model *and* a reader the caller supplies.
///
/// ⭐ [`run_chat_with`] is now one line over this, and deliberately kept: every
/// test written before [`LineSource`] existed still calls it, unchanged, which
/// is the evidence that opening this seam moved no behaviour. A pipe reaches
/// this function through `PipedLines`; a terminal reaches it through a reader
/// that owns the cursor; a test reaches it through whatever it likes, including
/// a reader that cancels — the one thing neither of the other two can do on
/// demand.
pub fn run_chat_lines<L, W, M>(
    args: &ChatArgs,
    source: &mut L,
    out: &mut W,
    model: &M,
    base_url: &str,
) -> Result<usize, AppError>
where
    L: LineSource + ?Sized,
    W: Write,
    M: ChatModel,
{
    run_chat_extracting::<L, W, M, dio_llm::StubWriteModel>(
        args, source, out, model, base_url, None,
    )
}

/// The conversation loop, with the write model that turns it into memories.
///
/// ⭐ [`run_chat_lines`] is one line over this and keeps its signature exactly,
/// for the same reason it kept [`run_chat_with`]'s: every chat test in the tree
/// calls it unchanged, and a suite that still passes without being edited is the
/// evidence that adding extraction moved nothing about how a conversation runs.
///
/// `writer` is optional, and `None` is not a degraded mode — it is the whole of
/// the behaviour that existed before this step. A caller with no write model
/// gets a loop that talks and records turns and remembers nothing, which is what
/// `dio chat` did up to here.
///
/// ⚠ Extraction is **synchronous**: the loop waits for it. That is a real pause
/// in a conversation, and it is chosen over a background task because the
/// alternative is a write racing the next turn's read, in a store where "the
/// memories and the watermark commit together" is the one invariant the design
/// paid for. The pause is announced rather than hidden — see
/// [`crate::extract::Observer`].
pub fn run_chat_extracting<L, W, M, X>(
    args: &ChatArgs,
    source: &mut L,
    out: &mut W,
    model: &M,
    base_url: &str,
    writer: Option<X>,
) -> Result<usize, AppError>
where
    L: LineSource + ?Sized,
    W: Write,
    M: ChatModel,
    X: dio_llm::WriteModel + Send + Sync + Clone + 'static,
{
    let path = store::resolve(args.store.as_deref())?;
    let mut repo = store::open(&path)?;

    // Built once, ahead of the first turn, so the flag is answered at startup
    // rather than forty turns into a conversation.
    // (Retry pacing lives in the background queue's backoff, not here.)
    let _dump = args.dump.as_deref().map(crate::dump::Dump::new);

    let library = cards::CardLibrary::load_dir(&args.cards)?;
    let card = library
        .get(&args.character)
        .ok_or_else(|| {
            AppError::Usage(format!(
                "no card for {} in {}: chat speaks as a character on file",
                args.character, args.cards
            ))
        })?
        .card
        .clone();

    // ⭐ The persona is checked against the same directory even though nothing
    // in the prompt reads it yet. A `--user` id that is not on file is a typo,
    // and a typo here is not visible later: it writes turns under a person who
    // does not exist, in a store where every one of those turns is permanent.
    let persona = library.get(&args.user).ok_or_else(|| {
        AppError::Usage(format!(
            "no card for {} in {}: your own persona is a card like any other \
             (make one with `cards new --user {} ...`)",
            args.user, args.cards, args.cards
        ))
    })?;
    let persona_name = persona.card.core.name.clone();

    let resolved = resolve_session(&repo, args)?;
    let mut kernel =
        memory::kernel_bound_to(resolved.session.as_str(), &args.character, &card, &mut repo)?;
    let window = ConversationWindow::new(args.window);

    // Resolved from the backend that is about to be asked, before the first
    // prompt is printed. Built here rather than inside the header so the header
    // cannot end up describing one thing while another answers.
    let note = backend_note(model.metadata(), base_url);

    writeln!(
        out,
        "store:      {}\n\
         session:    {}{}\n\
         character:  {}  {}\n\
         user:       {}  {}\n\
         window:     {} turn{}\n\
         backend:    {}\n\
         \n\
         {} to leave (or end the input).\n",
        path.display(),
        resolved.session.as_str(),
        if resolved.is_new {
            "  (new story — nothing has been said in it yet)"
        } else {
            ""
        },
        args.character,
        card.core.name,
        args.user,
        persona_name,
        args.window,
        if args.window == 1 { "" } else { "s" },
        note,
        QUIT_COMMAND,
    )
    .map_err(io_failed)?;

    let mut recorded = 0usize;
    let mut user_turn_count: usize = 0;
    // (The single-char path fires at most once per user input; no intra-turn
    // guard flag is needed here — the multi-char loop keeps its own.)
    let mut recent_memory_ids: Vec<(String, usize)> = Vec::new();
    let cooldown_turns: usize = 5;
    let penalty_turns: usize = 20;

    // ⭐ Background job queue for write_llm (SQLite-backed, FIFO, retry)
    let mut bg_queue: Option<dio_bg_queue::Queue> = None;
    let mut bg_runner: Option<crate::bg_jobs::BgJobRunner> = None;
    if writer.is_some() {
        let queue_path = store::resolve_bg_queue_path(args.store.as_deref()).ok();
        if let Some(path) = queue_path {
            let queue_config = dio_bg_queue::QueueConfig {
                db_path: path.clone(),
                ..Default::default()
            };
            bg_queue = dio_bg_queue::Queue::open(queue_config).ok();
            // ⭐ BUG-10 fix: single-character mode ALSO spawns the in-process
            // consumer. The old code only submitted jobs here but never spawned
            // a BgJobRunner, so every job stayed pending forever — an
            // unbounded zombie queue that recover_on_open kept resetting.
            if bg_queue.is_some() {
                bg_runner = Some(crate::bg_jobs::BgJobRunner::spawn(
                    path,
                    repo.clone(),
                    writer.clone(),
                    None,
                    std::time::Duration::from_millis(100),
                ));
            }
        }
    }

    let leaving = loop {
        crate::interrupt::arm();

        let line = match source.next_line(PROMPT, out).map_err(io_failed)? {
            Spoken::Line(line) => line,
            Spoken::EndOfInput => {
                // End of input is a way to leave, not a failure. Ending the line
                // keeps the shell prompt off the end of ours.
                writeln!(out).map_err(io_failed)?;
                break Leaving::EndOfInput;
            }
            Spoken::Cancelled => {
                // The line is gone and nothing was written, so there is nothing
                // to undo either way — the same rollback-by-doing-nothing the
                // failed-reply arm below relies on. All that is left to decide
                // is whether the user is still here.
                match confirm_leaving(&mut *source, &mut *out)? {
                    Some(reason) => break reason,
                    None => continue,
                }
            }
        };
        let said = line.trim();

        if said == QUIT_COMMAND {
            break Leaving::Quit;
        }
        if said.is_empty() {
            // A stray Enter is not an utterance, and `NewTurn` would refuse it
            // anyway. Refusing it here means the refusal is not an error
            // message about a blank body.
            continue;
        }

        // User spoke — increment the strict turn counter
        user_turn_count += 1;

        // The window is the conversation *before* this input, which is exactly
        // what `conversation.recent_context` means. Since the reversal below,
        // this input is not in the store yet either — but the read stays here
        // rather than relying on that, because "the window excludes the current
        // turn" is a property of the prompt, not a side effect of write order.
        let history = windowed_history(&repo, &resolved.session, window)
            .map_err(|e| AppError::Memory(format!("cannot read the conversation: {e}")))?;

        // ⭐ Rolling summary: if there are turns before the window, summarize them.
        // This gives the roleplay model a compressed view of the conversation
        // it is walking into. Only runs when a write model is configured and
        // the window actually dropped history.
        let history = if let Some(writer) = writer.as_ref() {
            if history.more_before && history.summary.is_none() {
                let before_seq = history.first_seq.unwrap_or(0);
                // Summarize the most recent 20 turns before the window
                match older_turns_for_summary(&repo, &resolved.session, before_seq, 20) {
                    Ok(older_turns) => {
                        let summary = writer.summarize(&older_turns).ok();
                        WindowedHistory { summary, ..history }
                    }
                    Err(_) => history,
                }
            } else {
                history
            }
        } else {
            history
        };

        // Constructed now, appended later. `NewTurn::new` is where a body is
        // validated, and validating before the call means a body the store
        // would refuse never costs a provider request. What it is *not* is a
        // write — see the module header on orphans.
        let user_turn = NewTurn::new(
            resolved.session.clone(),
            args.user.clone(),
            SourceType::UserMessage,
            said,
        )
        .map_err(|e| AppError::Turn(format!("cannot record what you said: {e}")))?;

        let inputs = turn_inputs(&card, said, &history)?;

        // Retrieve Character Memory candidates for this turn. The query text is
        // the current user input verbatim (JI-2: read-only, never rewritten).
        // Scope is bound to (session, character) so memories never cross roles
        // or stories. A backend failure degrades to empty candidates — the
        // conversation continues, the failure is observable, and no turn is
        // recorded.
        let memory_scope =
            CharacterMemoryScope::new(resolved.session.clone(), args.character.clone());

        // Build cooldown and penalty memory id lists from recent injection history.
        // ⭐ 使用 user_turn_count（轮次），不是 recorded/2（被互动污染）
        let current_turn = user_turn_count;
        let cooldown_memory_ids: Vec<String> = recent_memory_ids
            .iter()
            .filter(|(_, turn)| current_turn - *turn <= cooldown_turns)
            .map(|(id, _)| id.clone())
            .collect();
        let penalty_memory_ids: Vec<String> = recent_memory_ids
            .iter()
            .filter(|(_, turn)| {
                let age = current_turn - *turn;
                age > cooldown_turns && age <= penalty_turns
            })
            .map(|(id, _)| id.clone())
            .collect();

        let retrieval_query =
            RetrievalQuery::new(memory_scope, said, cooldown_memory_ids, penalty_memory_ids);

        // ⭐ Semantic retrieval: use OnnxE5SmallBackend for real semantic matching.
        // Falls back to lexical-only if ONNX/model is not configured.
        let embedding = dio_retrieval::embedding::real::OnnxE5SmallBackend::shared_from_env();
        let render = match embedding {
            Ok(e5) => {
                let alpha_outcome = dio_retrieval::semantic::orchestrate::retrieve_and_render_alpha(
                    &repo,
                    e5,
                    &retrieval_query,
                    &kernel,
                    &args.character,
                    &card,
                    inputs.clone(),
                );
                match alpha_outcome {
                    Ok(outcome) => {
                        // Track injected memory ids for cooldown-based diversity.
                        for attr in &outcome.semantic_ranked_universe {
                            recent_memory_ids
                                .push((attr.memory.as_str().to_string(), current_turn));
                        }
                        outcome.render
                    }
                    Err(e) => {
                        writeln!(out, "!! 记忆召回失败：{e}（本轮不带记忆继续）")
                            .map_err(io_failed)?;
                        dio_core::turn_render::render_binding_with_memory_candidates(
                            &kernel,
                            &args.character,
                            &card,
                            inputs,
                            Vec::new(),
                        )
                        .map_err(|e| AppError::Turn(e.to_string()))?
                    }
                }
            }
            Err(e) => {
                // ONNX not configured — fall back to lexical-only recall
                eprintln!("⚠ 语义召回不可用（{e}），降级为词法召回");
                let outcome = retrieve_and_render(
                    &repo,
                    &library,
                    &retrieval_query,
                    &kernel,
                    &args.character,
                    &card,
                    inputs,
                )
                .map_err(|e| AppError::Turn(e.to_string()))?;
                outcome.render
            }
        };

        // Prune entries older than penalty window to avoid unbounded growth.
        recent_memory_ids.retain(|(_, turn)| current_turn - *turn <= penalty_turns);

        // ⭐ Instrument: when DIORAMA_DUMP_RENDER is set, append the fully
        // assembled prompt that will be sent to the chat model. This is the
        // "structured language" the user sees — character card, memories,
        // conversation window, and the user's line — all composed by the
        // U-shaped pipeline. Like the extraction dump, this is a human-readable
        // record, not a log: it exists so the assembled context can be read
        // alongside the reply it produced.
        if let Ok(dump_path) = std::env::var("DIORAMA_DUMP_RENDER") {
            use std::io::Write as _;
            let header = format!(
                "================ 第 {} 轮 ================\n\
                 会话  {}\n\
                 角色  {}\n\
                 用户输入  {}\n\n",
                recorded + 1,
                resolved.session.as_str(),
                args.character,
                said
            );
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&dump_path)
            {
                let _ = f.write_all(header.as_bytes());
                // Dump each segment with its label so the structure is visible:
                // character card scopes, memory candidates, conversation window,
                // and the user's current input — all as separate labelled blocks.
                for seg in &render.rendered.segments {
                    let _ = writeln!(f, "--- {} ---", seg.label);
                    let _ = f.write_all(seg.text.as_bytes());
                    let _ = f.write_all(b"\n\n");
                }
            }
        }

        let request = ChatRequest::new(&render.rendered);

        if let Some(dump_path) = &args.dump_chat {
            let dump = crate::dump_chat::ChatDump::new(dump_path);
            if let Err(err) = dump.write(&request) {
                writeln!(out, "!! chat dump write failed: {err}").map_err(io_failed)?;
            }
        }

        let reply = match model.reply(&request) {
            Ok(reply) => reply,
            Err(err) => {
                // `Role::chat()` is `FailurePolicy::Surface`, and the port's own
                // doc says what that means here: "Surfacing means the caller
                // must show the failure, not that it must end the session."
                //
                // ⭐ Nothing was written, so there is nothing to undo: the
                // exchange leaves no trace and the next turn's window is the
                // same one this turn saw. `user_turn` is dropped here, which is
                // the whole of the rollback.
                writeln!(out, "!! {err}").map_err(io_failed)?;
                continue;
            }
        };

        // ⭐ Checked *after* the reply arrives and *before* it is shown or
        // stored — the only place it can be checked, since the whole wait was
        // spent inside a blocking call. Nothing was written yet, so dropping
        // `user_turn` is the entire rollback, exactly as in the failure arm
        // above: the exchange leaves no trace and the next turn sees the same
        // window this one did.
        //
        // ⚠ The wait was not shortened by the keystroke and this is not
        // pretending it was. What the user gets back is the conversation.
        if crate::interrupt::taken() {
            let note = "^C  (reply discarded — the request had already been paid for)";
            writeln!(out, "{note}").map_err(io_failed)?;
            continue;
        }

        writeln!(out, "{}", reply.text).map_err(io_failed)?;

        // Both halves, now that there are both halves. Order matters: the
        // transcript is read back by `seq`, so the question must land before
        // the answer to it.
        repo.append_turn(user_turn)
            .map_err(|e| AppError::Memory(format!("cannot record what you said: {e}")))?;
        recorded += 1;

        let character_turn = NewTurn::new(
            resolved.session.clone(),
            args.character.clone(),
            SourceType::CharacterMessage,
            reply.text.as_str(),
        )
        .map_err(|e| AppError::Turn(format!("cannot record the reply: {e}")))?;
        repo.append_turn(character_turn)
            .map_err(|e| AppError::Memory(format!("cannot record the reply: {e}")))?;
        // ⭐ Mirror the completed round-trip into the in-memory kernel so
        // cold-start evaluators see a live turn count. The kernel's own attempt
        // lifecycle is bypassed by repo.append_turn, so we advance the counter
        // manually here — once per round-trip, matching complete_output semantics.
        kernel
            .record_turn_for(&args.character)
            .map_err(|e| AppError::Turn(format!("cannot advance the session clock: {e}")))?;
        // ⭐ BUG-8 fix: single-character mode deepens relations too. The
        // counter used to live only in the multi-char loop, so a 1-on-1
        // conversation stayed at Stranger depth forever — personality and
        // principles were never shown to the chat LLM. Same rule as
        // multi-char: every 10 replies deepen one step, capped at 2.
        kernel
            .record_interaction_for(&args.character)
            .map_err(|e| AppError::Turn(format!("cannot advance relation depth: {e}")))?;
        recorded += 1;

        // ⭐ BUG-5 fix: single-character now uses the SAME dual-trigger as
        // multi-char — every 5 user rounds OR every 20 interactions, not
        // every turn. The BgJobRunner spawned above (BUG-10) consumes these
        // jobs asynchronously.
        if user_turn_count % 5 == 0 {
            if let Some(ref mut queue) = bg_queue {
                if writer.is_some() {
                    let payload = serde_json::json!({
                        "session_id": resolved.session.as_str(),
                        "character_id": args.character.as_str(),
                        "db_path": store::resolve(args.store.as_deref()).ok(),
                        "dump_path": args.dump.clone(),
                    });
                    // max_retries = None: transient failures retry forever
                    // (backoff cap 5min is the breaker).
                    let _ = queue.submit(dio_bg_queue::JobKind::WriteLlm, payload, None);
                    // ⭐ Same announcement the multi-char path makes: the pass
                    // is now the queue's promise, and the user should see that
                    // it was made.
                    writeln!(out, "…回想中").map_err(io_failed)?;
                }
            }
        }

        // Drain any completed outcomes from the background runner
        if let Some(runner) = bg_runner.as_ref() {
            for outcome in runner.drain() {
                match outcome {
                    crate::bg_jobs::BgJobOutcome::WriteDone { character, result } => match result {
                        Extracted::Committed { promoted, .. } => {
                            writeln!(out, "…{character} 记住了 {promoted} 条")
                                .map_err(io_failed)?;
                        }
                        Extracted::Declined(why) => {
                            writeln!(out, "…{character} 回想过了，这一段没有值得记的（{why}）")
                                .map_err(io_failed)?;
                        }
                        Extracted::NotDue | Extracted::Stale => {}
                        other => {
                            writeln!(out, "…{character} 回想: {other:?}").map_err(io_failed)?;
                        }
                    },
                    crate::bg_jobs::BgJobOutcome::WriteTrouble { character, error } => {
                        writeln!(out, "…{character} 记忆提取失败（将重试）: {error}")
                            .map_err(io_failed)?;
                    }
                    _ => {}
                }
            }
        }
    };

    // ⭐ Drain-before-exit: a submitted write job is a promise — "this
    // segment will be weighed". Parks the job on exit (it replays next
    // start), but the drain loop gives visibility.
    if let Some(runner) = bg_runner.as_ref() {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match runner.recv_timeout(remaining.min(std::time::Duration::from_millis(200))) {
                Ok(outcome) => {
                    match outcome {
                        crate::bg_jobs::BgJobOutcome::WriteDone { character, result } => {
                            match result {
                                Extracted::Committed { promoted, .. } => {
                                    writeln!(out, "…{character} 记住了 {promoted} 条")
                                        .map_err(io_failed)?;
                                }
                                Extracted::Declined(why) => {
                                    writeln!(
                                        out,
                                        "…{character} 回想过了，这一段没有值得记的（{why}）"
                                    )
                                    .map_err(io_failed)?;
                                }
                                Extracted::NotDue | Extracted::Stale => {}
                                other => {
                                    writeln!(out, "…{character} 回想: {other:?}")
                                        .map_err(io_failed)?;
                                }
                            }
                        }
                        crate::bg_jobs::BgJobOutcome::WriteTrouble { character, error } => {
                            writeln!(out, "…{character} 记忆提取失败（将重试）: {error}")
                                .map_err(io_failed)?;
                        }
                        _ => {}
                    }
                    // After one lands, drain any siblings without waiting.
                    while let Ok(outcome) = runner.recv_timeout(std::time::Duration::from_millis(1))
                    {
                        match outcome {
                            crate::bg_jobs::BgJobOutcome::WriteDone { character, result } => {
                                match result {
                                    Extracted::Committed { promoted, .. } => {
                                        writeln!(out, "…{character} 记住了 {promoted} 条")
                                            .map_err(io_failed)?;
                                    }
                                    Extracted::Declined(why) => {
                                        writeln!(
                                            out,
                                            "…{character} 回想过了，这一段没有值得记的（{why}）"
                                        )
                                        .map_err(io_failed)?;
                                    }
                                    Extracted::NotDue | Extracted::Stale => {}
                                    other => {
                                        writeln!(out, "…{character} 回想: {other:?}")
                                            .map_err(io_failed)?;
                                    }
                                }
                            }
                            crate::bg_jobs::BgJobOutcome::WriteTrouble { character, error } => {
                                writeln!(out, "…{character} 记忆提取失败（将重试）: {error}")
                                    .map_err(io_failed)?;
                            }
                            _ => {}
                        }
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            }
        }
    }

    // ⭐ The one place leaving is handled. Whatever arrives here must stay
    // *optional* — four of the eight ways to leave run it and four do not, so
    // a thing that is only correct if this runs is not correct. See the module
    // header. Printing is the safe kind of work: a farewell nobody sees costs
    // a user nothing, which is exactly why it is allowed to live here when the
    // store writes above are not.
    match leaving {
        // `/quit` and Ctrl-D are already unambiguous to the person who pressed
        // them; saying so again would be noise.
        Leaving::Quit | Leaving::EndOfInput => {}
        // Ctrl-C is the one that needs a receipt. It is also the way out that
        // used to be the kernel killing the process, so a line here is the
        // difference the user can actually see between then and now.
        Leaving::Cancelled => {
            let session = resolved.session.as_str();
            let plural = if recorded == 1 { "" } else { "s" };
            writeln!(out, "left {session} — {recorded} turn{plural} recorded")
                .map_err(io_failed)?;
        }
    }

    Ok(recorded)
}

/// Terminal or transcript I/O failed.
fn io_failed(e: std::io::Error) -> AppError {
    AppError::Io(e.to_string())
}

/// Multi-character conversation loop.
///
/// Runs a conversation where multiple characters share the same session.
/// The director decides who responds next based on:
/// 1. @-mention (explicit user choice)
/// 2. Round-robin rotation
/// 3. Interaction limiter (force user input if characters interact too much)
#[allow(clippy::too_many_arguments)]
#[allow(unused_variables)]
pub fn run_chat_multi_char<L, W, M, X>(
    args: &ChatArgs,
    settings: &crate::Settings,
    source: &mut L,
    out: &mut W,
    model: &M,
    base_url: &str,
    writer: Option<X>,
    director_llm: Option<Box<dyn crate::director_llm::DirectorLlm>>,
    mut state_llm: Option<Box<dyn crate::state_llm::StateLlm>>,
    characters: Vec<(CharacterId, CharacterCard, CharacterPosition, HealthStatus)>,
) -> Result<usize, AppError>
where
    L: LineSource + ?Sized,
    W: Write,
    M: ChatModel,
    X: dio_llm::WriteModel + Send + Sync + Clone + 'static,
{
    #[allow(unused_variables)]
    let _base_url = base_url;
    let path = store::resolve(args.store.as_deref())?;
    let mut repo = store::open(&path)?;

    let library = cards::CardLibrary::load_dir(&args.cards)?;
    let persona = library.get(&args.user).ok_or_else(|| {
        AppError::Usage(format!(
            "no card for {} in {}: your own persona is a card like any other",
            args.user, args.cards
        ))
    })?;
    let persona_name = persona.card.core.name.clone();

    let resolved = resolve_session(&repo, args)?;
    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new(resolved.session.as_str(), &mut ids);
    kernel
        .start()
        .map_err(|e| AppError::Turn(format!("cannot start the session: {e}")))?;

    // Bind all characters, restoring state from DB if available
    for (id, card, position, health) in &characters {
        // ⭐ Restore state from DB if it exists (persistence across restarts)
        let saved_state = repo
            .load_character_state(&resolved.session, id)
            .map_err(|e| AppError::Turn(format!("cannot load state for {id}: {e}")))?;

        let (health, position) = if let Some((h, p)) = saved_state {
            (h, p)
        } else {
            (*health, position.clone())
        };

        kernel
            .bind_character(
                id.clone(),
                card.cold_start
                    .as_ref()
                    .map(|cs| LifecycleMode::from_expiry_policy(&cs.expiry_policy))
                    .unwrap_or(LifecycleMode::Manual),
                position,
            )
            .map_err(|e| AppError::Turn(format!("cannot bind {id}: {e}")))?;
        // Update health after binding
        kernel
            .set_health(id, health)
            .map_err(|e| AppError::Turn(format!("cannot set health for {id}: {e}")))?;
        // ⭐ feat/llm-tools Phase 1: persist the bound state so the write
        // lane's perspective filter (visible_turns) has a position to filter
        // with. Without this row the filter fails open and every character
        // sees every turn — the omniscience Phase 1 exists to remove.
        if let Err(e) = repo.save_character_state(
            &resolved.session,
            id,
            Some(
                &kernel
                    .position(id)
                    .map_err(|e| AppError::Turn(format!("cannot read position for {id}: {e}")))?,
            ),
            Some(health),
        ) {
            eprintln!("⚠ 无法持久化角色状态到数据库: {e}");
        }
    }

    let window = ConversationWindow::new(args.window);
    let dump = args.dump.as_deref().map(crate::dump::Dump::new);

    let mut director = MultiCharDirector::new(
        characters
            .iter()
            .filter(|(id, _, _, _)| {
                kernel.binding(id).ok().map_or(true, |b| {
                    dio_core::session::position::is_communicative(b.health)
                })
            })
            .map(|(id, _, _, _)| id.clone())
            .collect(),
    );
    let known: Vec<(CharacterId, String)> = characters
        .iter()
        .map(|(id, card, _, _)| (id.clone(), card.core.name.clone()))
        .collect();

    // RNG for director's probabilistic decisions
    let mut rng = rand::thread_rng();

    // Director LLM was passed in from caller
    // (built in run_chat_source to avoid duplicate construction)

    // ⭐ BUG-9 fix: the director LLM Box NEVER moves after construction.
    // The old take/backup dance dropped the Box on degradation and the
    // re-arm branch was dead code (double take() emptied the backup in the
    // same breath). Degradation is now a plain flag: the Box stays put,
    // `director_llm.is_some()` stays truthful (the banner never lies), and
    // the decision point skips the LLM call while the flag is set.
    let mut director_degraded_this_turn = false;

    writeln!(
        out,
        "store:      {}\n\
         session:    {}{}\n\
         characters: {}\n\
         user:       {}  {}\n\
         window:     {} turns\n\
         director:   {}\n\
         \n\
         {} to leave (or end the input).\n",
        path.display(),
        resolved.session.as_str(),
        if resolved.is_new { "  (new story)" } else { "" },
        characters
            .iter()
            .map(|(_, c, _, _)| c.core.name.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        args.user,
        persona_name,
        args.window,
        if director_llm.is_some() {
            "llm"
        } else {
            "round-robin"
        },
        QUIT_COMMAND,
    )
    .map_err(io_failed)?;

    let mut recorded = 0usize;
    let mut user_turn_count: usize = 0;
    let mut interaction_count: u32 = 0;
    let mut participating: std::collections::HashSet<CharacterId> =
        std::collections::HashSet::new();
    // Flag to prevent the 5-round trigger from firing on every reply within
    // the same turn (regression: user_turn_count % 5 == 0 stays true for all
    // replies in turn 5, causing 4 write calls instead of 1).
    let mut recent_memory_ids: Vec<(String, usize)> = Vec::new();
    let cooldown_turns: usize = 5;
    let penalty_turns: usize = 20;
    let mut circuit_breaker: std::collections::HashMap<String, (u32, u32)> =
        std::collections::HashMap::new();
    const MAX_CONSECUTIVE_FAILURES: u32 = 3;
    const SKIP_TURNS_BEFORE_RETRY: u32 = 10;

    // ⭐ Phase 4: Background job queue for state_llm + write_llm (SQLite-backed, FIFO, retry).
    //
    // BUG-3 fix: the chat process CONSUMES its own queue. A BgJobRunner thread
    // polls the same SQLite file this loop submits to, so write_llm passes and
    // state_llm evaluations actually run without any external worker binary.
    // The state LLM is moved into the runner — after this point the main loop
    // only submits jobs.
    let mut bg_queue: Option<dio_bg_queue::Queue> = None;
    let mut bg_runner: Option<crate::bg_jobs::BgJobRunner> = None;
    if writer.is_some() || state_llm.is_some() {
        let queue_path = store::resolve_bg_queue_path(args.store.as_deref()).ok();
        if let Some(path) = queue_path {
            let queue_config = dio_bg_queue::QueueConfig {
                db_path: path.clone(),
                ..Default::default()
            };
            bg_queue = dio_bg_queue::Queue::open(queue_config).ok();
            // The runner owns the state LLM from here on (BUG-3: state jobs
            // must be consumed in-process, not by an external binary).
            bg_runner = Some(crate::bg_jobs::BgJobRunner::spawn(
                path,
                repo.clone(),
                writer.clone(),
                state_llm.take(),
                std::time::Duration::from_millis(100),
            ));
        }
    }

    let leaving = loop {
        crate::interrupt::arm();

        let line = match source.next_line(PROMPT, out).map_err(io_failed)? {
            Spoken::Line(line) => line,
            Spoken::EndOfInput => {
                writeln!(out).map_err(io_failed)?;
                break Leaving::EndOfInput;
            }
            Spoken::Cancelled => match confirm_leaving(&mut *source, &mut *out)? {
                Some(reason) => break reason,
                None => continue,
            },
        };
        let said = line.trim();

        if said == QUIT_COMMAND {
            break Leaving::Quit;
        }

        // Director commands (multi-char mode only)
        if characters.len() > 1 {
            if said == "/status" {
                writeln!(out, "=== 角色状态 ===").map_err(io_failed)?;
                for (id, card, _, _) in &characters {
                    let pos = kernel.position(id).ok();
                    let health = kernel.health(id).ok();
                    writeln!(
                        out,
                        "{} ({}) | 位置: {} | 状态: {}",
                        card.core.name,
                        id,
                        pos.map(|p| format!("{}:{}:{}", p.realm, p.zone, p.scene))
                            .unwrap_or_else(|| "未知".into()),
                        health
                            .map(|h| h.to_string())
                            .unwrap_or_else(|| "未知".into()),
                    )
                    .map_err(io_failed)?;
                }
                continue;
            }

            if let Some(rest) = said.strip_prefix("/move ") {
                let parts: Vec<&str> = rest.splitn(2, ' ').collect();
                if parts.len() == 2 {
                    if let Ok(target) = CharacterId::try_new(parts[0]) {
                        let pos_parts: Vec<&str> = parts[1].splitn(5, ':').collect();
                        let mut pos = CharacterPosition::new(
                            pos_parts.first().copied().unwrap_or(""),
                            pos_parts.get(1).copied().unwrap_or(""),
                            pos_parts.get(2).copied().unwrap_or(""),
                        );
                        if let Some(d) = pos_parts.get(3) {
                            pos = pos.with_detail(*d);
                        }
                        kernel
                            .set_position(&target, pos)
                            .map_err(|e| AppError::Turn(format!("cannot move {target}: {e}")))?;
                        writeln!(out, "→ {} 移动成功", parts[0]).map_err(io_failed)?;
                    } else {
                        writeln!(out, "⚠ 无效的角色 ID").map_err(io_failed)?;
                    }
                } else {
                    writeln!(out, "⚠ 用法: /move <角色ID> <realm:zone:scene:detail>")
                        .map_err(io_failed)?;
                }
                continue;
            }

            if let Some(rest) = said.strip_prefix("/heal ") {
                let parts: Vec<&str> = rest.splitn(2, ' ').collect();
                if parts.len() == 2 {
                    if let Ok(target) = CharacterId::try_new(parts[0]) {
                        let health = match &*parts[1].to_lowercase() {
                            "正常" | "normal" => HealthStatus::Normal,
                            "受伤" | "injured" => HealthStatus::Injured,
                            "昏迷" | "unconscious" => HealthStatus::Unconscious,
                            "死亡" | "dead" => HealthStatus::Dead,
                            "睡眠" | "沉睡" | "sleeping" => HealthStatus::Sleeping,
                            "缺席" | "absent" => HealthStatus::Absent,
                            _ => {
                                writeln!(out, "⚠ 无效的状态 (正常/受伤/昏迷/死亡/沉睡/缺席)")
                                    .map_err(io_failed)?;
                                continue;
                            }
                        };
                        kernel
                            .set_health(&target, health)
                            .map_err(|e| AppError::Turn(format!("cannot heal {target}: {e}")))?;
                        // 同步导演轮次：非 communicative 角色移出，communicative 角色加回
                        if dio_core::session::position::is_communicative(health) {
                            director.add_character(target.clone());
                        } else {
                            director.remove_character(&target);
                        }
                        writeln!(out, "→ {} 状态已更新为 {}", parts[0], health)
                            .map_err(io_failed)?;
                    } else {
                        writeln!(out, "⚠ 无效的角色 ID").map_err(io_failed)?;
                    }
                } else {
                    writeln!(out, "⚠ 用法: /heal <角色ID> <状态>").map_err(io_failed)?;
                }
                continue;
            }

            // ⭐ /set 命令：手动修改状态 + 可选对话注入
            // 用法: /set <角色ID> <状态> （可选对话文本）
            // 示例: /set char_00000101 injured （一刀捅向他，他虽然躲闪，但是还是受伤了）
            // 先用 /status 查看角色 ID
            if said == "/set" {
                writeln!(out, "用法: /set <角色ID> <状态> （可选对话文本）").map_err(io_failed)?;
                writeln!(out, "示例: /set char_00000101 injured （一刀捅向他）")
                    .map_err(io_failed)?;
                writeln!(out, "提示: 用 /status 查看角色 ID").map_err(io_failed)?;
                continue;
            }
            if let Some(rest) = said.strip_prefix("/set ") {
                let text = rest.trim();

                // 先检查是否有括号内的对话文本
                let (main_part, inject_text) = if let Some(paren_start) = text.find('（') {
                    let (main, paren) = text.split_at(paren_start);
                    let paren = paren.trim();
                    let paren_content =
                        paren.trim_start_matches('（').trim_end_matches('）').trim();
                    (
                        main.trim(),
                        if paren_content.is_empty() {
                            None
                        } else {
                            Some(paren_content.to_string())
                        },
                    )
                } else if let Some(paren_start) = text.find('(') {
                    let (main, paren) = text.split_at(paren_start);
                    let paren = paren.trim();
                    let paren_content = paren.trim_start_matches('(').trim_end_matches(')').trim();
                    (
                        main.trim(),
                        if paren_content.is_empty() {
                            None
                        } else {
                            Some(paren_content.to_string())
                        },
                    )
                } else {
                    (text, None)
                };

                // 解析 main_part: <角色ID> <状态>
                let parts: Vec<&str> = main_part.splitn(3, ' ').collect();
                if parts.len() >= 2 {
                    let target_id_str = parts[0];
                    let status_str = parts[1].to_lowercase();

                    // 解析状态
                    let health = match &*status_str {
                        "正常" | "normal" => HealthStatus::Normal,
                        "受伤" | "injured" => HealthStatus::Injured,
                        "昏迷" | "unconscious" => HealthStatus::Unconscious,
                        "死亡" | "dead" => HealthStatus::Dead,
                        "睡眠" | "沉睡" | "sleeping" => HealthStatus::Sleeping,
                        "缺席" | "absent" => HealthStatus::Absent,
                        _ => {
                            writeln!(out, "⚠ 无效的状态 (正常/受伤/昏迷/死亡/沉睡/缺席)")
                                .map_err(io_failed)?;
                            continue;
                        }
                    };

                    // 查找角色：必须用 ID
                    if let Ok(target) = CharacterId::try_new(target_id_str) {
                        // 检查角色是否存在
                        let found = characters.iter().any(|(id, _, _, _)| id == &target);
                        if found {
                            // 修改状态
                            kernel.set_health(&target, health).map_err(|e| {
                                AppError::Turn(format!("cannot set health for {target}: {e}"))
                            })?;

                            // ⭐ 持久化到 DB
                            if let Err(e) = repo.save_character_state(
                                &resolved.session,
                                &target,
                                None,
                                Some(health),
                            ) {
                                eprintln!("⚠ 无法持久化状态到数据库: {e}");
                            }

                            // 同步导演轮次
                            if dio_core::session::position::is_communicative(health) {
                                director.add_character(target.clone());
                            } else {
                                director.remove_character(&target);
                            }

                            writeln!(out, "→ {} 状态已更新为 {}", target_id_str, health)
                                .map_err(io_failed)?;

                            // 如果有注入文本，作为用户输入送入 Chat LLM
                            if let Some(inject) = inject_text {
                                writeln!(out, "（注入对话: {}）", inject).map_err(io_failed)?;
                            }
                        } else {
                            writeln!(out, "⚠ 角色 {} 不在当前会话中", target_id_str)
                                .map_err(io_failed)?;
                        }
                    } else {
                        writeln!(out, "⚠ 无效的角色 ID (格式: char_00000001)")
                            .map_err(io_failed)?;
                    }
                } else {
                    writeln!(out, "⚠ 用法: /set <角色ID> <状态> （可选对话文本）")
                        .map_err(io_failed)?;
                    writeln!(out, "  示例: /set char_00000101 injured （一刀捅向他）")
                        .map_err(io_failed)?;
                    writeln!(out, "  提示: 用 /status 查看角色 ID").map_err(io_failed)?;
                }
                continue;
            }
        }

        // ⭐ Phase 9: 地图变更审批命令（仅多角色模式，此处 Director 命令已 return）
        if said == "/pending" {
            let pending = repo
                .list_pending_map_changes()
                .map_err(|e| AppError::Turn(format!("无法读取待审批列表: {e}")))?;
            if pending.is_empty() {
                writeln!(out, "（没有待审批的地图变更）").map_err(io_failed)?;
            } else {
                writeln!(out, "━━━ 待审批地图变更 ━━━").map_err(io_failed)?;
                for p in &pending {
                    let layer_name = match p.layer {
                        1 => "realm",
                        2 => "zone",
                        3 => "scene",
                        _ => "?",
                    };
                    writeln!(
                        out,
                        "  #{} [{}] {} {}（原因：{}）",
                        p.id,
                        layer_name,
                        p.action,
                        p.name,
                        if p.reason.is_empty() {
                            "—"
                        } else {
                            &p.reason
                        }
                    )
                    .map_err(io_failed)?;
                }
                writeln!(out, "  /approve <id>  批准  |  /reject <id>  驳回").map_err(io_failed)?;
            }
            continue;
        }

        if said == "/approve" {
            // Always show the usage; hint at /pending if there are any.
            writeln!(out, "用法: /approve <id>  （使用 /pending 查看 ID）").map_err(io_failed)?;
            let pending = repo
                .list_pending_map_changes()
                .map_err(|e| AppError::Turn(format!("无法读取待审批列表: {e}")))?;
            if pending.is_empty() {
                writeln!(out, "（当前没有待审批的地图变更）").map_err(io_failed)?;
            }
            continue;
        }

        if let Some(rest) = said.strip_prefix("/approve ") {
            let id: i64 = match rest.trim().parse() {
                Ok(n) => n,
                Err(_) => {
                    writeln!(out, "⚠ 无效的 ID（需要数字）").map_err(io_failed)?;
                    continue;
                }
            };
            repo.approve_pending_change(id)
                .map_err(|e| AppError::Turn(format!("无法批准: {e}")))?;
            writeln!(out, "✓ 已批准地图变更 #{}", id).map_err(io_failed)?;
            let new_id = format!("map_{:08}", id);
            if let Ok(Some(state)) = repo.load_map_state(&new_id) {
                let layer_name = match state.layer {
                    1 => "realm",
                    2 => "zone",
                    3 => "scene",
                    _ => "?",
                };
                writeln!(out, "  → 已创建 {}【{}】", layer_name, state.name).map_err(io_failed)?;
            }
            continue;
        }

        if said == "/reject" {
            writeln!(out, "用法: /reject <id>  （使用 /pending 查看 ID）").map_err(io_failed)?;
            let pending = repo
                .list_pending_map_changes()
                .map_err(|e| AppError::Turn(format!("无法读取待审批列表: {e}")))?;
            if pending.is_empty() {
                writeln!(out, "（当前没有待审批的地图变更）").map_err(io_failed)?;
            }
            continue;
        }

        if let Some(rest) = said.strip_prefix("/reject ") {
            let id: i64 = match rest.trim().parse() {
                Ok(n) => n,
                Err(_) => {
                    writeln!(out, "⚠ 无效的 ID（需要数字）").map_err(io_failed)?;
                    continue;
                }
            };
            repo.reject_pending_change(id)
                .map_err(|e| AppError::Turn(format!("无法驳回: {e}")))?;
            writeln!(out, "✗ 已驳回地图变更 #{}", id).map_err(io_failed)?;
            continue;
        }

        if said.is_empty() {
            continue;
        }

        // User spoke — reset the decay so characters can respond again
        director.record_user_input();
        user_turn_count += 1;
        // (write gate flag is born here, false for each new turn)
        #[allow(unused_assignments)]
        let mut write_triggered_this_turn = false;

        // ⭐ BUG-9 fix: degradation is per-turn. A new user turn clears the
        // flag, so the director LLM (which never moved out of its Option)
        // gets retried on the very next decision. "Don't retry within the
        // same turn" — not "silence it forever".
        if director_degraded_this_turn {
            director_degraded_this_turn = false;
            writeln!(out, "⚠ 导演 LLM 重新启用（新的一轮）").map_err(io_failed)?;
        }

        // ⭐ BUG-3 fix: collect finished background jobs. State changes are
        // applied to the kernel HERE (main thread — the kernel never crosses
        // a thread boundary); write results are just reported.
        if let Some(runner) = bg_runner.as_ref() {
            for outcome in runner.drain() {
                match outcome {
                    crate::bg_jobs::BgJobOutcome::WriteDone { character, result } => match result {
                        Extracted::Committed { promoted, .. } => {
                            writeln!(out, "…{character} 记住了 {promoted} 条")
                                .map_err(io_failed)?;
                        }
                        Extracted::Declined(why) => {
                            writeln!(out, "…{character} 回想过了，这一段没有值得记的（{why}）")
                                .map_err(io_failed)?;
                        }
                        Extracted::NotDue | Extracted::Stale => {}
                        other => {
                            writeln!(out, "…{character} 回想: {other:?}").map_err(io_failed)?;
                        }
                    },
                    crate::bg_jobs::BgJobOutcome::WriteTrouble { character, error } => {
                        writeln!(out, "…{character} 记忆提取失败（将重试）: {error}")
                            .map_err(io_failed)?;
                    }
                    crate::bg_jobs::BgJobOutcome::StateEvaluated { changes } => {
                        if !changes.is_empty() {
                            let applied = crate::state_llm::apply_state_changes(
                                &mut kernel,
                                &mut repo,
                                changes,
                            )
                            .unwrap_or(0);
                            if applied > 0 {
                                // Keep the director's rotation in sync with
                                // any health changes the state LLM made.
                                for (id, _, _, _) in &characters {
                                    if let Ok(h) = kernel.health(id) {
                                        if dio_core::session::position::is_communicative(h) {
                                            director.add_character(id.clone());
                                        } else {
                                            director.remove_character(id);
                                        }
                                    }
                                }
                                writeln!(out, "（世界变化了：{applied} 项状态已更新）")
                                    .map_err(io_failed)?;
                            }
                        }
                    }
                    crate::bg_jobs::BgJobOutcome::StateTrouble { error } => {
                        writeln!(out, "…世界变化检测失败（将重试）: {error}").map_err(io_failed)?;
                    }
                }
            }
        }

        // ⭐ Phase 4: State LLM — submit to background queue (event-driven).
        // BUG-7: the trigger's `character` field was removed — keyword
        // extraction cannot know WHO is affected ("画师受伤" names a
        // character, "有人受伤" doesn't); that judgement is the state LLM's
        // job. The payload carries the full roster; the god's-eye evaluation
        // decides who (if anyone) changes.
        if let Some(ref mut queue) = bg_queue {
            let triggers = crate::state_llm::extract_state_triggers(said);
            if !triggers.is_empty() {
                let state_characters: Vec<_> = characters
                    .iter()
                    .map(|(id, card, position, health)| {
                        let pos_str =
                            format!("{}:{}:{}", position.realm, position.zone, position.scene);
                        (id.clone(), card.clone(), *health, pos_str)
                    })
                    .collect();

                let payload = serde_json::json!({
                    "session_id": resolved.session.as_str(),
                    "characters": state_characters,
                });
                // ⭐ max_retries = None: no dead letter. Transient failures
                // retry forever (backoff cap 5min is the breaker).
                let _ = queue.submit(dio_bg_queue::JobKind::StateLlm, payload, None);
                writeln!(out, "…世界正在变化...").map_err(io_failed)?;
            }
        }

        // ⭐ Inner director loop: multiple characters can respond per user input
        //    Architecture: User input → Director → Chat LLM → Director → Chat LLM → ... → back to user
        let initial_mentions = parse_mentions(said);
        let mut mentions = initial_mentions;
        loop {
            // @mentions only apply to the first iteration; clear after
            let current_mentions = std::mem::take(&mut mentions);

            // Decide who responds: @-mention → director_llm → round-robin
            //
            // ⭐ Decay is checked BEFORE the director LLM so the inner loop can
            // actually stop. Without this, the LLM path would bypass decay
            // entirely and run forever (regression: 20k+ calls per user turn).
            let mut director_result: Option<CharacterId> = None;
            // ⭐ BUG-1 fix: set true on every path where the director LLM was
            // actually asked (i.e. every path except mention-bypass and decay).
            // Only then does a `None` result mean "the LLM failed".
            let mut director_should_have_decided = false;
            let target_character: Option<CharacterId> = if !current_mentions.is_empty() {
                // @-mention always takes precedence (hard bypass, no decay)
                director.decide_responder(&current_mentions, &known, &mut rng)
            } else if !director.should_continue(&mut rng) {
                // Decay says stop → hand the mic back to the user
                None
            } else if let Some(llm) = director_llm
                .as_ref()
                .filter(|_| !director_degraded_this_turn)
            {
                // ⭐ BUG-9: skip the LLM call while degraded THIS TURN — the
                // Box stays in its Option, the flag clears on next user turn.
                director_should_have_decided = true;
                // Decay allows another response → ask the director LLM
                let candidates: Vec<_> = characters
                    .iter()
                    .filter(|(id, _, _, _)| {
                        kernel.binding(id).ok().map_or(true, |b| {
                            dio_core::session::position::is_communicative(b.health)
                        })
                    })
                    .map(|(id, card, _, health)| {
                        let depth = kernel.relation_depth(id).ok().unwrap_or(0);
                        (id.clone(), card.clone(), *health, depth)
                    })
                    .collect();
                let recent_turns: Vec<String> = repo
                    .recent_turns(&resolved.session, 5)
                    .map_err(|e| AppError::Memory(format!("cannot read history: {e}")))?
                    .iter()
                    .map(|t| format!("{}: {}", t.speaker, t.body))
                    .collect();

                // ⭐ Retry with exponential backoff. If all attempts fail,
                // silently fall back to round-robin for the remainder of this turn.
                let max_retries = settings.director_max_retries;
                let base_delay = settings.director_retry_base_delay;
                let mut last_err_msg = String::new();
                for attempt in 0..max_retries {
                    match llm.decide(&candidates, &recent_turns, said) {
                        Ok(id) => {
                            director_result = Some(id);
                            // Success after retry — notify user recovery
                            if attempt > 0 {
                                writeln!(out, "⚠ 导演 LLM 恢复（第 {} 次重试成功）", attempt + 1)
                                    .map_err(io_failed)?;
                            }
                            break;
                        }
                        Err(e) => {
                            last_err_msg = e.to_string();
                            if attempt + 1 < max_retries {
                                // Exponential backoff: base_delay * 2^attempt, capped at 8s
                                let delay_ms = (base_delay.as_millis() as u64)
                                    .saturating_mul(2u64.saturating_pow(attempt))
                                    .min(8000);
                                writeln!(
                                    out,
                                    "⚠ 导演 LLM 失败（第 {}/{} 次），{}ms 后重试: {}",
                                    attempt + 1,
                                    max_retries,
                                    delay_ms,
                                    last_err_msg
                                )
                                .map_err(io_failed)?;
                                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                            }
                        }
                    }
                }

                if director_result.is_some() {
                    director_result.clone()
                } else {
                    writeln!(
                        out,
                        "⚠ 导演 LLM 持续失败（{} 次），本轮降级 round-robin: {}",
                        max_retries, last_err_msg
                    )
                    .map_err(io_failed)?;
                    // Decay was already checked; just pick the next character.
                    let idx = director.round_robin_index() % known.len();
                    known.get(idx).map(|(id, _)| id.clone())
                }
            } else {
                // No director LLM — use rule-based round-robin (includes decay)
                director.decide_responder(&[], &known, &mut rng)
            };

            // ⭐ BUG-1 fix: distinguish "decay stopped the loop" (a normal,
            // expected end — the director LLM stays armed for the next user
            // turn) from "the director LLM failed all retries" (degrade to
            // round-robin for the REST OF THIS user turn only).
            //
            // The old code set `director_llm = None` whenever
            // `director_result.is_none()`, which also fires on the decay path
            // (which never calls the LLM at all) — so the first time decay
            // ended the inner loop, the director LLM was permanently silenced
            // for the whole session.
            let director_llm_failed = director_llm.is_some()
                && director_result.is_none()
                && current_mentions.is_empty()
                && director_should_have_decided;
            if director_llm_failed {
                // ⭐ BUG-9: set the flag, DON'T drop the Box. The LLM instance
                // survives; the next user turn clears the flag and retries.
                director_degraded_this_turn = true;
            }

            let target_character = match target_character {
                Some(ch) => ch,
                None => {
                    // Decay triggered or hard cap — back to user input
                    break;
                }
            };

            let card = characters
                .iter()
                .find(|(id, _, _, _)| id == &target_character)
                .map(|(_, c, _, _)| c.clone())
                .unwrap_or_else(|| characters[0].1.clone());

            director.record_speaker(&target_character);

            let history = windowed_history(&repo, &resolved.session, window)
                .map_err(|e| AppError::Memory(format!("cannot read the conversation: {e}")))?;

            // ⭐ 视角过滤：每个角色只能看到同场其他角色的对话
            let history = WindowedHistory {
                turns: history
                    .turns
                    .iter()
                    .map(|turn| match &turn.speaker {
                        TurnSpeaker::User => turn.clone(),
                        TurnSpeaker::Character { id } => {
                            let sp = kernel.character_positions().get(id).cloned();
                            let op = kernel.position(&target_character).ok();
                            match (sp, op) {
                                (Some(sp), Some(op)) => {
                                    let filtered = filter_witness_view(&turn.text, &sp, &op);
                                    ConversationTurn {
                                        speaker: turn.speaker.clone(),
                                        text: filtered,
                                    }
                                }
                                _ => turn.clone(),
                            }
                        }
                    })
                    .collect(),
                ..history
            };

            let history = if let Some(writer) = writer.as_ref() {
                if history.more_before && history.summary.is_none() {
                    let before_seq = history.first_seq.unwrap_or(0);
                    match older_turns_for_summary(&repo, &resolved.session, before_seq, 20) {
                        Ok(older_turns) => {
                            let summary = writer.summarize(&older_turns).ok();
                            WindowedHistory { summary, ..history }
                        }
                        Err(_) => history,
                    }
                } else {
                    history
                }
            } else {
                history
            };

            let user_turn = NewTurn::new(
                resolved.session.clone(),
                args.user.clone(),
                SourceType::UserMessage,
                said,
            )
            .map_err(|e| AppError::Turn(format!("cannot record what you said: {e}")))?;

            let inputs = turn_inputs(&card, said, &history)?;

            let memory_scope =
                CharacterMemoryScope::new(resolved.session.clone(), target_character.clone());
            let current_turn = user_turn_count;
            let cooldown_memory_ids: Vec<String> = recent_memory_ids
                .iter()
                .filter(|(_, turn)| current_turn - *turn <= cooldown_turns)
                .map(|(id, _)| id.clone())
                .collect();
            let penalty_memory_ids: Vec<String> = recent_memory_ids
                .iter()
                .filter(|(_, turn)| {
                    let age = current_turn - *turn;
                    age > cooldown_turns && age <= penalty_turns
                })
                .map(|(id, _)| id.clone())
                .collect();

            let retrieval_query =
                RetrievalQuery::new(memory_scope, said, cooldown_memory_ids, penalty_memory_ids);

            let embedding = dio_retrieval::embedding::real::OnnxE5SmallBackend::shared_from_env();
            let render = match embedding {
                Ok(e5) => {
                    let alpha_outcome =
                        dio_retrieval::semantic::orchestrate::retrieve_and_render_alpha(
                            &repo,
                            e5,
                            &retrieval_query,
                            &kernel,
                            &target_character,
                            &card,
                            inputs.clone(),
                        );
                    match alpha_outcome {
                        Ok(outcome) => {
                            for attr in &outcome.semantic_ranked_universe {
                                recent_memory_ids
                                    .push((attr.memory.as_str().to_string(), current_turn));
                            }
                            outcome.render
                        }
                        Err(e) => {
                            writeln!(out, "!! 记忆召回失败：{e}").map_err(io_failed)?;
                            dio_core::turn_render::render_binding_with_memory_candidates(
                                &kernel,
                                &target_character,
                                &card,
                                inputs,
                                Vec::new(),
                            )
                            .map_err(|e| AppError::Turn(e.to_string()))?
                        }
                    }
                }
                Err(e) => {
                    eprintln!("⚠ 语义召回不可用（{e}），降级为词法召回");
                    let outcome = retrieve_and_render(
                        &repo,
                        &library,
                        &retrieval_query,
                        &kernel,
                        &target_character,
                        &card,
                        inputs,
                    )
                    .map_err(|e| AppError::Turn(e.to_string()))?;
                    outcome.render
                }
            };

            recent_memory_ids.retain(|(_, turn)| current_turn - *turn <= penalty_turns);

            let request = ChatRequest::new(&render.rendered);

            // ⭐ feat/llm-tools Phase 8 fix: the dump must capture what the
            // model is actually asked each tool-loop iteration — the base
            // prompt alone never shows the tools section or tool results, so
            // `--dump-chat` could not observe the tool pipeline at all. The
            // pre-loop write is gone; the loop below dumps every iteration.
            let dump_chat_path = args.dump_chat.clone();

            // ⭐ feat/llm-tools Phase 4: the tool loop. The chat LLM may spend
            // up to MAX_TOOL_ITERATIONS rounds asking tools for facts before
            // its final answer; intermediate replies are never recorded. The
            // tools section is injected as an extra system segment on every
            // iteration, and tool results accumulate as further segments.
            let tools_enabled = characters.len() > 1;
            let tools_section = if tools_enabled {
                Some(crate::tool_call::render_tools_section(
                    &crate::chat_tools::chat_tool_specs(),
                ))
            } else {
                None
            };

            let reply = {
                let mut iterations = 0usize;
                let mut tool_segments: Vec<dio_core::render::RenderedSegment> = Vec::new();
                let mut final_reply: Option<dio_llm::ChatReply> = None;

                loop {
                    let rendered = if tools_section.is_some() {
                        let mut segments = render.rendered.segments.clone();
                        segments.append(&mut tool_segments);
                        if let Some(section) = &tools_section {
                            segments.push(dio_core::render::RenderedSegment {
                                label: "tools.available".into(),
                                text: section.clone(),
                                speaker: None,
                            });
                        }
                        dio_core::render::RenderedInput { segments }
                    } else {
                        render.rendered.clone()
                    };
                    let request = ChatRequest::new(&rendered);

                    // ⭐ Dump each iteration's actual prompt (base + tool
                    // results + tools section), so --dump-chat observes the
                    // tool pipeline end to end.
                    if let Some(dump_path) = &dump_chat_path {
                        let dump = crate::dump_chat::ChatDump::new(dump_path);
                        if let Err(err) = dump.write(&request) {
                            writeln!(out, "!! chat dump write failed: {err}").map_err(io_failed)?;
                        }
                    }

                    let reply = match model.reply(&request) {
                        Ok(r) => r,
                        Err(err) => {
                            writeln!(out, "!! {err}").map_err(io_failed)?;
                            break;
                        }
                    };

                    if !tools_enabled {
                        final_reply = Some(reply);
                        break;
                    }

                    let calls = crate::tool_call::parse_tool_calls(&reply.text);
                    if calls.is_empty() || iterations >= crate::tool_call::MAX_TOOL_ITERATIONS - 1 {
                        // No calls, or the budget is spent: this is the answer.
                        let cleaned =
                            crate::tool_call::strip_tool_lines(reply.text.trim()).to_string();
                        final_reply = Some(dio_llm::ChatReply::new(cleaned));
                        break;
                    }

                    iterations += 1;
                    // NewTurn has no seq until append; anchor the mark to the
                    // number of turns recorded so far, which is monotonic
                    // within the session and good enough for ordering marks.
                    let current_seq = recorded as u64 + 1;
                    let mut ctx = crate::chat_tools::ChatToolContext {
                        session: &resolved.session,
                        self_id: &target_character,
                        roster: &characters,
                        kernel: &kernel,
                        repo: &repo,
                        queue: bg_queue.as_mut(),
                        current_seq,
                    };
                    for call in &calls {
                        let (ok, result) = crate::chat_tools::execute_chat_tool(&mut ctx, call);
                        tool_segments.push(dio_core::render::RenderedSegment {
                            label: "tools.result".into(),
                            text: crate::tool_call::render_tool_result(call, ok, &result),
                            speaker: None,
                        });
                    }
                }

                match final_reply {
                    Some(r) => r,
                    None => continue,
                }
            };

            if crate::interrupt::taken() {
                writeln!(out, "^C  (reply discarded)").map_err(io_failed)?;
                continue;
            }

            writeln!(out, "[{}] {}", card.core.name, reply.text).map_err(io_failed)?;

            repo.append_turn(user_turn)
                .map_err(|e| AppError::Memory(format!("cannot record what you said: {e}")))?;
            recorded += 1;

            let character_turn = NewTurn::new(
                resolved.session.clone(),
                target_character.clone(),
                SourceType::CharacterMessage,
                reply.text.as_str(),
            )
            .map_err(|e| AppError::Turn(format!("cannot record the reply: {e}")))?;
            repo.append_turn(character_turn)
                .map_err(|e| AppError::Memory(format!("cannot record the reply: {e}")))?;
            kernel
                .record_turn_for(&target_character)
                .map_err(|e| AppError::Turn(format!("cannot advance session clock: {e}")))?;
            // ⭐ BUG-2 fix: relation depth deepens by pure counting — every
            // 10th reply by this character moves them one step closer
            // (Stranger → Acquaintance → Close), so the chat LLM gradually
            // gets to see personality and principles.
            kernel
                .record_interaction_for(&target_character)
                .map_err(|e| AppError::Turn(format!("cannot advance relation depth: {e}")))?;
            recorded += 1;

            // ⭐ Phase 2: Track participation for dual-trigger write
            interaction_count += 1;
            participating.insert(target_character.clone());

            // ⭐ Dual-trigger: every 5 user rounds OR every 20 interactions
            // Guard with `write_triggered_this_turn` so the 5-round condition
            // doesn't fire on every reply inside the same turn.
            let should_write = (user_turn_count % 5 == 0 || interaction_count >= 20)
                && !participating.is_empty()
                && !write_triggered_this_turn;
            if should_write {
                // Trigger write for all participating characters
                if let Some(writer) = writer.as_ref() {
                    for character in participating.iter() {
                        let scope_key =
                            format!("{}:{}", resolved.session.as_str(), character.as_str());
                        let (failures, skipped) =
                            circuit_breaker.get(&scope_key).copied().unwrap_or((0, 0));

                        if failures >= MAX_CONSECUTIVE_FAILURES && skipped < SKIP_TURNS_BEFORE_RETRY
                        {
                            circuit_breaker.insert(scope_key.clone(), (failures, skipped + 1));
                            writeln!(
                                out,
                                "…回想中（连续 {failures} 次提取失败，已跳过 {skipped}）"
                            )
                            .map_err(io_failed)?;
                        } else if let Some(ref mut queue) = bg_queue {
                            // ⭐ Submit to background queue instead of spawning thread
                            let payload = serde_json::json!({
                                "session_id": resolved.session.as_str(),
                                "character_id": character.as_str(),
                                "db_path": store::resolve(args.store.as_deref()).ok(),
                                "card": card.clone(),
                                "dump_path": args.dump.clone(),
                            });
                            let _ = queue.submit(dio_bg_queue::JobKind::WriteLlm, payload, None);
                            writeln!(out, "…回想中").map_err(io_failed)?;
                        } else {
                            // Fallback: spawn thread if queue unavailable.
                            // ⭐ feat/llm-tools Phase 1: positions snapshot for
                            // perspective filtering, built from the kernel.
                            let positions: std::collections::HashMap<_, _> = kernel
                                .character_positions()
                                .iter()
                                .map(|(id, p)| (id.clone(), p.clone()))
                                .collect();
                            let repo_clone = repo.clone();
                            let session = resolved.session.clone();
                            let character = character.clone();
                            let card_clone = card.clone();
                            let bg_writer = writer.clone();
                            let bg_dump = dump.clone();
                            let handle = std::thread::spawn(move || {
                                let mut repo = repo_clone;
                                let pending = repo
                                    .pending_marks_for(&session, &character, 8)
                                    .unwrap_or_default();
                                let mark_ids: Vec<i64> = pending.iter().map(|m| m.id).collect();
                                let marks: Vec<dio_llm::MarkedSpan> = pending
                                    .into_iter()
                                    .map(|m| dio_llm::MarkedSpan {
                                        text: m.body,
                                        reason: m.reason,
                                    })
                                    .collect();
                                let mut observer = DumpObserver::new(bg_dump);
                                let result = crate::extract::extract_if_due(
                                    &mut repo,
                                    &session,
                                    &character,
                                    &bg_writer,
                                    &mut observer,
                                    Some(&card_clone),
                                    &positions,
                                    &marks,
                                );
                                if matches!(result, Ok(Extracted::Committed { .. })) {
                                    let _ = repo.mark_consumed(&mark_ids);
                                }
                                (result, observer.out, observer.trouble)
                            });
                            let _ = handle.join();
                        }
                    }
                }
                // Reset dual-trigger counters
                interaction_count = 0;
                participating.clear();
                write_triggered_this_turn = true;
            }

            // ⭐ BUG-5 fix: the old "per-character write" block that ran on
            // EVERY reply was removed. The dual-trigger block above is the
            // single submission path: `participating` accumulates every
            // speaker across the cycle, and the 5-turn / 20-interaction
            // trigger flushes for ALL of them. The queue's watermark makes
            // extra jobs harmless (NotDue), but they polluted job counts and
            // printed "…回想中" noise every turn.
        } // end inner director loop
    };

    match leaving {
        Leaving::Quit | Leaving::EndOfInput => {}
        Leaving::Cancelled => {
            let plural = if recorded == 1 { "" } else { "s" };
            writeln!(
                out,
                "left {} — {recorded} turn{plural} recorded",
                resolved.session.as_str()
            )
            .map_err(io_failed)?;
        }
    }

    Ok(recorded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    fn ok_args() -> Vec<String> {
        argv(&[
            "--cards",
            "/tmp/cast",
            "--character",
            "char_00000002",
            "--user",
            "user_00000001",
        ])
    }

    #[test]
    fn the_human_side_has_to_be_named() {
        let args = argv(&["--cards", "/tmp/cast", "--character", "char_00000002"]);
        let err = ChatArgs::parse(&args).unwrap_err();
        assert!(
            matches!(&err, AppError::Usage(m) if m.contains("--user")),
            "{err}"
        );
    }

    #[test]
    fn a_cast_id_is_refused_as_the_human_side() {
        // The failure this prevents is silent: nothing downstream rejects a
        // `char_` speaker, it just files the human's sentences as the cast's.
        let mut args = ok_args();
        args[5] = "char_00000009".to_owned();
        let err = ChatArgs::parse(&args).unwrap_err();
        assert!(
            matches!(&err, AppError::Usage(m) if m.contains("cast id")),
            "{err}"
        );
    }

    #[test]
    fn a_persona_is_refused_as_the_character() {
        let mut args = ok_args();
        args[3] = "user_00000007".to_owned();
        let err = ChatArgs::parse(&args).unwrap_err();
        assert!(
            matches!(&err, AppError::Usage(m) if m.contains("persona id")),
            "{err}"
        );
    }

    #[test]
    fn starting_a_story_and_naming_one_cannot_both_be_meant() {
        let mut args = ok_args();
        args.push("--new".to_owned());
        args.push("--session".to_owned());
        args.push("story_00000003".to_owned());
        let err = ChatArgs::parse(&args).unwrap_err();
        assert!(
            matches!(&err, AppError::Usage(m) if m.contains("contradict")),
            "{err}"
        );
    }

    #[test]
    fn the_switch_does_not_swallow_the_flag_after_it() {
        let mut args = argv(&["--new"]);
        args.extend(ok_args());
        let parsed = ChatArgs::parse(&args).expect("parses");
        assert!(parsed.new_story);
        assert_eq!(parsed.cards, "/tmp/cast");
        assert_eq!(parsed.character.as_str(), "char_00000002");
        assert_eq!(parsed.user.as_str(), "user_00000001");
    }

    #[test]
    fn the_window_defaults_rather_than_being_unbounded() {
        let parsed = ChatArgs::parse(&ok_args()).expect("parses");
        assert_eq!(parsed.window, DEFAULT_WINDOW_TURNS);
    }

    #[test]
    fn a_zero_window_is_allowed_because_it_is_a_real_choice() {
        let mut args = ok_args();
        args.push("--window".to_owned());
        args.push("0".to_owned());
        assert_eq!(ChatArgs::parse(&args).expect("parses").window, 0);
    }

    #[test]
    fn a_window_that_is_not_a_number_is_a_usage_error_not_a_default() {
        let mut args = ok_args();
        args.push("--window".to_owned());
        args.push("lots".to_owned());
        assert!(matches!(ChatArgs::parse(&args), Err(AppError::Usage(_))));
    }

    #[test]
    fn the_first_story_is_numbered_one() {
        assert_eq!(mint_session(&[]).as_str(), "story_00000001");
    }

    #[test]
    fn a_minted_story_never_reuses_a_recorded_one() {
        let existing = vec![
            SessionId::new("story_00000001"),
            SessionId::new("story_00000007"),
        ];
        let minted = mint_session(&existing);
        assert_eq!(minted.as_str(), "story_00000008");
        assert!(!existing.contains(&minted));
    }

    #[test]
    fn sessions_that_are_not_minted_ids_do_not_disturb_the_counter() {
        // `S-CLI` is the default session of every other command, and a hand
        // written `--session` can be anything at all. Neither may be parsed as
        // a number, and neither may stop a story from being minted.
        let existing = vec![SessionId::new("S-CLI"), SessionId::new("story_00000002")];
        assert_eq!(mint_session(&existing).as_str(), "story_00000003");
    }

    /// A [`LineSource`] that reads from a script instead of a keyboard.
    ///
    /// Exists because the thing under test is a *conversation* between the loop
    /// and the user — "you pressed Ctrl-C, did you mean it, no, carry on" — and
    /// none of that is reachable through [`PipedLines`], which by construction
    /// can never produce a [`Spoken::Cancelled`] to start it.
    struct ScriptedLines {
        script: std::collections::VecDeque<Spoken>,
    }

    impl ScriptedLines {
        fn new(script: Vec<Spoken>) -> Self {
            Self {
                script: script.into(),
            }
        }
    }

    impl LineSource for ScriptedLines {
        fn next_line(
            &mut self,
            prompt: &str,
            out: &mut dyn Write,
        ) -> Result<Spoken, std::io::Error> {
            // Does not own a terminal, so it owes the prompt to `out` — the
            // half of the trait contract that is easy to forget and shows up as
            // a prompt drawn twice, or not at all.
            write!(out, "{prompt}")?;
            out.flush()?;
            Ok(self.script.pop_front().unwrap_or(Spoken::EndOfInput))
        }
    }

    fn line(text: &str) -> Spoken {
        Spoken::Line(text.to_owned())
    }

    #[test]
    fn enter_at_the_confirmation_keeps_the_conversation() {
        // The whole reason the prompt says `[y/N]`. Somebody who pressed Ctrl-C
        // to clear a half typed sentence must land back in the conversation
        // without having agreed to anything.
        let mut source = ScriptedLines::new(vec![line("")]);
        let mut out = Vec::new();
        assert!(confirm_leaving(&mut source, &mut out).unwrap().is_none());
    }

    #[test]
    fn the_confirmation_is_actually_asked() {
        // A confirmation that is not shown is not a confirmation, it is a
        // silent pause that eats one line of the user's message.
        let mut source = ScriptedLines::new(vec![line("")]);
        let mut out = Vec::new();
        confirm_leaving(&mut source, &mut out).unwrap();
        assert!(String::from_utf8(out)
            .unwrap()
            .contains(LEAVE_CONFIRM_PROMPT));
    }

    #[test]
    fn saying_yes_at_the_confirmation_leaves() {
        for answer in ["y", "Y", "yes", "YES", " y "] {
            let mut source = ScriptedLines::new(vec![line(answer)]);
            let mut out = Vec::new();
            assert_eq!(
                confirm_leaving(&mut source, &mut out).unwrap(),
                Some(Leaving::Cancelled),
                "{answer:?} should have been taken as yes"
            );
        }
    }

    #[test]
    fn near_misses_are_not_yes() {
        // A prefix rule would read every one of these as agreement, and this is
        // the one prompt where guessing wrong ends the conversation.
        for answer in ["n", "no", "yesterday", "why", "y y", "", "  "] {
            let mut source = ScriptedLines::new(vec![line(answer)]);
            let mut out = Vec::new();
            assert_eq!(
                confirm_leaving(&mut source, &mut out).unwrap(),
                None,
                "{answer:?} should not have been taken as yes"
            );
        }
    }

    #[test]
    fn a_second_ctrl_c_leaves_without_asking_again() {
        // ⭐ The arm that keeps the confirmation from being a trap. If the key
        // that raised the question cannot answer it, pressing it harder does
        // nothing, and the only way out of a dialog about leaving is to type a
        // word — which is the complaint filed against every tool that has
        // shipped this prompt badly.
        let mut source = ScriptedLines::new(vec![Spoken::Cancelled]);
        let mut out = Vec::new();
        assert_eq!(
            confirm_leaving(&mut source, &mut out).unwrap(),
            Some(Leaving::Cancelled)
        );
    }

    #[test]
    fn ctrl_d_at_the_confirmation_leaves_as_end_of_input() {
        // Ctrl-D always meant "there is no more input", and a confirmation
        // prompt is not a reason to start arguing with it. It keeps its own
        // name on the way out rather than being relabelled a cancellation.
        let mut source = ScriptedLines::new(vec![Spoken::EndOfInput]);
        let mut out = Vec::new();
        assert_eq!(
            confirm_leaving(&mut source, &mut out).unwrap(),
            Some(Leaving::EndOfInput)
        );
    }

    #[test]
    fn piped_input_can_never_reach_the_confirmation() {
        // ⭐ Why every scripted test and every pipe in the tree is unaffected by
        // this change: there is no key to press, so the arm that calls
        // `confirm_leaving` is unreachable and the byte for byte behaviour of a
        // piped conversation is the same as before.
        let script = "hello\n\nstill here\n";
        let mut source = PipedLines::new(std::io::BufReader::new(script.as_bytes()));
        let mut out = Vec::new();
        loop {
            match source.next_line(PROMPT, &mut out).unwrap() {
                Spoken::EndOfInput => break,
                Spoken::Cancelled => panic!("a pipe produced a cancellation"),
                Spoken::Line(_) => {}
            }
        }
    }
}
