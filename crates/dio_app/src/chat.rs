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
//!  A story with **no turns in it does not exist** as far as anything on disk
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
//!  This is a **reversal**. Until now the user's turn was appended before the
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
//!  The consequence to keep in view: a reply that arrives and then fails to
//! persist loses both halves rather than one. That is the trade taken
//! knowingly — a store that cannot be written to is a broken session either
//! way, whereas orphans were happening on every transient 429.
//!
//! # The ways out, and why only some of them can run code
//!
//!  This is the constraint that decides what may live at the end of the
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
//!  Ctrl-C is on three rows because it means three different things depending
//! on who is holding the terminal and how many times it has been pressed.
//! Inside `readline` the line editor sees the key and reports it. During the
//! wait for a reply the kernel sees it, and [`crate::interrupt`] is what stands
//! there now: the first press sets a flag and the reply is thrown away when it
//! arrives, the second press finds the default disposition back in place and
//! ends the process exactly as it always did.
//!
//! Four of the eight still run nothing at all, and the conclusion is unchanged:
//!
//! >  **Anything that is only done on the way out is skipped in half the ways
//! > out. A thing that is only correct if it runs there is not correct.**
//!
//! So the exit point exists ([`Leaving`]) and is deliberately a place to put
//! *optimisations* — work that would have happened anyway, done sooner. The
//! correctness has to be somewhere both survivable and repeatable: at the
//! **start** of the next session, which every one of them leads to.
//!
//!  The case against a handler was strong and is worth keeping, because it is
//! what the design had to answer rather than ignore: a handler that does slow
//! work (asking a provider anything) makes Ctrl-C appear to hang, which teaches
//! the user to press it twice — and the second press used to be the one that
//! killed the process mid-write, so the clean exit would get rarer rather than
//! commoner.  The answer is that the handler does no work at all. It sets a
//! flag and restores the default, so the second press still kills the process,
//! and the clean exit is not competing with it. See [`crate::interrupt`].
//!
//!  What Ctrl-C at the prompt *does* mean was got wrong once and is worth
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

use dio_lorebook::lorebook::LorebookStore;
use std::io::{BufRead, Write};
// Shared handle for the background-job [`crate::bg_jobs::Announcer`] that the
// conversation's driver hands down to the lane threads. `Arc` rather than a
// `&dyn` because a lane thread outlives every borrow the loop could make.
use std::sync::Arc;

use dio_core::axes::Annotated;
use dio_core::divergence::DivergenceField;
use dio_core::memory::{CharacterMemoryScope, SourceType};
use dio_core::scope::{CharacterState, ConversationScope, TurnSpeaker};
use dio_core::session::{
    CardInstance, CharacterId, LifecycleMode, SequentialIds, SessionId, SessionKernel,
};
use dio_core::transcript::{NewTurn, ToolCallMeta, TranscriptStore, TurnId};
use dio_core::window::{ConversationWindow, WindowedHistory};
use dio_core::CharacterCard;
use dio_llm::{ChatModel, ChatModelMetadata, ChatRequest, Hub, Role};
use dio_retrieval::{retrieve_and_render, RetrievalAttribution, RetrievalQuery};
// Phase 5.1: the persisted half of a retrieval attribution. The store crate
// already depends on retrieval, so this edge is the direction that does not
// close a cycle.
use dio_store::sqlite::RetrievalAttributionRecord;
use dio_store::SqliteCharacterMemoryRepository;

// Only the offline build names the stub; only the networked build names the
// thinking policy. Scoping each import to the configuration that uses it,
// instead of reaching for `allow(unused_imports)`, keeps the dead-code check
// live in both -- the same narrowing `judge.rs` and `hub::Endpoint` already use.
#[cfg(feature = "llm-http")]
use dio_llm::ThinkingPolicy;
#[cfg(not(feature = "llm-http"))]
use dio_llm::{StubChatModel, StubWriteModel};

use crate::dump::DumpObserver;
use crate::extract::Extracted;
use crate::multi_char::MultiCharDirector;
use crate::slash::{self, CmdError};
use crate::{cards, memory, store, AppError, Settings};
use dio_core::session::position::{CharacterPosition, HealthStatus};

/// How many past turns reach the prompt when neither `--window` nor
/// [`crate::Settings::history_window`] says otherwise.
///
/// An alias, not a second number: the window is a setting now, and two constants
/// that are both `20` would agree until one of them was edited. The doc that
/// explains the value — three boundaries, why twenty, what it costs — is
/// [`crate::config::DEFAULT_HISTORY_WINDOW`]'s.
pub const DEFAULT_WINDOW_TURNS: usize = crate::config::DEFAULT_HISTORY_WINDOW;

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
///  The loop used to leave through a bare `break`, twice, and a bare `break`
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
///  This describes only the *clean* ways out. A signal (SIGHUP, SIGTERM, or a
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
    ///  Reports the key, and decides nothing. What it means is the loop's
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
///  Reading a line looks like it belongs to [`BufRead`], and for a pipe it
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
///  The second chance, as an instruction the model can obey.
///
/// Says what is expected, not why the earlier rounds were dropped: a model told
/// "you have already used your tool budget" starts apologising for the budget,
/// and a model told why the turn was re-asked tends to repeat itself.
///  The line printed when a character was asked twice and said nothing.
///
/// Deliberately outside the model's voice: it is the system telling the user
/// what happened, not the character performing silence. A character who
/// "decides not to speak" is in-fiction; a model that spent its tool budget and
/// produced no text is a fact about the machinery, and dressing it as the
/// former would let the story explain away a failure.
///
///  The pronoun comes from the card, never from the name. See [`Gender`].
pub fn forced_silence_line(core: &dio_core::character_card::CharacterCore) -> String {
    format!("（{}沉思良久，没接上话）", core.gender.subject())
}
const MUST_SPEAK_NOW: &str = "现在轮到你说话。直接输出这一轮你要说的内容，不要再调用任何工具。";

/// 当前输入段的点名句：多角色回合里，上下文最近的发言是别人的 —— 「你」的
/// 指代会被最近发言者的口吻吸走。实测两种翻车形状：接话的人先滑进上一个
/// 发言者的身份（owner 2026-12-25：模型接着长老的话往下说，以为自己是长老，
/// 演了半句才切回米迦勒），正文里还重复标注自己的名字。名字与 id 都给：
/// 名字给口吻，id 给一个不可混淆的锚；点名句写在请求末尾 —— 它是模型
/// 读到的最后一句，接续惯性在这里被顶掉。
fn must_speak_now_as(speaker_label: &str, self_id: &str) -> String {
    format!(
        "{}{}",
        MUST_SPEAK_NOW,
        speaker_anchor(speaker_label, self_id)
    )
}

/// 点名正文（不带工具指令）。普通回复路径每次请求都带这一段：工具仍然
/// 可用，所以 forced 路径那句「不要再调用任何工具」不能跟过来。
fn speaker_anchor(speaker_label: &str, self_id: &str) -> String {
    format!(
        "本轮的发言者是「{speaker_label}」（{self_id}）。上下文里紧挨着的那些话是别人说的，不是你的 —— 不要接着它们的身份往下演，也不要替上下文里的任何人补台词；你现在开口，从头到尾都是「{speaker_label}」在说话：保持这个名字的身份与口吻，不要切换成其他角色，也不要在回复里写任何名字前缀。"
    )
}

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
    /// How many past turns reach the prompt, or `None` to take
    /// [`crate::Settings::history_window`].
    ///
    /// `Option` rather than a resolved number because the two answers are not
    /// interchangeable: an explicit `--window 20` and no flag at all mean
    /// different things once the setting exists, and collapsing them at parse
    /// time is exactly how a stored preference gets silently ignored. The flag
    /// wins — it is an override for one process, which is what a flag is for.
    pub window: Option<usize>,
    /// StateLLM 静默触发的轮数阈值。缺省取
    /// [`crate::config::STATE_LLM_QUIET_ROUNDS`]。设为 0 让结算每轮触发
    /// （静默轮数从 0 起算、`>= 阈值` 才触发，所以设 1 要等到第二轮）。
    pub state_quiet_rounds: Option<u32>,
    /// Database path override.
    pub store: Option<String>,
    /// Where to append a readable record of every extraction, if anywhere.
    ///
    ///  Off unless asked for. What it writes is a conversation in full,
    /// so a dump that appeared by default would be a second copy of the
    /// transcript in a place the user did not choose. See [`crate::dump`] for
    /// what it does and does not carry.
    pub dump: Option<String>,
    /// Where to append the full prompt sent to the chat model, if anywhere.
    ///
    ///  Off unless asked for. This includes character card, memory candidates,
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

impl MultiCharSpec {
    /// `--characters` 的一格：`id@realm:zone:scene[:detail]`。
    ///
    /// 没有位置（或位置不是一个地点）时只写 id —— 空位置不等于一个地点。
    pub fn to_arg(&self) -> String {
        format_character_spec(self.character_id.as_str(), Some(&self.position))
    }
}

/// 把「谁、在哪」写成 `--characters` 的一格。
///
/// 放在这里而不是调用方各自拼：导入新角色、重启引擎与命令行用的是**同一个**
/// 格式，两处各拼一遍就会有一处忘了带位置。
#[must_use]
pub fn format_character_spec(character_id: &str, position: Option<&CharacterPosition>) -> String {
    let Some(position) = position.filter(|p| p.is_placed()) else {
        return character_id.to_owned();
    };
    let mut place = format!("{}:{}:{}", position.realm, position.zone, position.scene);
    if let Some(detail) = &position.detail {
        place.push(':');
        place.push_str(detail.as_str());
    }
    format!("{character_id}@{place}")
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
        let mut state_quiet_rounds: Option<String> = None;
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
                "--state-quiet-rounds" => {
                    state_quiet_rounds = Some(crate::value_after(args, i, "--state-quiet-rounds")?)
                }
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

        //  The namespace *is* the check. `is_user()` is what decides whether a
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
            None => None,
            Some(raw) => Some(raw.trim().parse::<usize>().map_err(|_| {
                AppError::Usage(format!(
                    "--window takes a whole number of turns, not '{raw}'"
                ))
            })?),
        };

        Ok(ChatArgs {
            cards,
            character,
            user,
            session,
            new_story,
            window,
            state_quiet_rounds: state_quiet_rounds
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.parse::<u32>())
                .transpose()
                .map_err(|e| AppError::Usage(format!("--state-quiet-rounds: {e}")))?,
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
///  Not safe against two processes minting at the same instant, because the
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
///  Reads through the same [`LineSource`] as everything else rather than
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
        //  Rolling summary: the summary of turns that fell before the window.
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

/// ❶ 身份段的段名 —— 与 Composer 给 slot 60 用的路径同名，所以它插在
/// `character.cold_start`(65) / `character.character_state`(70) 之前时，
/// 排出来的位置正是 slot 60。
const IDENTITY_SEGMENT_LABEL: &str = "character.character_core";

/// 追随 / 寄宿 / 现身那一段的标签。只出现在当事人自己的提示里。
const BOND_SEGMENT_LABEL: &str = "character.companion_bond";

/// 请求最末尾「【记】」一栏的段名（见 `note_slot`）。
const NOTE_SLOT_LABEL: &str = "turn.note_slot";

/// ❷ 工具清单末尾那句：说清角色卡**不在**提示里。
///
/// 原先这里是按轮次分的两句，前 5 轮那句「你的角色卡已注入提示」是**假话**
/// —— 什么都没注入，与另一处「不会自动出现在提示里」直接矛盾，而 OOC
/// 恰好发生在前几轮：模型听的正是这句假的，于是永远不知道自己叫什么。
/// 所有者 2026-10-22：说清缺席，比装作有更诚实。不再按轮次分两句 ——
/// 轮次只该决定工具解锁，不该决定「提示里有什么」，那是能在同一轮里
/// 自相矛盾的东西。
///
/// 这一句**不点名任何工具**。工具清单本身就合法地列着所有工具名，而散文里
/// 出现工具名是会漏进台词的 —— 角色读到的是一句话，不是一段表。指向清单
/// 就够了：清单是它上面那段，读得到。
///
/// 2026-12-26 改：身份段早已注入名字、设定、身上的东西与原则（#45 之后），
/// 状态段给了心情与关系，旧句「其余那些不在提示里」成了反方向的假话；真
/// 实测里模型 28 句只读不写，这句把卡与状态整个讲成了要去查的东西。现在
/// 照实说给了什么、缺什么。仍然不点名任何工具。
const CARD_ABSENCE_NOTE: &str =
    "提示里已经给了你的名字、设定、原则、此刻的心情、对别人的看法和想起来的记忆；性格与长期目标没有写在这里。要读更多、要改，办法都在上面的清单里。";

/// 问题 3：世界状态结算进行中的运行时行（`@note` 通道）。
///
/// 结算**落地**时后端再写一条带 [`WORLD_CHANGING_DONE_SUFFIX`] 的结束信号，
/// 前端收到就把这条记录删掉 —— 所有者原话：「变化完这条消息就应该完全不存在」。
const WORLD_CHANGING_NOTE: &str = "…世界正在变化...";

/// 问题 3：结算落地的「结束」信号后缀。
///
/// 用后缀而不是第二句中文：后缀是**结构**，前端按它删掉正文相同的那条
/// 进行中记录、自己不显示；正文仍是同一句，所以 CLI 用户看到的是一句
/// 完整的「…世界正在变化...（已结算）」，不是协议噪音。
const WORLD_CHANGING_DONE_SUFFIX: &str = "（已结算）";

/// 结算落地、世界确实变了时那一行的前缀（`@note` 通道）。
///
/// 前端按它认出「世界变化」这一类，显示几秒后淡出；CLI 用户读到的是完整一句。
const WORLD_CHANGED_PREFIX: &str = "⟡ 世界变化：";

/// 「对话历史变了」—— 撤回 / 重发 / 改写之后发的那条协议行。
///
/// # 为什么要有它
///
/// `/retry` 与 `/edit` 会**撤回**上一轮（后端把旧行标成 `superseded_by`
/// 非空，它还在库里，但不再是「现在这一版」）。前端的对话窗口读的是
/// `recent_turns`，而 `recent_turns` 过滤作废行 —— 所以**重新读一次历史，
/// 旧的那一轮自然就不见了**。
///
/// 但界面**没有重拉的路径**：`reload()` 只在 `sessionId` 变化时跑。
/// 于是屏幕上的旧行一直挂着，新回答接在它下面 —— 所有者原话：
/// 「`/retry` 完你的前端还是显示了上一轮，OOC 就是 OOC 了，不能把问题藏起来」。
///
/// 这条协议行就是那个「该重拉了」的信号。
///
/// # 为什么是 `@note` 而不是新的一种协议行
///
/// `@note` 已经是「这不是任何角色说的话」这条通道，语义正好。而**新造一种
/// 协议行**要改三个地方（CLI 写、Tauri 解析、前端处理），而 `@note` 只改两个
/// —— 少一个地方就少一处能忘。
///
/// # 为什么不带被撤回的行 id
///
/// 前端**不需要知道**哪些行作废了：重拉历史时后端已经把作废的过滤掉了。
/// 带 id 只会让前端多一份「哪些行该删」的真相 —— 而那份真相会跟后端的
/// 过滤规则分叉（这正是清单第 3 项踩过的坑）。
///
/// 所以正文是一个**结构化标记**（`history-changed`），不是一句人话：
/// 人话是给 CLI 用户看的，标记是给机器看的。
const HISTORY_CHANGED_NOTE: &str = "history-changed";

/// The protocol line that says whether a round is being answered right now.
///
/// `@busy 1` when a user line has been accepted and the model is working on
/// it, `@busy 0` when the loop is back to waiting for the next line. The
/// desktop app paints its send button from this (#47), and it exists because
/// nothing else could answer the question: `speaker-change` is set and cleared
/// per *character*, so a round where the director lets two characters speak
/// clears it in the middle and a spinner driven by it would flicker; and
/// `chat-output` arrives once per reply, which cannot say "the round is over"
/// either, because the round may have another speaker coming.
///
/// It is a protocol line rather than an event of its own for the same reason
/// `@turn` and `@speaker` are: the chat loop already writes to stdout, and a
/// second channel would be a second thing to keep in step.
///
/// `@busy 0` is written at the top of the loop, before the prompt — so every
/// path that comes back around (a command, a failed round, a normal round)
/// clears it without having to remember to. A command is not a round: it
/// never sets busy in the first place.
/// 附件声明行的前缀。`\u{1}` 是控制字符，用户在输入框里打不出来，所以它不会
/// 与正常发言、斜杠命令或任何协议行撞车。
///
/// 一条声明带一张图；多张图就是连续多行。声明本身**不是发言**：不写库、不推进
/// 轮次、不触发任何计数 —— 它只是把图挂到「下一条用户发言」上。
const ATTACH_PREFIX: &str = "\u{1}attach ";

/// `\u{1}attach` 后面那一段 JSON 的形状。
///
/// 路径是**相对世界目录**的；这里同时拒绝绝对路径与 `..`，因为声明来自前端进程
/// 边界之外，不能假设它守规矩。
#[derive(Debug, serde::Deserialize)]
struct AttachLine {
    path: String,
    sha256: String,
    #[serde(default = "default_image_media_type")]
    media_type: String,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
}

fn default_image_media_type() -> String {
    "image/png".to_string()
}

impl AttachLine {
    /// 变成存储层要的形状；路径不合规时返回原因。
    fn into_new_attachment(self) -> Result<dio_core::transcript::NewAttachment, String> {
        let path = self.path.replace('\\', "/");
        if path.is_empty() {
            return Err("路径为空".to_string());
        }
        if path.starts_with('/') || path.contains(':') || path.split('/').any(|p| p == "..") {
            return Err(format!("路径必须是世界内的相对路径：{}", self.path));
        }
        Ok(dio_core::transcript::NewAttachment {
            path,
            sha256: self.sha256,
            media_type: self.media_type,
            width: self.width,
            height: self.height,
        })
    }
}

/// 回答进度（`@phase <character_id> <gender> <kind> [detail]`）。
///
/// 2026-12-08 安卓现场：一句话发出去，角色要先查自己的状态、看看周围，再
/// 开口；中间几轮工具调用屏幕上只有三个点，限流重试时更是什么都没有，用户
/// 只觉得角色「怎么也回答不出来」。这一行把进度说出来，由前端翻成故事里的
/// 话（「我环顾四周…」），从不把工具名给人看。
///
/// | kind | detail | 何时 |
/// |---|---|---|
/// | `start` | — | 刚选中说话人 |
/// | `recall` | — | 检索记忆 |
/// | `tool` | 工具名 [对方性别] | 执行一次工具调用；打量某人时带上那人卡上的性别，前端用他/她/TA |
/// | `compose` | — | 工具结果回来后，再请求一次模型 |
/// | `retry` | `n/max 等待毫秒 原因` | 传输层退避重试前 |
/// | `error` | 原因 | 这一轮请求最终失败 |
///
/// `gender` 是卡上的性别（`female`/`male`/`neutral`/`unspecified`），前端
/// 按它挑开场那句。
const PHASE: &str = "@phase";

fn gender_key(gender: &dio_core::character_card::Gender) -> &'static str {
    use dio_core::character_card::Gender;
    match gender {
        Gender::Female => "female",
        Gender::Male => "male",
        Gender::Neutral => "neutral",
        Gender::Unspecified => "unspecified",
    }
}

/// 进度行里「对方」的性别：只有打量某人（`observe_target`）说到别人。
/// 对方是玩家就用玩家卡的性别，是在场角色就用那张卡的；认不出就不带。
fn phase_target_gender(
    call: &crate::tool_call::ToolCall,
    user: &CharacterId,
    persona_gender: &'static str,
    characters: &[(CharacterId, CharacterCard, CharacterPosition, HealthStatus)],
) -> Option<&'static str> {
    if call.name != "observe_target" {
        return None;
    }
    let target = call.arg_str("target_id")?.trim();
    if target == user.as_str() {
        return Some(persona_gender);
    }
    characters
        .iter()
        .find(|(id, _, _, _)| id.as_str() == target)
        .map(|(_, card, _, _)| gender_key(&card.core.gender))
}

/// 给人看的失败原因：短、中文、不带任何提供方原文（原文可能回显请求）。
pub(crate) fn chat_error_label(error: &dio_llm::ChatModelError) -> String {
    use dio_llm::ChatModelError as E;
    match error {
        E::Rejected {
            status: Some(429), ..
        } => "限流（HTTP 429）".to_owned(),
        E::Rejected {
            status: Some(s), ..
        } if *s >= 500 => format!("服务端出错（HTTP {s}）"),
        E::Rejected {
            status: Some(s), ..
        } => format!("请求被拒（HTTP {s}）"),
        E::Rejected { status: None, .. } => "请求被拒".to_owned(),
        E::Transport(_) => "网络中断或超时".to_owned(),
        E::EmptyReply => "模型返回了空回复".to_owned(),
        E::ReasoningOnly => "模型只返回了思考过程".to_owned(),
        E::MalformedReply(_) => "回复格式无法解析".to_owned(),
        E::NotConfigured => "对话模型未配置".to_owned(),
        E::Busy { .. } => "并发已满".to_owned(),
        _ => "未知错误".to_owned(),
    }
}

/// 回复里是不是混进了提示词：点名了某个工具，或者写出了提示的套话。
///
/// 只认机器味的东西：工具名（全是 ASCII 下划线词，角色台词里不会自然出现）
/// 和几句只有提示词才会说的话。宁可漏判，不可误判 —— 误判的代价是重说一次。
pub(crate) fn leaks_prompt(text: &str, tool_names: &[&str]) -> bool {
    const PROMPT_TELLS: &[&str] = &[
        "请根据以下场景",
        "现在请你作为",
        "调用工具",
        "工具调用",
        "角色卡不在这段提示",
        "这段提示",
    ];
    tool_names.iter().any(|name| text.contains(name))
        || PROMPT_TELLS.iter().any(|tell| text.contains(tell))
}

/// 去掉混进提示词的段落；全被去掉就返回空串（由调用方当沉默处理）。
pub(crate) fn drop_leaked_paragraphs(text: &str, tool_names: &[&str]) -> String {
    text.split('\n')
        .filter(|line| !leaks_prompt(line, tool_names))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

/// 第二次机会的说明，专给「把提示词说出来了」那一种失败。
const LEAK_RETRY_NOW: &str = "你上一次的输出复述了系统说明，没有作为角色回应。现在只输出你作为角色此刻说的话和动作：不要提到任何工具、规则、提示或格式，不要复述对话记录。";

const BUSY_ON: &str = "@busy 1";
const BUSY_OFF: &str = "@busy 0";

/// 心跳区的一条 lane 状态（`@lane <lane> <state> [detail]`）。
///
/// 桌面端右下角画三个不直接出话的模型的状态（记忆提取 / 导演 / 世界状态）。
/// 队列里的那两个（记忆提取 / 世界状态）由队列表自己回答；**导演是内联跑在
/// 这个循环里的**，没有表可查，所以由这里说。
///
/// 状态词表，和队列的 `JobStatus` 对得上：
///
/// | state | 意思 |
/// |---|---|
/// | `working` | 正在请求 |
/// | `ok` | 上一次请求成功 |
/// | `retrying` | 上一次失败，正在退避重试（detail 带 `n/max` 和下次间隔） |
/// | `parked` | 连续失败到上限，搁置 |
const LANE_DIRECTOR: &str = "@lane director";

/// ❶ 身份段的正文：名字 / 种族 / 身份，加上**你自己的锚点**。
///
/// 为什么不是从卡拿：所有者 2026-10-22 的更正 ——「不应该从卡里拿，从
/// 角色状态里面拿姓名」。角色状态（kernel 的 [`CharacterState`]，即
/// `get_own_state` 读到的那份）才是模型与工具共享的同一来源；提示写一套、
/// 工具给另一套，两者就可能互相矛盾。
///
/// # 锚点为什么必须在提示里（#45）
///
/// 锚点是「你身上一直有的东西」：鬼差的卡写的是「手里那本翻旧了的簿子」，
/// 吟游诗人的卡写的是「那把旧琴」。这两个字段原来**只**出现在
/// `get_own_state` 工具的返回值里（`chat_tools.rs`），也就是模型得主动去查
/// 才看得见 —— 而一个不觉得自己有疑问的模型没有理由去查。
///
/// 结果是 2026-10-22 的现场：鬼差在场上看到有人弹琴，回头翻自己的身份描述
/// （只有名字、种族、身份三句），**里面没写它有什么**，于是它借了一把琴。
/// 它下一轮说「路的话，是吟游诗人说的，不是我的」—— 它纠正的是用词，不是
/// 那把琴，因为它真的不觉得自己手里有什么不对。
///
/// 所以锚点写在这里，用第二人称、作为「你身上的东西」陈述，而不是一句
/// 「你的角色卡里有这些」。模型读到的是事实，不是一条要去查的线索。
///
/// 每一项都是 `Option`：哪一项缺席（`None`，或空白 —— 卡上的空字段被
/// `apply_card_identity` 投影成 `Some("")`，空白与没写过在这里是同一件事）
/// 就**不写**那一句，不编一个。全部为空则整个段不给（返回 `None`）——
/// 「不知道自己是谁」必须能表达成缺席，而不是一段空文字。
/// 自我介绍句：名字、id、种族、设定，一句说完（#45 现场裁决 ——
/// handshake 与身份段合并，名字不许出现两次）。
/// 名字是这一句的地基，缺席就返回 None —— 保留 handshake 原句，不编。
fn role_identity_line(state: &CharacterState, self_id: &str) -> Option<String> {
    fn clean(s: &Option<String>) -> Option<&str> {
        s.as_deref().map(str::trim).filter(|t| !t.is_empty())
    }
    let name = clean(&state.name)?;
    let mut line = format!("从现在起，你的名字是{name}，id是{self_id}");
    if let Some(species) = clean(&state.species) {
        line.push_str(&format!("，种族是{species}"));
    }
    if let Some(identity) = clean(&state.core_identity) {
        line.push_str(&format!("，你的设定是{identity}"));
    }
    line.push('。');
    Some(line)
}

/// 身份**事实**段：锚点、原则、健康语义。名字/种族/设定已并入 handshake
/// 一句（`role_identity_line`），这里只剩「模型手里拿着什么」—— 每一样
/// 都是一句事实，不是一条要走过去查的线索。
fn identity_summary(state: &CharacterState) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    let anchors: Vec<&str> = state
        .role_anchors
        .iter()
        .map(|a| a.trim())
        .filter(|a| !a.is_empty())
        .collect();
    if !anchors.is_empty() {
        // 「你身上有的是」而不是「你的设定是」：前者是一句事实，后者是一
        // 条要走过去查的线索。
        parts.push(format!("你身上有的是：{}。", anchors.join("；")));
    }
    let principles: Vec<&str> = state
        .principles
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .collect();
    if !principles.is_empty() {
        parts.push(format!("你做事的原则：{}。", principles.join("；")));
    }
    //  健康的行动语义（#72 的 OOC：断了两只手的角色说「我来拉一下」）。
    //  Normal 不说 —— 默认即是，不该每轮都念一遍没发生的事。其余每档都说
    //  清「还能做什么」：受伤的角色要知道自己拉不了井绳但还能开口。
    if state.health != HealthStatus::Normal {
        let condition = match state.health {
            HealthStatus::Injured => "受伤——你仍能说话与行动，但伤势会体现在你的言行里",
            HealthStatus::Unconscious => "昏迷——你说不出话，也无法行动",
            HealthStatus::Sleeping => "沉睡——你说不出话，也无法行动",
            HealthStatus::Dead => "已经死亡——你无法说话，也无法行动",
            _ => "",
        };
        if !condition.is_empty() {
            parts.push(format!("你现在的状态：{condition}。"));
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n\n"))
    }
}

/// ❹ 当前用户输入带上说话人。
///
/// 历史用户句都以 `{{user_XXXXXXXX:名字}}：` 开头，只有**当前**这句不带
/// —— 形状不统一，模型会读成「不带前缀的话不重要」或「这是系统的输入」，
/// 而「把 `{{}}` 当前缀」正是后续一系列占位符误用的来源。
///
/// 为什么补在这里：Composer 给 `user.current_user_input` 这个段的
/// `speaker` 是 `None`（它按 label 判 role），而后端只在 speaker 在场时
/// 才写前缀（`http_chat::speaker_prefix`）。名字不在此处拼 —— 前缀由
/// 后端按 `CastNames` 统一渲染，这里只补「谁在说」这个事实。
fn apply_user_speaker_to_current_input(
    rendered: &mut dio_core::render::RenderedInput,
    user: &CharacterId,
) {
    for segment in &mut rendered.segments {
        if segment.label == dio_llm::chat::CURRENT_USER_INPUT_LABEL {
            segment.speaker = Some(TurnSpeaker::User { id: user.clone() });
        }
    }
}

/// ❶+❷ 把「你是谁」补进模型这一轮真正看到的渲染结果。
///
/// 为什么在渲染之后而不是在 `scaffold_inputs` 里填 `character_core`：
/// `TurnInputs::from_runtime_input`（`dio_core::turn_render`）**丢弃**
/// character 槽 —— scaffold 里填什么都不会到达提示，B5b 投影用的是 kernel
/// 的 `character_state`，而对话投影（`project_character_state_only`）刻意
/// 不把卡写进 `character_core`。所以身份段只能在这里、按段插入；`state`
/// 的来源是 `kernel.character_state_with_identity`，即角色状态本身。
///
/// 两件事读同一份角色状态、发生在同一个位置：
/// - ❶ 身份段插在 `character.cold_start`(65) / `character.character_state`(70)
///   之前 —— slot 60 的位置。名字/种族/身份哪一项缺席就不写哪一句。
/// - ❷ handshake「从现在起，你就是那个人。」→ 合并自我介绍句（名字/id/种族/设定）。
///   名字缺席时保持原文：
///   编一个名字比说「那个人」更坏。
fn inject_role_identity(
    rendered: &mut dio_core::render::RenderedInput,
    state: Option<&CharacterState>,
    self_id: &str,
) {
    let Some(state) = state else { return };
    //  #45 现场裁决：handshake 与身份段合并成一句。名字/id/种族/设定是一句
    //  自我介绍，不是两个段；拆开必然重复（名字出现两次）。名字缺席时保留
    //  原句 —— 不编。
    if let Some(line) = role_identity_line(state, self_id) {
        for segment in &mut rendered.segments {
            if segment.label == "system.handshake_protocol" {
                segment.text = segment.text.replace("从现在起，你就是那个人。", &line);
            }
        }
    }
    let Some(summary) = identity_summary(state) else {
        return;
    };
    let at = rendered
        .segments
        .iter()
        .position(|s| s.label == "character.cold_start" || s.label == "character.character_state")
        .unwrap_or(rendered.segments.len());
    rendered.segments.insert(
        at,
        dio_core::render::RenderedSegment {
            label: IDENTITY_SEGMENT_LABEL.into(),
            text: summary,
            speaker: None,
        },
    );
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
///  [`run_chat`] is one line over this. The split is what lets the terminal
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
    run_chat_source_announcing(
        settings,
        args,
        source,
        out,
        Arc::new(crate::bg_jobs::StdoutAnnouncer),
    )
}

/// [`run_chat_source`], with a destination for the `@bg-job` lines.
///
///  The one difference is `announcer`: where a background job's finished line
/// goes. The default (built by [`run_chat_source`]) prints to this process's
/// stdout, which is what a `diorama chat` process has and what every existing
/// caller keeps. A host that runs the conversation **inside** its own process
/// has no stdout to hand over — it collects protocol lines from the `out`
/// writer instead — and lane threads do not have that writer in hand, so the
/// destination has to come in as data. See [`crate::bg_jobs::Announcer`].
///
///  Deliberately *not* read from the environment, and deliberately not a
/// thread-local: one conversation's sink is passed to the threads that
/// announce into it, and nothing about a second conversation can influence the
/// first.
pub fn run_chat_source_announcing<L, W>(
    settings: &Settings,
    args: &ChatArgs,
    source: &mut L,
    out: &mut W,
    announcer: Arc<dyn crate::bg_jobs::Announcer>,
) -> Result<usize, AppError>
where
    L: LineSource + ?Sized,
    W: Write,
{
    if args.characters.len() > 1 {
        let hub: Hub = settings.build_hub()?;
        let role = Role::chat();
        #[cfg(feature = "llm-http")]
        let model = hub.http_chat_model_with(
            &role,
            if settings.chat_thinking {
                ThinkingPolicy::ProviderDefault
            } else {
                ThinkingPolicy::Off
            },
            Some(settings.chat_request_options()),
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
        let w_model = Some(hub.http_write_model_with(
            &Role::write(),
            Some(settings.write_sampling.request_options()),
        )?);
        #[cfg(not(feature = "llm-http"))]
        let w_model = Some(hub.meter(&Role::write(), StubWriteModel::new())?);

        //  Phase 3: Director LLM is required for multi-character mode
        #[cfg(feature = "llm-http")]
        let director_llm: Option<Box<dyn crate::director_llm::DirectorLlm>> = if settings
            .director_enabled
            && settings.director_endpoint.is_some()
            && settings.director_model.is_some()
        {
            if settings.director_api_kind == crate::config::DirectorApiKind::Decision {
                //  决策模型接口：与对话接口共用端点、模型与密钥。
                use dio_llm::hub::KeyStore;
                let key = dio_llm::hub::ChainKeyStore::standard()
                    .lookup(&Role::director())
                    .ok()
                    .flatten();
                let endpoint = settings.director_endpoint.as_deref().unwrap_or_default();
                let model = settings.director_model.as_deref().unwrap_or_default();
                let timeout = settings
                    .director_timeout
                    .unwrap_or(std::time::Duration::from_secs(30));
                match crate::director_decider::HttpDecisionBackend::new(
                    endpoint,
                    model,
                    key.as_ref(),
                    timeout,
                ) {
                    Ok(backend) => {
                        let mut director = crate::director_decider::DeciderDirector::new(
                            backend,
                            crate::director_decider::DeciderTuning::from_settings(settings),
                        );
                        //  选角层走角色卡那一路：判定要新人后，先由它写清来者是谁。
                        //  角色卡一路没配就不接（反正也车不了卡）。
                        if let Ok(card_model) = settings.build_hub().and_then(|hub| {
                            hub.http_chat_model_with(
                                &Role::card(),
                                settings.card_thinking_policy(),
                                Some(settings.card_sampling.request_options()),
                            )
                        }) {
                            director = director.with_cast_writer(Box::new(
                                crate::director_cast::ModelCastWriter::new(card_model),
                            ));
                        }
                        Some(Box::new(director))
                    }
                    Err(e) => {
                        writeln!(
                            out,
                            "@note ⚠ 导演决策接口不可用：{e}，回退到 round-robin 模式"
                        )
                        .map_err(io_failed)?;
                        None
                    }
                }
            } else {
                match settings.build_hub() {
                    Ok(hub) => match hub.http_chat_model_with(
                        &Role::director(),
                        ThinkingPolicy::Off,
                        Some(settings.director_sampling.request_options()),
                    ) {
                        Ok(metered) => {
                            Some(Box::new(crate::director_llm::HttpDirectorLlm::new(metered)))
                        }
                        Err(_) => {
                            writeln!(out, "@note ⚠ 导演 LLM 不可用，回退到 round-robin 模式")
                                .map_err(io_failed)?;
                            None
                        }
                    },
                    Err(e) => {
                        writeln!(
                            out,
                            "@note ⚠ 无法构建导演 Hub: {e}，回退到 round-robin 模式"
                        )
                        .map_err(io_failed)?;
                        None
                    }
                }
            }
        } else {
            None
        };
        #[cfg(not(feature = "llm-http"))]
        let director_llm: Option<Box<dyn crate::director_llm::DirectorLlm>> = None;

        //  Phase 4: State LLM for world/character state evolution
        #[cfg(feature = "llm-http")]
        let state_llm: Option<Box<dyn crate::state_llm::StateLlm>> = if settings.state_enabled
            && settings.state_endpoint.is_some()
            && settings.state_model.is_some()
        {
            match settings.build_hub() {
                Ok(hub) => match hub.http_chat_model_with(
                    &Role::state(),
                    ThinkingPolicy::Off,
                    Some(settings.state_sampling.request_options()),
                ) {
                    Ok(metered) => {
                        Some(Box::new(crate::state_llm_http::HttpStateLlm::new(metered)))
                    }
                    Err(_) => {
                        writeln!(
                            out,
                            "@note ⚠ State LLM 不可用，状态更新将仅通过 /heal /move 命令触发"
                        )
                        .map_err(io_failed)?;
                        None
                    }
                },
                Err(e) => {
                    writeln!(
                        out,
                        "@note ⚠ 无法构建 State Hub: {e}，状态更新将仅通过命令触发"
                    )
                    .map_err(io_failed)?;
                    None
                }
            }
        } else {
            None
        };
        #[cfg(not(feature = "llm-http"))]
        let state_llm: Option<Box<dyn crate::state_llm::StateLlm>> = None;

        return run_chat_multi_char_announcing::<L, W, _, _>(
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
            announcer,
        );
    }

    run_chat_single(settings, args, source, out, announcer)
}

/// Run single-character mode (original implementation).
fn run_chat_single<L, W>(
    settings: &Settings,
    args: &ChatArgs,
    source: &mut L,
    out: &mut W,
    announcer: Arc<dyn crate::bg_jobs::Announcer>,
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
    let model = hub.http_chat_model_with(
        &role,
        if settings.chat_thinking {
            ThinkingPolicy::ProviderDefault
        } else {
            ThinkingPolicy::Off
        },
        Some(settings.chat_request_options()),
    )?;
    #[cfg(not(feature = "llm-http"))]
    let model = hub.meter(&role, StubChatModel::new())?;

    // A second handle, on the write role, built exactly the way `judge` builds
    // its own.  It is a *different* role and not a reuse of the chat one: the
    // two have different concurrency leases and different failure policies, and
    // the whole point of `Hub` is that "which model answers a write" is settled
    // in one place rather than by whichever object happened to be nearby.
    #[cfg(feature = "llm-http")]
    let writer = hub.http_write_model_with(
        &Role::write(),
        Some(settings.write_sampling.request_options()),
    )?;
    #[cfg(not(feature = "llm-http"))]
    let writer = hub.meter(&Role::write(), StubWriteModel::new())?;

    run_chat_extracting_announcing(
        args,
        settings,
        source,
        out,
        &model,
        hub.resolve(&role)?.base_url(),
        Some(writer),
        announcer,
    )
}

/// The conversation loop, against a model the caller supplies.
///
///  Split out of [`run_chat`] so that **failure** is reachable from a test.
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
    let settings = crate::Settings::default();
    run_chat_lines(
        args,
        &mut PipedLines::new(input),
        out,
        model,
        base_url,
        &settings,
    )
}

/// The conversation loop, against a model *and* a reader the caller supplies.
///
///  [`run_chat_with`] is now one line over this, and deliberately kept: every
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
    settings: &crate::Settings,
) -> Result<usize, AppError>
where
    L: LineSource + ?Sized,
    W: Write,
    M: ChatModel,
{
    run_chat_extracting::<L, W, M, dio_llm::StubWriteModel>(
        args, settings, source, out, model, base_url, None,
    )
}

/// The conversation loop, with the write model that turns it into memories.
///
///  [`run_chat_lines`] is one line over this and keeps its signature exactly,
/// for the same reason it kept [`run_chat_with`]'s: every chat test in the tree
/// calls it unchanged, and a suite that still passes without being edited is the
/// evidence that adding extraction moved nothing about how a conversation runs.
///
/// `writer` is optional, and `None` is not a degraded mode — it is the whole of
/// the behaviour that existed before this step. A caller with no write model
/// gets a loop that talks and records turns and remembers nothing, which is what
/// `dio chat` did up to here.
///
///  Extraction is **synchronous**: the loop waits for it. That is a real pause
/// in a conversation, and it is chosen over a background task because the
/// alternative is a write racing the next turn's read, in a store where "the
/// memories and the watermark commit together" is the one invariant the design
/// paid for. The pause is announced rather than hidden — see
/// [`crate::extract::Observer`].
/// Single-character loop — now a thin wrapper over [`run_chat_multi_char`].
///
/// All behaviour lives in the multi-character loop; single-char is just the
/// one-character case. Kept as a separate public entry point so existing
/// callers (and tests) don't need to change their signatures.
pub fn run_chat_extracting<L, W, M, X>(
    args: &ChatArgs,
    settings: &Settings,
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
    run_chat_extracting_announcing(
        args,
        settings,
        source,
        out,
        model,
        base_url,
        writer,
        Arc::new(crate::bg_jobs::StdoutAnnouncer),
    )
}

/// [`run_chat_extracting`], with a destination for the `@bg-job` lines.
///
///  Same single difference as [`run_chat_source_announcing`]: the runner this
/// loop spawns announces through `announcer` instead of printing to stdout.
/// Every other line still goes to `out`, so a host that owns neither the
/// process's stdout nor its stdin gets the whole protocol through one stream —
/// which is the point: two destinations would be two orderings to reconcile.
#[allow(clippy::too_many_arguments)] // 四条输出/输入通道 + 编译期泛型，拆结构体只会把签名搬个地方
pub fn run_chat_extracting_announcing<L, W, M, X>(
    args: &ChatArgs,
    settings: &Settings,
    source: &mut L,
    out: &mut W,
    model: &M,
    base_url: &str,
    writer: Option<X>,
    announcer: Arc<dyn crate::bg_jobs::Announcer>,
) -> Result<usize, AppError>
where
    L: LineSource + ?Sized,
    W: Write,
    M: ChatModel,
    X: dio_llm::WriteModel + Send + Sync + Clone + 'static,
{
    // Load the single character's card.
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
    let position = CharacterPosition::new("", "", "");
    let health = HealthStatus::Normal;
    let one_character = vec![(args.character.clone(), card, position, health)];

    // State LLM — single-character is a special case of multi-character, state changes also need evaluation
    #[cfg(feature = "llm-http")]
    let state_llm: Option<Box<dyn crate::state_llm::StateLlm>> = if settings.state_enabled
        && settings.state_endpoint.is_some()
        && settings.state_model.is_some()
    {
        match settings.build_hub() {
            Ok(hub) => match hub.http_chat_model_with(
                &Role::state(),
                ThinkingPolicy::Off,
                Some(settings.state_sampling.request_options()),
            ) {
                Ok(metered) => Some(Box::new(crate::state_llm_http::HttpStateLlm::new(metered))),
                Err(_) => {
                    writeln!(
                        out,
                        "@note ⚠ State LLM 不可用，状态更新将仅通过 /heal /move 命令触发"
                    )
                    .map_err(io_failed)?;
                    None
                }
            },
            Err(e) => {
                writeln!(
                    out,
                    "@note ⚠ 无法构建 State Hub: {e}，状态更新将仅通过命令触发"
                )
                .map_err(io_failed)?;
                None
            }
        }
    } else {
        None
    };
    #[cfg(not(feature = "llm-http"))]
    let state_llm: Option<Box<dyn crate::state_llm::StateLlm>> = None;

    run_chat_multi_char_announcing::<L, W, _, _>(
        args,
        settings,
        source,
        out,
        model,
        base_url,
        writer,
        None, // director LLM: no director for single-char
        state_llm,
        one_character,
        announcer,
    )
}

/// Terminal or transcript I/O failed.
fn io_failed(e: std::io::Error) -> AppError {
    AppError::Io(e.to_string())
}

/// Persist one turn's retrieval attribution into the store (Phase 5.1).
///
/// Attribution is produced by `dio_retrieval` on every recall but is not
/// model-visible, so it was generated, returned, dropped, and then regenerated
/// on the next turn — nothing ever kept a copy. The frontend's
/// `get_retrieval_attribution` command asks the store for exactly this data by
/// turn id, and had nothing to answer with. This is where the gap closes.
///
/// It lives here rather than in `dio_retrieval` because the dependency runs the
/// other way: `dio_store` depends on `dio_retrieval`, never the reverse, so a
/// write issued from inside retrieval would be a cycle. `dio_app` is the layer
/// that already holds both the retrieved outcome and the store.
///
/// The turn id is the **character's** turn — the row the recall was assembled
/// for — not the user's line it answers. The frontend asks about the turn a
/// message is attached to, so filing provenance under the user's line would
/// put it one turn behind the reply it produced.
///
/// A write failure is not fatal. Attribution is developer/debug provenance: a
/// store that refuses the row leaves the conversation exactly as it was, and
/// ending somebody's turn over a diagnostic side-table would trade a real
/// feature for a non-feature. So it is reported on stderr (visible, not
/// silent) and the turn continues.
fn persist_retrieval_attributions(
    repo: &SqliteCharacterMemoryRepository,
    turn_id: &TurnId,
    attributions: &[RetrievalAttribution],
) -> Result<usize, String> {
    let turn_id = turn_id.as_str();
    let mut written = 0usize;
    for attr in attributions {
        let record = RetrievalAttributionRecord {
            turn_id: turn_id.to_string(),
            memory_id: attr.memory.as_str().to_string(),
            revision_id: attr.revision.as_str().to_string(),
            session: attr.scope.session().as_str().to_string(),
            character: attr.scope.character().as_str().to_string(),
            position: attr.position,
            inter: attr.score.inter,
            q_total: attr.score.q_total,
            content_preview: attr.content_preview.clone(),
            source: attr.source.clone(),
            was_filtered: attr.was_filtered,
            filter_reason: attr.filter_reason.clone(),
            similarity: attr.similarity,
        };
        repo.save_retrieval_attribution(turn_id, &record)?;
        written += 1;
    }
    Ok(written)
}

/// 结算（状态模型）看到的一行正文：玩家的心声剥掉。
///
/// 心声不是发生过的事 —— 没说出口、也没做出来。结算判的是世界里发生了什么，
/// 所以 `#…#` 不进它的提示。没有心声的行原样给，一个字都不动。
fn settlement_body(turn: &dio_core::transcript::TurnRecord) -> String {
    if turn.kind == SourceType::UserMessage && dio_core::memory::has_inner_voice(&turn.body) {
        dio_core::memory::strip_inner_voice(&turn.body)
    } else {
        turn.body.clone()
    }
}

/// Build the state-LLM settlement payload for one completed chat round.
///
/// The transcript and the live roster are the whole input: settlement is
/// deliberately independent of keyword matching, so "nobody said injured" can
/// never mean "nobody changed".
///
/// # Why the transcript carries turn ids
///
/// The payload used to be a list of `"{speaker}: {body}"` strings, and the turn
/// ids were lost on the way in. That made the dependency unanswerable: the
/// queue could not know which turns a settlement rested on, so a user edit
/// could not invalidate the settlements that read the edited turn.
///
/// So each turn is now `{turn_id, speaker, body}` — the same text the model
/// sees, plus the identity of the row it came from. The handler still renders
/// the same `"{speaker}: {body}"` lines for the model (see
/// [`crate::bg_jobs`]), so the prompt is byte-for-byte what it was; the ids
/// are carried alongside, not instead.
///
/// The dependency list is also written as a separate field
/// ([`dio_bg_queue::types::TURN_DEPENDENCY_FIELD`]), because that is the one
/// name the queue knows how to look at.
///
/// # Why only current turns are in it
///
/// A superseded turn is **history**, not "now this version of the
/// conversation". The window skips it ([`dio_core::window`] drops
/// `superseded_by` rows), so the settlement must skip it too — otherwise the
/// model is shown the same sentence twice, in two versions, and the
/// settlement is about a world that no longer exists.
///
/// The dependency list follows from the same rule, and it has to: a
/// settlement that depends on a superseded turn is *permanently* discarded
/// (see [`crate::state_llm::result_is_still_current`]), so one edited turn
/// would freeze every later settlement — the world would stop updating
/// forever. So the caller passes a transcript that is already filtered, and
/// this function builds both lists from the same filtered slice.
fn state_settlement_payload(
    session: &SessionId,
    characters: &[(CharacterId, CharacterCard, CharacterPosition, HealthStatus)],
    transcript: &[dio_core::transcript::TurnRecord],
) -> serde_json::Value {
    let roster = characters
        .iter()
        .map(|(id, card, position, health)| {
            (
                id.clone(),
                card.clone(),
                *health,
                crate::state_llm::format_state_position(position),
            )
        })
        .collect::<Vec<_>>();
    // The id travels with the text, and only for the turns that are still
    // current: the transcript and the dependency list are the same slice, so
    // the queue's dependency list can never name a turn the model was not
    // shown.
    let turns: Vec<serde_json::Value> = transcript
        .iter()
        .map(|turn| {
            serde_json::json!({
                "turn_id": turn.id.as_str(),
                "speaker": turn.speaker.as_str(),
                "body": settlement_body(turn),
            })
        })
        .collect();
    let depends_on_turns: Vec<&str> = transcript.iter().map(|turn| turn.id.as_str()).collect();
    serde_json::json!({
        "session_id": session.as_str(),
        "characters": roster,
        "transcript": turns,
        dio_bg_queue::types::TURN_DEPENDENCY_FIELD: depends_on_turns,
    })
}

/// ⭐ Record one world settlement: the state LLM's changes were applied and
/// the world is now different from what it was.
///
/// Called from every site that applies a state settlement — the round's own
/// inline barrier, the drain that catches a deferred one, and the drain on
/// exit — and from nowhere else. It is deliberately *not* called from the
/// scheduling site: a settlement job that was queued, ran, and applied nothing
/// is a pass, not a world change, and recording it would turn "last
/// settlement" into "last pass", which is a different and far less useful
/// claim.
///
/// # The two values are read, not passed
///
/// Both the round and the turn are derived from the store at write time, and
/// they are derived for the round the settlement *lands* in rather than the one
/// it was queued for. For the normal path — the round's own barrier waits for
/// its own job — those are the same round, and the user turn of the round being
/// settled is the newest user line on disk. For the deferred path, where a lane
/// outage pushed the settlement into the next round's drain, the newest user
/// line is that earlier round's line, because the next round's line has not
/// been written yet — which happens to be the right anchor for a settlement of
/// that earlier round. Neither case fabricates a value; both read what the
/// transcript actually holds.
///
/// # What is never written here
///
/// `world_clock` and `story_acts` stay unwritten, by decision and not by
/// omission — see [`dio_store::sqlite::SqliteCharacterMemoryRepository::record_settlement`]
/// for why the state LLM has no in-story time to record and why an act boundary
/// is a narrative decision rather than an evaluation result.
///
/// Warns and continues rather than failing the round: the settlement is a fact
/// the header reads and no model reads, so losing it is worth an eprintln, not
/// worth ending a conversation over.
pub(crate) fn record_world_settlement(
    repo: &dio_store::sqlite::SqliteCharacterMemoryRepository,
    session: &SessionId,
    source: &dio_store::StateSource,
) {
    // `current_round_index` is the round *in progress* — completed rounds plus
    // one — because a session with nothing typed yet is at the start of round
    // one. A settlement closes a round that already finished, so the number to
    // record is one less. Reading it as-is would stamp every settlement with
    // the round that had just begun, and the header's "settled N rounds ago"
    // would be off by one for every entry after the first.
    let Ok(in_progress) = repo.current_round_index(session) else {
        eprintln!("⚠ 无法推算当前轮次，本轮未记录结算点");
        return;
    };
    let round_index = in_progress.saturating_sub(1);
    // The user line the settlement belongs to, or `''` when the transcript
    // somehow holds none. Absence is recorded as absence rather than guessed
    // at with a character's reply: a settlement anchored to the wrong speaker
    // is worse than one anchored to nothing.
    let turn_id = latest_user_turn_id(repo, session).unwrap_or_default();
    let at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    if let Err(e) = repo.record_settlement_by(session, round_index, &turn_id, at_ms, source) {
        eprintln!("⚠ 无法记录世界结算点（第 {round_index} 轮）: {e}");
    }
}

/// The newest non-superseded user line in this session, if there is one.
///
/// Superseded rows are skipped for the same reason `current_round_index`
/// skips them: `/retry` and `/edit` leave the replaced line on disk as
/// evidence, and a settlement anchored to text nobody said any more would point
/// the header at a row the window no longer shows.
/// 给一个新世界写第一张地图：开局角色填下的地点。
///
/// # 节点从哪来
///
/// 地图是 界(1) / 域(2) / 场(3) / 处(4) 四层，`detail` 不是节点。**界可以有很多个**
/// —— 仙界、人界、妖界 —— 所以界按角色位置里的 `realm` 名字建，不再固定成世界名。
/// 世界名只当世界列表里的标题用。
///
/// zone/scene 来自开局 `--characters id@realm:zone:scene` 里用户明确填写的部分：
/// 填了就是授权，不必再走运行时的 `/approve` 审批。
///
/// 运行时的新地点仍需提议 + 审批（`ensure_named_path`）；本函数不能用
/// `ensure_path`，那需要一条并不存在的审批行来生成节点 id。
///
/// # 幂等与失败
///
/// id 由层级与名字派生，`insert_map_state` 的 `ON CONFLICT DO NOTHING` 让重复
/// 开局不产生第二份节点。写不进去就静默继续：地图是开局的可选设施，不该因为
/// 骨架写失败就让用户说不了话。真正该报错的是 `/approve`、`/pending` 那些
/// 明确在问地图的命令。
///
/// # 场景可以完全为空
///
/// 没有任何角色站在已知位置，就**一个节点都不建**。地图从空开始，用户画了才有。
fn seed_the_first_map(
    repo: &dio_store::SqliteCharacterMemoryRepository,
    session: &dio_core::session::SessionId,
    cast_positions: &[dio_core::session::position::CharacterPosition],
) {
    use dio_store::map_path::{LAYER_REALM, LAYER_SCENE, LAYER_ZONE};

    // 部分位置不是位置：三级不全等于「不知道站在哪」，不建半条路。
    let placed: Vec<_> = cast_positions
        .iter()
        .filter(|position| position.is_placed())
        .collect();
    if placed.is_empty() {
        return;
    }

    // 界按名字建，同名复用。两个角色都在「人间」就共用一个界节点。
    let mut realms: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for position in placed {
        let realm = position.realm.as_str().trim();
        let zone = position.zone.as_str().trim();
        let scene = position.scene.as_str().trim();

        let realm_id = match realms.get(realm) {
            Some(id) => id.clone(),
            None => {
                let existing =
                    repo.list_map_children(session.as_str(), "")
                        .ok()
                        .and_then(|roots| {
                            roots
                                .into_iter()
                                .find(|node| node.name == realm && node.status == "active")
                        });
                let id = match existing {
                    Some(node) => node.id,
                    None => {
                        let id = format!("seed_realm:{realm}");
                        let _ = repo.insert_map_state(
                            session.as_str(),
                            LAYER_REALM,
                            &id,
                            None,
                            realm,
                            None,
                            "tmpl",
                        );
                        id
                    }
                };
                realms.insert(realm.to_owned(), id.clone());
                id
            }
        };

        let zone_id = format!("seed_zone:{realm}:{zone}");
        let scene_id = format!("seed_scene:{realm}:{zone}:{scene}");
        let _ = repo.insert_map_state(
            session.as_str(),
            LAYER_ZONE,
            &zone_id,
            Some(&realm_id),
            zone,
            None,
            "tmpl",
        );
        let _ = repo.insert_map_state(
            session.as_str(),
            LAYER_SCENE,
            &scene_id,
            Some(&zone_id),
            scene,
            None,
            "tmpl",
        );
    }
}

fn latest_user_turn_id(
    repo: &dio_store::sqlite::SqliteCharacterMemoryRepository,
    session: &SessionId,
) -> Option<String> {
    latest_user_turn_record(repo, session).map(|turn| turn.id.as_str().to_string())
}

/// The newest user line, as a record rather than just an id.
///
/// A candidate's audibility is judged against **the moment the user said the
/// line**, and that question needs the record's `seq` and `scene_id`, not its
/// id. `recent_turns` already excludes superseded rows, so the last
/// `UserMessage` in this window is the line the current round is answering.
///
/// Bounded for the same reason [`latest_user_turn_id`] was: the newest user
/// line is at the end, and the window only has to span the replies since the
/// previous one.
fn latest_user_turn_record(
    repo: &dio_store::sqlite::SqliteCharacterMemoryRepository,
    session: &SessionId,
) -> Option<dio_core::transcript::TurnRecord> {
    let turns = repo.recent_turns(session, 64).ok()?;
    turns
        .into_iter()
        .rev()
        .find(|turn| matches!(turn.kind, SourceType::UserMessage))
}

/// Whether `character` heard `user_turn` **when it was said**.
///
/// The trail answers where the character stood at the user line's `seq`, which
/// is the whole point: `hears_now` compares *current* positions, so somebody
/// who left and came back is audible again even though the line was said while
/// it was away. Falling back to `hears_now` is deliberate — a missing user
/// record or a trail that could not be read must not empty the pool.
///
/// `one_room`：这个世界的地图完全为空（[`dio_core::session::scene_map`]）。
/// 轨迹那一支由轨迹自己带着这一格（`SceneTrail::with_one_room`）；兜底那一支
/// 在这里放行 —— 地图上没有地方，「此刻在不在场」也就无从谈起。
fn heard_when_user_spoke(
    one_room: bool,
    character: &CharacterId,
    user_turn: Option<&dio_core::transcript::TurnRecord>,
    trail: Option<&dio_core::memory::SceneTrail>,
    player_pos: Option<&CharacterPosition>,
    listener: Option<&CharacterPosition>,
) -> bool {
    match (user_turn, trail) {
        (Some(record), Some(trail)) => {
            dio_core::memory::judge_turns(character, std::slice::from_ref(record), trail)
                .iter()
                .any(|(_, verdict)| verdict.is_visible())
        }
        // No user line to judge against, or no trail for this character:
        // keep the old "can it hear the player now" rule rather than
        // silently emptying the candidate pool.
        _ => one_room || dio_core::session::position::hears_now(player_pos, listener),
    }
}

/// 这个角色能不能回答本轮这句用户话。
///
/// 新说的话按「说出时在场」判（[`heard_when_user_spoke`]）。**重答一句旧话**
/// （`/retry`、`/edit`、`/continue`）按「此刻谁在场」判：那句话的位置是旧的，
/// 按它判，之后才到场的人永远进不了池子 —— owner 2026-12-08 实测：米迦勒
/// 已经和用户同场，重发 / 接着说仍然只得到「此刻没有可回应的角色」。用户按
/// 重发就是在此刻把这句话再说一遍，所以听众是此刻在场的人；当时听见、后来
/// 离开的人不再接话（owner 认可这个代价）。
///
/// 重答路径的站位判定保留「此刻在场」语义，但**缺口与空落点都不算缺席**：
/// 任一侧没有位置记录（`None`）或写的是「空落点」（stub 会话、没有地图的
/// 会话），都按「一屋」放行。`hears_now` 与 [`shares_scene`](dio_core::session::position::CharacterPosition::shares_scene)
/// 把 `""` 落点判成不可声张（「两个人都在 nowhere」不是一句世界事实），那是
/// #45 在场过滤的规则；用在候选池上，无地图会话的 `Some("")` 位置就会把
/// 重答的池子清空 —— 重发永远得到「此刻没有可回应的角色」（owner 2026-12-08
/// 复盘：round_retry_and_edit 12 例红、分支点全绿，探针确认两侧都是
/// `Some(CharacterPosition { realm: "", zone: "", scene: "" })`、verdict=false）。
/// 两侧都真实落点时仍然严格按同场判，owner 要的「此刻不在场的人不再接话」
/// 不受影响。
///
/// **一屋**（`one_room`：地图完全为空，见 [`dio_core::session::scene_map`]）里
/// 两条路都不比地点：重答直接放行，新说的话交给轨迹（它带着同一格）判，只剩
/// 私语 / 心声与昏迷那两道与地点无关的闸。站位列里那些地图之外的地点
/// （状态结算编的、玩家被挪过的）不能把人隔开 —— 场景页上一个地方都没有。
fn can_answer_line(
    one_room: bool,
    rejudge_now: bool,
    character: &CharacterId,
    user_turn: Option<&dio_core::transcript::TurnRecord>,
    trail: Option<&dio_core::memory::SceneTrail>,
    player_pos: Option<&CharacterPosition>,
    listener: Option<&CharacterPosition>,
) -> bool {
    if rejudge_now {
        if one_room {
            return true;
        }
        return match (player_pos, listener) {
            (Some(player), Some(listener)) if player.is_placed() && listener.is_placed() => {
                player.shares_scene(listener)
            }
            // 缺口与空落点都不算缺席：按「一屋」放行，见上。
            _ => true,
        };
    }
    heard_when_user_spoke(one_room, character, user_turn, trail, player_pos, listener)
}

/// The `@note` text for a round nobody answered, if that round ended because
/// the candidate pool was empty and the user asked for the notice.
///
/// `None` for every other reason a round can be silent — a model error, decay,
/// `/quit`, or a normal end after somebody spoke — so the notice cannot be
/// mistaken for an error report. An empty setting also yields `None`.
fn no_reply_notice(
    settings: &Settings,
    pool_was_empty: bool,
    somebody_spoke: bool,
) -> Option<&str> {
    let text = settings.no_reply_notice.trim();
    (pool_was_empty && !somebody_spoke && !text.is_empty()).then_some(text)
}

/// `/as` 代演后让角色接话时的当前输入。
///
/// 代演的台词已经作为那个角色的发言在上下文的最后；这句只告诉导演和接话的人
/// 「接着它往下」，不让他们回头去答更早的用户话。台词照抄一遍，是为了只读
/// 「当前输入」的模型也知道刚发生了什么。
pub(crate) fn as_reply_cue(name: &str, line: &str) -> String {
    format!(
        "（{name}刚说：「{}」。顺着眼下的情形接下去，不必回头去答更早的话。）",
        line.trim()
    )
}

/// 从窗口里去掉「本轮正在回答的用户话」：按**行**、不按位置。
///
/// 它已经以 `user.current_user_input` 进提示，留在 `recent_context` 会重复。
/// 以前按位置砍最后一条，赌「窗口最后一条就是刚写进来的用户话」——@ 远程时
/// 赌注输掉：那条用户话对观察者不可见（不同场景），最后一条是角色**自己的
/// 上一句**，被顺手砍掉（story11：被 @ 的人忘掉自己刚说的话）。
fn without_answering_turn(
    turns: &[dio_core::scope::ConversationTurn],
    visible: &[dio_core::transcript::TurnRecord],
    answering: Option<&TurnId>,
) -> Vec<dio_core::scope::ConversationTurn> {
    let Some(id) = answering else {
        return turns.to_vec();
    };
    let at = visible
        .iter()
        .filter(|t| t.superseded_by.is_empty())
        .position(|t| t.id.as_str() == id.as_str());
    match at {
        Some(at) => turns
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != at)
            .map(|(_, turn)| turn.clone())
            .collect(),
        None => turns.to_vec(),
    }
}

/// 这个角色现在能不能说话（可交流）。
///
/// **全仓只有这一处判定。** 导演旋转名册的构建与同步、`still_able`（本回合还能
/// 说话的人）都走它 —— 之前有两套写法（`kernel.health(id)` 与
/// `kernel.binding(id).health`），那让「能说话的名单」在两条路径上可能不一致
/// （Hark #10 第 2 条）。
///
/// 内核里查不到这个角色时按「能说话」处理（`map_or(true, …)`）：这是既有的
/// 保守选择 —— 查不到不等于不能说话，把它当成不能说话会静默让一个角色消失。
fn can_speak(kernel: &SessionKernel, id: &CharacterId) -> bool {
    kernel
        .health(id)
        .map_or(true, dio_core::session::position::is_communicative)
}

/// 让追随者 / 寄宿者站到玩家身边，并把移动同步进 kernel。
///
/// 幂等：每轮开头、以及聊天进程自己挪过玩家之后各调一次。绑定的角色按 kernel
/// 的位置判（kernel 是本进程里的现在），没绑定的按库里的。失败只打一行：
/// 一次没对齐，下一轮还会再对齐，不值得为此中断一段对话。
fn sync_companions(
    repo: &dio_store::sqlite::SqliteCharacterMemoryRepository,
    session: &SessionId,
    kernel: &mut SessionKernel,
) -> Vec<(CharacterId, CharacterPosition)> {
    let moved = {
        let kernel_ref = &*kernel;
        let current = |id: &CharacterId| -> Option<(CharacterPosition, HealthStatus)> {
            if kernel_ref.is_bound(id) {
                Some((
                    kernel_ref.position(id).ok()?,
                    kernel_ref.health(id).unwrap_or(HealthStatus::Normal),
                ))
            } else {
                repo.load_character_state(session, id)
                    .ok()
                    .flatten()
                    .map(|(h, p)| (p, h))
            }
        };
        match crate::companion::reconcile(repo, session, &current) {
            Ok(moved) => moved,
            Err(e) => {
                eprintln!("⚠ 追随者没能跟上：{e}");
                Vec::new()
            }
        }
    };
    for (id, pos) in &moved {
        if kernel.is_bound(id) {
            let _ = kernel.set_position(id, pos.clone());
        }
    }
    moved
}

/// 把绑定角色的状态从库里读回 kernel（每轮开口前一次）。
///
/// kernel 是这个进程里的「现在」，库是持久的那一份；两者平时同写。不同写的
/// 只有进程外的改动：桌面端删除发言时按流水撤回（契约 §五）、设置页的手改。
/// 不读回的话，下一句回复的提示词还是删除之前的状态，而库已经回去了。
///
/// 只读回、不写库；读不到或 kernel 拒绝的就跳过 —— 下一轮还会再对一次。
fn resync_kernel_from_store(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    kernel: &mut SessionKernel,
    director: &mut MultiCharDirector,
) {
    let ids: Vec<CharacterId> = kernel.bound_characters().cloned().collect();
    for id in &ids {
        if let Ok(Some((health, position))) = repo.load_character_state(session, id) {
            if kernel.health(id).ok() != Some(health) && kernel.set_health(id, health).is_ok() {
                if dio_core::session::position::is_communicative(health) {
                    director.add_character(id.clone());
                } else {
                    director.remove_character(id);
                }
            }
            if position.is_placed() && kernel.position(id).ok().as_ref() != Some(&position) {
                let _ = kernel.set_position(id, position);
            }
        }
        if let Ok(stored) = repo.load_emotional_state(session, id) {
            let live = kernel
                .binding(id)
                .ok()
                .and_then(|b| b.emotional_state.clone());
            if live != stored {
                let _ = kernel.set_emotional_state(id, stored.unwrap_or_default());
            }
        }
        if let Ok(Some(interior)) = repo.load_evolved_interior(session, id) {
            let live = kernel.evolved_interior(id);
            if live.as_ref() != Some(&interior.trimmed()) {
                let _ = kernel.restore_evolved(id, Some(&interior));
            }
        }
        if let Ok(stored) = repo.load_relationships(session, id) {
            let live: Vec<(CharacterId, String)> = kernel
                .binding(id)
                .map(|b| {
                    b.relationships
                        .iter()
                        .map(|r| (r.target_id.clone(), r.summary.clone()))
                        .collect()
                })
                .unwrap_or_default();
            for (target, _) in &live {
                if !stored.iter().any(|r| &r.target_id == target) {
                    let _ = kernel.remove_relationship(id, target);
                }
            }
            for r in &stored {
                if !live
                    .iter()
                    .any(|(t, s)| *t == r.target_id && *s == r.summary)
                {
                    let _ = kernel.set_relationship(id, &r.target_id, r.summary.clone());
                }
            }
        }
    }
}

/// 会话卡实例也从库里读回（v48）：删除发言撤回了长期评估存下的卡、桌面端手改了
/// 卡，下一轮开口用的就是库里的那张。kernel 与角色表（下游读卡都从这里取）一起换。
fn resync_instance_cards(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    kernel: &mut SessionKernel,
    characters: &mut [(CharacterId, CharacterCard, CharacterPosition, HealthStatus)],
) {
    for (id, card, ..) in characters.iter_mut() {
        let Ok(Some(stored)) = repo.load_card_instance(session, id) else {
            continue;
        };
        let live = kernel
            .instance(id)
            .ok()
            .flatten()
            .map(|i| i.content_hash.clone());
        if live.as_deref() == Some(stored.content_hash.as_str()) {
            continue;
        }
        if kernel
            .replace_instance_card(id, stored.card.clone(), Some(stored.base_version))
            .is_ok()
        {
            *card = stored.card;
        }
    }
}

/// Multi-character conversation loop.
///
/// Runs a conversation where multiple characters share the same session.
/// The director decides who responds next based on:
/// 1. @-mention (explicit user choice)
/// 2. Round-robin rotation
/// 3. Interaction limiter (force user input if characters interact too much)
#[allow(clippy::too_many_arguments)]
pub fn run_chat_multi_char<L, W, M, X>(
    args: &ChatArgs,
    settings: &crate::Settings,
    source: &mut L,
    out: &mut W,
    model: &M,
    base_url: &str,
    writer: Option<X>,
    director_llm: Option<Box<dyn crate::director_llm::DirectorLlm>>,
    state_llm: Option<Box<dyn crate::state_llm::StateLlm>>,
    characters: Vec<(CharacterId, CharacterCard, CharacterPosition, HealthStatus)>,
) -> Result<usize, AppError>
where
    L: LineSource + ?Sized,
    W: Write,
    M: ChatModel,
    X: dio_llm::WriteModel + Send + Sync + Clone + 'static,
{
    run_chat_multi_char_announcing(
        args,
        settings,
        source,
        out,
        model,
        base_url,
        writer,
        director_llm,
        state_llm,
        characters,
        Arc::new(crate::bg_jobs::StdoutAnnouncer),
    )
}

/// [`run_chat_multi_char`], with a destination for the `@bg-job` lines.
///
///  The loop spawns a [`crate::bg_jobs::BgJobRunner`], whose lane threads
/// announce finished jobs on the protocol. Those threads have no `out` in hand
/// — it belongs to this thread — so the destination arrives as data and is
/// cloned into the runner. With [`crate::bg_jobs::StdoutAnnouncer`] this is
/// byte-for-byte the `println!` the lanes always did; a host that collects the
/// protocol through a channel passes an announcer over that same channel, and
/// `@bg-job` then arrives interleaved with everything else rather than being
/// lost to a stdout the host never reads.
///
///  Everything about a round — the director rotation, the queue, the session
/// kernel — is identical. Only where one line is delivered differs, and only
/// when a caller asks.
#[allow(clippy::too_many_arguments)]
#[allow(unused_variables)]
pub fn run_chat_multi_char_announcing<L, W, M, X>(
    args: &ChatArgs,
    settings: &crate::Settings,
    source: &mut L,
    out: &mut W,
    model: &M,
    base_url: &str,
    writer: Option<X>,
    director_llm: Option<Box<dyn crate::director_llm::DirectorLlm>>,
    mut state_llm: Option<Box<dyn crate::state_llm::StateLlm>>,
    mut characters: Vec<(CharacterId, CharacterCard, CharacterPosition, HealthStatus)>,
    announcer: Arc<dyn crate::bg_jobs::Announcer>,
) -> Result<usize, AppError>
where
    L: LineSource + ?Sized,
    W: Write,
    M: ChatModel,
    X: dio_llm::WriteModel + Send + Sync + Clone + 'static,
{
    //  Which fields this round's characters wrote themselves, read by the
    // divergence sweep once the inner loop ends. A field somebody wrote has
    // been attended to, so its unattended-drift streak restarts from zero
    // instead of counting the write as one more round of drift.
    let mut self_written_fields: Vec<DivergenceField> = Vec::new();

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
    let persona_gender = gender_key(&persona.card.core.gender);

    let resolved = resolve_session(&repo, args)?;
    let created_world =
        crate::session::ensure_session_row(&mut repo, &resolved.session, &settings.world_name)?;
    if created_world.is_some() {
        // 新世界的第一张地图（#60）。
        //
        // 界按角色位置里的 realm 名字建（可以有多个：仙界 / 人界 / 妖界），
        // 开局角色填下的 zone/scene 同时落地 —— 角色一旦有位置，那个位置必须
        // 指向已存在的地图节点。世界标题只做列表标题，不再当作界名。
        let cast_positions: Vec<_> = args
            .characters
            .iter()
            .map(|spec| spec.position.clone())
            .collect();
        seed_the_first_map(&repo, &resolved.session, &cast_positions);
    }
    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new(resolved.session.as_str(), &mut ids);
    kernel
        .start()
        .map_err(|e| AppError::Turn(format!("cannot start the session: {e}")))?;

    //  处的隔音开关（v46）：开场先换上这个世界的，别带着上一个世界的。
    dio_core::session::position::set_open_places(
        repo.open_place_paths(resolved.session.as_str())
            .unwrap_or_default(),
    );
    // Bind all characters, restoring state from DB if available.
    //
    // Each character's roster card is swapped for this session's card instance
    // as it is bound, so every downstream roster reader — the per-round clone,
    // the prompt identity, the divergence baseline, the tool context — converges
    // on the snapshot this conversation is actually talking to rather than on
    // the global chain head. Collected here and applied after the loop because
    // the loop borrows `characters`.
    let mut instance_cards: Vec<(CharacterId, CharacterCard)> = Vec::new();
    for (id, card, position, health) in &characters {
        //  Restore state from DB if it exists (persistence across restarts)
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

        //  debt-2 phase 1: restore the cold-start lifecycle, or declare it.
        //
        // Two sources, and the distinction between them is the whole point. A
        // row means an earlier run already decided how many rounds this
        // character has been through and whether its cold start is still in
        // force; that pair is applied **verbatim**, because re-deriving `active`
        // from the count is what lets a retired cold start come back on the next
        // launch. No row means this session has never recorded anything, and the
        // card is the only thing that can say: a card with no cold-start section
        // declares nothing in force, and one whose `enabled` is false is off from
        // the start regardless of the threshold it carries.
        let enabled = card.cold_start.as_ref().is_some_and(|cs| cs.enabled);
        match repo.load_cold_start_runtime(&resolved.session, id) {
            Ok(Some((turns, active))) => kernel
                .restore_cold_start_runtime(id, turns, active)
                .map_err(|e| AppError::Turn(format!("cannot restore cold start for {id}: {e}")))?,
            Ok(None) => kernel
                .initialize_cold_start(id.clone(), enabled)
                .map_err(|e| {
                    AppError::Turn(format!("cannot initialize cold start for {id}: {e}"))
                })?,
            // A store that cannot be read is not a store that has no row. Refuse
            // rather than silently re-declare a lifecycle, which would hand a
            // character its introduction back mid-story.
            Err(e) => {
                return Err(AppError::Turn(format!(
                    "cannot read the cold-start lifecycle for {id}: {e}"
                )))
            }
        }
        //  Restore the character's own interior, or baseline it from the card.
        //
        // This is the only place a card's values are copied into the state.
        // Everything after it — the character's own `set_own_*` writes, and the
        // re-base a card revision performs — is a real change to a real value.
        // Re-projecting per round instead is what made the divergence counters
        // incapable of ever reading anything but zero.
        //
        // The two sources are not interchangeable. A stored interior means this
        // character has already said what it has become, and handing it the
        // card's values instead would silently return a moved character to its
        // baseline on restart — zeroing a live divergence streak for a reason
        // that has nothing to do with the character. No stored interior means it
        // never has, and the instance card is the only thing that can supply a
        // baseline.
        //
        //  The baseline card is this session's instance, not the chain head. A
        // stored instance is restored verbatim: re-snapshotting from the head on
        // restart would move the card back under a conversation already talking
        // to the old one. No instance means this session — or an old session
        // predating instances — has never taken one, so snapshot the current
        // head. That backfills old sessions without touching their evolved
        // interior or divergence counters, which are restored above regardless.
        let instance = match repo
            .load_card_instance(&resolved.session, id)
            .map_err(|e| AppError::Turn(format!("cannot read the card instance of {id}: {e}")))?
        {
            Some(stored) => stored,
            None => {
                let now = SqliteCharacterMemoryRepository::card_revision_now_millis();
                crate::card_apply::seed_baseline(&repo, id, card, now).map_err(|e| {
                    AppError::Turn(format!("cannot seed the baseline of {id}: {e}"))
                })?;
                let head = crate::card_apply::head_revision(&repo, id)
                    .map_err(|e| AppError::Turn(format!("cannot read the head of {id}: {e}")))?;
                let instance = CardInstance::new(head.version, head.card);
                if let Err(e) = repo.save_card_instance_by(
                    &resolved.session,
                    id,
                    &instance,
                    &dio_store::StateSource::system(),
                ) {
                    eprintln!("⚠ 无法持久化 {id} 的会话卡实例: {e}");
                }
                instance
            }
        };
        kernel
            .initialize_instance(id, instance.clone())
            .map_err(|e| AppError::Turn(format!("cannot snapshot the instance of {id}: {e}")))?;
        let current = instance.card.clone();
        instance_cards.push((id.clone(), instance.card));
        let stored = repo
            .load_evolved_interior(&resolved.session, id)
            .map_err(|e| AppError::Turn(format!("cannot read the interior of {id}: {e}")))?;
        if let Err(e) = kernel.restore_evolved(id, stored.as_ref()) {
            return Err(AppError::Turn(format!(
                "cannot restore the interior of {id}: {e}"
            )));
        }
        if kernel
            .initialize_evolved(id, &current)
            .map_err(|e| AppError::Turn(format!("cannot baseline the interior of {id}: {e}")))?
        {
            //  A fresh baseline is written straight away, so the *first* run
            // and the second agree about what this character's interior is.
            if let Some(interior) = kernel.evolved_interior(id) {
                if let Err(e) = repo.save_evolved_interior_by(
                    &resolved.session,
                    id,
                    &interior,
                    &dio_store::StateSource::system(),
                ) {
                    eprintln!("⚠ 无法持久化 {id} 的性格基线: {e}");
                }
            }
        }
        //  A roster field added after this character was bound has nothing in
        // its interior, and `initialize_evolved` above will not touch it — it
        // refuses to write twice, which is what stops a restart from restoring
        // the card over a character that has moved. So the comparison of that
        // field would read `Undefined` for the rest of the story, and a counter
        // reading `Undefined` is not a counter at zero, it is no counter.
        //
        // Filling only the empty fields is what makes this safe to run every
        // round: a field that has a value keeps it.
        let backfilled = kernel
            .backfill_evolved(id, &current)
            .map_err(|e| AppError::Turn(format!("cannot backfill the interior of {id}: {e}")))?;
        if !backfilled.is_empty() {
            if let Some(interior) = kernel.evolved_interior(id) {
                if let Err(e) = repo.save_evolved_interior_by(
                    &resolved.session,
                    id,
                    &interior,
                    &dio_store::StateSource::system(),
                ) {
                    eprintln!("⚠ 无法持久化 {id} 的补种字段: {e}");
                }
            }
        }
        //  feat/llm-tools Phase 1: persist the bound state so the write
        // lane's perspective filter (visible_turns) has a position to filter
        // with. Without this row the filter fails open and every character
        // sees every turn — the omniscience Phase 1 exists to remove.
        if let Err(e) = repo.save_character_state_by(
            &resolved.session,
            id,
            Some(
                &kernel
                    .position(id)
                    .map_err(|e| AppError::Turn(format!("cannot read position for {id}: {e}")))?,
            ),
            Some(health),
            &dio_store::StateSource::system(),
        ) {
            eprintln!("⚠ 无法持久化角色状态到数据库: {e}");
        }
        //  v32：把「开场时它在这里」也记进历史。
        //
        //  `character_states` 只有**现在**。没有这一行，一个角色的路线里第一
        //  站就是它第一次移动 —— 而站在那之前的位置谁都没记过，于是可见性
        //  判定只能把它当成「一开始就在新地方」，让它继承走进这间屋子之前
        //  的所有对话。
        //
        //  只在一条历史都没有时写。重复进同一个会话不该每次都追加一行；
        //  开场时 `latest_turn_seq` 是 0，这一行因此读作「从第一句起就在」，
        //  正是它对的意思。中途被拉进会话的角色拿到的是当时的 seq，也对。
        if repo
            .state_history_for(&resolved.session, id, 1)
            .is_ok_and(|rows| rows.is_empty())
        {
            if let Ok(position) = kernel.position(id) {
                let at_seq = repo.latest_turn_seq(&resolved.session).unwrap_or(0);
                if let Err(e) = repo.append_state_history_at(
                    &resolved.session,
                    id,
                    health,
                    &position,
                    "开场位置",
                    at_seq,
                ) {
                    eprintln!("⚠ 无法记录开场位置: {e}");
                }
            }
        }
    }

    //  Converge the roster on the instances just bound. Every reader downstream
    // takes the card from this vec, so swapping the content here is what makes
    // the whole session speak to its own snapshot instead of the chain head.
    for (id, instance_card) in instance_cards {
        if let Some(entry) = characters.iter_mut().find(|(cid, ..)| *cid == id) {
            entry.1 = instance_card;
        }
    }

    //  用户与角色同构（#72 所有者裁决）：位置也入库、也能被 /move 移动。
    //  差别只剩一条，而且是**结构性**的：user 永远不进导演候选与下一轮轮转
    //  —— 轮转池来自命令行的角色表，user 本来就不在其中，没有过滤可漏。
    //
    //  种子位置 = 第一位角色的位置：故事从哪里开始，用户就从哪里站着。
    //  只在**没有**这一行时写 —— 重启绝不覆盖用户自己 /move 出来的位置。
    //
    //  不进 kernel：绑定会牵动轮转/结算/memory 提取的候选面，而这里要的
    //  只是「一行位置」。仓库表本身按 (session, character) 寻址，不要求绑定。
    if repo
        .load_character_state(&resolved.session, &args.user)
        .map_err(|e| AppError::Turn(format!("cannot read the user's state: {e}")))?
        .is_none()
    {
        let seed = characters
            .first()
            .map(|(_, _, pos, _)| pos.clone())
            .unwrap_or_else(|| CharacterPosition::new("", "", ""));
        if let Err(e) = repo.save_character_state_by(
            &resolved.session,
            &args.user,
            Some(&seed),
            Some(dio_core::session::position::HealthStatus::Normal),
            &dio_store::StateSource::system(),
        ) {
            eprintln!("⚠ 无法为用户写入位置行: {e}");
        }
        //  v32：同一条种子行进历史。用户也是说话人，它说的话按它所在的场景
        //  判断 —— 没有这一行，用户的路线是空的，可见性判定只能一律当它
        //  「不在任何地方」。
        if let Err(e) = repo.append_state_history_at(
            &resolved.session,
            &args.user,
            dio_core::session::position::HealthStatus::Normal,
            &seed,
            "开场位置",
            repo.latest_turn_seq(&resolved.session).unwrap_or(0),
        ) {
            eprintln!("⚠ 无法记录用户的出场位置: {e}");
        }
    }

    //  The cast the model may name, and nobody else.
    //
    //  Two lanes, and the second one is not optional:
    //
    //  * the **roster** — the ids in this world's `character_states`, which
    //    the bind loop above has just written. That table is the world's
    //    own record of who is in it.
    //  * the **player** — `args.user`, the persona the human side speaks
    //    as. The player is the narrator's voice, heard by everybody.
    //
    //    The player **does** hold a row in `character_states` (#72 ruling):
    //    health plus a seeded position, written a few lines above, and
    //    `/move` moves it. What keeps the player out of rotation is
    //    structural, not a filter — settlement's candidate list is the
    //    characters bound by the argv table, and the player was never in
    //    it. So this comment must not be read as "the player has no
    //    state": the state panel shows health and position for the player
    //    precisely because those two rows exist.
    //
    //  The card directory is **not** the cast. It holds every character
    //  anybody ever wrote down, and a system prompt carrying a map of the
    //  whole library tells the model about people who are not in this
    //  world. That was the bug this replaces.
    //
    //  A roster that cannot be read **stops the run**. Carrying on with an
    //  empty list would render every character as 「查无此人」 for the whole
    //  session, and the model would copy that into memory (Hark #21). The
    //  error names the cause and what the user can do about it; see
    //  `store::roster_unreadable`.
    let roster: Vec<CharacterId> = match repo.all_character_states(&resolved.session) {
        Ok(rows) => rows.into_iter().map(|(id, _, _)| id).collect(),
        Err(e) => return Err(store::roster_unreadable(&path, &e)),
    };
    let reference_names = library.world_names(&roster, &args.user);

    //  debt-2 phase 5: restore each character's own directed relationships.
    //
    // A **second pass, after every character is bound**: a relationship toward
    // a character that is bound later in the roster would be refused as an
    // unbound target if this ran inside the bind loop, and silently dropped.
    // The session's roster is the referent set, so the whole set has to exist
    // before any row is checked against it.
    //
    // Loaded per owner, so a character gets its own rows back and nothing else.
    // A row whose target is not bound at all is dropped rather than restored
    // as a feeling about nobody. A relationship that vanished on restart would
    // be a relationship the character does not have.
    //  debt-2 phase 2: restore each character's own emotional state, on the
    // same second pass as the relationships and for the same reason — a
    // relationship toward a character bound later would be refused as an unbound
    // target from inside the bind loop and silently dropped.
    //
    // A row means this character has already said what it felt; it is applied
    // verbatim. No row means it has not, and an emotion that vanishes on restart
    // would reset a divergence streak that was legitimately running.
    for (id, _, _, _) in &characters {
        match repo.load_emotional_state(&resolved.session, id) {
            Ok(Some(state)) => {
                if let Err(e) = kernel.set_emotional_state(id, state) {
                    eprintln!("⚠ 无法恢复 {id} 的情绪状态: {e}");
                }
            }
            Ok(None) => {}
            Err(e) => eprintln!("⚠ 无法读取 {id} 的情绪状态: {e}"),
        }
    }

    for (id, _, _, _) in &characters {
        match repo.load_relationships(&resolved.session, id) {
            Ok(rows) => {
                for rel in rows {
                    // An unbound target means the referent left the session.
                    // Expected, so it is not reported as a failure.
                    let _ = kernel.set_relationship(id, &rel.target_id, rel.summary);
                }
            }
            Err(e) => eprintln!("⚠ 无法读取 {id} 的关系状态: {e}"),
        }
    }

    let window_turns = args.window.unwrap_or(settings.history_window);
    let window = ConversationWindow::new(window_turns)
        .with_records_per_turn(settings.history_records_per_turn);
    let dump = args.dump.as_deref().map(crate::dump::Dump::new);

    let mut director = MultiCharDirector::new(
        characters
            .iter()
            .filter(|(id, _, _, _)| can_speak(&kernel, id))
            .map(|(id, _, _, _)| id.clone())
            .collect(),
    )
    .with_reply_strategy(settings.reply_strategy)
    .with_hard_cap(settings.hard_cap)
    .with_decay_factor(settings.decay_factor);
    let known: Vec<(CharacterId, String)> = characters
        .iter()
        .map(|(id, card, _, _)| (id.clone(), card.core.name.clone()))
        .collect();

    // RNG for director's probabilistic decisions
    let mut rng = rand::thread_rng();

    // Director LLM was passed in from caller
    // (built in run_chat_source to avoid duplicate construction)

    //  BUG-9 fix: the director LLM Box NEVER moves after construction.
    // The old take/backup dance dropped the Box on degradation and the
    // re-arm branch was dead code (double take() emptied the backup in the
    // same breath). Degradation is now a plain flag: the Box stays put,
    // `director_llm.is_some()` stays truthful (the banner never lies), and
    // the decision point skips the LLM call while the flag is set.
    let mut director_degraded_this_turn = false;
    if characters.len() == 1 {
        // Single-character mode: use same header the old loop wrote
        let card_name = characters[0].1.core.name.as_str();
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
            characters[0].0,
            card_name,
            args.user,
            persona_name,
            window_turns,
            if window_turns == 1 { "" } else { "s" },
            note,
            QUIT_COMMAND,
        )
        .map_err(io_failed)?;
    } else {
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
            window_turns,
            if director_llm.is_some() {
                "llm"
            } else {
                "round-robin"
            },
            QUIT_COMMAND,
        )
        .map_err(io_failed)?;
    }

    let mut recorded = 0usize;
    //  占位符的三档计数（模型直接写对 / 兜底转录 / 保留纯文本）。
    //
    //  只走 stderr，**不进台词** —— 台词是角色说的话，统计不是。
    //  报告在退出时打一次，因为逐句打印会淹掉对话本身。
    let mut placeholder_tally = PlaceholderTally::default();
    let mut user_turn_count: usize = 0;
    //  M2: per-character silence counters for the self-write backstop. This
    // *replaces* the old global five-round / twenty-interaction rule rather than
    // sitting beside it: the global rule was the main path, and a backstop that
    // runs on a fixed cadence is not a backstop.
    let mut self_write_counter = crate::self_write_counter::SelfWriteCounter::with_threshold(
        settings.self_write_rounds as usize,
    );
    let mut participating: std::collections::HashSet<CharacterId> =
        std::collections::HashSet::new();
    //  debt-2 phase 1: who spoke in the round now ending. Distinct from
    // `participating`, which the dual-trigger block empties as soon as it
    // submits, and from `round_counted`, which answers "did anybody speak at
    // all". This one answers "which characters lived through *this* round", which
    // is what the cold-start counter is advanced by.
    let mut round_speakers: std::collections::HashSet<CharacterId> =
        std::collections::HashSet::new();
    // Flag to prevent the 5-round trigger from firing on every reply within
    // the same turn (regression: user_turn_count % 5 == 0 stays true for all
    // replies in turn 5, causing 4 write calls instead of 1).
    let mut recent_memory_ids: Vec<(String, usize)> = Vec::new();
    let cooldown_turns: usize = 5;
    let penalty_turns: usize = 20;
    // 2026-10-05: The extraction circuit breaker has been removed.
    //
    // It tracked two numbers: `failures` (consecutive failure count) and `skipped` (rounds already skipped),
    // intending to "skip the next 10 rounds after 3 failures". But `failures` only appears twice in the
    // entire file — read and passed by value, never incremented — so `failures >= MAX_CONSECUTIVE_FAILURES`
    // is always false, the entire branch never executed, `SKIP_TURNS_BEFORE_RETRY = 10` is a dead constant,
    // and the user-visible "…recalling (N consecutive extraction failures, M skipped)" was never printed.
    //
    // Why delete rather than fix: retry responsibility belongs solely to the queue
    // (`crates/dio_bg_queue/src/recovery.rs`: 500ms → 2^n → cap 300s, ±25%
    // jitter). Adding another failure strategy here would make two strategies compete.
    //
    // If this protection mechanism is ever restored: first confirm in production what the actual
    // phenomenon of "consecutive extraction failures" is — frequency? Related to model/quota? Does
    // skipping 10 rounds really help? That question can only be answered with real traffic; the answer

    //  Phase 4: Background job queue for state_llm + write_llm (SQLite-backed, FIFO, retry).
    //
    // BUG-3 fix: the chat process CONSUMES its own queue. A BgJobRunner thread
    // polls the same SQLite file this loop submits to, so write_llm passes and
    // state_llm evaluations actually run without any external worker binary.
    // The state LLM is moved into the runner — after this point the main loop
    // only submits jobs.
    let mut bg_queue: Option<dio_bg_queue::Queue> = None;
    let mut bg_runner: Option<crate::bg_jobs::BgJobRunner> = None;
    let has_state_worker = state_llm.is_some();

    //  debt-2 phase 10: the divergence watcher. Built once, from the
    // *configured* threshold, and restored from the store so a streak that
    // started before the last restart is still counting after it. Restoring
    // with `Settings::divergence_config()` rather than the default is what
    // makes the settings page's number the number the runtime uses — see
    // `DivergenceWatcher::restore`.
    let mut divergence_watcher = crate::divergence::DivergenceWatcher::restore(
        &repo,
        &resolved.session,
        settings.divergence_config(),
    );

    //  feat/worldview slice 4: the role-world round counter.
    //
    // Restored from the store rather than starting at zero, for the same
    // reason the divergence watcher is: a streak that began before the last
    // restart is still counting after it. Starting fresh would push every
    // character's first reading one restart later, every time.
    use dio_lorebook::roleworld::RoleWorldStore as _;
    //  The counter store trait, re-exported through the counter module. Named
    // here because the loop below calls two of its methods and a missing import
    // would read as "this store has no such method" rather than "this scope
    // cannot see it".
    use crate::role_world_counter::Interval as RoleWorldInterval;
    use crate::role_world_counter::RoleWorldCounterStore as _;
    use crate::role_world_inject;
    let mut role_world_counter = crate::role_world_counter::RoleWorldCounter::default();
    for (id, _, _, _) in &characters {
        if let Ok(Some(n)) = repo.load_role_world_count(&resolved.session, id) {
            role_world_counter.restore(id, n);
        }
    }
    // Who spoke this round, for the counter to advance. Separate from
    // `round_speakers` because that one is drained by the cold-start block
    // below and cannot be read twice.
    let mut role_world_speakers: Vec<CharacterId> = Vec::new();
    if writer.is_some() || state_llm.is_some() {
        //  One queue file per session (#53): this process works on
        //  `resolved.session`, so it opens that world's file. Other worlds'
        //  jobs are not filtered out of the results, they are not in this
        //  file at all.
        let queue_path =
            store::resolve_bg_queue_path_for(args.store.as_deref(), resolved.session.as_str()).ok();
        if let Some(path) = queue_path {
            //  The backoff is overridable so a test can exercise the retry
            // path without waiting out the real five minutes. `None` everywhere
            // in production leaves the queue's own default, which is the number
            // that protects a rate-limited provider.
            let mut queue_config = dio_bg_queue::QueueConfig {
                db_path: path.clone(),
                ..Default::default()
            };
            if let Some(base) = settings.queue_retry_base_delay {
                queue_config.base_delay = base;
            }
            if let Some(max) = settings.queue_retry_max_backoff {
                queue_config.max_backoff = max;
            }
            bg_queue = dio_bg_queue::Queue::open(queue_config).ok();
            // The runner owns the state LLM from here on (BUG-3: state jobs
            // must be consumed in-process, not by an external binary).
            bg_runner = Some(crate::bg_jobs::BgJobRunner::spawn_with_announcer(
                path,
                repo.clone(),
                writer.clone(),
                state_llm.take(),
                //  debt-2 phase 7: the long-term lane needs the cast on
                // disk. A library is already loaded here, and handing it over
                // costs a clone of a map of parsed cards.
                Some(library.clone()),
                std::time::Duration::from_millis(100),
                //  The one place the lanes learn their backoff. The runner used
                // to build each of its three queue handles from the default
                // config, so the overrides wired into `chat.rs` above reached
                // nothing that retries — see the note on the parameter.
                crate::bg_jobs::QueueBackoff {
                    base_delay: settings
                        .queue_retry_base_delay
                        .unwrap_or(dio_bg_queue::QueueConfig::default().base_delay),
                    max_backoff: settings
                        .queue_retry_max_backoff
                        .unwrap_or(dio_bg_queue::QueueConfig::default().max_backoff),
                    // 状态结算的独立重试间隔。QUEUE 的 base delay 归所有通道
                    // 共用；只有状态通道读这个字段，避免改它波及写入与长评。
                    state_base_delay: Some(settings.state_retry_base_delay),
                },
                //  #53 step 3: which world this process is talking to. The
                //  delegation thread must never drain it (its work is the
                //  lanes'), and it is the world whose quiet the drain measures.
                resolved.session.as_str().to_owned(),
                //  Stage 1d: the card generation lane. `Some` whenever the
                //  loop has settings; the lane itself refuses a job whose card
                //  role is unconfigured, so a caller with no card role simply
                //  never submits one.
                Some(settings.clone()),
                //  Where this loop's `@bg-job` lines go. The conversation's
                // thread owns the protocol writer; the lanes do not, so the
                // destination is handed over rather than assumed to be stdout.
                announcer,
            ));

            //  #81.3 重启结算：上一场重跑留下的「待定稿」标记，在这里兑现 ——
            //  runner 已经起来，提交的结算会被它消费。提交成功才清标记；
            //  失败留给下次重启再试。队列没开成（None）就留着标记不动。
            let marker = deferred_settlement_marker_path(&repo, &resolved.session);
            if let (Some(marker), Some(queue)) = (marker.filter(|p| p.exists()), bg_queue.as_mut())
            {
                match settle_deferred_on_startup(
                    &repo,
                    &resolved.session,
                    &characters,
                    settings.state_max_retries,
                    queue,
                ) {
                    Ok(true) => {
                        if let Err(e) = std::fs::remove_file(&marker) {
                            eprintln!("⚠ 待定稿标记删除失败：{e}");
                        }
                        if let Err(e) = repo.note_state_change(&resolved.session) {
                            eprintln!("⚠ 重置状态静默轮数失败：{e}");
                        }
                    }
                    Ok(false) => {}
                    Err(e) => {
                        eprintln!("⚠ 待定稿结算未能提交（下次重启再试）：{e}");
                    }
                }
            }
        }
    }

    //  M6: the id → name map for every user-visible string this loop prints.
    // Built once from the roster because the roster is the only place a name
    // lives, and rebuilt nowhere: a rename goes through the global card chain
    // and a new process, so a stale map here costs one process's worth of
    // display and a live rebuild would mean a re-read of the cast on every
    // line printed.
    let cast_names: std::collections::BTreeMap<CharacterId, String> = characters
        .iter()
        .map(|(id, card, ..)| (id.clone(), card.core.name.clone()))
        .collect();
    let name_resolver = crate::display::resolver_from(cast_names);

    //  slash 命令里角色位 / 玩家位的名字 → id（手打名字的兜底；前端候选
    //  选中时已写 id）。名字 + 别名，玩家也在内。
    let slash_names: Vec<slash::NameEntry> = std::iter::once(slash::NameEntry {
        id: args.user.to_string(),
        names: std::iter::once(persona_name.clone())
            .chain(persona.card.core.aliases.iter().cloned())
            .collect(),
    })
    .chain(characters.iter().map(|(id, card, ..)| {
        slash::NameEntry {
            id: id.to_string(),
            names: std::iter::once(card.core.name.clone())
                .chain(card.core.aliases.iter().cloned())
                .collect(),
        }
    }))
    .collect();

    //  本轮「已经声明、但还没挂到发言上」的图。
    //
    //  放在 loop 外：声明行与它对应的那句发言之间可能隔着别的行（甚至是别的
    //  命令），图要一直等到真正的发言出现。命令不消费它 —— 贴了图又敲 `/status`
    //  的人，图还应该挂在他接下来那句话上。
    let mut pending_attachments: Vec<dio_core::transcript::NewAttachment> = Vec::new();

    //  重启后提案可能仍占着这一回合。第一次回到等待输入时把它报出来，宿主才
    //  知道要暂停、要指路到提案面板；否则界面看起来能输入，而引擎每次都拒绝。
    //  放在 `@busy 0` 之后：宿主读线程此时已经接上，启动横幅那几行可能已经错过。
    let mut startup_announced = false;

    let leaving = 'outer: loop {
        crate::interrupt::arm();
        crate::round_cancel::clear();

        //  Back to waiting for the next line: whatever the last round did,
        //  it is over. Written here rather than at each round's end so a
        //  command, a failed round and a finished round all clear it the same
        //  way — there is no path out of the body that skips this line.
        writeln!(out, "{BUSY_OFF}").map_err(io_failed)?;
        if !startup_announced {
            startup_announced = true;
            let store = crate::card_pending::PendingStore::new(args.cards.as_str());
            if let Some(held) = crate::card_gate::active(&store, &resolved.session)
                .map_err(|e| AppError::Io(format!("cannot read card proposals: {e}")))?
            {
                writeln!(out, "{}", crate::card_gate::proposal_line(&held)).map_err(io_failed)?;
            }
        }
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
        let said_owned;
        let said = if said.starts_with('/') {
            match slash::resolve_names(said, &slash_names) {
                Ok(resolved) => {
                    said_owned = resolved;
                    said_owned.as_str()
                }
                Err(why) => {
                    //  `@note`：宿主只画协议行，裸文字行在界面上看不见。
                    writeln!(out, "@note {why}").map_err(io_failed)?;
                    continue;
                }
            }
        } else {
            said
        };

        //  车卡提案占住这一回合时，引擎不接受新输入。唯一的例外是宿主发来的
        //  恢复行（保存或拒绝）—— 它不是用户发言，不写用户行。提案的正本在
        //  `.pending/`，所以重启后也能判出「这一回合还停着」。
        let pending_store = crate::card_pending::PendingStore::new(args.cards.as_str());
        let held_before = crate::card_gate::active(&pending_store, &resolved.session)
            .map_err(|e| AppError::Io(format!("cannot read card proposals: {e}")))?;
        if held_before.is_some() && !said.starts_with(crate::card_gate::RESOLVE_PREFIX) {
            writeln!(out, "@note 角色卡提案待处理，保存或拒绝提案后恢复对话。")
                .map_err(io_failed)?;
            continue;
        }
        let known_proposals: std::collections::HashSet<String> =
            held_before.iter().map(|p| p.id.clone()).collect();

        //  附件声明：`\u{1}attach {json}`。不是发言 —— 不写库、不推进轮次，
        //  只是把图暂存到下一条用户发言上。解析失败只说一句并丢掉这一行：
        //  一张图挂错了比丢掉更糟（那会让模型看见一张用户没打算发的图）。
        if let Some(payload) = said.strip_prefix(ATTACH_PREFIX) {
            match serde_json::from_str::<AttachLine>(payload) {
                Ok(parsed) => match parsed.into_new_attachment() {
                    Ok(attachment) => pending_attachments.push(attachment),
                    Err(why) => {
                        writeln!(out, "附件未接受：{why}").map_err(io_failed)?;
                    }
                },
                Err(e) => {
                    writeln!(out, "附件声明无法解析：{e}").map_err(io_failed)?;
                }
            }
            continue;
        }

        if said == QUIT_COMMAND {
            break Leaving::Quit;
        }

        //  通知类命令（`/move` `/heal` …）：先告诉宿主「这一回合是命令」。它的
        //  回执是通知不是台词 —— 宿主据此把下面那些裸文字行画成通知小字，直到
        //  下一次 `@busy 0`（回到等待输入）为止。
        if let Some(name) = slash::notice_command(said) {
            writeln!(out, "@cmd {name}").map_err(io_failed)?;
        }

        // Command handling — single-character is a special case of multi-character, commands are uniformly available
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
                    pos.map(|p| {
                        let base = format!("{}:{}:{}", p.realm, p.zone, p.scene);
                        match &p.detail {
                            Some(d) => format!("{}:{}", base, d.as_str()),
                            None => base,
                        }
                    })
                    .unwrap_or_else(|| "未知".into()),
                    health
                        .map(|h| h.to_string())
                        .unwrap_or_else(|| "未知".into()),
                )
                .map_err(io_failed)?;
                //  随身关系：`/status` 是主人的视角（operator），当事双方之外
                //  的规矩管的是角色的提示词，不管主人。
                let bond = repo
                    .load_companion_state(&resolved.session, id)
                    .unwrap_or_default();
                let mut parts: Vec<String> = Vec::new();
                if let Some(u) = &bond.follow {
                    parts.push(format!("追随 {u}"));
                }
                if let Some(u) = &bond.reside {
                    parts.push(format!(
                        "寄宿于 {u}（{}）",
                        if bond.manifested {
                            "已现身"
                        } else {
                            "未现身"
                        }
                    ));
                }
                if bond.may_leave {
                    parts.push("可自行离开".into());
                }
                if bond.may_manifest {
                    parts.push("可自行现身".into());
                }
                if !parts.is_empty() {
                    writeln!(out, "    随身：{}", parts.join(" · ")).map_err(io_failed)?;
                }
            }
            continue;
        }

        //  追随 / 寄宿 / 现身 / 可自行开关。解析在 `slash::parse_companion`，
        //  落库在 `companion::apply_command`，与设置页走同一个函数。
        if let Some(parsed) = slash::parse_companion(said) {
            match parsed {
                Err(e) => {
                    writeln!(out, "{}", e.message()).map_err(io_failed)?;
                }
                Ok(command) => {
                    let roster_rows = repo
                        .all_character_states(&resolved.session)
                        .map_err(|e| AppError::Turn(format!("cannot read the roster: {e}")))?;
                    match crate::companion::apply_command(
                        &repo,
                        &resolved.session,
                        &command,
                        &roster_rows,
                    ) {
                        Ok(lines) => {
                            for line in lines {
                                writeln!(out, "{line}").map_err(io_failed)?;
                            }
                            let _ = repo.note_state_change(&resolved.session);
                            for (id, pos) in sync_companions(&repo, &resolved.session, &mut kernel)
                            {
                                writeln!(out, "→ {id} 跟到了 {}", pos.scene_path())
                                    .map_err(io_failed)?;
                            }
                        }
                        Err(why) => {
                            writeln!(out, "@note ⚠ {why}").map_err(io_failed)?;
                        }
                    }
                }
            }
            continue;
        }

        if let Some(rest) = said.strip_prefix("/move ") {
            let move_args = match slash::parse_move(rest) {
                Ok(a) => a,
                Err(CmdError::Usage(_)) | Err(CmdError::BadValue(_)) => {
                    writeln!(out, "{}", slash::parse_move(rest).unwrap_err().message())
                        .map_err(io_failed)?;
                    continue;
                }
            };
            let target = &move_args.target;
            let pos = move_args.position;
            //  user 与角色同构（#72）：user 也能被移动。它没绑进
            //  kernel（绑定会牵动轮转/结算的候选面），下面的落库对
            //  它走纯仓库路径。
            if !kernel.is_bound(target) && *target != args.user {
                writeln!(out, "@note ⚠ 角色 {target} 不在当前会话中").map_err(io_failed)?;
                continue;
            }
            //  user 没绑进 kernel（绑定会牵动轮转/结算的候选面），
            //  user 的移动走纯仓库路径；健康恒为 Normal —— user 不
            //  参与健康结算。
            let bound = kernel.is_bound(target);
            if bound {
                kernel
                    .set_position(target, pos.clone())
                    .map_err(|e| AppError::Turn(format!("cannot move {target}: {e}")))?;
            }
            // Persist to DB, otherwise position is lost after restart
            repo.save_character_state(
                &resolved.session,
                target,
                Some(&pos),
                if bound {
                    None
                } else {
                    Some(dio_core::session::position::HealthStatus::Normal)
                },
            )
            .map_err(|e| AppError::Turn(format!("cannot persist move: {e}")))?;
            let health = if bound {
                kernel.health(target).unwrap_or(HealthStatus::Normal)
            } else {
                HealthStatus::Normal
            };
            //  Stamp the move with the transcript's own "now". Without it the
            //  row says `at_seq = 0`, which is the value a character that was
            //  here since the first line also has — and the perspective filter
            //  cannot tell "walked in at round 12" from "was always here".
            let at_seq = repo.latest_turn_seq(&resolved.session).unwrap_or(0);
            repo.append_state_history_at(
                &resolved.session,
                target,
                health,
                &pos,
                "手动 /move",
                at_seq,
            )
            .map_err(|e| AppError::Turn(format!("cannot record move history: {e}")))?;
            let _ = repo.note_state_change(&resolved.session);
            writeln!(out, "→ {target} 移动成功").map_err(io_failed)?;
            //  挪的是玩家（或者把追随者挪走了）：追随者立刻跟上 / 被拉回。
            for (id, pos) in sync_companions(&repo, &resolved.session, &mut kernel) {
                writeln!(out, "→ {id} 跟到了 {}", pos.scene_path()).map_err(io_failed)?;
            }
            continue;
        }

        if let Some(rest) = said.strip_prefix("/heal ") {
            let heal_args = match slash::HealArgs::parse(rest) {
                Ok(a) => a,
                Err(e) => {
                    writeln!(out, "{}", e.message()).map_err(io_failed)?;
                    continue;
                }
            };
            let target = &heal_args.target;
            let health = heal_args.health;
            if !kernel.is_bound(target) {
                writeln!(out, "@note ⚠ 角色 {target} 不在当前会话中").map_err(io_failed)?;
                continue;
            }
            kernel
                .set_health(target, health)
                .map_err(|e| AppError::Turn(format!("cannot heal {target}: {e}")))?;
            // Persist to DB
            repo.save_character_state(&resolved.session, target, None, Some(health))
                .map_err(|e| AppError::Turn(format!("cannot persist heal: {e}")))?;
            if let Ok(pos) = kernel.position(target) {
                //  A heal does not move anybody, but the row it writes is the
                //  one a later reader will read the position from — so it
                //  carries the seq like any other. `0` here would claim the
                //  change happened before the story started.
                let at_seq = repo.latest_turn_seq(&resolved.session).unwrap_or(0);
                repo.append_state_history_at(
                    &resolved.session,
                    target,
                    health,
                    &pos,
                    "手动 /heal",
                    at_seq,
                )
                .map_err(|e| AppError::Turn(format!("cannot record heal history: {e}")))?;
                let _ = repo.note_state_change(&resolved.session);
            }
            // Sync director rotation: non-communicative characters removed, communicative characters added back
            if dio_core::session::position::is_communicative(health) {
                director.add_character(target.clone());
            } else {
                director.remove_character(target);
            }
            writeln!(out, "→ {target} 状态已更新为 {health}").map_err(io_failed)?;
            continue;
        }

        // /set: 手动改状态 + 可选括号对话注入。解析收进 slash，副作用原地。
        if said == "/set" {
            writeln!(out, "用法: /set <角色ID> <状态> （可选对话文本）").map_err(io_failed)?;
            writeln!(out, "示例: /set char_00000101 injured （一刀捅向他）").map_err(io_failed)?;
            writeln!(out, "提示: 用 /status 查看角色 ID").map_err(io_failed)?;
            continue;
        }
        if let Some(rest) = said.strip_prefix("/set ") {
            let set_args = match slash::SetArgs::parse(rest) {
                Ok(a) => a,
                Err(e) => {
                    writeln!(out, "{}", e.message()).map_err(io_failed)?;
                    continue;
                }
            };
            let target_id_str = &set_args.target_id;
            let health = set_args.health;
            let inject_text = set_args.inject.clone();

            // Find character: must use ID
            if let Ok(target) = CharacterId::try_new(target_id_str) {
                // Check if character exists
                let found = characters.iter().any(|(id, _, _, _)| id == &target);
                if found {
                    // Modify status
                    kernel.set_health(&target, health).map_err(|e| {
                        AppError::Turn(format!("cannot set health for {target}: {e}"))
                    })?;

                    // Persist to DB
                    if let Err(e) =
                        repo.save_character_state(&resolved.session, &target, None, Some(health))
                    {
                        eprintln!("⚠ 无法持久化状态到数据库: {e}");
                    }
                    if let Ok(pos) = kernel.position(&target) {
                        let at_seq = repo.latest_turn_seq(&resolved.session).unwrap_or(0);
                        if let Err(e) = repo.append_state_history_at(
                            &resolved.session,
                            &target,
                            health,
                            &pos,
                            "手动 /set",
                            at_seq,
                        ) {
                            eprintln!("⚠ 无法记录状态历史: {e}");
                        }
                        let _ = repo.note_state_change(&resolved.session);
                    }

                    // Sync director rotation
                    if dio_core::session::position::is_communicative(health) {
                        director.add_character(target.clone());
                    } else {
                        director.remove_character(&target);
                    }

                    writeln!(out, "→ {} 状态已更新为 {}", target_id_str, health)
                        .map_err(io_failed)?;

                    // If there is injected text, send it as user input to the Chat LLM
                    if let Some(inject) = inject_text {
                        writeln!(out, "（注入对话: {}）", inject).map_err(io_failed)?;
                    }
                } else {
                    writeln!(out, "@note ⚠ 角色 {} 不在当前会话中", target_id_str)
                        .map_err(io_failed)?;
                }
            } else {
                writeln!(out, "@note ⚠ 无效的角色 ID (格式: char_00000001)").map_err(io_failed)?;
            }
            continue;
        }

        // Map change approval command — single-character is a special case of multi-character, commands are uniformly available
        //  The map's approval commands, under one name.
        //
        //  `/map pending`, `/map approve <id>`, `/map reject <id>` and
        //  `/map edit <id> <界/域/场>`. The old `/approve` / `/reject` /
        //  `/pending` still work — they are the same commands, and a user who
        //  learned the old ones should not have to relearn them — but the
        //  map's commands are gathered under one word because there are now
        //  two kinds of thing to approve (a world-map proposal and a
        //  character's request to move), and `/approve` alone no longer says
        //  which.
        if said == "/map" || said == "/map pending" {
            let pending = repo
                .list_pending_map_changes(resolved.session.as_str())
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
                    //  A move request names a character and a place; a map
                    //  proposal names a place and nobody. They are told apart
                    //  by `kind`, and the list says which is which — a line
                    //  that read the same for both would leave the user
                    //  approving a move without knowing whose it was.
                    if p.kind == "move" {
                        writeln!(
                            out,
                            "  #{} [{}] {} 要去 {}（角色 {}；原因：{}）",
                            p.id,
                            layer_name,
                            p.requested_by,
                            p.name,
                            p.requested_by,
                            if p.reason.is_empty() {
                                "—"
                            } else {
                                &p.reason
                            }
                        )
                        .map_err(io_failed)?;
                    } else {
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
                }
                writeln!(
                    out,
                    "  /map approve <id>  批准  |  /map reject <id>  驳回  |  /map edit <id> <界/域/场>  |  /map add <段>[/<段>...]"
                )
                .map_err(io_failed)?;
            }
            continue;
        }

        //  /map edit <id> <realm>/<zone>/<scene>[/<detail>]
        //
        //  The whole path, because a proposal to stand in a place that does
        //  not exist is not right in one of its parts — it is right or wrong
        //  as a path. Editing one segment of it and leaving the others alone
        //  would produce a path nobody proposed.
        if let Some(rest) = said.strip_prefix("/map edit ") {
            // 解析 <id> + <界/域/场>[/<详情>] 收进 slash；副作用（登记新提案/驳回旧项）原地。
            let mut parts = rest.splitn(2, ' ');
            let id: i64 = match parts.next().unwrap_or("").trim().parse() {
                Ok(n) => n,
                Err(_) => {
                    writeln!(
                        out,
                        "{}",
                        slash::CmdError::BadValue("无效的 ID（需要数字）".into()).message()
                    )
                    .map_err(io_failed)?;
                    continue;
                }
            };
            let path = parts.next().unwrap_or("").trim();
            let segments: Vec<String> = path.split('/').map(|seg| seg.trim().to_string()).collect();
            if segments.len() < 3 || segments.len() > 4 || segments.iter().any(|s| s.is_empty()) {
                writeln!(
                    out,
                    "{}",
                    slash::CmdError::Usage("/map edit <id> <界/域/场>[/<详情>]").message()
                )
                .map_err(io_failed)?;
                continue;
            }
            let (realm, zone, scene) = (
                segments[0].as_str(),
                segments[1].as_str(),
                segments[2].as_str(),
            );
            let pending = repo
                .list_pending_map_changes(resolved.session.as_str())
                .map_err(|e| AppError::Turn(format!("无法读取待审批列表: {e}")))?;
            let Some(target) = pending.iter().find(|p| p.id == id).cloned() else {
                writeln!(out, "@note ⚠ 没有待审批项 #{id}").map_err(io_failed)?;
                continue;
            };
            //  The edit is written as a **new** proposal for the same layer:
            //  the queue is append-only, so replacing a row in place would
            //  lose the fact that the user changed their mind. The old row is
            //  rejected and the new one carries the reason.
            let edited_path = format!("{realm}/{zone}/{scene}");
            let new_id = repo
                .add_pending_map_change(
                    resolved.session.as_str(),
                    target.layer,
                    "add",
                    Some(target.parent_id.as_str()),
                    &edited_path,
                    Some(&format!("由 {} 改来", target.name)),
                    &target.kind,
                    &target.requested_by,
                )
                .map_err(|e| AppError::Turn(format!("无法登记编辑: {e}")))?;
            repo.reject_pending_change(resolved.session.as_str(), id)
                .map_err(|e| AppError::Turn(format!("无法驳回原项: {e}")))?;
            writeln!(
                out,
                "✓ 已将 #{} 改为 #{}（{realm}/{zone}/{scene}）",
                id, new_id
            )
            .map_err(io_failed)?;
            writeln!(out, "  → 批准 #{} 后才会落地", new_id).map_err(io_failed)?;
            continue;
        }

        //  /map add <段>[/<段>...]
        //
        //  写进地图一条路径。地图本来就是建节点用的，缺哪层就建哪层 —— 空世界
        //  也能一条命令从零补齐。
        //
        //  # 输入按「右边对齐到第 4 级」解释
        //
        //  段数决定输入占最深的几级，左边缺的层用**用户当前所在位置**补：
        //  用户在 人间/长安/杂货铺/后院 时，
        //    长安            → 人间/长安/杂货铺/长安
        //    人间/长安        → 人间/长安/人间/长安
        //    人间/长安/长乐坊  → 人间/人间/长安/长乐坊
        //    界/域/场/处      → 原样写入，不看用户位置
        //  用户没有立足之地、或位置不满所需层数时报错，并指出缺哪几级 —— 那时只有
        //  写满四段才能确定挂在哪。
        if said == "/map add" {
            writeln!(
                out,
                "用法：/map add <段>[/<段>...]（1–4 段，靠右对齐到第 4 级）"
            )
            .map_err(io_failed)?;
            writeln!(out, "左边缺的层用你当前所在位置补；写满四段则原样写入。")
                .map_err(io_failed)?;
            continue;
        }
        if let Some(rest) = said.strip_prefix("/map add ") {
            let names: Vec<&str> = rest.split('/').map(str::trim).collect();
            if names.is_empty() || names.iter().any(|name| name.is_empty()) || names.len() > 4 {
                writeln!(
                    out,
                    "用法：/map add <段>[/<段>...]（1–4 段，靠右对齐到第 4 级）"
                )
                .map_err(io_failed)?;
                continue;
            }

            let need = 4 - names.len();
            let mut full: Vec<String> = Vec::new();
            if need > 0 {
                let position = repo
                    .load_character_state(&resolved.session, &args.user)
                    .map_err(|e| AppError::Turn(format!("cannot read the user's state: {e}")))?
                    .map(|(_, position)| position);
                let Some(position) = position else {
                    writeln!(
                        out,
                        "用户还没有位置，补不出「{}」前面的 {need} 级。请写满四级：/map add 界/域/场/处",
                        names.join("/")
                    )
                    .map_err(io_failed)?;
                    continue;
                };
                // Display 是 realm/zone/scene[/detail]，空的层会留成空串。
                let shown = position.to_string();
                let parts: Vec<&str> = shown.split('/').map(str::trim).collect();
                let missing: Vec<String> = (0..need)
                    .filter(|index| parts.get(*index).map_or(true, |part| part.is_empty()))
                    .map(|index| format!("第 {} 级", index + 1))
                    .collect();
                if !missing.is_empty() {
                    writeln!(
                        out,
                        "缺少{}：用户当前只站在 {shown}，补不出「{}」前面的 {need} 级。请写满四级：/map add 界/域/场/处",
                        missing.join("、"),
                        names.join("/")
                    )
                    .map_err(io_failed)?;
                    continue;
                }
                full.extend(parts[..need].iter().map(|part| (*part).to_string()));
            }
            full.extend(names.iter().map(|name| (*name).to_string()));

            let segments: Vec<&str> = full.iter().map(|name| name.as_str()).collect();
            match repo.ensure_map_path(resolved.session.as_str(), &segments, "manual") {
                Ok(ids) => {
                    // 按**实际节点名**回报（界可能叫世界名，跟输入的第 1 段不同）。
                    let mut written = Vec::new();
                    for id in &ids {
                        if let Ok(Some(node)) = repo.load_map_state(resolved.session.as_str(), id) {
                            written.push(node.name);
                        }
                    }
                    writeln!(out, "✓ 已写入地图：{}", written.join("/")).map_err(io_failed)?;
                }
                Err(e) => {
                    writeln!(out, "写入地图失败：{e}").map_err(io_failed)?;
                }
            }
            continue;
        }

        //  /map approve <id>
        //
        //  A move request is not only a node to create: the character asked to
        //  stand there, so approving it also puts them there. A map proposal
        //  with nobody attached creates the node and stops there.
        if let Some(rest) = said.strip_prefix("/map approve ") {
            let id: i64 = match rest.trim().parse() {
                Ok(n) => n,
                Err(_) => {
                    writeln!(
                        out,
                        "{}",
                        slash::CmdError::BadValue("无效的 ID（需要数字）".into()).message()
                    )
                    .map_err(io_failed)?;
                    continue;
                }
            };
            let pending = repo
                .list_pending_map_changes(resolved.session.as_str())
                .map_err(|e| AppError::Turn(format!("无法读取待审批列表: {e}")))?;
            let Some(target) = pending.iter().find(|p| p.id == id).cloned() else {
                writeln!(out, "@note ⚠ 没有待审批项 #{id}").map_err(io_failed)?;
                continue;
            };
            if target.kind == "move" {
                //  The row carries the whole path the character named, and
                //  the character who named it. The place goes on the map
                //  first, and the character goes there second — the order is
                //  in `map_moves`, so the desktop app's button does the same
                //  thing this command does.
                let outcome = crate::map_moves::approve_move(
                    &repo,
                    resolved.session.as_str(),
                    id,
                    &target.name,
                    &target.requested_by,
                )
                .map_err(|e| AppError::Turn(format!("无法创建地图节点: {e}")))?;
                repo.reject_pending_change(resolved.session.as_str(), id)
                    .map_err(|e| AppError::Turn(format!("无法清理待审批项: {e}")))?;
                match outcome {
                    crate::map_moves::MoveOutcome::Moved {
                        scene_id,
                        character,
                        position,
                    } => {
                        writeln!(out, "✓ 已批准移动请求 #{}（{}）", id, target.name)
                            .map_err(io_failed)?;
                        if let Ok(Some(state)) =
                            repo.load_map_state(resolved.session.as_str(), &scene_id)
                        {
                            writeln!(out, "  → 已创建 scene【{}】", state.name)
                                .map_err(io_failed)?;
                        }
                        //  The place exists; now the character goes into it.
                        let mover = CharacterId::try_new(character.as_str())
                            .map_err(|e| AppError::Turn(format!("无效的角色 ID: {e}")))?;
                        match kernel.set_position(&mover, position.clone()) {
                            Ok(()) => {
                                if let Ok(health) = kernel.health(&mover) {
                                    let reason = format!("主人批准了移动请求 #{id}");
                                    if let Err(e) = crate::map_moves::persist_position(
                                        &repo,
                                        &resolved.session,
                                        &mover,
                                        &position,
                                        health,
                                        &reason,
                                    ) {
                                        eprintln!("⚠ cannot record the approved move: {e}");
                                    }
                                }
                                writeln!(out, "  → {} 已移动到 {}", mover, position)
                                    .map_err(io_failed)?;
                            }
                            Err(e) => {
                                writeln!(out, "  → 移动未生效：{e}").map_err(io_failed)?;
                            }
                        }
                    }
                    crate::map_moves::MoveOutcome::NotMoved { reason } => {
                        writeln!(out, "✓ 已批准移动请求 #{}（{}）", id, target.name)
                            .map_err(io_failed)?;
                        let why = match reason {
                            crate::map_moves::NotMovedReason::Rejected => "已驳回",
                            crate::map_moves::NotMovedReason::NoSuchCharacter => {
                                "提出请求的角色不在当前会话中，未移动"
                            }
                            crate::map_moves::NotMovedReason::UnreadablePath => {
                                "路径无法解析，未移动"
                            }
                            crate::map_moves::NotMovedReason::StoreFailed(e) => {
                                writeln!(out, "  → 写入失败：{e}").map_err(io_failed)?;
                                "写入失败"
                            }
                        };
                        writeln!(out, "  → {why}").map_err(io_failed)?;
                    }
                }
            } else {
                repo.approve_pending_change(resolved.session.as_str(), id)
                    .map_err(|e| AppError::Turn(format!("无法批准: {e}")))?;
                writeln!(out, "✓ 已批准地图变更 #{}", id).map_err(io_failed)?;
                let new_id = format!("map_{:08}", id);
                if let Ok(Some(state)) = repo.load_map_state(resolved.session.as_str(), &new_id) {
                    let layer_name = match state.layer {
                        1 => "realm",
                        2 => "zone",
                        3 => "scene",
                        _ => "?",
                    };
                    writeln!(out, "  → 已创建 {}【{}】", layer_name, state.name)
                        .map_err(io_failed)?;
                }
            }
            continue;
        }

        //  /map reject <id>
        if let Some(rest) = said.strip_prefix("/map reject ") {
            let id: i64 = match rest.trim().parse() {
                Ok(n) => n,
                Err(_) => {
                    writeln!(
                        out,
                        "{}",
                        slash::CmdError::BadValue("无效的 ID（需要数字）".into()).message()
                    )
                    .map_err(io_failed)?;
                    continue;
                }
            };
            repo.reject_pending_change(resolved.session.as_str(), id)
                .map_err(|e| AppError::Turn(format!("无法驳回: {e}")))?;
            writeln!(out, "✗ 已驳回地图变更 #{}", id).map_err(io_failed)?;
            continue;
        }

        // 跨角色状态提议的审核命令。
        //  `/state pending` 列出；`/state approve <id> [新值]` 允许（可改值）；
        //  `/state reject <id>` 拒绝。允许时直接用提议带的 after 值落地，
        //  不经过 StateLLM —— 这是主人裁决，模型只负责提议。
        if said == "/state" || said == "/state pending" {
            let pending = repo
                .list_pending_state_changes(resolved.session.as_str())
                .map_err(|e| AppError::Turn(format!("无法读取待审核提议: {e}")))?;
            if pending.is_empty() {
                writeln!(out, "（没有待审核的状态提议）").map_err(io_failed)?;
            } else {
                writeln!(out, "━━━ 待审核状态提议 ━━━").map_err(io_failed)?;
                for q in &pending {
                    writeln!(
                        out,
                        "#{} {} → {} / {}：{} → {}（提议人 {}）",
                        q.id,
                        q.proposed_by,
                        q.target_id,
                        q.field,
                        q.before_value,
                        q.after_value,
                        q.reason
                    )
                    .map_err(io_failed)?;
                }
            }
            continue;
        }
        if let Some(rest) = said.strip_prefix("/state approve ") {
            let mut parts = rest.splitn(2, ' ');
            let id = crate::slash::parse_id(parts.next().unwrap_or(""))
                .map_err(|e| AppError::Turn(format!("无效的提议编号：{}", e.message())))?;
            let edited = parts.next().map(str::trim).filter(|s| !s.is_empty());
            let pending = repo
                .list_pending_state_changes(resolved.session.as_str())
                .map_err(|e| AppError::Turn(format!("无法读取待审核提议: {e}")))?;
            let Some(q) = pending.into_iter().find(|x| x.id == id) else {
                writeln!(out, "（没有编号 {} 的提议）", id).map_err(io_failed)?;
                continue;
            };
            let after = edited.unwrap_or(&q.after_value).to_string();
            let target = dio_core::session::CharacterId::new(&q.target_id);
            let reason = format!("主人批准状态提议 #{}：{}", q.id, q.reason);
            let at_seq = repo.latest_turn_seq(&resolved.session).unwrap_or(0);
            //  提议获批：这次写入的来源是提这条提议的那句回复（契约 §5.2）。
            //  那句回复已经删了（撤回开关关着时提议会留在列表里）：主人照样能批，这次
            //  写入不再挂来源，否则写闸会拒绝它（契约 §5.12）。
            let proposal_turn: Vec<String> = [q.source_turn.clone()]
                .into_iter()
                .filter(|t| {
                    !t.is_empty()
                        && repo
                            .dead_source_turns(std::slice::from_ref(t))
                            .map_or(true, |dead| dead.is_empty())
                })
                .collect();
            let approved_by =
                dio_store::StateSource::new(dio_store::StateActor::Approved, proposal_turn);
            match q.field.as_str() {
                "health" => {
                    let health = crate::chat_tools::parse_health_status(&after)
                        .ok_or_else(|| AppError::Turn(format!("无效健康值：{after}")))?;
                    kernel
                        .set_health(&target, health)
                        .map_err(|e| AppError::Turn(format!("无法设置健康：{e}")))?;
                    repo.save_character_state_by(
                        &resolved.session,
                        &target,
                        None,
                        Some(health),
                        &approved_by,
                    )
                    .map_err(|e| AppError::Turn(format!("无法保存健康：{e}")))?;
                    if let Ok(pos) = kernel.position(&target) {
                        repo.append_state_history_at(
                            &resolved.session,
                            &target,
                            health,
                            &pos,
                            &reason,
                            at_seq,
                        )
                        .map_err(|e| AppError::Turn(format!("无法记录状态历史：{e}")))?;
                    }
                    if dio_core::session::position::is_communicative(health) {
                        director.add_character(target.clone());
                    } else {
                        director.remove_character(&target);
                    }
                }
                "position" => {
                    let parts: Vec<&str> = after.split('/').collect();
                    if parts.len() < 3 || parts.iter().take(3).any(|p| p.trim().is_empty()) {
                        writeln!(out, "（位置须写成 界/域/场 或 界/域/场/处）")
                            .map_err(io_failed)?;
                        continue;
                    }
                    let mut pos = CharacterPosition::new(parts[0], parts[1], parts[2]);
                    if parts.len() == 4 {
                        pos = pos.with_detail(parts[3]);
                    }
                    kernel
                        .set_position(&target, pos.clone())
                        .map_err(|e| AppError::Turn(format!("无法移动：{e}")))?;
                    repo.save_character_state_by(
                        &resolved.session,
                        &target,
                        Some(&pos),
                        None,
                        &approved_by,
                    )
                    .map_err(|e| AppError::Turn(format!("无法保存位置：{e}")))?;
                    let health = kernel
                        .health(&target)
                        .unwrap_or(dio_core::session::position::HealthStatus::Normal);
                    repo.append_state_history_at(
                        &resolved.session,
                        &target,
                        health,
                        &pos,
                        &reason,
                        at_seq,
                    )
                    .map_err(|e| AppError::Turn(format!("无法记录位置历史：{e}")))?;
                }
                _ => {
                    writeln!(out, "（不支持的提议字段）").map_err(io_failed)?;
                    continue;
                }
            }
            let _ = repo.note_state_change(&resolved.session);
            //  清掉提议与落地同来源：删掉那句回复，落地与「已处理」一起撤回（v49）。
            repo.reject_pending_state_change_by(resolved.session.as_str(), id, &approved_by)
                .map_err(|e| AppError::Turn(format!("无法清除提议：{e}")))?;
            writeln!(out, "✓ 已批准状态提议 #{}", id).map_err(io_failed)?;
            continue;
        }
        // 交由状态模型重新审理：把提议作为 claim 写进 job payload，
        // 由 god's-eye 判定对照对话证据后决定是否落地。
        if let Some(rest) = said.strip_prefix("/state review ") {
            let id = crate::slash::parse_id(rest.trim())
                .map_err(|e| AppError::Turn(format!("无效的提议编号：{}", e.message())))?;
            let pending = repo
                .list_pending_state_changes(resolved.session.as_str())
                .map_err(|e| AppError::Turn(format!("无法读取待审核提议: {e}")))?;
            let Some(q) = pending.into_iter().find(|x| x.id == id) else {
                writeln!(out, "（没有编号 {} 的提议）", id).map_err(io_failed)?;
                continue;
            };
            let proposal = crate::state_llm::StateProposal {
                target: q.target_id.clone(),
                status: q.after_value.clone(),
                reason: q.reason.clone(),
                field: q.field.clone(),
            };
            let transcript = current_turns(&repo, &resolved.session).unwrap_or_default();
            let mut payload = state_settlement_payload(&resolved.session, &characters, &transcript);
            payload["proposal"] =
                serde_json::to_value(&proposal).unwrap_or(serde_json::Value::Null);
            match bg_queue.as_mut() {
                Some(queue) => {
                    if let Err(e) = queue.submit(
                        dio_bg_queue::JobKind::StateLlm,
                        payload,
                        Some(settings.state_max_retries),
                    ) {
                        writeln!(out, "（提交状态模型审理失败：{e}）").map_err(io_failed)?;
                        continue;
                    }
                    let _ = repo.note_state_change(&resolved.session);
                    repo.reject_pending_state_change(resolved.session.as_str(), id)
                        .map_err(|e| AppError::Turn(format!("无法清除提议：{e}")))?;
                    writeln!(out, "✓ 已交由状态模型审理提议 #{}", id).map_err(io_failed)?;
                }
                None => {
                    writeln!(out, "（本会话没有状态模型队列，无法审理）").map_err(io_failed)?;
                }
            }
            continue;
        }
        if let Some(rest) = said.strip_prefix("/state reject ") {
            let id = crate::slash::parse_id(rest.trim())
                .map_err(|e| AppError::Turn(format!("无效的提议编号：{}", e.message())))?;
            repo.reject_pending_state_change(resolved.session.as_str(), id)
                .map_err(|e| AppError::Turn(format!("无法驳回提议：{e}")))?;
            writeln!(out, "✗ 已驳回状态提议 #{}", id).map_err(io_failed)?;
            continue;
        }

        if said == "/pending" {
            let pending = repo
                .list_pending_map_changes(resolved.session.as_str())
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
                .list_pending_map_changes(resolved.session.as_str())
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
                    writeln!(
                        out,
                        "{}",
                        slash::CmdError::BadValue("无效的 ID（需要数字）".into()).message()
                    )
                    .map_err(io_failed)?;
                    continue;
                }
            };
            repo.approve_pending_change(resolved.session.as_str(), id)
                .map_err(|e| AppError::Turn(format!("无法批准: {e}")))?;
            writeln!(out, "✓ 已批准地图变更 #{}", id).map_err(io_failed)?;
            let new_id = format!("map_{:08}", id);
            if let Ok(Some(state)) = repo.load_map_state(resolved.session.as_str(), &new_id) {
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
                .list_pending_map_changes(resolved.session.as_str())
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
                    writeln!(
                        out,
                        "{}",
                        slash::CmdError::BadValue("无效的 ID（需要数字）".into()).message()
                    )
                    .map_err(io_failed)?;
                    continue;
                }
            };
            repo.reject_pending_change(resolved.session.as_str(), id)
                .map_err(|e| AppError::Turn(format!("无法驳回: {e}")))?;
            writeln!(out, "✗ 已驳回地图变更 #{}", id).map_err(io_failed)?;
            continue;
        }

        //  /as <character-id> <line> — a user-authored character turn.
        //
        // The user writes a character's line, no model involved. It counts: a
        // character produced valid output, so the character owes a round and
        // the exchange owes a user round. The author differs; the event does
        // not. This is the manual half of what the model's half does — useful
        // for pulling a character back from OOC, and for playing one directly.
        //
        //  The character id is REQUIRED even when one character is on stage.
        // There is no "assume the only one" form: that guess has to stay
        // correct as casts grow to two, three, more, and a guess that silently
        // succeeds is worse than one that refuses. One form, always explicit.
        //
        //  It counts, and it counts through the same sites the model's reply
        // does. A manual turn that reaches the store but not the counters reads
        // perfectly and times nothing — that character would never form a
        // reading, and nothing would throw.

        //  The round a `/retry` or `/edit` redid, and the text it now holds.
        //
        //  Both commands end in the **same** place: the round is rewritten and
        //  then spoken again, right away — the characters answer the
        //  rewritten line without the user having to say anything else.
        //
        //  The rewritten line is already on disk (that is what the atomic
        //  redo wrote), so the turn that follows does not write it again; it
        //  only drives the round. `None` means "an ordinary turn": the user's
        //  line is written and answered as usual.
        let mut redone: Option<(String, TurnId)> = None;
        //  这一轮是不是在**重答**一句旧话（`/retry`、`/edit`、`/continue`）。
        //  是的话，谁听得见按此刻的站位判，见 [`can_answer_line`]。提案恢复行
        //  不算：它接的是同一刻还没答完的那一轮。
        let mut rejudge_now = false;
        //  `/as` 代演之后接话（设置 · 通用）：刚被代演的角色与那句台词。
        //
        //  有值时这一轮仍挂在上一句用户话上（计数、未答标记照旧），但**不重答
        //  那句话**：它留在上下文里原来的位置，本轮的「当前输入」换成代演那句
        //  的接话提示。以前走 `/continue` 同一条路，把旧的用户话从上下文里拿出来
        //  放到最后当输入 —— 代演之后的角色于是去回答一句已经答过的话（加百列
        //  用米迦勒的口气回「我可以摸摸吗」）。
        let mut after_as: Option<CharacterId> = None;

        //  提案恢复后的两个调度指令。都只活这一回合：
        //  `forced_speaker` 用于保存导演提案后由新角色答这一回合；
        //  `director_retry` 用于拒绝导演提案后把导演再叫起来，换一套提示词、
        //  从在场的人里选，并且不再给它创建角色的工具。
        let mut forced_speaker: Option<CharacterId> = None;
        let mut director_retry = false;
        //  导演本回合还能不能提「加人」。owner 定：一个用户回合只有一次；提过就收走，
        //  被拒之后重新选人时也不给回来 —— 否则「这一场缺人」会变成绕过选人的后门。
        let mut card_request_available = settings.card_tool_enabled;

        //  宿主在提案保存 / 拒绝之后发来的恢复行。它不是用户发言：复用那条还没
        //  被回答的用户行（`redone`），不写新行、不新增用户回合。
        if let Some(resolve) = crate::card_gate::Resolve::from_line(said) {
            // 命令先改提案文件、再发恢复行，所以到这里提案已经不在 `.pending/` 了。
            // 只剩另一张提案占着时才拒绝恢复 —— 那说明这一回合还没等到它的结论。
            match crate::card_gate::active(&pending_store, &resolved.session)
                .map_err(|e| AppError::Io(format!("cannot read card proposals: {e}")))?
            {
                None => {
                    let round = match latest_round(&repo, &resolved.session)
                        .map_err(|e| AppError::Memory(format!("cannot read the last round: {e}")))?
                    {
                        RoundLookup::Found(round) => round,
                        RoundLookup::Empty | RoundLookup::Refused(_) => {
                            writeln!(out, "@note 没有等待回答的回合，提案恢复未生效。")
                                .map_err(io_failed)?;
                            continue;
                        }
                    };
                    let Some(user_turn_id) = round.user_turn_id.as_ref() else {
                        writeln!(out, "@note 没有等待回答的用户发言，提案恢复未生效。")
                            .map_err(io_failed)?;
                        continue;
                    };
                    let body = repo
                        .turn(&TurnId::new(user_turn_id))
                        .map_err(|e| AppError::Memory(format!("cannot read what you said: {e}")))?
                        .body;
                    writeln!(out).map_err(io_failed)?;
                    writeln!(out, "{BUSY_ON}").map_err(io_failed)?;
                    redone = Some((body, TurnId::new(user_turn_id)));
                    //  提案把这一回合的创建权用掉了：角色来源也不能在恢复之后
                    //  再提第二张 —— owner 定一个用户回合只有一次。
                    if resolve.caller != crate::card_gen::ProposalCaller::User {
                        card_request_available = false;
                    }
                    if resolve.caller == crate::card_gen::ProposalCaller::Director {
                        if resolve.saved {
                            forced_speaker = resolve.new_character_id.map(CharacterId::new);
                        } else {
                            director_retry = true;
                        }
                    }
                }
                _ => {
                    writeln!(out, "@note 提案已不在等待，恢复行未生效。").map_err(io_failed)?;
                    continue;
                }
            }
        }

        //  /edit <text> — rewrite the last round.
        //
        //  A **round** is the user's line plus every character reply the
        //  director drove out of it. The owner's rule: the round is what gets
        //  redone, not just the user's sentence. So `/edit` withdraws that
        //  round's replies and rewrites the user's line **where it stands**.
        //
        //  Not appended to the end. A line that jumps to the end of the
        //  transcript is a different line, and the round it belonged to would
        //  then have two user lines — the reader would see the story jump
        //  forward and back.
        //
        //  The original rows stay on disk, marked. A memory's `source_excerpt`
        //  quotes them, and the window is the only thing that stops showing
        //  them — so the conversation changes without the record lying about
        //  what was typed.
        if said.starts_with("/edit") {
            let edit_args = slash::EditArgs::parse(said).unwrap();
            if edit_args.sub == slash::EditSub::Help {
                writeln!(out, "用法: /edit <改写后的内容>").map_err(io_failed)?;
                writeln!(out, "改写的是最近一轮：你那句话，加上这一轮角色的回答。")
                    .map_err(io_failed)?;
                continue;
            }
            let rest = &edit_args.text;
            let round = match latest_round(&repo, &resolved.session)
                .map_err(|e| AppError::Memory(format!("cannot read the last round: {e}")))?
            {
                RoundLookup::Found(round) => round,
                RoundLookup::Empty => {
                    writeln!(out, "没有可改写的一轮 —— 还没有说过话。").map_err(io_failed)?;
                    continue;
                }
                RoundLookup::Refused(why) => {
                    writeln!(out, "{why}").map_err(io_failed)?;
                    continue;
                }
            };
            match redo_round(&mut repo, &resolved.session, &round, rest, false) {
                Ok(outcome) => {
                    //  撤下的那一轮带来的变化照删除一样撤回（契约 §5.4）。
                    if let Err(e) = retract_turns(
                        &repo,
                        &resolved.session,
                        &round.turn_ids(),
                        RetractOnDelete::from_settings(settings),
                        "重说这一轮：撤回撤下的那一轮带来的变化",
                    ) {
                        eprintln!("⚠ {e}");
                    }
                    recorded += 1;
                    //  「对话变了」信号 —— 前端据此重拉历史，旧的那一轮才消失。
                    //
                    //  两件事的顺序都不能错：
                    //
                    //  ① 先补一个换行 —— 提示符 `> ` 是 `next_line` 写的、**没有
                    //     换行**，所以命令输出接在它后面（`> 已改写这一轮。`）。
                    //     Tauri 的协议解析靠 `line.starts_with('@')` 认协议行，
                    //     带着 `> ` 就认不出来了 —— 跟 `@turn` 前面那个
                    //     `writeln!(out)` 是同一件事。
                    //  ② 再写协议行，且在**这句人话之前** —— 协议行必须先把上一条
                    //     回复冲出去（解析器靠 `@` 前缀判断「上一条到此为止」），
                    //     否则「已改写这一轮。」会被当成续行粘进角色的台词里。
                    writeln!(out).map_err(io_failed)?;
                    writeln!(out, "@note {HISTORY_CHANGED_NOTE}").map_err(io_failed)?;
                    writeln!(out, "已改写这一轮。").map_err(io_failed)?;
                    //  接着就要把这一轮重新说一遍，所以在这里置忙：不置忙的话
                    //  从「已改写」到第一句台词之间，界面看上去是空闲的，那颗
                    //  按钮还能再点一次 —— 连点两次就是两轮。
                    writeln!(out, "{BUSY_ON}").map_err(io_failed)?;
                    report_invalidation(out, &outcome.invalidation)?;
                    report_stranded(out, &outcome.stranded)?;
                    //  The rewritten line is this turn's input. No `continue`:
                    //  the round is spoken again below, because a rewrite the
                    //  user has to ask a second time to be answered is a
                    //  rewrite that did not do its job.
                    redone = Some((rest.to_owned(), TurnId::new(outcome.user_turn_id)));
                    rejudge_now = true;
                }
                Err(e) => {
                    writeln!(out, "改写失败：{e}").map_err(io_failed)?;
                    continue;
                }
            }
        }

        //  /retry — say the last round again.
        //
        //  The same move as `/edit`, with the text the user already said:
        //  the round is withdrawn and the user's line is put back in place,
        //  unchanged, so the model answers it afresh.
        //
        //  `/retry <text>` used to exist and duplicated `/edit <text>` exactly.
        //  Two commands for one action is one command too many, and the
        //  argument form was the confusing one: it looked like a third way to
        //  say something, when it was a way to *change* something.
        if said == "/retry" || said.starts_with("/retry ") {
            let retry_args = slash::RetryArgs::parse(said).unwrap();
            if retry_args.sub == slash::RetrySub::Misused {
                writeln!(out, "/retry 是重发，不是改写。").map_err(io_failed)?;
                writeln!(out, "要改内容请用：/edit <新内容>").map_err(io_failed)?;
                continue;
            }
            let round = match latest_round(&repo, &resolved.session)
                .map_err(|e| AppError::Memory(format!("cannot read the last round: {e}")))?
            {
                RoundLookup::Found(round) => round,
                RoundLookup::Empty => {
                    writeln!(out, "没有可重发的一轮 —— 还没有说过话。").map_err(io_failed)?;
                    continue;
                }
                RoundLookup::Refused(why) => {
                    writeln!(out, "{why}").map_err(io_failed)?;
                    continue;
                }
            };
            //  The text as it reads now: the user's line, unchanged. Read
            //  before the round is rewritten, because afterwards the id names
            //  the row that was replaced.
            let Some(user_turn_id) = round.user_turn_id.as_ref() else {
                writeln!(out, "这一轮没有你的话可以重发。").map_err(io_failed)?;
                continue;
            };
            let body = repo
                .turn(&TurnId::new(user_turn_id))
                .map_err(|e| AppError::Memory(format!("cannot read what you said: {e}")))?
                .body;
            match redo_round(&mut repo, &resolved.session, &round, &body, true) {
                Ok(outcome) => {
                    //  撤下的那一轮带来的变化照删除一样撤回（契约 §5.4）。
                    if let Err(e) = retract_turns(
                        &repo,
                        &resolved.session,
                        &round.turn_ids(),
                        RetractOnDelete::from_settings(settings),
                        "重说这一轮：撤回撤下的那一轮带来的变化",
                    ) {
                        eprintln!("⚠ {e}");
                    }
                    recorded += 1;
                    //  「对话变了」信号 —— 前端据此重拉历史，旧的那一轮才消失。
                    //
                    //  换行与顺序的理由同 `/edit` 那处：提示符 `> ` 没有换行，
                    //  协议行带着它就认不出来；而协议行必须在那句人话**之前**，
                    //  否则人话会被当成续行粘进角色的台词里。
                    writeln!(out).map_err(io_failed)?;
                    writeln!(out, "@note {HISTORY_CHANGED_NOTE}").map_err(io_failed)?;
                    writeln!(out, "已重发这一轮。").map_err(io_failed)?;
                    //  同 `/edit`：这一轮马上要重新说一遍，先置忙。
                    writeln!(out, "{BUSY_ON}").map_err(io_failed)?;
                    report_invalidation(out, &outcome.invalidation)?;
                    report_stranded(out, &outcome.stranded)?;
                    //  Same as `/edit`: the round is spoken again right away.
                    redone = Some((body, TurnId::new(outcome.user_turn_id)));
                    rejudge_now = true;
                }
                Err(e) => {
                    writeln!(out, "重发失败：{e}").map_err(io_failed)?;
                    continue;
                }
            }
        }

        //  /continue — 不新增一句用户话，让角色接着往下说。
        //
        //  与 `/retry` 的两处不同，都是刻意的：
        //
        //  * **不撤回上一段回答**。`/retry` 是「这段答得不对，重来」；`/continue`
        //    是「这段还没说完 / 想再听下去」，撤掉等于把要接着的东西删掉。
        //  * **不写一条新的用户话**。用户什么都没说，库里就不该多一行
        //    `UserMessage`；否则上下文窗口会看到一句他没说过的话，而那一轮的
        //    「你这个回合说了什么」也就成了假话。
        //
        //  复用上一轮那条用户话的 id（`redone`）就够了：模型拿到的是同一句话，
        //  只是这次没有撤回，新台词接在后面。谁能接话按**此刻**在场判（见
        //  [`can_answer_line`]）：那句话之后才到场的人也能接着往下说。
        //
        //  轮次照常 +1（`round_counted` 那段与普通回合同一条路径）：一轮对话真的
        //  发生了 ——「有人说了一轮话」和「用户打了一句话」是两件事，计数记的是
        //  前者。
        if said == "/continue" || said.starts_with("/continue ") {
            if said.trim() != "/continue" {
                writeln!(out, "用法: /continue（不带参数）").map_err(io_failed)?;
                continue;
            }
            let round = match latest_round(&repo, &resolved.session)
                .map_err(|e| AppError::Memory(format!("cannot read the last round: {e}")))?
            {
                RoundLookup::Found(round) => round,
                RoundLookup::Empty => {
                    writeln!(out, "没有可接着说的上一轮 —— 还没有说过话。").map_err(io_failed)?;
                    continue;
                }
                RoundLookup::Refused(why) => {
                    writeln!(out, "{why}").map_err(io_failed)?;
                    continue;
                }
            };
            let Some(user_turn_id) = round.user_turn_id.as_ref() else {
                writeln!(out, "这一轮没有你的话可以接着。").map_err(io_failed)?;
                continue;
            };
            let body = repo
                .turn(&TurnId::new(user_turn_id))
                .map_err(|e| AppError::Memory(format!("cannot read what you said: {e}")))?
                .body;
            //  提示符 `> ` 没有换行，`@busy` 必须自己占一行 —— 与下面写用户话
            //  那处同一个理由：前端按 `strip_prefix("@busy ")` 认，挤在提示符后面
            //  就认不出来，转圈不会出现。
            writeln!(out).map_err(io_failed)?;
            writeln!(out, "{BUSY_ON}").map_err(io_failed)?;
            redone = Some((body, TurnId::new(user_turn_id)));
            rejudge_now = true;
        }

        //  /lore <character-id> [@file | text] — put one character back on
        // the world for exactly one turn.
        //
        //  The character id is REQUIRED, even with one character on stage.
        // There is no "assume the only one" form: that guess has to stay right
        // as a cast grows, and a guess that silently succeeds is worse than one
        // that refuses. It also removes an ambiguity — `/lore @story.md` cannot
        // mean "read this file", because the first argument is always a
        // character and `@` only means a file in the second position.
        //
        //  One-shot. The flag is spent on read, so there is nothing to cancel
        // and no `/delore` to write: a cancel command for a state that does not
        // persist would suggest one does.
        //
        //  Not an utterance. It does not name a speaker, does not reach the
        // director, and does not advance any counter — the same treatment
        // `/status` gets.
        if said == "/lore" || said.starts_with("/lore ") {
            let lore_args = match slash::LoreArgs::parse(said) {
                Ok(a) => a,
                Err(e) => {
                    writeln!(out, "{}", e.message()).map_err(io_failed)?;
                    continue;
                }
            };
            let wanted = lore_args.actor_id.as_str();
            let given = &lore_args.text;

            // `@` in the first position is a mistyped filename, not an actor.
            // Saying so beats reporting "no such character: @story.md".
            let Some((actor, card, _, _)) = characters
                .iter()
                .find(|(id, _, _, _)| id.as_str() == wanted)
            else {
                if wanted.starts_with('@') {
                    writeln!(
                        out,
                        "第一个参数是角色ID，不是文件。\n读文件请写：/lore {id} {wanted}",
                        id = characters
                            .first()
                            .map(|(id, ..)| id.as_str())
                            .unwrap_or("<角色ID>"),
                        wanted = wanted
                    )
                    .map_err(io_failed)?;
                } else {
                    writeln!(out, "没有这个角色：{wanted}").map_err(io_failed)?;
                }
                writeln!(out, "用法: /lore <角色ID> [@文件 | 文本]").map_err(io_failed)?;
                continue;
            };

            //  `@` reads a file; anything else is the text itself. Deciding
            // this on the `@` and not on the shape of the path means
            // `/lore id /etc/passwd` injects that string as prose rather than
            // handing the CLI a filename the user did not mean as one.
            let payload: Option<String> = match &lore_args.payload_kind {
                slash::PayloadKind::Default => None,
                slash::PayloadKind::Text => Some(given.to_string()),
                slash::PayloadKind::File(path) => match std::fs::read_to_string(path) {
                    Ok(text) if !text.trim().is_empty() => Some(text),
                    Ok(_) => {
                        writeln!(out, "文件是空的：{path}").map_err(io_failed)?;
                        continue;
                    }
                    Err(e) => {
                        writeln!(out, "读不到文件 {path}：{e}").map_err(io_failed)?;
                        continue;
                    }
                },
            };

            //  `Some("")` is refused above rather than stored: an empty
            // injection produces the same prompt as none, and a flag that says
            // "yes" while meaning "no" is worse than an absent one.
            repo.arm_lore_replay(
                &resolved.session,
                actor.as_str(),
                payload.as_deref(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0),
            )
            .map_err(|e| AppError::Turn(format!("无法设定重播：{e}")))?;

            writeln!(
                out,
                "已设定：{} 下一轮会重新读{}。",
                card.core.name,
                match &payload {
                    None => "设定集",
                    Some(_) => "你给的内容",
                }
            )
            .map_err(io_failed)?;
            continue;
        }

        if said == "/as" || said.starts_with("/as ") {
            //  出错写成 `@note`：宿主只画协议行，裸文字行在界面上看不见。
            let as_args = match slash::AsArgs::parse(said) {
                Ok(a) => a,
                Err(e) => {
                    writeln!(out, "@note {}", e.message()).map_err(io_failed)?;
                    continue;
                }
            };
            let wanted = as_args.actor_id.as_str();
            let line = &as_args.line;

            // Always show usage on a malformed call — including the id that
            // nobody is playing. Naming the characters on stage is what makes
            // the next attempt correct.
            let Some((actor, card, _, _)) = characters
                .iter()
                .find(|(id, _, _, _)| id.as_str() == wanted)
            else {
                writeln!(out, "@note 没有这个角色：{wanted}。用法：/as <角色> <台词>")
                    .map_err(io_failed)?;
                continue;
            };

            let character_turn = NewTurn::new(
                resolved.session.clone(),
                actor.clone(),
                SourceType::CharacterMessage,
                line,
            )
            .map_err(|e| AppError::Turn(format!("无法记录代演的台词: {e}")))?;
            let as_turn_id = repo
                .append_turn(character_turn)
                .map_err(|e| AppError::Memory(format!("无法记录代演的台词: {e}")))?;
            //  代演的台词同样按说话人此刻的随身关系判：隐身寄宿者替写的一句
            //  也只有宿主听得见。
            if let Ok(book) = repo.all_companion_states(&resolved.session) {
                let row = crate::companion::speaker_privacy(&book, actor);
                if let Err(e) = repo.save_turn_privacy(&resolved.session, as_turn_id.as_str(), &row)
                {
                    eprintln!("⚠ 私语记录写入失败：{e}");
                }
            }
            recorded += 1;

            //  The counters. Same two sites as a model-authored reply, and
            // for the same reason: the line is on disk, so the character has
            // lived a round.
            //  `round_counted` lives inside the round loop further down,
            // which this branch never enters — it handles the whole exchange
            // and returns. So the lock is re-established here, at the only
            // place a user-authored turn can be recorded: one `/as` is one
            // exchange, and there is no second one to lock out.
            user_turn_count += 1;
            round_speakers.insert(actor.clone());
            self_write_counter.observe_round(std::iter::once(actor.clone()));

            //  And the counter is advanced **and persisted here**, not by the
            // block after the round loop. This branch `continue`s past that
            // block, and `role_world_speakers` is drained there — so pushing to
            // it and moving on leaves the count at zero while the store holds a
            // turn. That reads correctly and times nothing: the character never
            // reaches a reading, and nothing throws.
            //
            // Same rule as below: a count that could not be saved is retried
            // next round rather than ending the conversation.
            role_world_counter.observe(actor);
            if let Err(e) = repo.store_role_world_count(
                &resolved.session,
                actor,
                role_world_counter.count(actor),
            ) {
                eprintln!("⚠ 无法持久化 {actor} 的世界观轮次计数: {e}");
            }
            kernel
                .record_turn_for(actor)
                .map_err(|e| AppError::Turn(format!("无法推进会话时钟: {e}")))?;
            //  和模型台词同一套协议行：前端按 `@turn` / `@speaker` 把这句画成
            //  这个角色的发言（以前写「（由你代演）[名字]」，宿主认不出，屏幕上
            //  只剩用户那条 `/as …` 原文）。
            writeln!(out).map_err(io_failed)?;
            writeln!(out, "@turn {}", as_turn_id.as_str()).map_err(io_failed)?;
            writeln!(out, "@speaker {}", actor.as_str()).map_err(io_failed)?;
            writeln!(out, "[{}] {}", card.core.name, line).map_err(io_failed)?;

            //  代演之后要不要立刻让角色们接话（设置 · 通用，默认不接）。接的话
            //  走 `/continue` 同一条路：以最近一句用户的话为本轮，代演那句已在
            //  历史里，导演照常选下一位。还没有用户说过话时没有可接的一轮。
            if !settings.as_triggers_reply {
                continue;
            }
            let Ok(RoundLookup::Found(round)) = latest_round(&repo, &resolved.session) else {
                continue;
            };
            let Some(user_turn_id) = round.user_turn_id.as_ref() else {
                continue;
            };
            let Ok(user_turn) = repo.turn(&TurnId::new(user_turn_id)) else {
                continue;
            };
            writeln!(out, "{BUSY_ON}").map_err(io_failed)?;
            after_as = Some(actor.clone());
            redone = Some((
                as_reply_cue(&card.core.name, line),
                TurnId::new(user_turn_id),
            ));
            rejudge_now = true;
        }

        //  The text this turn is about.
        //
        //  A redo already rewrote the user's line on disk, and the round is
        //  spoken again with what that line now says — not with the command
        //  that rewrote it. Without this the characters would answer
        //  "/retry".
        let said = match &redone {
            Some((text, _)) => text.as_str(),
            None => said,
        };

        if said.is_empty() {
            continue;
        }

        // User spoke — reset the decay so characters can respond again
        director.record_user_input();
        //  决策模型导演靠它推进「新角色」冷却；对话模型导演什么也不做。
        if let Some(llm) = director_llm.as_ref() {
            llm.begin_turn();
        }
        // Round counting moved into the inner loop (after the first character's complete reply)
        // (write gate flag is born here, false for each new turn)
        #[allow(unused_assignments)]
        let mut write_triggered_this_turn = false;
        //  Director 省话模式（settings.director_economy_mode）的每轮游标：
        //  本轮第一次问 director LLM 后置 true，之后的选人走本地
        //  round-robin。默认关闭 —— 所有者 2026-12-09 裁决：后续角色仍可能
        //  需要被导演指定，省话只做成可选，不改变默认行为。
        let mut first_director_pick_done = false;

        //  BUG-9 fix: degradation is per-turn. A new user turn clears the
        // flag, so the director LLM (which never moved out of its Option)
        // gets retried on the very next decision. "Don't retry within the
        // same turn" — not "silence it forever".
        if director_degraded_this_turn {
            director_degraded_this_turn = false;
            //  闲聊走 stderr；它和「恢复」是同一条时间线，玩家不需要看。
            eprintln!("⚠ 导演 LLM 重新启用（新的一轮）");
        }

        //  BUG-3 fix: collect finished background jobs. State changes are
        // applied to the kernel HERE (main thread — the kernel never crosses
        // a thread boundary); write results are just reported.
        if let Some(runner) = bg_runner.as_ref() {
            for outcome in runner.drain() {
                match outcome {
                    crate::bg_jobs::BgJobOutcome::WriteDone {
                        character, result, ..
                    } => match result {
                        Extracted::Committed { promoted, .. } => {
                            writeln!(out, "@note …{character} 记住了 {promoted} 条")
                                .map_err(io_failed)?;
                        }
                        Extracted::Declined(why) => {
                            writeln!(
                                out,
                                "@note …{character} 回想过了，这一段没有值得记的（{why}）"
                            )
                            .map_err(io_failed)?;
                        }
                        Extracted::NotDue | Extracted::Stale => {}
                        other => {
                            writeln!(out, "@note …{character} 回想: {other:?}")
                                .map_err(io_failed)?;
                        }
                    },
                    crate::bg_jobs::BgJobOutcome::WriteTrouble {
                        character, error, ..
                    } => {
                        writeln!(out, "@note …{character} 记忆提取失败（将重试）: {error}")
                            .map_err(io_failed)?;
                    }
                    crate::bg_jobs::BgJobOutcome::StateEvaluated { job_id, changes } => {
                        if !changes.is_empty() {
                            //  The currency check lives inside the apply, not
                            //  beside it: a settlement whose conversation was
                            //  edited must be discarded at *every* place that
                            //  applies one.
                            let (applied, fate) = crate::state_llm::apply_settlement(
                                &mut repo,
                                &mut kernel,
                                &resolved.session,
                                bg_queue.as_mut(),
                                &job_id,
                                changes,
                            );
                            if fate == crate::state_llm::SettlementFate::Discarded {
                                writeln!(
                                    out,
                                    "@note …本次结算结果已丢弃（对话已被修改，将按新版本重算）"
                                )
                                .map_err(io_failed)?;
                            }
                            if applied > 0 {
                                // The world really moved, so the story ruler's
                                // "last settlement" has a new answer. Recorded
                                // only here — a settlement that applied
                                // nothing is a pass, not a change, and the
                                // header would be reporting "last ran" as if
                                // it were "last changed".
                                //  The settlement point itself is recorded by
                                //  `apply_settlement`, with the settlement's
                                //  own sources (v49).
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
                                writeln!(out, "@note {WORLD_CHANGED_PREFIX}{applied} 项状态已更新")
                                    .map_err(io_failed)?;
                            }
                        }
                    }
                    crate::bg_jobs::BgJobOutcome::StateTrouble { error, .. } => {
                        writeln!(out, "@note …世界变化检测失败（将重试）: {error}")
                            .map_err(io_failed)?;
                    }
                    // The settlement's result was discarded: the conversation it
                    // read was replaced while it was running, so the state
                    // changes it produced describe a world that no longer
                    // exists. Nothing is applied, and the queue has already
                    // queued a replacement against the new text.
                    crate::bg_jobs::BgJobOutcome::Superseded { .. } => {
                        writeln!(
                            out,
                            "@note …本次结算结果已丢弃（对话已被修改，将按新版本重算）"
                        )
                        .map_err(io_failed)?;
                    }
                    //  debt-2 phases 7 and 8: a long-term evaluation finished
                    // and its accepted candidates were applied. The chat loop
                    // reports which version the card reached; it decides
                    // nothing, and holds no card.
                    crate::bg_jobs::BgJobOutcome::LongTermEvaluated {
                        character,
                        evaluation,
                        applied,
                        ..
                    } => {
                        match applied {
                            Some(applied) => {
                                writeln!(out, "@note …{}", applied.summary()).map_err(io_failed)?;
                                for refused in &applied.refused {
                                    writeln!(
                                        out,
                                        "@note …一项已通过校验的长期变更未被应用（{}）：{}",
                                        refused.field, refused.reason
                                    )
                                    .map_err(io_failed)?;
                                }
                            }
                            None if evaluation.proposed_change() => {
                                writeln!(
                                    out,
                                    "@note …{} 的长期变更候选均未生效（{} 项）",
                                    character,
                                    evaluation.accepted.len()
                                )
                                .map_err(io_failed)?;
                            }
                            None => {}
                        }
                        for rejected in &evaluation.rejected {
                            writeln!(
                                out,
                                "@note …已拒绝一项长期变更候选（{} {}）：{}",
                                rejected.candidate.field, rejected.candidate.after, rejected.reason
                            )
                            .map_err(io_failed)?;
                        }
                    }
                    crate::bg_jobs::BgJobOutcome::LongTermTrouble { error, .. } => {
                        writeln!(out, "@note …长期评估失败（将重试）: {error}")
                            .map_err(io_failed)?;
                    }
                    //  A role-world settled. Reported rather than silent
                    // because it changes what every later turn is rendered with:
                    // a character who has just formed a position will speak
                    // differently from one who has not, and the user would
                    // otherwise see that shift with no explanation.
                    crate::bg_jobs::BgJobOutcome::RoleWorldSettled {
                        character, outcome, ..
                    } => match *outcome {
                        crate::role_world_prompt::RoleWorldOutcome::Stored { version } => {
                            writeln!(
                                out,
                                "@note …{character} 重新理解了这个世界的运转方式（第 {version} 版）"
                            )
                            .map_err(io_failed)?;
                        }
                        // A decline prints nothing. The character formed no view
                        // and nothing changed, so there is no event to report —
                        // same treatment `Extracted::NotDue` gets.
                        crate::role_world_prompt::RoleWorldOutcome::Declined => {}
                    },
                    crate::bg_jobs::BgJobOutcome::RoleWorldTrouble {
                        character, error, ..
                    } => {
                        writeln!(
                            out,
                            "@note …{character} 的世界理解生成失败（将重试）: {error}"
                        )
                        .map_err(io_failed)?;
                    }
                    //  Stage 1d: a card proposal was staged. Reported because
                    // the character asked for somebody new and the user is
                    // waiting to approve them; the proposal itself is read from
                    // the pending store by the approval surface.
                    crate::bg_jobs::BgJobOutcome::CardGenDone { .. } => {
                        writeln!(
                            out,
                            "@note …一张新的角色卡已生成，等待你在「车卡提案」里审批"
                        )
                        .map_err(io_failed)?;
                    }
                    crate::bg_jobs::BgJobOutcome::CardGenTrouble { error, .. } => {
                        writeln!(out, "@note …车卡生成失败（将重试）: {error}")
                            .map_err(io_failed)?;
                    }
                }
            }
        }

        // BUGFIX-StateLLM: commit after the inner loop ends

        //  The user's line, written **unless** a redo already wrote it.
        //
        //  A redo rewrote the line in place, on disk, in its own transaction:
        //  the row is there and it carries the new words. Writing it a second
        //  time here would append a *second* user line — the round would have
        //  two questions in it, and the one the model answers would be the
        //  wrong one.
        //
        //  So the redo path skips the write and reuses the row's id, and the
        //  marker is already on it (the redo wrote that too, in the same
        //  transaction). The marker is what makes the second `/retry` find
        //  this round instead of walking back to the one before it.
        //  本轮正在回答的那条用户话（redo 时就是被重写的那一行）。窗口组装
        //  之后要按它把重复的那条从 `recent_context` 里去掉 —— 按行、不按
        //  位置（理由见窗口组装处）。
        //  追随者先跟上，再写这句话。
        //
        //  顺序要紧：跟随移动记在 `state_history` 的当前 seq 上，而「那一刻
        //  在哪」用的是严格早于（`SceneTrail::scene_at`）。先写用户话再对齐，
        //  跟着玩家进门的人会被判成「这句话说的时候还没到」，于是听不见玩家
        //  进门后说的第一句。
        //
        //  玩家可能是被设置页、地图审批或别的路径挪走的；不管是谁挪的，对齐
        //  都在这里发生一次。
        //  库是现在的真相：删除发言撤回的状态、设置页的手改都只写库。每轮开口前
        //  把绑定角色的健康、位置、心情、内在、关系从库里读回 kernel。
        resync_kernel_from_store(&repo, &resolved.session, &mut kernel, &mut director);
        resync_instance_cards(&repo, &resolved.session, &mut kernel, &mut characters);
        for (id, pos) in sync_companions(&repo, &resolved.session, &mut kernel) {
            writeln!(out, "→ {id} 跟到了 {}", pos.scene_path()).map_err(io_failed)?;
        }
        //  本轮的随身关系与私密记录：每个候选的视角都从这两份读。随身关系
        //  每轮读一次（设置页可能刚改过），私密记录在写完这句之后再读。
        let companion_book = repo
            .all_companion_states(&resolved.session)
            .unwrap_or_else(|e| {
                eprintln!("⚠ 读取随身关系失败：{e}");
                Default::default()
            });

        let mut answering: Option<TurnId> = redone.as_ref().map(|(_, id)| id.clone());
        match &redone {
            Some((_, turn_id)) => {
                //  The line is on disk already; make sure the marker still
                //  names it, in case something cleared it in between.
                //
                //  The row that carries the words the model is about to answer
                //  is the one the redo wrote — the old row is history, and it
                //  is not what this turn is about.
                crate::unanswered::mark(&mut repo, &resolved.session, turn_id).map_err(|e| {
                    AppError::Memory(format!("cannot mark the line unanswered: {e}"))
                })?;
            }
            None => {
                let mut user_turn = Some(
                    NewTurn::new(
                        resolved.session.clone(),
                        args.user.clone(),
                        SourceType::UserMessage,
                        said,
                    )
                    .map_err(|e| AppError::Turn(format!("cannot record what you said: {e}")))?,
                );

                //  The user's line is written here, before the model is called, not
                //  after it answers.
                //
                // It used to be written after, so a turn the model answered with
                // nothing — HTTP 200, no text, which a refusal or an empty completion
                // both look like — dropped the line as well. The Goose cross-process run
                // lost two of seventy-five rounds exactly that way: the input was in the
                // dump, so the product had it, and no UserMessage row existed, so it was
                // gone before the store.
                //
                // Writing first does not charge a round. Rounds are counted below, from
                // the characters who actually produced output; a stored line with no
                // answer beside it is a fact about what was said, not an exchange.
                //
                //  `recorded` counts rows, not exchanges — it is what the user is
                //  told on exit ("2 turns recorded"), so it moves with the write. Whether
                //  the turn *counts* as a round is decided elsewhere, from the characters
                //  who produced output; conflating the two would report a failed round as
                //  a successful one.
                //  The model is about to answer this line. Said before the
                //  write so the spinner covers the store work too — from the
                //  reader's side the round began the moment they pressed
                //  Enter.
                //  The prompt line (`> `) was written without a trailing
                //  newline by `PipedLines::next_line`; close it so `@busy`
                //  stands alone on its line. The Tauri parser matches with
                //  `strip_prefix("@busy ")`, which fails when the marker
                //  shares a line with the prompt — the same trap `@turn`
                //  documents right below.
                writeln!(out).map_err(io_failed)?;
                writeln!(out, "{BUSY_ON}").map_err(io_failed)?;
                //  与图片同一个事务：分开写会留下「有发言没图」或「有图没发言」。
                let attachments = std::mem::take(&mut pending_attachments);
                let turn_id = repo
                    .append_turn_with_attachments(
                        user_turn.take().expect("just built"),
                        &attachments,
                    )
                    .map_err(|e| AppError::Memory(format!("cannot record what you said: {e}")))?;
                answering = Some(turn_id.clone());
                recorded += 1;
                //  Named as the unanswered line until a character answers. `/retry`
                //  and `/edit` act on this, which is why it is recorded here rather than
                //  derived: the user looking at a failed turn is looking at *this* one,
                //  and a rule that guessed which line they meant would guess wrong the
                //  moment they said something else.
                crate::unanswered::mark(&mut repo, &resolved.session, &turn_id).map_err(|e| {
                    AppError::Memory(format!("cannot mark the line unanswered: {e}"))
                })?;
            }
        }

        //  心声：这句话里 `#…#` 的部分谁读得到（此刻的寄宿者），整句都是心声
        //  时谁听得见这句话。冻结在写入这一刻 —— 之后才寄宿的人读不到它。
        if let Some(turn_id) = answering.as_ref().filter(|_| after_as.is_none()) {
            let row = crate::companion::user_line_privacy(&companion_book, &args.user, said);
            if let Err(e) = repo.save_turn_privacy(&resolved.session, turn_id.as_str(), &row) {
                eprintln!("⚠ 心声记录写入失败：{e}");
            }
        }
        let turn_privacy = repo
            .load_turn_privacy(&resolved.session)
            .unwrap_or_else(|e| {
                eprintln!("⚠ 读取私密记录失败：{e}");
                Default::default()
            });
        //  这句话对谁来说只有心声（剥掉之后什么都不剩）：除了寄宿者，谁都没有
        //  听见一句话，也就没有一句话可接。
        let said_is_only_inner_voice = dio_core::memory::has_inner_voice(said)
            && dio_core::memory::strip_inner_voice(said).is_empty();

        //  Mentions that name nobody on stage are dropped here, so an
        // unresolvable `@` cannot force a bypass that leads nowhere.
        let initial_mentions = crate::director::resolvable_mentions(said, &known);
        let mut mentions = initial_mentions;
        //  决策模型判出来的点名（玩家没写 `@`，但称呼了、问了某人）：本回合按
        //  点名先后依次先开口。只在第一次选人时判一次。
        let mut addressed_queue: std::collections::VecDeque<CharacterId> =
            std::collections::VecDeque::new();
        let mut addressed_checked = false;
        let mut round_counted = false;
        //  This round ended because the candidate pool ran out, not because
        //  decay/model failure stopped it. Only that case gets the no-reply
        //  notice below.
        let mut pool_was_empty = false;
        // A `timing=now` action cancels only the current character. The
        // following loop iteration must get one fresh selection opportunity;
        // normal probabilistic decay still controls all other turns.
        //
        //  与「一次说完」的关系：它只绕过**衰减**，不绕过本回合的发言记录 ——
        //  被它触发的新一轮选人仍然只在「本回合还能说话的人」里挑。所以
        //  `timing=now` 的效果会落地，但接话的一定是还没说过话的人；如果全场
        //  都已经说过，这一回合就到此为止（不会把话塞回刚被打断的那个人）。
        let mut force_next_selection = false;
        //  一次说完（owner 裁决）：同一个角色在一个用户回合里只说一次。
        let mut spoken_this_turn: Vec<CharacterId> = Vec::new();
        //  导演掌握话筒时，本回合点过几次人（不论说没说成）。硬上限按它算：
        //  说话失败的人不进 `spoken_this_turn`、也不进衰减计数，没有这一格，
        //  导演反复点同一个说不出话的人就停不下来。
        let mut director_picks_this_turn: u32 = 0;
        //  代演那句就是这个角色本回合说的话：一次说完，接话的是别人。台上只有
        //  他一个人时不拦 —— 否则「代演后接话」在单角色故事里永远没人接。
        if let Some(actor) = after_as.as_ref().filter(|_| characters.len() > 1) {
            spoken_this_turn.push(actor.clone());
        }
        //  上下文里要拿掉的那一行：重答时是被重答的用户话；代演后接话时什么都
        //  不拿 —— 旧的用户话留在原处，当前输入是接话提示。
        let context_answering: Option<TurnId> = if after_as.is_some() {
            None
        } else {
            answering.clone()
        };
        //  The line this round is answering, and where each candidate stood
        //  **when it was said**. Both are read once per user turn, not once per
        //  selection: the trail is a history query, and repeating it inside the
        //  loop would put a store read between every attempt to pick a speaker.
        //
        //  `None` in either place falls back to the old "hear the player now"
        //  rule. A missing user row or an unreadable trail is a reason to be
        //  conservative, not a reason to empty the pool.
        let user_echo = latest_user_turn_record(&repo, &resolved.session);
        //  地图完全为空 = 一屋：谁都听得见谁（私语与心声除外）。每个用户回合
        //  读一次 —— 审批过的新地点会在回合之间落到地图上。读不出来按「有地图」
        //  算：那是原来的规则，不是新放开的口子。
        let one_room = repo
            .scene_map_is_empty(resolved.session.as_str())
            .unwrap_or(false);
        //  处的隔音开关（v46）：场景页随时能改，每个用户回合刷新一次。
        dio_core::session::position::set_open_places(
            repo.open_place_paths(resolved.session.as_str())
                .unwrap_or_default(),
        );
        let listening_trails: std::collections::HashMap<CharacterId, dio_core::memory::SceneTrail> =
            match user_echo.as_ref() {
                Some(_) => known
                    .iter()
                    .filter_map(|(id, _)| match repo.scene_trail(&resolved.session, id) {
                        Ok(stops) => {
                            let present = kernel
                                .position(id)
                                .ok()
                                .map(|p| p.hearing_path())
                                .unwrap_or_default();
                            Some((
                                id.clone(),
                                dio_core::memory::SceneTrail::new(stops, present)
                                    .with_privacy(turn_privacy.clone())
                                    .with_one_room(one_room),
                            ))
                        }
                        Err(e) => {
                            eprintln!(
                                "⚠ 无法读取 {id} 的场景轨迹，本回合对它退回「此刻」判据: {e}"
                            );
                            None
                        }
                    })
                    .collect(),
                None => std::collections::HashMap::new(),
            };
        //  玩家的位置不在 kernel 里（注释见 `chat.rs` 种子那段：*不进
        //  kernel*，绑定了会牵动轮转与结算的候选面）。所以这里从仓库读
        //  它自己那一行 —— 和写入 `turns.scene_id` 的那段用的是同一张表，
        //  不存在第二个真相。它只用于「找不到用户那条消息 / 没有轨迹」时的
        //  旧判据兜底；正常情况下判的是那句话说出时的站位。
        let player_pos = repo
            .load_character_state(&resolved.session, &args.user)
            .ok()
            .flatten()
            .map(|(_, pos)| pos);
        //  选角层的世界背景：设定集全文 + 玩家所在场景（名字链与场景描述）。
        //  每个用户回合读一次；没有设定集、没有站位时各自省掉。
        let cast_world = {
            let lore = crate::lorebook_inject::current_world(&path, &resolved.session);
            let scene = player_pos.as_ref().and_then(|pos| {
                let names: Vec<&str> = [pos.realm.as_str(), pos.zone.as_str(), pos.scene.as_str()]
                    .into_iter()
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .collect();
                if names.is_empty() {
                    return None;
                }
                let description = match dio_store::map_path::resolve_path(
                    &repo,
                    resolved.session.as_str(),
                    pos,
                ) {
                    Ok(dio_store::map_path::MapPath::Complete { scene_id, .. }) => repo
                        .list_map_nodes(resolved.session.as_str())
                        .ok()
                        .and_then(|nodes| nodes.into_iter().find(|n| n.id == scene_id))
                        .map(|n| n.description.trim().to_owned())
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                let mut line = names.join(" › ");
                if !description.is_empty() {
                    line.push('：');
                    line.push_str(&description);
                }
                Some(line)
            });
            crate::director_cast::render_world(lore.as_ref(), scene.as_deref())
        };
        loop {
            //  界面按了「停止回复」：不再开始下一次请求，回到等待输入。
            if crate::round_cancel::requested() {
                writeln!(out, "{}", crate::round_cancel::CANCELLED_LINE).map_err(io_failed)?;
                continue 'outer;
            }
            // @mentions only apply to the first iteration; clear after
            let current_mentions = std::mem::take(&mut mentions);

            //  本回合还能说话的人 = **可交流 ∩ 本回合还没说过话**。
            //
            //  一个集合，三处共用：回合收尾判定、导演候选、降级/规则选人。
            //  各算各的会让过滤在某条路径上悄悄失效 —— Hark #9 的两条阻塞就是
            //  这个形状：降级分支从全名册里挑，恰好挑中昏迷的人；规则路径压根
            //  没用这份名单（`decide_responder` 的 `known` 只用于解析 @ 点名）。
            //
            //  一个不剩就结束这个回合，把话筒还给用户 —— 否则会在空候选上问导演
            //  （`NoCandidates` + 白等几秒退避），或者让 round-robin 拿到空名册。
            //
            //  为什么「一次说完」由运行时兜底而不是只写进提示词：导演看到的是
            //  **会话累计**发言次数（`replies`），它没有「本回合」这个视角，因此
            //  没有依据知道自己刚刚点过谁 —— owner 实测到鬼差连答三条、内容几乎
            //  逐字重复。规则给确定性；提示词将来可以再加自然度。
            //  候选 = 本回合没说过 ∧ 状态能开口 ∧ **用户那句话说出时听得见**。
            //
            //  第三条以前判的是「此刻」：站在桥头的人可以被选中去回答石阶上的
            //  那句话 —— 它其实听不见，提示里的历史又全被场景过滤掉了，结果
            //  它只能接着自己上一句往下说。更隐蔽的一种是**离开又回来**的人：
            //  此刻它听得见，但用户那句话是在它不在场时说的，于是它被叫起来
            //  回答一句它没听见的话。判据改为那条用户消息的 `seq` 上的站位，
            //  与 `judge_turns` 同源；两侧都没位置（没有地图的会话）按「一屋」
            //  算，否则没地图的会话谁都接不了话。
            //  有导演时由导演掌握话筒（所有者 2026-12-26）：玩家说完 → 导演点一个
            //  角色 → 说完 → 导演再点下一个角色或交回玩家。这一段里不跑衰减，
            //  说过的人也可以再被点（A→B→A），只是不能紧接着自己再说一遍；
            //  兜底只有硬上限。导演本回合失败降级、省话模式问过一次之后，回到
            //  轮转 + 衰减 + 一次说完。
            let director_owns = director_llm.is_some()
                && !director_degraded_this_turn
                && !(settings.director_economy_mode && first_director_pick_done)
                && characters.len() > 1;
            let still_able: Vec<(CharacterId, String)> = known
                .iter()
                .filter(|(id, name)| {
                    //  「一次说完」对 @ 也成立：说过的人不再开口。有导演时只拦
                    //  刚说完的那一位（不让同一个人连着说两段）。
                    let blocked = if director_owns {
                        spoken_this_turn.last() == Some(id)
                    } else {
                        spoken_this_turn.contains(id)
                    };
                    if blocked {
                        return false;
                    }
                    //  @ 点名强拉（owner 2026-11-18）：「哪怕不在场，哪怕昏迷，都要
                    //  强答」。它绕过的是导演与候选池，所以这里必须**先放行**，
                    //  否则池子被过滤空之后循环在下面直接 break，@ 永远走不到。
                    //  窗口照常按簇组装 —— 强拉只决定谁开口，不改变它听见了什么。
                    //
                    //  `@` 后面写的可能是 id，也可能是卡上的名字，两样都认。
                    if current_mentions
                        .iter()
                        .any(|mention| mention.name == id.as_str() || mention.name == name.as_str())
                    {
                        return true;
                    }
                    if !can_speak(&kernel, id) {
                        return false;
                    }
                    //  整句心声：只有寄宿在玩家身上的人「听见」了。走轨迹判定
                    //  时私语名单已经挡住了别人；这一条挡的是「此刻」判据那条
                    //  兜底路径（重发、找不到用户行）。
                    if said_is_only_inner_voice && !companion_book.get(id).resides_in(&args.user) {
                        return false;
                    }
                    let listener = kernel.position(id).ok();
                    can_answer_line(
                        one_room,
                        rejudge_now,
                        id,
                        user_echo.as_ref(),
                        listening_trails.get(id),
                        player_pos.as_ref(),
                        listener.as_ref(),
                    )
                })
                .cloned()
                .collect();
            if still_able.is_empty() {
                pool_was_empty = true;
                break;
            }
            if director_owns && director_picks_this_turn >= settings.hard_cap.max(1) {
                break;
            }
            let able_ids: Vec<CharacterId> = still_able.iter().map(|(id, _)| id.clone()).collect();
            //  在场、听得见、只是开不了口的人（昏迷、沉睡……）：交给导演当名册
            //  背景，标明无法接话，不进候选。「某某醒了没有」靠它才认得出某某是谁、
            //  身边是谁。听不见的人照旧不出现，免得导演知道玩家不该知道的人。
            if let Some(llm) = director_llm.as_ref() {
                let bystanders: Vec<_> = characters
                    .iter()
                    .filter(|(id, ..)| !able_ids.contains(id) && !spoken_this_turn.contains(id))
                    .filter(|(id, ..)| !can_speak(&kernel, id))
                    .filter(|(id, ..)| {
                        let listener = kernel.position(id).ok();
                        can_answer_line(
                            one_room,
                            rejudge_now,
                            id,
                            user_echo.as_ref(),
                            listening_trails.get(id),
                            player_pos.as_ref(),
                            listener.as_ref(),
                        )
                    })
                    .map(|(id, card, _, _)| {
                        let health = kernel.health(id).unwrap_or(HealthStatus::Normal);
                        let replies = kernel.reply_tally(id).unwrap_or(0);
                        (id.clone(), card.clone(), health, replies)
                    })
                    .collect();
                llm.set_bystanders(&bystanders);
                //  其余本世界角色（不在场或听不见）：只给选角层核对旧识，不进对话。
                let offstage: Vec<_> = characters
                    .iter()
                    .filter(|(id, ..)| {
                        !able_ids.contains(id) && !bystanders.iter().any(|b| &b.0 == id)
                    })
                    .map(|(id, card, _, _)| (id.clone(), card.clone()))
                    .collect();
                llm.set_offstage(&offstage);
                llm.set_world(&cast_world);
            }

            //  「玩家点了谁」的预判队列：有导演掌握话筒时不用 —— 它会绕过导演
            //  先排好人（2026-12-26 殿侧那一轮：预判先排了一位，导演又三次点
            //  她，三次都被判无效）。谁先接话由导演这一次决定。
            if !addressed_checked && !director_owns {
                addressed_checked = true;
                if current_mentions.is_empty() && characters.len() > 1 && !said_is_only_inner_voice
                {
                    if let Some(llm) = director_llm
                        .as_ref()
                        .filter(|_| !director_degraded_this_turn)
                    {
                        let candidates: Vec<_> = characters
                            .iter()
                            .filter(|(id, _, _, _)| able_ids.contains(id))
                            .map(|(id, card, _, _)| {
                                let health = kernel.health(id).unwrap_or(HealthStatus::Normal);
                                let replies = kernel.reply_tally(id).unwrap_or(0);
                                (id.clone(), card.clone(), health, replies)
                            })
                            .collect();
                        let recent_turns: Vec<String> = repo
                            .recent_turns(&resolved.session, 5)
                            .map(|turns| {
                                turn_privacy
                                    .public_view(turns)
                                    .iter()
                                    .map(|t| format!("{}: {}", t.speaker, t.body))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let heard = dio_core::memory::strip_inner_voice(said);
                        addressed_queue = llm.addressed(&candidates, &recent_turns, &heard).into();
                        if !addressed_queue.is_empty() {
                            let names: Vec<String> = addressed_queue
                                .iter()
                                .map(|id| {
                                    characters
                                        .iter()
                                        .find(|(cid, ..)| cid == id)
                                        .map(|(_, card, ..)| card.core.name.clone())
                                        .unwrap_or_else(|| id.as_str().to_string())
                                })
                                .collect();
                            eprintln!("导演判定点名：{}", names.join("、"));
                        }
                    }
                }
            }
            //  队首若已说过或此刻接不了话，跳过它，取下一个。
            let mut addressed_next: Option<CharacterId> = None;
            while let Some(id) = addressed_queue.pop_front() {
                if able_ids.contains(&id) {
                    addressed_next = Some(id);
                    break;
                }
            }

            // Decide who responds: @-mention → director_llm → round-robin
            //
            //  Decay is checked BEFORE the director LLM so the inner loop can
            // actually stop. Without this, the LLM path would bypass decay
            // entirely and run forever (regression: 20k+ calls per user turn).
            let mut director_result: Option<CharacterId> = None;
            //  BUG-1 fix: set true on every path where the director LLM was
            // actually asked (i.e. every path except mention-bypass and decay).
            // Only then does a `None` result mean "the LLM failed".
            let mut director_should_have_decided = false;
            //  保存的提案可能只落盘、没有导入（手动路径）：那个 id 不在名册里，
            //  不能让它凭空说话；落到普通选人。
            let forced = forced_speaker
                .take()
                .filter(|id| characters.iter().any(|(cid, _, _, _)| cid == id));
            let target_character: Option<CharacterId> = if let Some(id) = forced {
                // 保存导演提案后，新角色已经在名册里：这一回合由它答。
                Some(id)
            } else if characters.len() == 1 {
                //  Single-char: auto-select the only character, no director needed.
                Some(characters[0].0.clone())
            } else if let Some(id) = addressed_next {
                //  被点名的人先开口：玩家的意思，不受衰减约束（与 `@` 同理）。
                Some(id)
            } else if !current_mentions.is_empty() {
                // @-mention always takes precedence (hard bypass, no decay).
                //
                //  它**故意**不受健康/场景过滤约束（既有契约，测试
                //  `mention_bypasses_health_filter` / `mention_bypasses_scene_filter`
                //  盯着它）：点名是用户的显式指令，不是调度意见。所以这里走
                //  `decide_responder`（池子 = 全名册）而不是带集合的那个方法 ——
                //  一次说完不需要额外约束它：mention 只在回合第一次迭代生效，
                //  那时还没人说过话。
                director.decide_responder(&current_mentions, &known, &mut rng)
            } else if (!director_owns
                && !force_next_selection
                && !director.should_continue(&mut rng))
                || !director.within_hard_cap()
            {
                // Decay says stop → hand the mic back to the user
                None
            } else if director_llm.is_some()
                && able_ids.len() == 1
                && (!card_request_available || first_director_pick_done)
                //  导演掌握话筒、已经有人说过：剩下的那一位接不接，还是交回玩家，
                //  仍要问导演。
                && !(director_owns && !spoken_this_turn.is_empty())
            {
                //  只剩一个能开口的人：「谁接话」没有可问的。还要问导演的只有
                //  「要不要加新人」，而那只在本回合第一次选人、且建角色的工具还
                //  在时才有意义 —— 回应玩家这句话时要不要有人登场。之后的接棒
                //  （前面的人都说过了）再问一遍，对话模型导演就是白发一次请求、
                //  解析出这唯一的 id。
                //  不算「导演该决定却没决定」，所以不动 director_should_have_decided。
                able_ids.first().cloned()
            } else if let Some(llm) = director_llm
                .as_ref()
                .filter(|_| !director_degraded_this_turn)
                //  省话模式：本轮已问过一次 director LLM 就不再问（后续选人
                //  落到最后的 round-robin 分支）。默认关闭，见
                //  `first_director_pick_done` 处的注释。
                .filter(|_| !(settings.director_economy_mode && first_director_pick_done))
            {
                //  BUG-9: skip the LLM call while degraded THIS TURN — the
                // Box stays in its Option, the flag clears on next user turn.
                director_should_have_decided = true;
                first_director_pick_done = true;
                // Decay allows another response → ask the director LLM
                let candidates: Vec<_> = characters
                    .iter()
                    // 候选 = 「本回合还能说话的人」（可交流 ∩ 未说过），从同一个
                    // 集合派生 —— 不在这里另算一遍过滤条件。
                    .filter(|(id, _, _, _)| able_ids.contains(id))
                    .map(|(id, card, _, _)| {
                        let health = kernel.health(id).unwrap_or(HealthStatus::Normal);
                        //  debt-2 phase 5: the director gets the raw reply
                        // tally, not `relation_depth`. The depth is a
                        // compatibility counter kept for old sessions; feeding
                        // it to the director is how "ten replies make a
                        // stranger" became a scheduling rule. A relationship is
                        // never passed here — it is the character's own, and
                        // the director has no business reading it.
                        let replies = kernel.reply_tally(id).unwrap_or(0);
                        (id.clone(), card.clone(), health, replies)
                    })
                    .collect();
                //  导演看的是「公开发生了什么」：隐身寄宿者对宿主的私语不在里面
                //  （否则导演会安排别人去接一句别人听不见的话），玩家的心声也剥
                //  掉。随身关系的标签更不进导演提示 —— 它只属于当事双方。
                let recent_turns: Vec<String> = turn_privacy
                    .public_view(
                        repo.recent_turns(&resolved.session, 5)
                            .map_err(|e| AppError::Memory(format!("cannot read history: {e}")))?,
                    )
                    .iter()
                    .map(|t| format!("{}: {}", t.speaker, t.body))
                    .collect();

                //  本回合谁已经按什么顺序说过：导演据此判断这句话回应够了没有，
                //  该接着点人还是交回玩家（只在导演掌握话筒时给）。
                let turn_order: Vec<(CharacterId, String)> = if director_owns {
                    spoken_this_turn
                        .iter()
                        .map(|id| {
                            let name = characters
                                .iter()
                                .find(|(cid, ..)| cid == id)
                                .map(|(_, card, ..)| card.core.name.clone())
                                .unwrap_or_else(|| id.as_str().to_string());
                            (id.clone(), name)
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                llm.set_turn_order(&turn_order, director_owns);
                //  导演说「交回玩家」或给了无效答复（掌握话筒时）：本回合到此为止。
                let mut director_yielded = false;
                let mut director_invalid: Option<String> = None;

                //  Retry with exponential backoff. If all attempts fail,
                // silently fall back to round-robin for the remainder of this turn.
                let max_retries = settings.director_max_retries;
                let base_delay = settings.director_retry_base_delay;
                let mut last_err_msg = String::new();
                for attempt in 0..max_retries {
                    //  一次说完 + 健康过滤的兜底：导演只能点「本回合还能说话的人」。
                    //  真实的导演实现在解析响应时已经拿候选校验过
                    //  （`InvalidResponse`），这一层让别的实现 —— 测试替身、将来
                    //  换的模型 —— 也绕不过这条规则。
                    //  #53 activity stamp: the owner's idle rule counts ANY of
                    //  the four lanes firing, and the director's decision is
                    //  one of them. Stamped before the call rather than after
                    //  so a slow or failing request still counts as "the user
                    //  was active just now" — a timeout is not quiet.
                    crate::world_activity::record_llm_activity();
                    //  心跳区：黄色「处理请求中」。写在**每次**尝试之前，所以退避
                    //  之后的重试也会亮回来 —— 那一格该一直亮着，直到这一次有结果。
                    writeln!(out, "{LANE_DIRECTOR} working").map_err(io_failed)?;
                    //  Stage 1d: the director gets the same card tool as the
                    // chat LLM, but only when the switch is on and it has not
                    // already asked this turn — otherwise the prompt must not
                    // advertise it. It needs no queue: the tool stages a draft,
                    // and a draft costs nothing.
                    let card_gen = if card_request_available {
                        Some(crate::director_llm::CardGenSubmitter {
                            cards_dir: args.cards.as_str(),
                            session: &resolved.session,
                            available: &mut card_request_available,
                            position: player_pos.as_ref(),
                        })
                    } else {
                        None
                    };
                    //  导演听见的是这句话公开的那一半。整句都是心声时只说「玩家在
                    //  心里说了一句话」—— 候选池此时只剩寄宿者，导演要知道这一轮
                    //  为什么只有这几个人可选，但不该读到心声本身。
                    let said_for_director = if said_is_only_inner_voice {
                        "（玩家在心里说了一句话，只有寄宿在玩家身上的角色听得见）".to_string()
                    } else {
                        dio_core::memory::strip_inner_voice(said)
                    };
                    let decision = (if director_retry {
                        llm.decide_after_rejection(
                            &candidates,
                            &recent_turns,
                            &said_for_director,
                            card_gen,
                        )
                    } else {
                        llm.decide(&candidates, &recent_turns, &said_for_director, card_gen)
                    })
                    .and_then(|id| {
                        if able_ids.contains(&id) {
                            Ok(id)
                        } else {
                            Err(crate::director_llm::DirectorError::InvalidResponse(
                                format!("{} has already spoken in this turn", id.as_str()),
                            ))
                        }
                    });
                    // 导演刚登记了一张提案：这一回合停在半空，通知宿主后回到等
                    // 输入处。用户行已经在库里，角色行还没有 —— 这就是暂停的形状。
                    if let Some(held) = crate::card_gate::active(&pending_store, &resolved.session)
                        .map_err(|e| AppError::Io(format!("cannot read card proposals: {e}")))?
                    {
                        if !known_proposals.contains(&held.id) {
                            writeln!(out, "{}", crate::card_gate::proposal_line(&held))
                                .map_err(io_failed)?;
                            continue 'outer;
                        }
                    }
                    match decision {
                        Ok(id) => {
                            //  心跳区：上一次请求成功了（#71）。detail 带上选中的
                            //  人 —— hover 时「上轮点了谁」是玩家最想看的一格。
                            let chosen = characters
                                .iter()
                                .find(|(cid, ..)| *cid == id)
                                .map(|(_, card, ..)| card.core.name.clone())
                                .unwrap_or_else(|| id.as_str().to_string());
                            director_result = Some(id);
                            writeln!(out, "{LANE_DIRECTOR} ok {chosen}\n").map_err(io_failed)?;
                            // Success after retry — notify user recovery
                            if attempt > 0 {
                                //  重试闲聊走 stderr：它是运维诊断，对玩家零价值。
                                //  写到 stdout 会被 Tauri 读线程当成上一条回复的
                                //  续行，粘进角色台词里（所有者 2026-10-26 真机看到
                                //  的就是这个）。
                                eprintln!("⚠ 导演 LLM 恢复（第 {} 次重试成功）", attempt + 1);
                            }
                            break;
                        }
                        Err(crate::director_llm::DirectorError::PlayerTurn)
                            if director_owns && !spoken_this_turn.is_empty() =>
                        {
                            director_yielded = true;
                            writeln!(out, "{LANE_DIRECTOR} ok 玩家\n").map_err(io_failed)?;
                            break;
                        }
                        //  掌握话筒时，答非所问不重试：重试三次再轮转，正是那一轮
                        //  「同一个人被点三次、最后轮到别人」的来路。
                        Err(crate::director_llm::DirectorError::InvalidResponse(msg))
                            if director_owns =>
                        {
                            last_err_msg = msg.clone();
                            director_invalid = Some(msg);
                            break;
                        }
                        Err(e) => {
                            last_err_msg = e.to_string();
                            if attempt + 1 < max_retries {
                                // Exponential backoff: base_delay * 5^attempt,
                                // capped at 25s — same 1/5/25 schedule as
                                // `dio_llm::hub::backoff_delay`.
                                let delay_ms = (base_delay.as_millis() as u64)
                                    .saturating_mul(5u64.saturating_pow(attempt))
                                    .min(25000);
                                eprintln!(
                                    "⚠ 导演 LLM 失败（第 {}/{} 次），{}ms 后重试: {}",
                                    attempt + 1,
                                    max_retries,
                                    delay_ms,
                                    last_err_msg
                                );
                                //  心跳区：黄色的「重试中」——这一格正是所有者描述
                                //  的「一次请求失败了，正在指数退避重试」。
                                writeln!(
                                    out,
                                    "{LANE_DIRECTOR} retrying {}/{} {}ms",
                                    attempt + 1,
                                    max_retries,
                                    delay_ms
                                )
                                .map_err(io_failed)?;
                                if crate::round_cancel::sleep(std::time::Duration::from_millis(
                                    delay_ms,
                                )) {
                                    break;
                                }
                            }
                        }
                    }
                }

                //  The director's record: the exact question it was asked and
                // the verdict it returned. This is the only proof on disk that
                // the director LLM was reached rather than silently bypassed
                // (mention, decay, hard cap, or the BUG-9 degraded turn).
                //
                //  A dump that cannot be written is reported and swallowed:
                // losing an instrument must not lose a turn.
                if let Some(dump_path) = args.dump_chat.as_deref().map(std::path::Path::new) {
                    let mut body = String::new();
                    body.push_str(&format!("said: {}\n", said.trim()));
                    body.push_str(&format!(
                        "candidates: {}\n",
                        candidates
                            .iter()
                            .map(|(id, card, health, replies)| format!(
                                "{} ({name} / {health:?} / replies={replies})",
                                id.as_str(),
                                name = card.core.name,
                            ))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                    //  一次说完：本回合已经说过话的人被排除在候选之外。这条比
                    //  `replies=` 更重要 —— 它说明的是**本回合**，而 `replies` 是
                    //  会话累计（导演看不出“刚刚是谁说的”）。
                    if !spoken_this_turn.is_empty() {
                        body.push_str(&format!(
                            "spoken this turn (excluded): {}\n",
                            spoken_this_turn
                                .iter()
                                .map(|id| id.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ));
                    }
                    body.push_str("recent turns:\n");
                    for turn in &recent_turns {
                        body.push_str(&format!("  {turn}\n"));
                    }
                    body.push_str(&format!(
                        "outcome: {}\n",
                        match &director_result {
                            Some(id) => format!("selected {}", id.as_str()),
                            None if director_yielded => "player".to_string(),
                            None if director_invalid.is_some() =>
                                format!("invalid: {last_err_msg}"),
                            None => format!("failed after {max_retries} attempts: {last_err_msg}"),
                        }
                    ));
                    if let Err(err) = crate::dump_chat::append_section(dump_path, "director", &body)
                    {
                        eprintln!("!! director dump write failed: {err}");
                    }
                }

                if director_result.is_some() {
                    director_result.clone()
                } else if director_yielded {
                    //  导演判定这句话回应够了：话筒交回玩家。不是失败。
                    director_should_have_decided = false;
                    None
                } else if director_invalid.is_some() && !spoken_this_turn.is_empty() {
                    //  已经有人接过话，导演又答不出有效的下一位：按所有者的规则
                    //  当作交回玩家，不再轮转硬塞一个人。
                    director_should_have_decided = false;
                    writeln!(out, "{LANE_DIRECTOR} ok 玩家\n").map_err(io_failed)?;
                    eprintln!("⚠ 导演答复无效，交回玩家：{last_err_msg}");
                    None
                } else {
                    //  `@note`：这是**行为变化**（这一轮改成轮转选人），玩家该
                    //  知道，但必须以运行时小字出现 —— 不带前缀会被拼进上一条
                    //  台词，读起来像角色说了句警告。
                    //
                    //  前面那句 `writeln!(out)` 是必须的：提示符 `> ` 由
                    //  `next_line` 写出、**没有换行**，不先关掉这行，实际输出是
                    //  `> @note ⚠ …` —— 前缀对不上，前端照样当成续行。`@turn`
                    //  踩过同一个坑。
                    //  心跳区：红色「搁置」——连续失败到上限，这一轮不再问它。
                    writeln!(out, "{LANE_DIRECTOR} parked {max_retries}").map_err(io_failed)?;
                    writeln!(out).map_err(io_failed)?;
                    writeln!(
                        out,
                        "@note ⚠ 导演 LLM 持续失败（{} 次），本轮降级 round-robin: {}",
                        max_retries, last_err_msg
                    )
                    .map_err(io_failed)?;
                    // Decay was already checked; pick from 「本回合还能说话的人」——
                    // 昏迷/离场的人不在里面（Hark #9 阻塞 1：老代码从全名册里挑，
                    // 恰好能挑中昏迷的人）。
                    let idx = director.round_robin_index() % able_ids.len();
                    able_ids.get(idx).cloned()
                }
            } else {
                // No director LLM — rule-based round-robin (includes decay), and
                // it picks from the same set. `decide_responder` cannot do that:
                // its roster argument only resolves `@` mentions, the selection
                // reads the director's own table (Hark #9 阻塞 2).
                director.decide_responder_from(&current_mentions, &known, &able_ids, &mut rng)
            };

            //  BUG-1 fix: distinguish "decay stopped the loop" (a normal,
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
                //  BUG-9: set the flag, DON'T drop the Box. The LLM instance
                // survives; the next user turn clears the flag and retries.
                director_degraded_this_turn = true;
            }

            let target_character = match target_character {
                Some(ch) => {
                    force_next_selection = false;
                    ch
                }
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

            director.advance_round_robin();
            if director_owns {
                director_picks_this_turn += 1;
            }

            writeln!(out, "@speaker {}", target_character.as_str()).map_err(io_failed)?;
            let phase_head = format!(
                "{PHASE} {} {}",
                target_character.as_str(),
                gender_key(&card.core.gender)
            );
            writeln!(out, "{phase_head} start").map_err(io_failed)?;

            // Perspective filtering: each character can only see dialogue from other characters in the same scene
            //
            // # Why the ids are re-fetched
            //
            // A `ConversationTurn` carries no id — its own documentation says
            // "No timestamp and no id", because duplicating them would create
            // "a second, competing history of the same turns". So the verdict
            // this filter reaches cannot be written against the turn it is
            // about unless the turn records are read alongside it.
            //
            // `windowed_history` does exactly two things — `recent_turns` with
            // the window's bound, then `window.apply` — so doing them here
            // instead of calling it yields the *same* `WindowedHistory` with
            // the records still in hand. The window decides everything from what
            // it is given, so the two paths cannot disagree about which turns
            // are kept.
            //
            // # The bound
            //
            // The window is per **observer** (`apply_for_observer`): it counts
            // this character's own lines, because a record count covers ten
            // rounds with one character on stage and five with three. That makes
            // the bound a different number from `fetch_limit`'s — twenty of one
            // character's lines are spread across as many records as the other
            // participants fill in between. `fetch_span(participants)` is
            // `dio_core`'s answer, not one chosen here, and it is the reason
            // this call no longer needs a slack constant of its own to mirror:
            // the window owns the whole bound, so there is nothing local left to
            // drift from it.
            //
            // It also does not have to bound the *rounds* or the *records*:
            // `apply_for_observer` takes the tightest of three boundaries — the
            // turn budget, a cap in rounds, and a cap in records — so a character
            // that has been silent for hundreds of rounds cannot spend its one
            // remaining turn on a window that reaches back to where it last
            // spoke, and a scene with sixteen voices a round cannot turn twenty
            // rounds into three hundred records of prompt. `fetch_span` already
            // includes the record cap in its own arithmetic, which is why adding
            // that cap needed no new number here.
            //
            // `participants` counts the user plus everyone on the roster, not
            // just who is in this scene: the roster is the larger number, so the
            // span errs long, and the surplus rows are dropped by the window
            // like any other.
            //
            // # Why the write is batched
            //
            // This is the hot path. The window is walked per observer on every
            // reply — a window of 20 with a cast of 4 is 80 judgements each
            // time — and one synchronous INSERT per pair would put a lock
            // acquire and a disk sync on every one of them.
            let mut visibility_verdicts: Vec<(String, String, &str)> = Vec::new();
            let trail = {
                //  读取失败不等于「从未移动」：后者是合法状态（开局放置后
                //  没动过，此刻即过去），前者是基础设施故障。这里与回声路径
                //  （listening_trails 的 Err 分支）同一裁决 —— 警告后退回
                //  「此刻」判据，让失败可诊断，而不是把它静默伪装成
                //  「从未移动」。降级方向保持一致：不在这里改判「失忆」，
                //  一次读抖动抹掉一个角色的全部记忆是更糟的失败。
                let stops = match repo.scene_trail(&resolved.session, &target_character) {
                    Ok(stops) => stops,
                    Err(e) => {
                        eprintln!(
                            "⚠ 无法读取 {target_character} 的场景轨迹，本回合退回「此刻」判据: {e}"
                        );
                        Vec::new()
                    }
                };
                let present = kernel
                    .position(&target_character)
                    .map(|p| p.hearing_path())
                    .unwrap_or_default();
                //  私语与心声：场景之外的那道闸跟着轨迹走（见 `dio_core::memory::privacy`）。
                //  地图完全为空时这是一屋：窗口、总结、审计（视角高亮读的那张表）
                //  都不按地点筛。
                dio_core::memory::SceneTrail::new(stops, present)
                    .with_privacy(turn_privacy.clone())
                    .with_one_room(
                        repo.scene_map_is_empty(resolved.session.as_str())
                            .unwrap_or(false),
                    )
            };
            //  # 读多少行：按需要读，不按我估的固定跨度
            //
            //  以前一次读 `fetch_span(人数)` 行，读回什么算什么。那个数是
            //  「一次读够、别每轮多次查库」的估计，v32 之前成立 —— 每一行都
            //  能用。加上可见性过滤之后不成立了：一个大部分时间不在场的
            //  角色，一页里只挑得出几句，切点找不到，而找不到的原因不是
            //  「他没听过」，是「没读到」。
            //
            //  改成往回读：切点没落在已取到的范围里，就再往前读一页；读到
            //  会话开头就停。界是历史本身，不是某个常数。
            let mut span = window.fetch_span(characters.len().saturating_add(1));
            let (visible, history, verdict_of, records) = loop {
                let fetched = repo
                    .recent_turns(&resolved.session, span)
                    .map_err(|e| AppError::Memory(format!("cannot read the conversation: {e}")))?;
                //  读回来的行数少于要的，只有一种解释：已经读到会话开头。
                //  这是唯一可靠的「到底了」信号 —— 下面那个 `more_before` 说
                //  的是「窗口在切片里砍掉了东西」，不是「前面没有东西」。
                let reached_start = fetched.len() < span;
                //  先过私密那道闸：隐身寄宿者对宿主的私语不在旁人的流里，玩家
                //  的心声只有寄宿者读得到（其他人拿到剥掉心声的版本；整句心声
                //  的那一行对他们不存在）。放在「数轮数」之前 —— 一句没听见的
                //  话不该占一个人窗口的名额。
                let fetched = trail.perceive(&target_character, fetched);
                //  # 先数后筛（owner 2026-11-19）：窗口判定范围，经历判定看不看
                //  ①② 数轮数、切点吸附用户话都在**未筛**的流上：轮数与消息帽
                //  数的是对话本身的轮 —— 别人在另一间屋子的话占范围的名额、
                //  不给内容。缺席者的窗口因此是「最近 N 轮里他经历过的部分」；
                //  更早的经历由滚动总结（同一条判据）携带，不让旧场景的内容
                //  顶进窗口（轮数下限的本意是回答当前场景）。
                let raw: Vec<&dio_core::transcript::TurnRecord> = fetched
                    .iter()
                    .filter(|t| t.superseded_by.is_empty())
                    .collect();
                let start = window.window_start_index(&raw, &target_character);
                let cut_seq = raw.get(start).map(|t| t.seq);
                let judged = dio_core::memory::judge_turns(&target_character, &fetched, &trail);
                let verdicts: std::collections::HashMap<String, &'static str> = judged
                    .iter()
                    .map(|(record, verdict)| (record.id.as_str().to_string(), verdict.as_str()))
                    .collect();
                //  ③④ 取交集：经历判定（`judge_turns`，簇成员的等价判据）∧
                //  范围（切点之后）。筛子必须是场景判定而不是簇成员 —— 远程
                //  消息（`@` 强拉）的 `scene_id` 是说话人自己的站位，却落在
                //  玩家所在段里，按簇成员筛会把没听见的人算进来。
                let visible: Vec<dio_core::transcript::TurnRecord> = judged
                    .iter()
                    .filter(|(_, verdict)| verdict.is_visible())
                    .filter(|(record, _)| cut_seq.map_or(true, |cut| record.seq >= cut))
                    .map(|(record, _)| (*record).clone())
                    .collect();
                let history = dio_core::window::WindowedHistory {
                    turns: visible.iter().map(|t| t.to_conversation_turn()).collect(),
                    more_before: start > 0,
                    first_seq: cut_seq,
                    summary: None,
                };
                //  审计写的是「这个窗口跨过的那一段里的每一条」，不是「给出去
                //  的那些」。只记给出去的，表里永远不会有一条 `dropped` —— 而
                //  「谁没听到什么」正是这张表要回答的问题，开发者视图和事后
                //  审计都靠它。`unknown` 同样要记：它说的是缺数据，不是跨场景。
                let records: Vec<dio_core::transcript::TurnRecord> = match cut_seq {
                    Some(first_seq) => fetched
                        .iter()
                        .filter(|t| t.superseded_by.is_empty() && t.seq >= first_seq)
                        .cloned()
                        .collect(),
                    None => Vec::new(),
                };
                //  切点落在已取到的范围里（窗口砍掉了东西）就没有再读的必要；
                //  没落在且还没到底，说明前面还有没读到的，一页一页往前翻。
                if reached_start || history.more_before {
                    break (visible, history, verdicts, records);
                }
                span = span.saturating_mul(2);
            };
            //  审计与视角在这里分开：`records` 是窗口跨过的那一段（含被挡掉
            //  的），只用来写审计；`visible` 决定模型看到什么。两者不再互相
            //  决定 —— 以前审计跟着可见行走，于是"没听到"永远没有记录。
            for record in &records {
                if let Some(verdict) = verdict_of.get(record.id.as_str()) {
                    visibility_verdicts.push((
                        record.id.as_str().to_string(),
                        target_character.as_str().to_string(),
                        verdict,
                    ));
                }
            }

            if !visibility_verdicts.is_empty() {
                if let Err(e) =
                    repo.record_visibility_batch(&resolved.session, &visibility_verdicts)
                {
                    // Warned rather than fatal. The filter has already decided
                    // what this character sees; it is the *record* of that
                    // decision that failed, and ending a conversation over an
                    // audit row the model never reads is a bad trade.
                    eprintln!("⚠ 可见性判定写入失败：{e}");
                }
            }

            let history = if let Some(writer) = writer.as_ref() {
                if history.more_before && history.summary.is_none() {
                    let before_seq = history.first_seq.unwrap_or(0);
                    //  # 总结读的是这个角色听过的，不是这场对话发生过的
                    //
                    //  窗口那一段已经按 `judge_turns` 过滤了，窗外的旧行一直是
                    //  原样交给总结器的。总结进 120 槽（对话提示），于是没听过
                    //  的内容经摘要重新渗回提示 —— 和窗口那一道正好相反方向：
                    //  那边丢，这边渗，两边都不报错，只是模型记错了自己知道
                    //  什么。判据用同一条 `trail`，窗内窗外一个规则。
                    match dio_core::window::audible_turns_before(
                        &repo,
                        &resolved.session,
                        &target_character,
                        before_seq,
                        20,
                        &trail,
                    ) {
                        Ok(heard) => {
                            if heard.is_empty() {
                                //  窗外没有一句是他听过的。不调模型：没有内容可
                                //  总结，而一句「摘要：无」进提示只会让模型以为
                                //  自己漏了什么。窗口就是他听过的全部。
                                history
                            } else {
                                //  窗外的旧行同一道私密闸：总结器不能把心声或
                                //  私语从后门塞回提示。
                                let heard = trail.perceive(&target_character, heard);
                                let summary = writer.summarize(&heard).ok();
                                WindowedHistory { summary, ..history }
                            }
                        }
                        Err(_) => history,
                    }
                } else {
                    history
                }
            } else {
                history
            };

            //  The window the model is shown must not contain the line this
            // turn is answering.
            //
            //  The user's words are written before the model is called, so a
            // turn that never completes still leaves a record — and the window
            // read from the store therefore includes them. Without removing
            // that line here it reaches the prompt twice: once as
            // `conversation.recent_context` and again as
            // `user.current_user_input`, and the second copy is the one the
            // module contract says "is not marked as the thing being answered".
            //
            //  Built after the summary merge so it carries it. A summary of
            // what came before the window is part of what the model is told,
            // and dropping it here would have quietly capped the window at
            // `max_turns` turns of the most recent conversation while the
            // compressed remainder went unread.
            //
            //  By **row**, not by position. The old rule dropped the last turn
            //  on the theory that "the window is read newest-last and a user
            //  line is written newest, so the last turn is the one just
            //  persisted". That assumed the perspective filter always passes
            //  the user's line through — false for a remote `@` reply: the
            //  user's line is said where the player stands, so it is dropped
            //  for an observer elsewhere, and the last visible turn is the
            //  observer's own previous line. The positional rule ate it
            //  (story11: the forced speaker forgot what it had just said).
            //  Removing by id leaves a window that never contained the line
            //  untouched.
            let past: WindowedHistory = WindowedHistory {
                turns: without_answering_turn(&history.turns, &visible, context_answering.as_ref()),
                ..history.clone()
            };

            //  `ConversationTurn` deliberately carries no seq, so the seqs that
            //  line up with `past.turns` are recovered from the window's kept
            //  records: `apply_for_observer` builds its turns from exactly the
            //  non-superseded visible rows at or after `first_seq`, in order.
            //  The in-flight user line is the one dropped above, so it is
            //  dropped here too.
            let past_seqs: Vec<u64> = match history.first_seq {
                Some(first_seq) => visible
                    .iter()
                    .filter(|t| t.superseded_by.is_empty() && t.seq >= first_seq)
                    .map(|t| t.seq)
                    .collect(),
                None => Vec::new(),
            };

            //  当前这句话在这个角色耳朵里是什么样：寄宿者原样读到心声，其他人
            //  拿到剥掉心声的那一半。判据是这一行的私密记录（写入那一刻的寄宿者），
            //  记录缺席时按「没有读者」剥掉。
            let said_for_target: String = match answering.as_ref() {
                Some(turn_id)
                    if dio_core::memory::has_inner_voice(said)
                        && !turn_privacy
                            .row(turn_id.as_str())
                            .is_some_and(|r| r.inner_readers.contains(&target_character)) =>
                {
                    dio_core::memory::strip_inner_voice(said)
                }
                None if dio_core::memory::has_inner_voice(said) => {
                    dio_core::memory::strip_inner_voice(said)
                }
                _ => said.to_string(),
            };
            let mut inputs = turn_inputs(&card, &said_for_target, &past)?;
            //  Fill each turn's cluster provenance. The composer uses it to
            //  decide where a new segment starts and which marker to write; a
            //  line the store cannot answer for keeps an empty string, and the
            //  composer does not guess.
            if let Some(rc) = inputs
                .conversation
                .as_mut()
                .and_then(|conv| conv.recent_context.as_mut())
            {
                let seqs: Vec<u64> = past_seqs.iter().copied().take(rc.node.len()).collect();
                if seqs.len() == rc.node.len() {
                    match repo.cluster_marks(&resolved.session, &seqs) {
                        Ok(marks) => {
                            for (turn, seq) in rc.node.iter_mut().zip(seqs.iter()) {
                                if let Some((cluster_id, opened_by)) = marks.get(seq) {
                                    turn.cluster_id = cluster_id.clone();
                                    turn.scene_opened_by = opened_by.clone();
                                }
                            }
                        }
                        //  A missing marker is "unknown", which the composer
                        //  already renders as no transition line. Failing the
                        //  whole turn over a read that only sharpens wording
                        //  would be the worse trade.
                        Err(e) => eprintln!("⚠ 读取簇标记失败：{e}"),
                    }
                }
            }
            //  The world's rules, on the first turn of the session and never
            // again. After this the sliding window carries them out on its own,
            // so nothing here — or anywhere else — has to keep them pinned.
            //
            //  Read *before* the injection, and every turn. The flag is
            // consumed on read, so a turn that returns early below still spends
            // it rather than leaving it armed for a turn that already said its
            // line.
            //
            //  Keyed by the character about to answer, so `/lore <id>` puts
            // one character back on the world instead of making the whole cast
            // re-read it. Falls back to the session-wide row inside the store,
            // which is what the world page's button arms.
            //
            // Three states, and `Some(None)` is not `Some(Some(""))`:
            // nothing armed, armed with the lorebook, armed with text.
            let lore_replay = repo
                .take_lore_replay(&resolved.session, target_character.as_str())
                .unwrap_or_else(|e| {
                    eprintln!("⚠ 读取设定重播标记失败：{e}");
                    None
                });
            //  The world is told to the model once, on the opening turn, and
            // after that it is left to the sliding window.
            //
            //  The window read above is the store, and the store now holds the
            // line this turn is about to answer: the user's words are written
            // before the model is called, so that a turn the model never
            // completes still leaves a record. That makes a one-turn conversation
            // indistinguishable from a one-turn history, and asking "is the
            // window empty" here would answer "no" on the opening turn and stop
            // the world being sent at all.
            //
            //  So the line in flight is removed before the question is asked.
            // By position, not by text: the window is read newest-last, a user
            // line is written newest, and the perspective filter above passes
            // user turns through untouched — so the last turn is the one just
            // persisted. Matching on the body instead would drop an earlier
            // identical line, which is the very thing `--retry` produces.
            crate::lorebook_inject::inject_lorebook_for(
                &mut inputs,
                &past,
                &path,
                &resolved.session,
                //  Passed through whole. `map(...unwrap_or_default())` would
                // turn `Some(None)` and `Some(Some(""))` into the same value,
                // which is the collapse the store's return type exists to
                // prevent — replay the world and inject nothing are not the
                // same prompt.
                lore_replay.clone(),
                &target_character,
            );
            //  `is_some()` on a clone rather than the moved value: the flag
            // has to stay readable after being handed to the injector, because
            // "injected" and "the user was told" are the same fact and one of
            // them would otherwise be a second lookup that can disagree.
            let lore_was_armed = lore_replay.is_some();
            if lore_was_armed {
                // Not a debug line. A replay the user cannot see is a world
                // appearing and vanishing with no explanation, and the next
                // thing they would do is assume the command did nothing.
                writeln!(out, ">> 设定已重新注入本轮。").map_err(io_failed)?;
            }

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

            let retrieval_query = RetrievalQuery::new(
                memory_scope,
                &said_for_target,
                cooldown_memory_ids,
                penalty_memory_ids,
            );

            //  feat/worldview slice 5: read the character's current reading once
            // per turn, before the render, and hand it to whichever branch runs.
            //
            // Read here rather than inside each branch because the three branches
            // below must not be able to disagree — a turn that got a reading
            // because the embedding backend happened to be unavailable would make
            // the character's opinion depend on the host's configuration.
            //
            // A read failure yields `None` and a line on the terminal, and the
            // turn continues. The alternative is ending a conversation because a
            // supplementary opinion could not be loaded, which is a bad trade for
            // a few hundred characters of context.
            let role_world =
                role_world_inject::current_reading(&repo, &resolved.session, &target_character);

            //  工具清单在渲染**之前**就位。它是 Composer 槽位表上的一行
            //  （slot 180），而 Composer 跑在下面那条渲染路径里 —— 原来它是
            //  渲染之后被手工拼成最后一段的，于是它的顺序与压缩语义没有任何
            //  地方声明，全靠拼接位置碰巧对。下面那条自检句（slot 185）同一
            //  个道理：它原本也是渲染后手工 append 的，清单进表后被默默挤到
            //  了清单后面。
            //
            //  How many user turns this session has already had. This is the
            // same unit the divergence counter and the self-write backstop both
            // use — one user turn, however many characters answered it — so the
            // role-anchor gate and those two agree on what "turn 50" is without
            // any of them being rescaled to character replies.
            //  Counted from the transcript rather than kept in a counter of
            // our own, so it survives a restart and cannot drift from the
            // record. Only user turns count — a turn where three characters all
            // answered is still one turn, which is the same unit the divergence
            // counter and the self-write backstop use.
            //  Read at most `unlock_at + 1` turns, not the whole session. The
            // count only has to distinguish "before the gate" from "at or after
            // it", so anything past that is a number nobody looks at — and
            // reading a 700-turn transcript on every turn is a cost that grows
            // with the story for no gain. `+ 1` is what makes the comparison
            // exact: a session with `unlock_at` user turns already has the
            // tool, and that case is distinguished from one turn short of it.
            let user_turns_so_far = {
                // Zero means the gate is off and the count is unused.
                let cap = settings.role_anchor_unlock_turn.saturating_add(1);
                let mut seen = 0_u32;
                if cap > 0 {
                    if let Ok(turns) = repo.recent_turns(
                        &resolved.session,
                        // A user turn plus its replies, generously.
                        cap as usize * 8 + 64,
                    ) {
                        for turn in &turns {
                            if turn.kind == dio_core::memory::SourceType::UserMessage {
                                seen += 1;
                                if seen >= cap {
                                    break;
                                }
                            }
                        }
                    }
                }
                seen
            };

            //  `set_own_companion` 只给此刻真能用它的人（追随且允许离开、寄宿且
            //  允许自行现身）。读这一刻的库：这一轮里它可能刚被设置页改过。
            let own_bond = repo
                .load_companion_state(&resolved.session, &target_character)
                .unwrap_or_default();
            let companion_tool = crate::companion::self_tool_available(&own_bond);
            let tool_list = {
                let mut specs = crate::chat_tools::chat_tool_specs_gated(
                    //  The turn this reply belongs to. `user_turns_so_far`
                    // counts what is already on disk, and this reply's user turn
                    // is persisted before the model is called, so it is already
                    // included — adding one would skip the tool's first turn.
                    user_turns_so_far,
                    settings.role_anchor_unlock_turn,
                    //  The card tool is withheld here and in the native list by
                    // the same predicate, so the prompt and the wire agree.
                    settings.card_tool_enabled && card_request_available,
                );
                if companion_tool {
                    specs.push(crate::chat_tools::companion_tool_spec());
                }
                crate::tool_call::render_tools_section(&specs)
            };

            //  ❷+❸ 工具清单的末尾：`### 指代他人` 小节 + 卡缺席那句。
            //
            //  ❸ 「指代他人」并进工具清单（Goose 的做法：讲工具用法的文字
            //  跟工具在一起）。它讲的写法来自 `perceive_nearby` 的返回 ——
            //  角色模型能拿到的合法 id 只有那些，这一节必须与那份清单同处
            //  一段。原来的独立段 `system.reference_others` 取消：它不在
            //  Composer 的槽位表里，吊在清单后面既不伦不类，又把
            //  `user.current_user_input` 挤到了两段系统文字中间。
            //
            //  自己的 id 与名字运行时才知道 —— 名字取名册给这个角色用的
            //  那个（与历史台词前缀同源），不硬编码。
            let reference_section = dio_llm::prompt::reference_others_section(
                &target_character,
                reference_names.label_for(&target_character),
            );
            //  ❷ 末尾那句说清卡不在提示里（原先后半句是「已注入」的假话，
            //  按轮次分两句还会在同一轮里自相矛盾）。
            inputs.tools = Some(Annotated::new(
                dio_core::runtime_input::ToolInventory {
                    text: format!("{tool_list}\n\n{reference_section}\n\n{CARD_ABSENCE_NOTE}\n"),
                },
                //  这两个值必须与 `composer::static_annotation` 的 180 号行
                //  一致 —— 表是唯一真源，带错的轴是一个硬错误，不是一个警告。
                dio_core::axes::Priority::Tail,
                dio_core::axes::Compressibility::Forbidden,
            ));

            //  **S2: the pre-speech self-check.** Table row 185 — the last
            // standing segment of the prompt, right after the tool list it
            // answers to. It used to be pushed onto the finished render, which
            // meant the one segment that says "before you open your mouth" sat
            // wherever the concatenation happened to leave it.
            //
            // Appended to the base render, not to the per-iteration request,
            // so it survives every iteration of the tool loop rather than
            // appearing on the first pass and vanishing once a tool result
            // pushed it off the end.
            //
            // The condition is co-scene company, and it is deliberately coarse —
            // see `dio_core::self_check` for why a named-or-mentioned rule was
            // rejected: every way it misses does so silently, while a
            // false-positive costs one sentence of self-examination. The
            // position comes from the kernel rather than from the roster
            // argument, because the kernel is what the Director and the state
            // settlement read, and a check keyed on a different source would
            // be a check about a different world.
            //
            // No tool is called and no state is written here. The character is
            // asked to carry what it already knows into how it speaks; the
            // state tools remain the path for a state that genuinely changed,
            // exactly as before.
            //  「有没有别人在场」不算隐身寄宿者：对这个角色来说它不在场。
            let perceivable_positions: std::collections::HashMap<_, _> = kernel
                .character_positions()
                .into_iter()
                .filter(|(id, _)| companion_book.can_perceive(&target_character, id))
                .collect();
            //  一屋（地图完全为空）里名册上的每个别人都在场。
            let self_check_line = if repo
                .scene_map_is_empty(resolved.session.as_str())
                .unwrap_or(false)
            {
                dio_core::self_check::pre_speech_self_check_in_one_room(
                    &target_character,
                    &perceivable_positions,
                )
            } else {
                dio_core::self_check::pre_speech_self_check(
                    &target_character,
                    kernel.position(&target_character).ok().as_ref(),
                    &perceivable_positions,
                )
            };
            if let Some(line) = self_check_line {
                inputs.self_check = Some(Annotated::new(
                    dio_core::runtime_input::PreSpeechSelfCheck { text: line },
                    //  与 185 号行同一对值；自检句是不可改写的整句。
                    dio_core::axes::Priority::Tail,
                    dio_core::axes::Compressibility::Forbidden,
                ));
            }

            // Model preference: bge-small-zh (fast, Chinese-native) first, then
            // e5-small. Both are optional — the runtime dylib and model dir are
            // supplied by the user, so absence is a normal state, not an error.
            // Any semantic failure degrades to lexical below; nothing about the
            // backend is written into the conversation stream.
            // 用户门槛只对 bge 生效：e5 的平方余弦分布与 bge 的原始余弦不在
            // 同一区间，套用 bge 的门槛会让几乎所有记忆都通过，等于关掉精度
            // 优先。e5 因此沿用其独立实测门槛，不受这个设置项影响。
            //  「我在回想往事…」只在真有往事可想时出现。原先每条回复都打这一行
            //  —— 没有一条记忆的角色也「在回想」，所有者看到的是「角色老在读记
            //  忆却从来不写」（2026-12-26）。
            let has_memories = {
                use dio_core::memory::CharacterMemoryRepository as _;
                repo.memories_for(&dio_core::memory::CharacterMemoryScope::new(
                    resolved.session.clone(),
                    target_character.clone(),
                ))
                .map(|m| !m.is_empty())
                .unwrap_or(false)
            };
            if has_memories {
                writeln!(out, "{phase_head} recall").map_err(io_failed)?;
            }
            let bge = dio_retrieval::embedding::real::OnnxE5SmallBackend::shared_bge_from_env();
            let (embedding, threshold_override) = match bge {
                Ok(bge) => (Ok(bge), Some(settings.semantic_recall_threshold)),
                Err(_) => (
                    dio_retrieval::embedding::real::OnnxE5SmallBackend::shared_from_env(),
                    None,
                ),
            };
            //  Phase 5.1: kept aside so it can be written once this turn has an
            // id to be filed under. The character's turn row is minted after the
            // model answers, so nothing at this point in the loop knows the turn
            // id yet — and minting one here instead would invent a turn that
            // never happened in the transcript.
            let pending_attributions: Vec<RetrievalAttribution>;
            let mut render = match embedding {
                Ok(e5) => {
                    let alpha_outcome =
                        dio_retrieval::semantic::orchestrate::retrieve_and_render_alpha(
                            &repo,
                            e5,
                            &library,
                            &retrieval_query,
                            &kernel,
                            &target_character,
                            &card,
                            inputs.clone(),
                            role_world.clone(),
                            threshold_override,
                        );
                    match alpha_outcome {
                        Ok(outcome) => {
                            for attr in &outcome.semantic_ranked_universe {
                                recent_memory_ids
                                    .push((attr.memory.as_str().to_string(), current_turn));
                            }
                            //  The α branch's lexical matched view is the only
                            // one of its three honest views that carries a full
                            // `RetrievalAttribution` (memory, revision, scope,
                            // containment evidence, preview). The semantic
                            // ranked universe holds a bare cosine with no
                            // preview and no lexical counts, so persisting it
                            // would mean inventing the missing columns.
                            pending_attributions = outcome.lexical_matched_view;
                            outcome.render
                        }
                        Err(e) => {
                            // A semantic backend that loads but fails at query
                            // time is still a backend failure: degrade to the
                            // lexical path instead of emptying memory or
                            // writing the raw error into the story. The detail
                            // belongs in the log, never in the conversation.
                            eprintln!("⚠ 语义召回失败，降级为词法召回：{e}");
                            let outcome = retrieve_and_render(
                                &repo,
                                &library,
                                &retrieval_query,
                                &kernel,
                                &target_character,
                                &card,
                                inputs,
                                role_world.clone(),
                            )
                            .map_err(|e| AppError::Turn(e.to_string()))?;
                            pending_attributions = outcome.attributions;
                            outcome.render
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
                        role_world.clone(),
                    )
                    .map_err(|e| AppError::Turn(e.to_string()))?;
                    pending_attributions = outcome.attributions;
                    outcome.render
                }
            };

            // ❶+❷+❹ 把「你是谁」与「谁在说」补进模型这一轮看到的渲染结果。
            //
            // 身份三字段（名字/种族/身份）从**角色状态**拿 ——
            // `character_state_with_identity` 建的状态正是 `get_own_state`
            // 读到的同一份（卡只灌它那四个身份字段）。读不到（角色未绑定）
            // 就整个跳过：不编一个身份。
            let speaking_state = kernel
                .character_state_with_identity(&target_character, &card)
                .ok();
            apply_user_speaker_to_current_input(&mut render.rendered, &args.user);
            inject_role_identity(
                &mut render.rendered,
                speaking_state.as_ref(),
                target_character.as_str(),
            );
            //  追随 / 寄宿 / 现身：只进当事人自己的提示（`bond_lines` 走
            //  `Perspective`，第三人那里是 `None`）。插在身份段之后、状态段
            //  之前 —— 它和健康一样是「你此刻是什么处境」。
            if let Some(text) = crate::companion::bond_lines(
                &target_character,
                &target_character,
                &own_bond,
                &|id: &CharacterId| {
                    dio_core::placeholder::reference(id, reference_names.label_for(id))
                },
            ) {
                let at = render
                    .rendered
                    .segments
                    .iter()
                    .position(|seg| seg.label == "character.character_state")
                    .unwrap_or(render.rendered.segments.len());
                render.rendered.segments.insert(
                    at,
                    dio_core::render::RenderedSegment {
                        label: BOND_SEGMENT_LABEL.into(),
                        text,
                        speaker: None,
                    },
                );
            }

            recent_memory_ids.retain(|(_, turn)| current_turn - *turn <= penalty_turns);

            //  ── 图片 ──────────────────────────────────────────────────────────
            //
            //  两道闸，顺序不能反：
            //  ① 窗口先裁 —— 更早的发言根本不在 `visible` 里，图自然也不在；
            //  ② 再按设置筛 —— `rounds` 只是「最近多少轮以内才值得再花一次钱」，
            //     它是**收紧**用的；上限就是窗口本身，不另写一个取小值的判断。
            //
            //  `visible` 与组装结果同序（同一个切点、同一道可见性闸），去掉本轮
            //  正在回答的那条之后，它的 user 发言序号就是 `to_messages` 里 user
            //  消息的序号 —— 图因此能挂回它当时那句话。
            let replay_config = crate::image_input::ReplayConfig::from_settings(settings);
            let image_root = path
                .parent()
                .unwrap_or(std::path::Path::new("."))
                .to_path_buf();
            let index_turns: Vec<dio_core::transcript::TurnRecord> = visible
                .iter()
                .filter(|t| context_answering.as_ref() != Some(&t.id))
                .cloned()
                .collect();
            let index_ids: Vec<dio_core::transcript::TurnId> =
                index_turns.iter().map(|t| t.id.clone()).collect();
            let attachments = repo.attachments_for_turns(&index_ids).unwrap_or_default();
            let mut images_by_user: Vec<(usize, Vec<dio_llm::ImagePart>)> = Vec::new();
            for (index, items) in crate::image_input::pick_replay(
                &index_turns,
                &target_character,
                replay_config,
                &attachments,
            ) {
                let (images, failures) = crate::image_input::read_images(&image_root, &items);
                if !failures.is_empty() {
                    //  读到失败不阻断：图少了，这句话照发。但必须留痕 —— 否则模型
                    //  会对着「看看这张」凭空猜，而用户以为它看过。
                    eprintln!("⚠ 图片未随请求发出：{}", failures.join("；"));
                }
                if !images.is_empty() {
                    images_by_user.push((index, images));
                }
            }
            //  本轮贴的图挂在最后一条 user 消息上（当前输入就是最后一条）。
            let current_images = context_answering
                .as_ref()
                .and_then(|id| repo.attachments_for_turn(id).ok())
                .map(|items| crate::image_input::read_images(&image_root, &items).0)
                .unwrap_or_default();

            let request = ChatRequest::new(&render.rendered)
                .with_names(&reference_names)
                .with_images_by_user(images_by_user)
                .with_images(current_images);

            //  feat/llm-tools Phase 8 fix: the dump must capture what the
            // model is actually asked each tool-loop iteration — the base
            // prompt alone never shows the tool results, so `--dump-chat`
            // could not observe the tool pipeline at all. The pre-loop write
            // is gone; the loop below dumps every iteration.
            let dump_chat_path = args.dump_chat.clone();

            //  feat/llm-tools Phase 4: the tool loop. The chat LLM may spend
            // up to MAX_TOOL_ITERATIONS rounds asking tools for facts before
            // Tool injection — always enabled (single-character is a special case of multi-character).
            // Early design restricted tool injection to characters.len() > 1,
            // now single-character goes through run_chat_multi_char(vec![one]), behavior should be unified.

            //  Self-owned state actions. The chat LLM may change its own
            // health; `set_own_state` returns a validated internal marker
            // rather than touching the kernel, so `ChatToolContext` stays
            // immutable. `now` cancels the rest of the reply (a character
            // that just died does not finish the sentence); `after_reply`
            // waits until the turn is on disk.
            //  流水的「从这里之后」：这一位回复落库之前写下的角色自改（工具、自述
            //  移动、`timing=now`）还没有回复的 id，落库后按这个标记补上来源。
            let journal_mark = repo
                .state_journal_head(&resolved.session)
                .unwrap_or(i64::MAX);
            let mut now_self_state: Option<crate::chat_tools::SelfStateAction> = None;
            let mut deferred_self_state: Option<crate::chat_tools::SelfStateAction> = None;

            //  A character asking to stand somewhere. Unlike a health change,
            //  a move does **not** interrupt the sentence: "I'm walking over to
            //  the bank" is a whole sentence, and the walking happens while it
            //  is said. So there is one slot and no timing, and the move lands
            //  with the rest of the round's writes.
            let mut self_position: Option<crate::chat_tools::SelfPositionAction> = None;

            //  debt-2 phase 5: the owning character's own relationship update.
            // It has no `now` timing — a feeling is not a physical event, so
            // there is nothing to interrupt — and it always lands after the
            // reply is on disk, so a discarded reply never leaves a feeling
            // behind. First request in a round wins, for the same reason the
            // self-state path takes only one.
            let mut deferred_self_emotional: Option<crate::chat_tools::SelfEmotionalAction> = None;
            let mut deferred_self_relationship: Option<crate::chat_tools::SelfRelationshipAction> =
                None;
            //  The three evolvable interior writes. One slot per field rather
            // than one in total: a character may legitimately say "I am more
            // talkative now" and "and I have changed what I want" in the same
            // reply, and a single slot would silently drop the second.
            let mut deferred_evolved: Vec<crate::chat_tools::EvolvedAction> = Vec::new();
            //  Which fields this round's characters wrote themselves, recorded
            // as they are taken below and read by the divergence sweep further
            // down. A field somebody wrote has been attended to, so its
            // unattended-drift streak restarts from zero instead of counting the
            // write as one more round of drift.
            //  M1: the character's own memory write. Deferred like the rest,
            // and the reason is stronger than the rest: a memory outlives the
            // process, so one recorded against a reply that is thrown away is a
            // permanent fact about something the user never saw.
            let mut deferred_self_memory: Option<crate::chat_tools::SelfMemoryWrite> = None;
            //  这条回复末尾「【记】」一栏里拆出来的几句，回复落盘后再写。
            let mut slot_notes: Vec<crate::note_slot::Note> = Vec::new();

            // 角色 A 提议改角色 B 的状态：只登记，回复落盘后写 pending。
            // 与自写状态分开：提议不落地，只有主人审核后才改客观状态层。
            let mut deferred_state_proposals: Vec<crate::chat_tools::StateProposalAction> =
                Vec::new();

            // Tool call metadata accumulated across all iterations of this
            // reply, persisted with the character turn so the front-end
            // can show what tools were called.
            let mut tool_calls_meta: Vec<ToolCallMeta> = Vec::new();

            let reply = {
                let mut iterations = 0usize;
                let mut tool_segments: Vec<dio_core::render::RenderedSegment> = Vec::new();
                let mut final_reply: Option<dio_llm::ChatReply> = None;

                //  Two flags for one problem: a model that spends the whole
                // tool budget without ever speaking.
                //
                // `forced_speech` is the second chance. `forced_silence` records
                // that the second chance was also taken and also produced nothing,
                // which is what the writer needs in order to say so on screen.
                let mut forced_speech = false;
                let mut forced_silence = false;
                //  第二次机会是因为「把提示词说出来了」而给的（不是因为沉默）。
                let mut leak_retry = false;
                let leak_tool_names: Vec<String> =
                    crate::chat_tools::chat_tool_definitions_gated(true)
                        .into_iter()
                        .map(|t| t.name)
                        .chain([
                            crate::self_write::WRITE_OWN_MEMORY.to_owned(),
                            crate::role_world_tool::TOOL_NAME.to_owned(),
                            crate::companion::SELF_TOOL_NAME.to_owned(),
                        ])
                        .collect();
                let leak_tool_names: Vec<&str> =
                    leak_tool_names.iter().map(String::as_str).collect();
                //  The standard protocol's bookkeeping, carried across
                // iterations of this one reply. A provider correlates a result
                // with its call by `tool_call_id`, so the assistant turn that
                // made the calls has to be replayed on the next request or the
                // result is a message about something that never happened.
                let mut wire_calls: Vec<dio_llm::ToolCallRequest> = Vec::new();
                let mut wire_results: Vec<dio_llm::ToolResultMessage> = Vec::new();
                // Tool call metadata accumulated across all iterations of this
                // reply, persisted with the character turn so the front-end
                // can show what tools were called.

                loop {
                    //  每轮的工具结果接在渲染好的提示之后。工具清单不再在这里
                    //  手工拼：它是 Composer 表上的一行，已经随基础提示渲染好了
                    //  （slot 180，排在 `user.current_user_input` 之后），所以
                    //  它的位置与压缩语义由那张表声明，而不是由这段拼接的顺序
                    //  决定。
                    let mut segments = render.rendered.segments.clone();
                    segments.append(&mut tool_segments);
                    let rendered = dio_core::render::RenderedInput { segments };
                    //  The second chance's instruction, appended after this
                    // iteration's tool results: a cast that never got a line in
                    // its budget is being asked to speak now, and the ask is the
                    // last thing it reads.
                    let rendered = if forced_speech {
                        let mut segments = rendered.segments.clone();
                        segments.push(dio_core::render::RenderedSegment {
                            label: "director.must_speak".into(),
                            text: if leak_retry {
                                format!(
                                    "{LEAK_RETRY_NOW}{}",
                                    must_speak_now_as(
                                        reference_names.label_for(&target_character).unwrap_or(""),
                                        target_character.as_str(),
                                    )
                                )
                            } else {
                                must_speak_now_as(
                                    reference_names.label_for(&target_character).unwrap_or(""),
                                    target_character.as_str(),
                                )
                            },
                            speaker: None,
                        });
                        dio_core::render::RenderedInput { segments }
                    } else {
                        //  普通路径同样点名。身份漂移不是只有强制发言才有：每次
                        //  回复都从「读完别人刚刚说的话」开始，接续惯性会把模型
                        //  带进上一个发言者的身份（owner 2026-12-25：模型接着
                        //  长老的话往下说，以为自己是长老，演了半句才切回自己）。
                        //  锚定放请求末尾 —— 它是模型读到的最后一句。forced
                        //  路径已经有 director.must_speak，不重复。
                        let mut segments = rendered.segments.clone();
                        //  「【记】」一栏（note_slot.rs）：角色以前的回复后面都补上
                        //  「【记】无」—— 实测里历史带着这一栏，填写率从 6/20 升到
                        //  16/21；全是「无」的历史也顺带告诉模型平时是什么比例。
                        let note_slot_on = settings.note_slot_enabled;
                        for seg in segments.iter_mut().filter(|_| note_slot_on) {
                            if matches!(seg.speaker, Some(TurnSpeaker::Character { .. })) {
                                seg.text = format!(
                                    "{}\n\n{}",
                                    seg.text.trim_end(),
                                    crate::note_slot::EMPTY_NOTE_LINE
                                );
                            }
                        }
                        segments.push(dio_core::render::RenderedSegment {
                            label: "turn.speaker_anchor".into(),
                            text: speaker_anchor(
                                reference_names.label_for(&target_character).unwrap_or(""),
                                target_character.as_str(),
                            ),
                            speaker: None,
                        });
                        //  放在最后：埋进开头那一大段系统提示时 0/20。
                        if note_slot_on {
                            segments.push(dio_core::render::RenderedSegment {
                                label: NOTE_SLOT_LABEL.into(),
                                text: crate::note_slot::NOTE_SLOT_TEXT.into(),
                                speaker: None,
                            });
                        }
                        dio_core::render::RenderedInput { segments }
                    };
                    //  The tools ride as data on every iteration. Whether the
                    // provider can serve them is the backend's problem to
                    // discover and remember, not this loop's to guess; the text
                    // section above stays either way, so a provider that turns
                    // out not to support the field degrades to exactly the
                    // behaviour it has today instead of losing its tools.
                    //  The second chance is offered with **no tools**. It asks
                    // for a line, and handing over the tool list is how the
                    // model spends another three iterations without speaking —
                    // which is the exact thing being recovered from, and it makes
                    // a runaway model cost more turns than the budget allows
                    // rather than fewer.
                    let request = if forced_speech {
                        ChatRequest::new(&rendered)
                            .with_names(&reference_names)
                            .with_tool_exchange(wire_calls.clone(), wire_results.clone())
                    } else {
                        ChatRequest::new(&rendered)
                            .with_names(&reference_names)
                            .with_tools({
                                let mut defs = crate::chat_tools::chat_tool_definitions_gated(
                                    settings.card_tool_enabled && card_request_available,
                                );
                                //  与文字清单同一个判据（`companion_tool`）。
                                if companion_tool {
                                    defs.push(crate::chat_tools::companion_tool_definition());
                                }
                                defs
                            })
                            .with_tool_exchange(wire_calls.clone(), wire_results.clone())
                    };

                    //  Dump each iteration's actual prompt (base + tool
                    // results + tools section), so --dump-chat observes the
                    // tool pipeline end to end.
                    if let Some(dump_path) = &dump_chat_path {
                        let dump = crate::dump_chat::ChatDump::new(dump_path);
                        if let Err(err) = dump.write(&request) {
                            writeln!(out, "!! chat dump write failed: {err}").map_err(io_failed)?;
                        }
                    }

                    //  #53 activity stamp — the chat reply is the lane the user
                    //  is directly waiting on, so it is the one that most
                    //  obviously must keep the world non-idle.
                    crate::world_activity::record_llm_activity();
                    if iterations > 0 || forced_speech {
                        writeln!(out, "{phase_head} compose").map_err(io_failed)?;
                    }
                    //  重试的通知在传输层的循环里发生，那时这里正阻塞在
                    // `reply` 上；回调借 `out` 写一行进度。写失败不打断重试 ——
                    // 进度行丢了，回复还在路上。
                    //  已经按过「停止」就以取消态开始，这次请求不会真的发出去。
                    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
                        crate::round_cancel::requested(),
                    ));
                    let _stream_guard = track_active_stream(std::sync::Arc::clone(&cancel));
                    let stream_text = std::cell::RefCell::new(String::new());
                    let stream_visible = std::cell::Cell::new(false);
                    let stream_started = std::cell::Cell::new(false);
                    let stream_suppressed = std::cell::Cell::new(false);
                    let stream_leak = std::cell::Cell::new(false);
                    //  已经推给前端的字节数：「【记】」一栏不上屏，流式也一样。
                    let stream_emitted = std::cell::Cell::new(0usize);
                    let stream_can_retry = !forced_speech;
                    let reply_result = {
                        let sink = std::cell::RefCell::new(&mut *out);
                        let notify = |n: &dio_llm::RetryNotice| {
                            let _ = writeln!(
                                sink.borrow_mut(),
                                "{phase_head} retry {}/{} {} {}",
                                n.next_attempt,
                                n.max_attempts,
                                n.delay.as_millis(),
                                chat_error_label(&n.error)
                            );
                        };
                        let request = request.with_retry_observer(&notify);
                        let on_delta = |delta: &str| {
                            let mut accumulated = stream_text.borrow_mut();
                            accumulated.push_str(delta);
                            if stream_suppressed.get() {
                                return;
                            }
                            if !stream_visible.get() {
                                let trimmed = accumulated.trim_start();
                                if trimmed.starts_with('{') || trimmed.starts_with('[') {
                                    stream_suppressed.set(true);
                                    return;
                                }
                            }
                            if leaks_prompt(&accumulated, &leak_tool_names) {
                                if stream_can_retry {
                                    stream_leak.set(true);
                                    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                                } else {
                                    stream_suppressed.set(true);
                                }
                                return;
                            }
                            if delta.is_empty() {
                                return;
                            }
                            //  只推「【记】」之前的部分；结尾半个「【」「【记」先扣着，
                            //  等下一段来了再判。
                            let mark = crate::note_slot::NOTE_MARK;
                            let visible_end = match accumulated.find(mark) {
                                Some(at) => at,
                                None => {
                                    let held = ["【记", "【"]
                                        .iter()
                                        .find(|p| accumulated.ends_with(*p))
                                        .map_or(0, |p| p.len());
                                    accumulated.len() - held
                                }
                            };
                            let start = stream_emitted.get();
                            if visible_end <= start {
                                return;
                            }
                            let piece = accumulated[start..visible_end].to_owned();
                            stream_emitted.set(visible_end);
                            stream_visible.set(true);
                            let payload = serde_json::json!({
                                "character_id": target_character.as_str(),
                                "character_name": card.core.name,
                                "text": piece,
                                "reset": false,
                            });
                            if let Ok(mut writer) = sink.try_borrow_mut() {
                                if !stream_started.get() {
                                    let _ = writeln!(writer);
                                    stream_started.set(true);
                                }
                                let _ = writeln!(writer, "@stream {}", payload);
                            }
                        };
                        model.reply_streaming(&request, &on_delta, Some(cancel.as_ref()))
                    };
                    if stream_leak.get() {
                        if stream_visible.get() {
                            writeln!(out).map_err(io_failed)?;
                            writeln!(out, "@stream-reset").map_err(io_failed)?;
                        }
                        leak_retry = true;
                        forced_speech = true;
                        continue;
                    }
                    let reply = match reply_result {
                        Ok(r) => r,
                        Err(err) => {
                            if stream_visible.get() {
                                writeln!(out).map_err(io_failed)?;
                                writeln!(out, "@stream-reset").map_err(io_failed)?;
                            }
                            //  用户自己停的：不是故障，不报错；回合顶上的检查会
                            //  写「已停止」并回到等待输入。
                            if crate::round_cancel::requested() {
                                break;
                            }
                            writeln!(out, "{phase_head} error {}", chat_error_label(&err))
                                .map_err(io_failed)?;
                            writeln!(out, "!! {err}").map_err(io_failed)?;
                            break;
                        }
                    };

                    //  The structured path is tried first. When the model
                    // speaks the standard protocol there is no JSON to find in
                    // its prose, and parsing anyway would be reading a tool
                    // call out of dialogue that happens to look like one.
                    let mut calls: Vec<crate::tool_call::ToolCall> = reply
                        .tool_calls
                        .iter()
                        .map(|c| crate::tool_call::ToolCall {
                            name: c.name.clone(),
                            args: c.arguments.clone(),
                        })
                        .collect();
                    let structured = !calls.is_empty();
                    if structured {
                        if stream_visible.get() {
                            writeln!(out).map_err(io_failed)?;
                            writeln!(out, "@stream-reset").map_err(io_failed)?;
                            stream_visible.set(false);
                        }
                        // The wire records keep their own ids; they are what
                        // the next request replays.
                        wire_calls.extend(reply.tool_calls.iter().cloned());
                    }

                    //  M3: a self-write whose *container* is broken is salvaged
                    // here, because `parse_tool_calls` is strict by design and
                    // will not see a truncated object at all. The strictness is
                    // right for transcript hygiene and wrong for this tool: a
                    // model that closed its object one brace early meant a real
                    // event by a real character, and dropping the call teaches
                    // it the tool is unreliable — which is how a model stops
                    // using a tool at all.
                    //
                    // Only this one tool, only the mechanical repairs, and only
                    // when the strict parse found nothing: a well-formed call is
                    // never second-guessed, and prose that merely mentions the
                    // name is never touched.
                    //
                    //  This is the **degraded** path. It runs only when the
                    // provider did not speak the standard protocol, which is the
                    // same condition under which the text tools section above is
                    // the only contract the model has.
                    let mut salvaged_repair: Option<crate::self_write::Repair> = None;
                    if !structured {
                        calls = crate::tool_call::parse_tool_calls(&reply.text);
                    }
                    if calls.is_empty() {
                        if let Some((raw, note)) =
                            reply.text.lines().find_map(crate::self_write::salvage_call)
                        {
                            salvaged_repair = note;
                            calls = vec![crate::tool_call::ToolCall {
                                name: crate::self_write::WRITE_OWN_MEMORY.to_owned(),
                                args: serde_json::json!({
                                    "actor_id": raw.actor_id,
                                    "action": raw.action,
                                    "outcome": raw.outcome,
                                })
                                .as_object()
                                .cloned()
                                .unwrap_or_default(),
                            }];
                        }
                    }
                    // 工具循环轮数走 env.conf 读取的 helper（与状态结算共用
                    // 同一个旋钮）。下限 2：末轮要留给「强制收尾」那一次，
                    // 且 `- 1` 在 0 上会下溢 panic。
                    let max_iterations = crate::tool_call::max_tool_iterations().max(2);
                    if calls.is_empty() || iterations >= max_iterations - 1 {
                        // No calls, or the budget is spent: this is the answer.
                        //  The scrubber still runs on a structured turn, and
                        // not defensively: a model that narrates and calls in
                        // one breath under the standard protocol has no JSON in
                        // its prose to scrub, so the pass is a no-op — and if a
                        // provider ever does mix dialects, the transcript
                        // guarantee holds for both. The alternative, skipping
                        // it because "the model used the protocol", is the exact
                        // assumption that leaked 240 turns once already.
                        let mut cleaned =
                            crate::tool_call::strip_tool_lines(reply.text.trim()).to_string();
                        //  先把「【记】」一栏从台词里拆出来：它只给运行时看，
                        //  不上屏、不进记录，也不该被下面的漏词检查当成台词。
                        {
                            let (speech, notes) = crate::note_slot::split(&cleaned);
                            cleaned = speech;
                            slot_notes = notes;
                        }
                        //  2026-12-08：模型把提示词当台词说了出来（点名
                        // get_own_state、「现在请你作为…做出回应」）。这不是一句
                        // 能上屏的话：先给一次重说的机会；重说还漏，就只留下
                        // 没漏的那几行，一行都不剩就按沉默处理。
                        if !cleaned.trim().is_empty() && leaks_prompt(&cleaned, &leak_tool_names) {
                            if !forced_speech && iterations < max_iterations {
                                leak_retry = true;
                                forced_speech = true;
                                continue;
                            }
                            cleaned = drop_leaked_paragraphs(&cleaned, &leak_tool_names);
                        }
                        //  A turn that was only tool calls and ran out of
                        // budget has produced **no answer**, not an empty one.
                        // Recording an empty body is refused downstream, and
                        // that refusal ends the conversation — so a model that
                        // calls tools without ever speaking used to be able to
                        // take the session down with it. Same treatment as a
                        // model that fails to reply: this round has no reply in
                        // it, so the loop waits for the next thing to say.
                        if cleaned.trim().is_empty() {
                            //  The budget ran out on tool calls and the model
                            // said nothing. Asking once more is not a retry of a
                            // failure — it is the request "this round's text is
                            // what you are for" being made enforceable, because
                            // the loop's own instruction to answer is not.
                            //
                            // `final_reply = None` here would end the round with
                            // no line in it: the user pressed enter, three model
                            // calls ran, and the screen showed nothing at all.
                            // That is not a degraded answer, it is a missing one,
                            // and a user watching their own conversation go
                            // silent cannot tell it from a crash.
                            if !forced_speech && iterations < max_iterations {
                                //  Asked through the prompt, not as a tool
                                // result: a tool result must carry the id of a
                                // call the model made, and there is no call to
                                // answer here. Inventing one would put a message
                                // in the wire history about a tool nobody called.
                                //
                                //  The bound matters. Without it the second
                                // chance is a fourth iteration, and a model that
                                // never stops calling tools costs a turn more
                                // than the budget allows — the runaway this
                                // loop is capped against.
                                forced_speech = true;
                                continue;
                            }
                            //  Asked twice and still silent. The line is
                            // written below rather than left off the screen, but
                            // this is a failure, not a turn — see
                            // `forced_silence` at the writer.
                            forced_silence = true;
                            final_reply = None;
                        } else {
                            final_reply = Some(dio_llm::ChatReply::new(cleaned));
                        }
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
                        current_seq,
                        //  The live queue, so a tool that *submits* work can.
                        // `None` when no queue opened, and the submit tool then
                        // refuses in-character rather than reporting a success
                        // that queued nothing.
                        queue: bg_queue.as_mut(),
                        //  The card tool stages proposals here and refuses when
                        //  its role is not configured; both are configuration
                        //  the chat loop already holds.
                        cards_dir: args.cards.as_str(),
                        settings,
                        card_request_available: &card_request_available,
                        player: Some(&args.user),
                    };
                    //  One place that records "this call was answered with
                    // this text", because there are six branches below that
                    // answer a call and a second bookkeeping path that has to
                    // agree with all six. Deriving the answer afterwards by
                    // reading the rendered segment back would make the wire
                    // depend on a wording decision made for a human reader.
                    let mut answered: Vec<(bool, String)> = Vec::with_capacity(calls.len());
                    macro_rules! answer {
                        ($ok:expr, $text:expr) => {{
                            let text: String = ($text).to_owned();
                            tool_segments.push(dio_core::render::RenderedSegment {
                                label: "tools.result".into(),
                                text: text.clone(),
                                speaker: None,
                            });
                            answered.push(($ok, text));
                        }};
                    }
                    for call in &calls {
                        match phase_target_gender(call, &args.user, persona_gender, &characters) {
                            Some(g) => writeln!(out, "{phase_head} tool {} {g}", call.name),
                            None => writeln!(out, "{phase_head} tool {}", call.name),
                        }
                        .map_err(io_failed)?;
                        let (ok, result) = crate::chat_tools::execute_chat_tool(&mut ctx, call);
                        //  A successful self-state action is an instruction to
                        // the engine, not text for the transcript. Intercept it
                        // here, keep the acknowledgement the model sees short,
                        // and never let the raw marker reach the prompt.
                        if ok {
                            if let Some(action) = crate::chat_tools::parse_self_state_marker(
                                &result,
                                &target_character,
                            ) {
                                let ack =
                                    if action.timing == crate::chat_tools::SelfStateTiming::Now {
                                        "你已倒下，这句话没能说完。"
                                    } else {
                                        "（你的身体状况已记录）"
                                    };
                                answer!(
                                    true,
                                    crate::tool_call::render_tool_result(call, true, ack)
                                );
                                match action.timing {
                                    crate::chat_tools::SelfStateTiming::Now => {
                                        now_self_state = Some(action);
                                    }
                                    crate::chat_tools::SelfStateTiming::AfterReply => {
                                        // First request in a round wins; a second
                                        // one would be the model arguing with
                                        // itself mid-reply.
                                        if deferred_self_state.is_none() {
                                            deferred_self_state = Some(action);
                                        }
                                    }
                                }
                                continue;
                            }
                        }
                        //  debt-2 phase 2: an emotional-state update is the
                        // same shape as a relationship update — an instruction
                        // to the engine, not transcript text — so it is
                        // intercepted here and applied below once the reply is
                        // persisted. Deferred, never `now`: a feeling does not
                        // interrupt a sentence the way a collapse does.
                        //  A move request is an instruction to the engine, not
                        //  transcript text, so it is intercepted here and the
                        //  raw marker never reaches the prompt. Whether the
                        //  character actually got there is decided below, and
                        //  told to the model there — telling it it moved when
                        //  it did not would be a lie the next turn has to live
                        //  with.
                        if ok {
                            if let Some(action) = crate::chat_tools::parse_self_position_marker(
                                &result,
                                &target_character,
                            ) {
                                //  First request in a round wins, for the same
                                //  reason the self-state path takes only one:
                                //  a second one is the model arguing with
                                //  itself mid-reply.
                                if self_position.is_none() {
                                    self_position = Some(action);
                                }
                                answer!(
                                    true,
                                    crate::tool_call::render_tool_result(
                                        call,
                                        true,
                                        "（你要去的地方已记下）",
                                    )
                                );
                                continue;
                            }
                        }
                        if ok {
                            if let Some(action) = crate::chat_tools::parse_self_emotional_marker(
                                &result,
                                &target_character,
                            ) {
                                answer!(
                                    true,
                                    crate::tool_call::render_tool_result(
                                        call,
                                        true,
                                        "（你记下了自己此刻的心情）",
                                    )
                                );
                                if deferred_self_emotional.is_none() {
                                    deferred_self_emotional = Some(action);
                                }
                                continue;
                            }
                        }
                        //  An interior update is the same shape as an
                        // emotional one — an instruction to the engine, not
                        // transcript text — so it is intercepted here and
                        // applied below once the reply is persisted. Deferred,
                        // never `now`: becoming somebody else does not interrupt
                        // a sentence.
                        if ok {
                            //  The roster, not a list typed out here: the
                            // fourth field would otherwise be silently
                            // unwritable, which is the dead counter again —
                            // a field the model can be asked about and can
                            // never answer.
                            let parsed = dio_core::scope::EvolvedField::ROSTER
                                .into_iter()
                                .find_map(|field| {
                                    crate::chat_tools::parse_self_evolved_marker(
                                        &result,
                                        &target_character,
                                        field,
                                    )
                                });
                            if let Some(action) = parsed {
                                let ack = match action.field {
                                    dio_core::scope::EvolvedField::Personality => {
                                        "（你记下了自己现在的性格）"
                                    }
                                    dio_core::scope::EvolvedField::Principles => {
                                        "（你记下了自己现在的原则）"
                                    }
                                    dio_core::scope::EvolvedField::LongTermGoals => {
                                        "（你记下了自己现在的长期目标）"
                                    }
                                    dio_core::scope::EvolvedField::RoleAnchors => {
                                        "（你记下了自己现在扮演的角色）"
                                    }
                                };
                                answer!(
                                    true,
                                    crate::tool_call::render_tool_result(call, true, ack)
                                );
                                // First request per field wins; a second one
                                // would be the model arguing with itself
                                // mid-reply.
                                if !deferred_evolved.iter().any(|a| a.field == action.field) {
                                    deferred_evolved.push(action);
                                }
                                continue;
                            }
                        }
                        //  debt-2 phase 5: a relationship update is likewise
                        // an instruction to the engine, not transcript text.
                        // It is deferred (never `now`) and applied below once
                        // the reply is persisted.
                        if ok {
                            if let Some(action) = crate::chat_tools::parse_self_relationship_marker(
                                &result,
                                &target_character,
                            ) {
                                answer!(
                                    true,
                                    crate::tool_call::render_tool_result(
                                        call,
                                        true,
                                        "（你记下了自己对这个角色的感受）",
                                    )
                                );
                                if deferred_self_relationship.is_none() {
                                    deferred_self_relationship = Some(action);
                                }
                                continue;
                            }
                        }
                        //  A self-written memory is the same shape as the
                        // other self-owned writes — an instruction to the engine,
                        // not transcript text — and is deferred for the same
                        // reason plus one more: a memory is permanent, so it must
                        // not be written for a reply that is then discarded.
                        if ok {
                            if let Some(action) = crate::chat_tools::parse_self_memory_marker(
                                &result,
                                &target_character,
                            ) {
                                //  M3: when the container was repaired rather
                                // than parsed, the model is told so *and* shown
                                // that the write landed anyway. A model that
                                // truncates its object every time and is met
                                // with silence would try the same thing forever;
                                // one that is met with a success has no reason to.
                                let ack = match salvaged_repair {
                                    Some(repair) => format!(
                                        "{} {}",
                                        crate::voice::for_model(&card, recorded as u64),
                                        repair.note()
                                    ),
                                    None => {
                                        crate::voice::for_model(&card, recorded as u64).to_owned()
                                    }
                                };
                                answer!(
                                    true,
                                    crate::tool_call::render_tool_result(call, true, &ack)
                                );
                                // First write in a round wins: a second one
                                // would be the model arguing with itself about
                                // what just happened.
                                if deferred_self_memory.is_none() {
                                    deferred_self_memory = Some(action);
                                }
                                continue;
                            }
                        }
                        // 跨角色状态提议：只 stage，不落地。marker 换成短 ack，
                        // 回复落盘后才写 pending 表等主人审核。
                        if ok {
                            if let Some(proposal) = crate::chat_tools::parse_state_proposal_marker(
                                &result,
                                &target_character,
                            ) {
                                answer!(
                                    true,
                                    crate::tool_call::render_tool_result(
                                        call,
                                        true,
                                        "（提议已记录，等待主人审核）",
                                    )
                                );
                                if !deferred_state_proposals.iter().any(|x| {
                                    x.target == proposal.target && x.field == proposal.field
                                }) {
                                    deferred_state_proposals.push(proposal);
                                }
                                continue;
                            }
                        }
                        answer!(ok, crate::tool_call::render_tool_result(call, ok, &result));
                    }

                    //  Accumulate tool call metadata for the character turn.
                    //  This is captured *before* `strip_tool_lines` removes
                    //  protocol text from the character's speech, so the
                    //  front-end can show what tools were called.
                    for (call, (ok, result)) in calls.iter().zip(answered.iter()) {
                        tool_calls_meta.push(ToolCallMeta {
                            name: call.name.clone(),
                            arguments: serde_json::Value::Object(call.args.clone()),
                            result: result.clone(),
                            success: *ok,
                        });
                    }

                    // 角色刚登记了一张提案：这一句不再往下生成，回合停在半空。
                    // 宿主收到协议行后打开提案面板；保存或拒绝之前引擎不接受新输入。
                    if let Some(held) = crate::card_gate::active(&pending_store, &resolved.session)
                        .map_err(|e| AppError::Io(format!("cannot read card proposals: {e}")))?
                    {
                        if !known_proposals.contains(&held.id) {
                            writeln!(out, "{}", crate::card_gate::proposal_line(&held))
                                .map_err(io_failed)?;
                            continue 'outer;
                        }
                    }

                    //  Answer every call on the wire, in the order the provider
                    // asked. A provider that gets a result for one call and none
                    // for the next in the same turn either errors out or waits
                    // for a call it will never see; leaving one unanswered is the
                    // failure mode the protocol has instead of ours.
                    if structured {
                        let made = wire_calls.len() - calls.len();
                        for (offset, call) in calls.iter().enumerate() {
                            let Some((wire, (ok, text))) =
                                wire_calls.get(made + offset).zip(answered.get(offset))
                            else {
                                break;
                            };
                            wire_results.push(if *ok {
                                dio_llm::ToolResultMessage::ok(
                                    wire.id.clone(),
                                    call.name.clone(),
                                    text.clone(),
                                )
                            } else {
                                dio_llm::ToolResultMessage::failed(
                                    wire.id.clone(),
                                    call.name.clone(),
                                    text.clone(),
                                )
                            });
                        }
                    }

                    if now_self_state.is_some() {
                        //  timing=now: the character is no longer standing.
                        // Drop the remaining model output and produce no reply.
                        final_reply = None;
                        break;
                    }
                }

                if let Some(action) = now_self_state.take() {
                    //  timing=now: the body changed mid-reply. Apply it to
                    // kernel + store + history, say so, and end the round
                    // without recording a reply that the character no longer
                    // gets to finish.
                    let reason = format!("角色自述：{}", action.reason);
                    let action_committed = match crate::state_llm::apply_own_health_change(
                        &mut kernel,
                        &mut repo,
                        &resolved.session,
                        &action.character,
                        action.health,
                        &reason,
                        &dio_store::StateSource::new(
                            dio_store::StateActor::SelfWrite,
                            Vec::<String>::new(),
                        ),
                    ) {
                        Ok(changed) => {
                            if changed {
                                writeln!(out, "（{} 已无法继续说话）", card.core.name)
                                    .map_err(io_failed)?;
                            }
                            let _ = repo.note_state_change(&resolved.session);
                            true
                        }
                        Err(e) => {
                            writeln!(out, "（自身状态未生效：{e}）").map_err(io_failed)?;
                            false
                        }
                    };
                    //  这一位不会再有回复落库：它在这一轮里自己改的那几样，来源记成
                    //  这一轮的用户发言（没有用户发言的回合就没有来源）。
                    if let Some(line) = answering.as_ref() {
                        let _ = repo.attach_state_journal_orphans(
                            &resolved.session,
                            journal_mark,
                            line.as_str(),
                        );
                    }
                    // `timing=now` intentionally suppresses only this
                    // character's remaining model output. Persist the user's
                    // input once, then let the Director choose another live
                    // character in the same round.
                    if action_committed {
                        if let Ok(health) = kernel.health(&action.character) {
                            if dio_core::session::position::is_communicative(health) {
                                director.add_character(action.character.clone());
                            } else {
                                director.remove_character(&action.character);
                            }
                        }
                        //  No write here. The user's line is written once,
                        // before the model is called; this branch used to be
                        // where that happened, and leaving it would write it
                        // twice for a round where `timing=now` fired.
                    }
                    if characters.len() == 1 {
                        break;
                    }
                    force_next_selection = true;
                    continue;
                }

                //  A move request, landing. The place is resolved against the
                //  map: if it is there, the character goes; if it is not, the
                //  place goes to the user, and the character does **not** move
                //  until they say yes.
                //
                //  This sits outside the self-state block above on purpose: a
                //  character that changed its health and a character that
                //  moved are two independent events, and the second must not
                //  be conditional on the first.
                if let Some(action) = self_position.take() {
                    let position = CharacterPosition::new(
                        action.realm.as_str(),
                        action.zone.as_str(),
                        action.scene.as_str(),
                    );
                    let position = match &action.detail {
                        Some(detail) => position.with_detail(detail.as_str()),
                        None => position,
                    };
                    let resolved_path = dio_store::map_path::resolve_path(
                        &repo,
                        resolved.session.as_str(),
                        &position,
                    );
                    match resolved_path {
                        Ok(dio_store::map_path::MapPath::Complete { .. }) => {
                            match kernel.set_position(&action.character, position.clone()) {
                                Ok(()) => {
                                    if let Err(e) = repo.save_character_state_by(
                                        &resolved.session,
                                        &action.character,
                                        Some(&position),
                                        None,
                                        &dio_store::StateSource::new(
                                            dio_store::StateActor::SelfWrite,
                                            Vec::<String>::new(),
                                        ),
                                    ) {
                                        eprintln!(
                                            "⚠ cannot persist the move of {}: {e}",
                                            action.character
                                        );
                                    }
                                    if let Ok(health) = kernel.health(&action.character) {
                                        let reason = format!("角色自述移动：{}", action.reason);
                                        //  The seq this move happened at, so a
                                        //  perspective can later ask what had
                                        //  been said before this character
                                        //  arrived. The newest recorded turn is
                                        //  the transcript's own idea of "now" —
                                        //  `recorded` is a per-round counter and
                                        //  would not compare against `turns.seq`.
                                        let at_seq = repo
                                            .recent_turns(&resolved.session, 1)
                                            .ok()
                                            .and_then(|t| t.first().map(|r| r.seq))
                                            .unwrap_or(0);
                                        if let Err(e) = repo.append_state_history_at(
                                            &resolved.session,
                                            &action.character,
                                            health,
                                            &position,
                                            &reason,
                                            at_seq,
                                        ) {
                                            eprintln!(
                                                "⚠ cannot record the move history of {}: {e}",
                                                action.character
                                            );
                                        }
                                    }
                                    let _ = repo.note_state_change(&resolved.session);
                                    writeln!(out, "（{} 移动到了 {}）", card.core.name, position)
                                        .map_err(io_failed)?;
                                }
                                Err(e) => {
                                    writeln!(out, "（移动未生效：{e}）").map_err(io_failed)?;
                                }
                            }
                        }
                        Ok(missing) => {
                            //  The place is not on the map. It becomes a
                            //  proposal the user answers — and until they do,
                            //  the character has not gone anywhere.
                            let (layer, name, parent_id) = match &missing {
                                dio_store::map_path::MapPath::Missing {
                                    missing_layer,
                                    missing_name,
                                    parent_id,
                                } => (*missing_layer, missing_name.clone(), parent_id.clone()),
                                _ => unreachable!("only a missing path reaches here"),
                            };
                            //  The queue row carries the **whole path**, not
                            //  just the missing leaf: approving it has to be
                            //  able to put the character somewhere, and a leaf
                            //  alone does not say where.
                            let path = format!("{}/{}/{}", action.realm, action.zone, action.scene);
                            //  角色自己的请求，回复还没落库：记 `self`、暂无来源，回复落库后
                            //  `attach_state_journal_orphans` 补上；这句回复被删时请求撤掉（v49）。
                            let queued = repo.add_pending_map_change_by(
                                resolved.session.as_str(),
                                layer,
                                "add",
                                Some(parent_id.as_str()),
                                &path,
                                Some(action.reason.as_str()),
                                "move",
                                action.character.as_str(),
                                &dio_store::StateSource::new(
                                    dio_store::StateActor::SelfWrite,
                                    Vec::<String>::new(),
                                ),
                            );
                            match queued {
                                Ok(id) => {
                                    writeln!(
                                        out,
                                        "（{} 想去的地方还不在这张地图上，已列入待审批 #{}）",
                                        card.core.name, id
                                    )
                                    .map_err(io_failed)?;
                                }
                                Err(e) => {
                                    writeln!(out, "（移动未生效：无法登记待审批：{e}）")
                                        .map_err(io_failed)?;
                                }
                            }
                        }
                        Err(e) => {
                            writeln!(out, "（移动未生效：{e}）").map_err(io_failed)?;
                        }
                    }
                }

                match final_reply {
                    Some(r) => r,
                    None if forced_silence => {
                        //  Asked twice, still nothing. The user pressed enter and
                        // is watching a conversation go quiet — a silent turn is
                        // indistinguishable from a crash, so it says something.
                        //
                        // It does not count as a round: nobody produced output,
                        // and a line that exists only to say "nothing happened"
                        // is not the character answering. It is not written to
                        // the transcript either, for the same reason — otherwise
                        // the next reading would find the character quoting her
                        // own silence.
                        //  No `record_interaction_for` here. The silence line
                        // is the system reporting that the model produced no
                        // text; the character did not speak, so nothing happened
                        // to them and the counter must not move. A character
                        // whose reading is built from rounds would otherwise
                        // form a conclusion out of the machinery failing.

                        writeln!(out, "{}", forced_silence_line(&card.core)).map_err(io_failed)?;
                        //  `break`, not `continue`. This is the end of the user's
                        // turn: asking again would read the next line as if the
                        // user had meant to add to a sentence the character never
                        // spoke. The model had its second chance already; going
                        // back for a third would be the loop retrying something
                        // the user did not ask it to retry.
                        break;
                    }
                    None => {
                        //  Single-char mode: don't retry, get new user input
                        if characters.len() == 1 {
                            break;
                        }
                        continue;
                    }
                }
            };

            if crate::interrupt::taken() {
                writeln!(out, "^C  (reply discarded)").map_err(io_failed)?;
                continue;
            }
            //  回复回来了，但用户已经按了停止（整段请求停不住，只能作废）。
            if crate::round_cancel::requested() {
                writeln!(out, "{}", crate::round_cancel::CANCELLED_LINE).map_err(io_failed)?;
                continue 'outer;
            }

            let tool_calls_json = if !tool_calls_meta.is_empty() {
                Some(serde_json::to_string(&tool_calls_meta).unwrap())
            } else {
                None
            };
            //  落库前的占位符校验。
            //
            //  台词正文里的 `{{id:名字}}` 是身份标记：id 是身份，名字是快照。
            //  模型可能写出它这一回合**够不着**的人（越界的知识），也可能写出
            //  坏语法的残片（用户会看到半截 `{{`）—— 两者都在落库前处理掉。
            //
            //  校验顺序是规格定的：**合并换行 → 扫描 → 降级/转录 → 剥残片 →
            //  计数**（见 [`audit_placeholders`]）。
            //
            //  候选集是**本回合说话人够得着的人**（见 [`referable_cast`]），
            //  不是整个世界，更不是角色库。
            //  隐身寄宿者不在旁人能指代的人里：看不见的人叫不出名字。
            let perceivable_cast: Vec<_> = characters
                .iter()
                .filter(|(id, ..)| companion_book.can_perceive(&target_character, id))
                .cloned()
                .collect();
            let referable = referable_cast(
                repo.scene_map_is_empty(resolved.session.as_str())
                    .unwrap_or(false),
                &perceivable_cast,
                kernel.position(&target_character).ok().as_ref(),
                &target_character,
                &args.user,
                &persona_name,
            );
            // 说话人显示名随行：行首「自己的名字：」是模型重复标注，剥掉。
            let speaker_label = referable.name_of(&target_character);
            let (checked_body, audit) = audit_placeholders(&reply.text, &referable, speaker_label);
            placeholder_tally.record(&audit);

            let character_turn = NewTurn::new(
                resolved.session.clone(),
                target_character.clone(),
                SourceType::CharacterMessage,
                checked_body.as_str(),
            )
            .map_err(|e| AppError::Turn(format!("cannot record the reply: {e}")))?
            .with_tool_calls(tool_calls_meta);
            let character_turn_id = repo
                .append_turn(character_turn)
                .map_err(|e| AppError::Memory(format!("cannot record the reply: {e}")))?;
            //  回复落库之前写下的角色自改，来源补成这句回复（契约 §5.2）。
            let _ = repo.attach_state_journal_orphans(
                &resolved.session,
                journal_mark,
                character_turn_id.as_str(),
            );
            let own_source = dio_store::StateSource::new(
                dio_store::StateActor::SelfWrite,
                [character_turn_id.as_str()],
            );
            //  隐身寄宿者的话是私语：只有宿主（与同住的寄宿者）听得见。按说完
            //  这一刻的状态判 —— 它可能刚在这一轮里用工具现身或隐去，所以重读
            //  一次库，而不是用本轮开头那份。
            {
                let fresh = repo
                    .all_companion_states(&resolved.session)
                    .unwrap_or_else(|_| companion_book.clone());
                let row = crate::companion::speaker_privacy(&fresh, &target_character);
                if let Err(e) =
                    repo.save_turn_privacy(&resolved.session, character_turn_id.as_str(), &row)
                {
                    eprintln!("⚠ 私语记录写入失败：{e}");
                }
            }
            //  这句话说在哪。从刚写下的行里读回，而不是拿 kernel 再算一遍：
            //  `append_turn` 里的 `snapshot_coordinates` 是唯一写入点，第二个
            //  公式就是第二个真相。空串照原样下发 —— 没有位置不是「到处都是」。
            let reply_scene = repo
                .turn(&character_turn_id)
                .map(|turn| turn.scene_id)
                .unwrap_or_default();
            //  一次说完（owner 裁决）：这句话已经落库，这个角色在本回合里说完了 ——
            //  之后不再进候选。放在落库之后而不是选中之后：模型没产出台词的那条
            //  路径不算“说过话”，不该因此把这个人从本回合里划掉。
            spoken_this_turn.push(target_character.clone());
            // The prompt line (`> `) was written without a trailing newline by
            // PipedLines::next_line; close it so `@turn` stands alone on its
            // own line. The Tauri stdout parser matches lines with
            // strip_prefix("@turn "), which fails when the marker shares a line
            // with the prompt.
            writeln!(out).map_err(io_failed)?;
            writeln!(out, "@turn {}", character_turn_id.as_str()).map_err(io_failed)?;
            //  地点跟着 `@turn` 走，且**总是**写：空串也是一次显式重置，
            //  前端按「上一条 @scene 属于下一条台词」消费，缺行会让上一句的
            //  地点漏到这一句上。`@` 开头，所以它同时是上一条回复的结束信号。
            writeln!(out, "@scene {}", reply_scene).map_err(io_failed)?;
            // Signal only: stdout is the *user-visible* channel, and the tool
            // protocol must never be echoed into it (that is the whole contract
            // `tool_rounds_are_hidden_and_results_reach_the_model` asserts).
            if tool_calls_json.is_some() {
                writeln!(out, "@tools {}", character_turn_id.as_str()).map_err(io_failed)?;
            }
            //  显示的是**渲染过的**正文：用户看到的是**名字**，不是
            //  `{{char_00000002:药师}}`。
            //
            //  落库存的是占位符**原文**（id 是身份，名字是快照），而读的那
            //  一侧负责把 id 换成此刻的名字。CLI 的 stdout 就是读的那一侧
            //  —— 它把这一行直接打在用户眼前，所以它必须渲染。
            //
            //  `display::for_user` 是那**唯一**的一处人侧渲染（见该模块的
            //  头注释：模型侧的渲染走 `expand_for_model`，两边不能混）。
            let shown_body = crate::display::for_user(&checked_body, &name_resolver);
            writeln!(out, "[{}] {}", card.core.name, shown_body).map_err(io_failed)?;
            //  Phase 5.1: the recall that fed this reply now has a turn to be
            // filed under, so write its provenance — before anything below can
            // end the round early. `stderr`, not `out`: the reply is already on
            // screen, and a line of chrome injected between it and the next
            // prompt would read as something the character said.
            if !pending_attributions.is_empty() {
                if let Err(e) =
                    persist_retrieval_attributions(&repo, &character_turn_id, &pending_attributions)
                {
                    eprintln!("⚠ 检索归因写入失败：{e}");
                }
            }
            //  The reply is on disk — the character has actually spoken.
            // This is the same criterion as `user_turn_count`: the two counters
            // no longer diverge on failure paths. Placed outside the
            // `round_counted` lock so multiple characters in one user turn
            // each get counted.
            director.record_speech(&target_character);
            kernel
                .record_turn_for(&target_character)
                .map_err(|e| AppError::Turn(format!("cannot advance session clock: {e}")))?;
            //  BUG-2 fix: relation depth deepens by pure counting — every
            // 10th reply by this character moves them one step closer
            // (Stranger → Acquaintance → Close), so the chat LLM gradually
            // gets to see personality and principles.
            kernel
                .record_interaction_for(&target_character)
                .map_err(|e| AppError::Turn(format!("cannot advance relation depth: {e}")))?;
            recorded += 1;
            //  The line has been answered, so it is no longer the line a
            // /retry or /edit would touch. Clearing here rather than only in the
            // commands is what stops the marker naming a turn the conversation
            // has already moved past.
            crate::unanswered::clear(&mut repo, &resolved.session)
                .map_err(|e| AppError::Memory(format!("cannot clear the retry marker: {e}")))?;

            //  timing=after_reply: the reply is accepted and on disk, so the
            // self-owned state change lands now. Applying it here (not before
            // the append) means a character that dies at the end of its line
            // still gets to finish the line.
            if let Some(action) = deferred_self_state.take() {
                let reason = format!("角色自述：{}", action.reason);
                match crate::state_llm::apply_own_health_change(
                    &mut kernel,
                    &mut repo,
                    &resolved.session,
                    &action.character,
                    action.health,
                    &reason,
                    &own_source,
                ) {
                    Ok(true) => writeln!(
                        out,
                        "（{} 的状态已改变：{}）",
                        card.core.name, action.health
                    )
                    .map_err(io_failed)?,
                    Ok(false) => {}
                    Err(e) => writeln!(out, "（自身状态未生效：{e}）").map_err(io_failed)?,
                }
                let _ = repo.note_state_change(&resolved.session);
            }

            // 跨角色状态提议落地为待审核项。提议本身不是状态变更，
            // 所以这里不 note_state_change —— 只有主人批准落地时才重置计数。
            for proposal in std::mem::take(&mut deferred_state_proposals) {
                //  记下是哪一句提的（`source_turn` 列 + 流水来源）：这句回复被删，
                //  提议从待审列表撤掉；批准落地后被删，那次写入撤回（v49）。
                if let Err(e) = repo.add_pending_state_change_by(
                    resolved.session.as_str(),
                    proposal.target.as_str(),
                    proposal.field.as_str(),
                    &proposal.before,
                    &proposal.after,
                    &proposal.reason,
                    target_character.as_str(),
                    &own_source,
                ) {
                    eprintln!("⚠ 无法登记状态提议：{e}");
                }
            }

            //  debt-2 phase 5: apply the owner's own relationship update.
            // The kernel is the live source and the `character_relationships`
            // row is the durable one; both are written here, after the reply
            // is on disk. Direction is fixed by the marker's owner (the
            // character that spoke) — nothing here can be aimed at another
            // character's feelings, and the State LLM has no arm that reaches
            // this table at all.
            if let Some(action) = deferred_self_relationship.take() {
                match kernel.set_relationship(&action.owner, &action.target, action.summary.clone())
                {
                    Ok(()) => {
                        self_written_fields.push(DivergenceField::RelationshipState);
                        if let Err(e) = repo.save_relationship_by(
                            &resolved.session,
                            &action.owner,
                            &action.target,
                            &action.summary,
                            &own_source,
                        ) {
                            writeln!(out, "（关系未持久化：{e}）").map_err(io_failed)?;
                        }
                        let _ = repo.note_state_change(&resolved.session);
                    }
                    Err(e) => {
                        writeln!(out, "（关系未生效：{e}）").map_err(io_failed)?;
                    }
                }
            }

            //  debt-2 phase 2: apply the owner's own emotional-state update.
            // The kernel is the live source and the `character_states` row is
            // the durable one, written here after the reply is on disk. The owner
            // is fixed by the marker's owner — nothing here can be aimed at
            // another character's interior, and the State LLM has no arm that
            // reaches this column.
            //  Apply the owner's own interior writes. The kernel is the live
            // source and the `character_states` row is the durable one, written
            // here after the reply is on disk — the same order, and for the same
            // reason, as the emotional state above. The owner is fixed by the
            // marker; nothing here can be aimed at another character's interior.
            //
            //  The durable write names the field the tool wrote, not the whole
            // interior. `set_evolved` changed one column, and persisting all
            // three would make this sentence the author of two fields it never
            // mentioned — with their `updated_at` bumped, so an audit reader
            // asking when a field last changed gets an answer this tool
            // invented. The three fields have three separate tools precisely so
            // that each has one writer; the save side has to keep that promise
            // or the separation is only true in memory.

            self_written_fields.extend(
                deferred_evolved
                    .iter()
                    .map(|a| DivergenceField::from_key(a.field.as_key()).unwrap()),
            );
            for action in std::mem::take(&mut deferred_evolved) {
                let values = action.values.clone();
                match kernel.set_evolved(&action.owner, action.field, values.clone()) {
                    Ok(()) => {
                        if let Err(e) = repo.save_evolved_field_by(
                            &resolved.session,
                            &action.owner,
                            action.field,
                            &values,
                            &own_source,
                        ) {
                            writeln!(out, "（性格未持久化：{e}）").map_err(io_failed)?;
                        }
                        let _ = repo.note_state_change(&resolved.session);
                    }
                    Err(e) => {
                        writeln!(out, "（性格未生效：{e}）").map_err(io_failed)?;
                    }
                }
            }

            //  M1/M2/M6: commit the character's own memory, then zero its
            // silence counter, then say one line in the fiction.
            //
            // The order is the design. The write lands first because the counter
            // reset and the line both assert it did; and all three happen *here*,
            // after the reply is on disk, because a memory is the one artefact
            // in this list that cannot be taken back.
            if let Some(action) = deferred_self_memory.take() {
                let write = crate::self_write::SelfWrite {
                    owner: action.owner.clone(),
                    body: action.body.clone(),
                };
                match crate::self_write::commit_from(
                    &mut repo,
                    &resolved.session,
                    &write,
                    recorded as u64,
                    Some(character_turn_id.as_str()),
                ) {
                    Ok(_) => {
                        //  M2: the character wrote, so it has not gone silent.
                        // Reset to zero rather than to just-under-the-threshold —
                        // see `SelfWriteCounter::record_write`.
                        self_write_counter.record_write(&action.owner);
                        //  M6: the user sees a line in the character's own
                        // temperament and nothing else — no tool name, no
                        // arguments, and no id, because this text is routed
                        // through the one display entry point.
                        writeln!(
                            out,
                            "{}",
                            crate::display::for_user(
                                crate::voice::for_user(&card, recorded as u64),
                                &name_resolver
                            )
                        )
                        .map_err(io_failed)?;
                    }
                    Err(e) => {
                        writeln!(out, "（这一件没有记住：{e}）").map_err(io_failed)?;
                    }
                }
            }

            if let Some(action) = deferred_self_emotional.take() {
                match kernel.set_emotional_state(&action.owner, action.emotional_state.clone()) {
                    Ok(()) => {
                        self_written_fields.push(DivergenceField::EmotionalState);
                        if let Err(e) = repo.save_emotional_state_by(
                            &resolved.session,
                            &action.owner,
                            &action.emotional_state,
                            &own_source,
                        ) {
                            writeln!(out, "（情绪未持久化：{e}）").map_err(io_failed)?;
                        }
                        let _ = repo.note_state_change(&resolved.session);
                    }
                    Err(e) => {
                        writeln!(out, "（情绪未生效：{e}）").map_err(io_failed)?;
                    }
                }
            }

            //  「【记】」一栏：事进记忆（与已有记忆太像的丢掉），看法、心情
            //  跟现在一样就不改。主人永远是这一轮的发言者。
            if !slot_notes.is_empty() {
                let people: Vec<(String, String)> = characters
                    .iter()
                    .map(|(id, card, ..)| (id.as_str().to_owned(), card.core.name.clone()))
                    .chain(std::iter::once((
                        args.user.as_str().to_owned(),
                        reference_names
                            .label_for(&args.user)
                            .unwrap_or("")
                            .to_owned(),
                    )))
                    .collect();
                let owner = target_character.clone();
                let scope = dio_core::memory::CharacterMemoryScope::new(
                    resolved.session.clone(),
                    owner.clone(),
                );
                let mut known_bodies: Vec<String> = {
                    use dio_core::memory::CharacterMemoryRepository as _;
                    repo.memories_for(&scope)
                        .unwrap_or_default()
                        .iter()
                        .filter_map(|m| repo.effective_revisions(&m.id).ok()?.pop())
                        .map(|r| r.content.body)
                        .collect()
                };
                for note in std::mem::take(&mut slot_notes) {
                    match note {
                        crate::note_slot::Note::Memory(body) => {
                            //  模型有时写「玩家」而不是名字；记忆里要的是那个人。
                            let body = match reference_names.label_for(&args.user) {
                                Some(name) if !name.trim().is_empty() => body.replace("玩家", name),
                                _ => body,
                            };
                            if known_bodies
                                .iter()
                                .any(|k| crate::note_slot::is_near_duplicate(k, &body))
                            {
                                continue;
                            }
                            let write = crate::self_write::SelfWrite {
                                owner: owner.clone(),
                                body: body.clone(),
                            };
                            match crate::self_write::commit_from(
                                &mut repo,
                                &resolved.session,
                                &write,
                                recorded as u64,
                                Some(character_turn_id.as_str()),
                            ) {
                                Ok(_) => {
                                    self_write_counter.record_write(&owner);
                                    known_bodies.push(body);
                                }
                                Err(e) => {
                                    writeln!(out, "（这一件没有记住：{e}）").map_err(io_failed)?
                                }
                            }
                        }
                        crate::note_slot::Note::View { who, summary } => {
                            let Some(target) = crate::note_slot::resolve_who(
                                &who,
                                people.iter().map(|(i, n)| (i.as_str(), n.as_str())),
                                Some(args.user.as_str()),
                            ) else {
                                continue;
                            };
                            let target = CharacterId::new(target);
                            if target == owner {
                                continue;
                            }
                            let unchanged = kernel
                                .binding(&owner)
                                .map(|b| {
                                    b.relationships
                                        .iter()
                                        .any(|r| r.target_id == target && r.summary == summary)
                                })
                                .unwrap_or(false);
                            if unchanged {
                                continue;
                            }
                            match kernel.set_relationship(&owner, &target, summary.clone()) {
                                Ok(()) => {
                                    self_written_fields.push(DivergenceField::RelationshipState);
                                    if let Err(e) = repo.save_relationship_by(
                                        &resolved.session,
                                        &owner,
                                        &target,
                                        &summary,
                                        &own_source,
                                    ) {
                                        writeln!(out, "（关系未持久化：{e}）")
                                            .map_err(io_failed)?;
                                    }
                                    let _ = repo.note_state_change(&resolved.session);
                                }
                                Err(e) => {
                                    writeln!(out, "（关系未生效：{e}）").map_err(io_failed)?
                                }
                            }
                        }
                        crate::note_slot::Note::Mood(mood) => {
                            let unchanged = kernel
                                .binding(&owner)
                                .map(|b| b.emotional_state.as_deref() == Some(mood.as_str()))
                                .unwrap_or(false);
                            if unchanged {
                                continue;
                            }
                            match kernel.set_emotional_state(&owner, mood.clone()) {
                                Ok(()) => {
                                    self_written_fields.push(DivergenceField::EmotionalState);
                                    if let Err(e) = repo.save_emotional_state_by(
                                        &resolved.session,
                                        &owner,
                                        &mood,
                                        &own_source,
                                    ) {
                                        writeln!(out, "（情绪未持久化：{e}）")
                                            .map_err(io_failed)?;
                                    }
                                    let _ = repo.note_state_change(&resolved.session);
                                }
                                Err(e) => {
                                    writeln!(out, "（情绪未生效：{e}）").map_err(io_failed)?
                                }
                            }
                        }
                    }
                }
            }

            //  Phase 2: Track participation for the write backstop.
            participating.insert(target_character.clone());
            //  debt-2 phase 1: who spoke in *this* round, for the cold-start
            // lifecycle write at the end of it. A separate set from
            // `participating`, which the dual-trigger block clears once it
            // submits — reusing it would mean a character whose write trigger
            // fired mid-round silently stops counting rounds.
            round_speakers.insert(target_character.clone());
            //  The role-world counter advances on the same condition, into
            // its own set: `round_speakers` is drained by the cold-start block
            // below, so reading it from the role-world block would find it
            // empty.
            if !role_world_speakers.contains(&target_character) {
                role_world_speakers.push(target_character.clone());
            }

            // After the first character's complete reply, round +1 and locked
            if !round_counted {
                user_turn_count += 1;
                round_counted = true;
                //  M2: one user round is one exchange of the story, so every
                // character who lived through it owes the round — and only
                // those. Advanced here rather than at the dual-trigger, which
                // fires on its own schedule and would make the silence count
                // depend on the backstop rather than on the conversation.
                self_write_counter.observe_round(round_speakers.iter().cloned());
            }

            //  M2: the write LLM is now a **backstop**, and the backstop is
            // scheduled per character by how long that character has gone
            // without writing anything down. The old global rule — every five
            // user rounds, for everybody who spoke — is what this replaces, and
            // the reason it had to go is that it was the *main path*: a
            // character that remembered something in the moment had that fact
            // re-derived from a transcript read five turns later anyway.
            //
            // A character that wrote is at zero and is skipped; a character that
            // has been quiet for `SELF_WRITE_ROUNDS` is the one this exists for.
            // `write_triggered_this_turn` still guards, so a due character is
            // scheduled once per turn rather than once per reply inside it.
            let should_write = !participating.is_empty()
                && !write_triggered_this_turn
                && participating.iter().any(|c| self_write_counter.is_due(c));
            if should_write {
                // Trigger write for all participating characters
                if let Some(writer) = writer.as_ref() {
                    for character in participating.iter() {
                        //  Only the characters the counter named. Iterating
                        // `participating` and letting the queue's watermark
                        // absorb the rest would be the old behaviour with a new
                        // justification attached, and the watermark is not a
                        // scheduler: it says a pass is redundant, not that the
                        // character had anything to say.
                        if !self_write_counter.is_due(character) {
                            continue;
                        }
                        if let Some(ref mut queue) = bg_queue {
                            //  Submit to background queue instead of spawning thread
                            let payload = serde_json::json!({
                                "session_id": resolved.session.as_str(),
                                "character_id": character.as_str(),
                                //  The player's persona id. The write lane
                                //  needs it because the extraction prompt
                                //  shows a **name** beside every identity it
                                //  may name, and the player is on their own
                                //  lane: the persona is not in
                                //  `character_states` (the player has no
                                //  health, position or interior in the
                                //  world) but the player is in every
                                //  conversation. A job submitted before
                                //  this field existed simply has no player
                                //  lane, and the reference says so.
                                "user_id": args.user.as_str(),
                                "db_path": store::resolve(args.store.as_deref()).ok(),
                                "card": card.clone(),
                                "dump_path": args.dump.clone(),
                                //  The same file the chat prompt goes to, so
                                //  the queue path leaves the same "write"
                                //  section the inline thread does.
                                "dump_chat_path": args.dump_chat.clone(),
                            });
                            // Don't discard the return value: submission failure must be known to the caller,
                            // otherwise the counter reset would happen when nothing was queued
                            // (the reset below depends on this Ok signal).
                            match queue.submit(dio_bg_queue::JobKind::WriteLlm, payload, None) {
                                Ok(_) => {
                                    // Only reset when actually queued.
                                    //
                                    // The old code placed this reset outside the `if let Some(writer)`
                                    // block unconditionally, so "no write model configured",
                                    // "no queue", and "submit failed" would all clear
                                    // an entire SELF_WRITE_ROUNDS period (default 50 user rounds)
                                    // — the character thought it had recalled, but nothing actually happened.
                                    //
                                    // The same file's role_world explicitly does not clear
                                    // the count on submit failure ("a position erased and unrecoverable is worse"), same rule here.
                                    self_write_counter.record_write(character);
                                    writeln!(out, "@note …回想中").map_err(io_failed)?;
                                }
                                Err(e) => {
                                    writeln!(out, "@note …回想失败（任务未入队：{e}）")
                                        .map_err(io_failed)?;
                                }
                            }
                            //  Single-char mode: drain the queue synchronously so the result
                            // appears before the next user input (matches old behavior).
                            if characters.len() == 1 {
                                if let Some(runner) = bg_runner.as_ref() {
                                    // Wait for the job to complete (with timeout)
                                    let deadline = std::time::Instant::now()
                                        + std::time::Duration::from_secs(5);
                                    loop {
                                        let remaining = deadline
                                            .saturating_duration_since(std::time::Instant::now());
                                        if remaining.is_zero() {
                                            break;
                                        }
                                        match runner.recv_timeout(
                                            remaining.min(std::time::Duration::from_millis(100)),
                                        ) {
                                            Ok(outcome) => {
                                                match outcome {
                                                    crate::bg_jobs::BgJobOutcome::WriteDone { character, result, .. } => match result {
                                                        Extracted::Committed { promoted, .. } => {
                                                            writeln!(out, "@note …{character} 记住了 {promoted} 条")
                                                                .map_err(io_failed)?;
                                                        }
                                                        Extracted::Declined(why) => {
                                                            writeln!(out, "@note …{character} 回想过了，这一段没有值得记的（{why}）")
                                                                .map_err(io_failed)?;
                                                        }
                                                        Extracted::NotDue | Extracted::Stale => {}
                                                        other => {
                                                            writeln!(out, "@note …{character} 回想: {other:?}").map_err(io_failed)?;
                                                        }
                                                    },
                                                    crate::bg_jobs::BgJobOutcome::WriteTrouble { character, error, .. } => {
                                                        writeln!(out, "@note …{character} 记忆提取失败（将重试）: {error}")
                                                            .map_err(io_failed)?;
                                                    }
                                                    // Single-char mode only ever waits on its own
                                                    // write job here; a long-term outcome arriving
                                                    // in that window is left for the per-turn drain,
                                                    // which is where long-term results are reported.
                                                    _ => {}
                                                }
                                                break;
                                            }
                                            Err(
                                                std::sync::mpsc::RecvTimeoutError::Disconnected,
                                            ) => break,
                                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                                                continue
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            // Fallback: spawn thread if queue unavailable.
                            //  Perspective filtering needs this character's own
                            //  trail through the session plus where it stands
                            //  now — not everybody's position, because the
                            //  speaker's scene is already on the turn.
                            let trail = {
                                //  与主回复路径同一裁决：读取失败不是「从未移动」，
                                //  警告后退回「此刻」判据，失败保持可诊断。
                                let stops = match repo.scene_trail(&resolved.session, character) {
                                    Ok(stops) => stops,
                                    Err(e) => {
                                        eprintln!(
                                            "⚠ 无法读取 {character} 的场景轨迹，本份总结退回「此刻」判据: {e}"
                                        );
                                        Vec::new()
                                    }
                                };
                                let present = kernel
                                    .position(character)
                                    .map(|p| p.hearing_path())
                                    .unwrap_or_default();
                                let privacy = repo
                                    .load_turn_privacy(&resolved.session)
                                    .unwrap_or_default();
                                dio_core::memory::SceneTrail::new(stops, present)
                                    .with_privacy(privacy)
                                    .with_one_room(
                                        repo.scene_map_is_empty(resolved.session.as_str())
                                            .unwrap_or(false),
                                    )
                            };
                            let repo_clone = repo.clone();
                            let session = resolved.session.clone();
                            let character = character.clone();
                            let card_clone = card.clone();
                            let bg_writer = writer.clone();
                            // The cast travels into the thread: the reference
                            // form needs a name beside every identity, and a
                            // thread cannot read the card directory.
                            let bg_names = reference_names.clone();
                            let bg_dump = dump.clone();
                            let bg_dump_chat = args.dump_chat.clone();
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
                                    &bg_names,
                                    &trail,
                                    &marks,
                                    bg_dump_chat.as_deref().map(std::path::Path::new),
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
                // Reset the trigger's own bookkeeping.
                participating.clear();
                write_triggered_this_turn = true;
                // Character-level reset has been moved into the submit success branch above.
                //
                // The old code unconditionally iterated due() to reset here, outside `if let Some(writer)`
                // — so no writer / no queue / submit failure would all waste a full
                // an entire SELF_WRITE_ROUNDS period (default 50 user rounds): the character thought it had recalled,
                // but nothing actually happened. Now only characters actually queued are marked as "recalled".
                //
                // The same file's role_world explicitly does not clear the count ("a position erased and unrecoverable
                // erased and unrecoverable is worse"), same rule here.
                //
                // The record_write in the submit branch modifies the counter, but this block no longer reads it,
                // so there is no side effect.
            }

            //  BUG-5 fix, still holding: the old "per-character write" block
            // that ran on EVERY reply stays removed. The backstop block above is
            // the single submission path, and it now submits only for the
            // characters the silence counter named — so a character that has
            // been keeping its own notes does not get a transcript read on top
            // of them, and the "…回想中" line stops printing every turn.
            if characters.len() == 1 {
                break;
            }
        } // end inner director loop

        //  A round where nobody could hear the user ends silently as far as the
        //  transcript is concerned — the line is stored, no reply is. That is
        //  correct (there is nobody to answer), but the player is left looking
        //  at a prompt with no indication anything happened. This is the one
        //  visible acknowledgement, and it says so in the runtime-note channel
        //  rather than in a character's mouth.
        //
        //  Only the empty-pool path qualifies: a model error, decay, or `/quit`
        //  already produce their own signals, and a notice there would read as
        //  a second, contradictory error report.
        if let Some(notice) = no_reply_notice(settings, pool_was_empty, round_counted) {
            //  Close the prompt line first. `> ` is written by `next_line`
            //  without a trailing newline, and the redo path does not pass
            //  through the `@busy` write that closes it on a fresh turn. Without
            //  this the note becomes `> @note …` and the Tauri parser — which
            //  matches with `strip_prefix("@note ")` — reads it as a
            //  continuation of the previous reply.
            writeln!(out).map_err(io_failed)?;
            writeln!(out, "@note {notice}").map_err(io_failed)?;
        }

        // StateLLM is a quiet-world backstop, not a per-round guest: a world
        // where someone changed state already has a maintained objective layer.
        // Each state write calls `note_state_change` and clears the counter;
        // here a round with no change bumps it. Only a world that has been quiet
        // for `STATE_LLM_QUIET_ROUNDS` rounds pays for the model call.
        //
        // Reading and bumping are split deliberately: at the threshold we do
        // NOT bump — submit clears to zero, so "triggered but nothing changed"
        // still counts as a change and the next trigger is a full five rounds
        // away. That is the owner's "不宜频繁重复触发".
        let quiet_rounds = repo.quiet_rounds(&resolved.session).unwrap_or_else(|e| {
            eprintln!("⚠ 读取状态静默轮数失败：{e}");
            0
        });
        let quiet_threshold = args
            .state_quiet_rounds
            .unwrap_or(crate::config::STATE_LLM_QUIET_ROUNDS);
        let state_due = quiet_rounds >= quiet_threshold;
        if !state_due {
            if let Err(e) = repo.bump_quiet_rounds(&resolved.session) {
                eprintln!("⚠ 记录状态静默轮数失败：{e}");
            }
        }
        if has_state_worker && state_due {
            if let (Some(ref mut queue), Some(runner)) = (bg_queue.as_mut(), bg_runner.as_ref()) {
                //  Only the **current** turns go into the settlement.
                //
                //  A superseded turn is history — the user edited it, deleted
                //  it, or asked for it again, and the row stays on disk as the
                //  evidence of what was said. It is not part of "now this
                //  version of the conversation", and the conversation window
                //  already skips it (see `dio_core::window`), so the settlement
                //  must skip the same rows: a state LLM shown two versions of
                //  one sentence is reading a conversation that never
                //  happened.
                //
                //  The dependency list is built from this same slice, and that
                //  is the part that is not merely cosmetic. A settlement that
                //  depends on a superseded turn is *permanently* discarded by
                //  `result_is_still_current` — the row it names is gone, so
                //  the result describes a world that does not exist. Reading
                //  the unfiltered transcript would therefore have made **one**
                //  edit freeze **every** later settlement: the world would
                //  stop updating for the rest of the session.
                let transcript = current_turns(&repo, &resolved.session).map_err(|e| {
                    AppError::Memory(format!("cannot read state settlement transcript: {e}"))
                })?;
                let state_characters: Vec<_> = characters
                    .iter()
                    .map(|(id, card, _, _)| {
                        let position = kernel
                            .position(id)
                            .unwrap_or_else(|_| CharacterPosition::new("", "", ""));
                        let health = kernel.health(id).unwrap_or(HealthStatus::Normal);
                        (id.clone(), card.clone(), position, health)
                    })
                    .collect();
                let payload =
                    state_settlement_payload(&resolved.session, &state_characters, &transcript);
                //  The state's record, kept before `payload` is moved into the
                // queue: this JSON is exactly the roster and transcript the
                // state LLM is given, so a missing `state` section below means
                // the settlement was never even submitted.
                let state_dump_body = format!(
                    "session: {}\nroster: {}\ntranscript turns: {}\n",
                    resolved.session.as_str(),
                    state_characters.len(),
                    transcript.len()
                );
                let state_dump_outcome;
                // 重试预算来自设置页，不再是写死的「永久重试」。用尽的作业
                // 由队列 park 成 failed 并保留待重放 —— 状态是客观事实，
                // 丢了比慢一步严重，所以失败必须看得见，不能静默丢。
                let settlement_job = queue
                    .submit(
                        dio_bg_queue::JobKind::StateLlm,
                        payload,
                        Some(settings.state_max_retries),
                    )
                    .map_err(|e| AppError::Turn(format!("cannot queue state settlement: {e}")))?;
                // 队列接受后才清零；提交失败则计数留着，下一轮再触发 ——
                // 与 role_world_counter 同一条「确认后才清」的规则。
                // 在这里清零同时实现「触发即算变更」：结算什么都没判出来
                // 也换得五轮静默，不会每轮重复触发。
                if let Err(e) = repo.note_state_change(&resolved.session) {
                    eprintln!("⚠ 重置状态静默轮数失败：{e}");
                }
                //  `@note` 前缀：这是运行时状态行，不是任何角色说的话。
                //
                //  不加前缀时它是一行普通 stdout，前端读线程会把它当作上一条
                //  回复的续行，接进角色的正文里（截图里它就挤在苏晚的话下面）。
                //  前端按 `@note` 把它渲染成一行独立的小字；CLI 用户本来就看得
                //  到 `@turn`/`@speaker` 这些协议行，所以这不新增机器味。
                writeln!(out, "@note {WORLD_CHANGING_NOTE}").map_err(io_failed)?;

                // Critical state is a round barrier: wait for this exact queue
                // identity and apply it before the next Director decision. Write
                // outcomes may continue asynchronously and are intentionally
                // not part of this wait.
                //  Wait only if the lane can actually run this job. The
                // state lane is strict-order, so once an earlier settlement is
                // inside its backoff, every later one is queued and unrunnable
                // until that backoff expires. Blocking here for the full
                // timeout would freeze the whole story for the length of the
                // outage, every round, with no output — the user cannot tell a
                // slow model from a hung program.
                //
                // The job is already durable and still ordered behind the head,
                // so deferring loses nothing: it settles in turn once the head
                // clears. What changes is only whether this round waits for it.
                let deferred = runner.state_lane_backed_off();
                let outcome: Option<Result<crate::bg_jobs::BgJobOutcome, _>> = if deferred {
                    None
                } else {
                    //  How long a round waits for its settlement inline.
                    //
                    // Five minutes is the right production number: the head of the
                    // state lane is ordered, and the next round's state depends
                    // on this one having landed, so returning early would let a
                    // later state be applied before an earlier one. That is a
                    // correctness constraint, not a tuning choice.
                    //
                    // It is also the whole cost of that constraint when the
                    // settlement *cannot* land — a rate-limited provider means
                    // every round waits out the full budget, and a test that
                    // drives two failing rounds spends ten minutes proving it.
                    // Hence the setting: production leaves it at five minutes,
                    // and a test shortens it. The ordering guarantee is unaffected
                    // either way — a shorter deadline defers the wait to the next
                    // round, it does not skip the state.
                    Some(runner.wait_for_job(&settlement_job, settings.state_settle_wait))
                };
                match outcome {
                    Some(Ok(crate::bg_jobs::BgJobOutcome::StateEvaluated { job_id, changes })) => {
                        //  落地后给玩家看「谁怎样了」：先留一份，`changes` 下面被拿走。
                        let change_line = crate::state_llm::describe_changes(&changes, &|id| {
                            characters
                                .iter()
                                .find(|(cid, _, _, _)| cid == id)
                                .map(|(_, card, _, _)| card.core.name.clone())
                                .unwrap_or_else(|| id.as_str().to_string())
                        });
                        //  The currency check lives inside the apply, not
                        //  beside it: a settlement whose conversation was
                        //  edited must be discarded at *every* place that
                        //  applies one.
                        let (applied, fate) = crate::state_llm::apply_settlement(
                            &mut repo,
                            &mut kernel,
                            &resolved.session,
                            Some(&mut *queue),
                            &job_id,
                            changes,
                        );
                        state_dump_outcome = if fate == crate::state_llm::SettlementFate::Discarded
                        {
                            "StateEvaluated: discarded (the conversation was replaced)".to_string()
                        } else {
                            format!("StateEvaluated: applied {applied} changes")
                        };
                        if fate == crate::state_llm::SettlementFate::Discarded {
                            writeln!(
                                out,
                                "@note …本次结算结果已丢弃（对话已被修改，将按新版本重算）"
                            )
                            .map_err(io_failed)?;
                        }
                        if applied > 0 {
                            //  结算点由 `apply_settlement` 记下（同来源，v49）。
                            for (id, _, _, _) in &characters {
                                if let Ok(health) = kernel.health(id) {
                                    if dio_core::session::position::is_communicative(health) {
                                        director.add_character(id.clone());
                                    } else {
                                        director.remove_character(id);
                                    }
                                }
                            }
                            //  `@note` 通道：裸行会被前端当成上一条台词的续行。
                            if change_line.is_empty() {
                                writeln!(out, "@note {WORLD_CHANGED_PREFIX}{applied} 项状态已更新")
                                    .map_err(io_failed)?;
                            } else {
                                writeln!(out, "@note {WORLD_CHANGED_PREFIX}{change_line}")
                                    .map_err(io_failed)?;
                            }
                        }
                        //  问题 3：结算**已经落地** —— applied 或 discarded
                        //  都算落地（判定本身完成了：要么世界变了，要么判定
                        //  不需要变）。开头那行「世界正在变化」此刻必须
                        //  **完全消失**：结束信号走同一条 `@note` 通道，
                        //  前端按后缀删掉那条记录、信号自己不显示。
                        //
                        //  失败/超时/排队三条路**不**发：变化还没完成，那行
                        //  仍然为真（任务还在队列里将自动重试），删掉它才是
                        //  假话。
                        writeln!(
                            out,
                            "@note {WORLD_CHANGING_NOTE}{WORLD_CHANGING_DONE_SUFFIX}"
                        )
                        .map_err(io_failed)?;
                    }
                    //  A failed settlement is a delayed round, not a dead
                    // story. `mark_failed` already kept the job with a backoff
                    // deadline, so the queue owns the retry and the round is not
                    // lost — killing the conversation here (7a21992) threw away
                    // every turn already on disk over a rate limit, which is the
                    // opposite of what the queue exists to prevent.
                    Some(Ok(crate::bg_jobs::BgJobOutcome::StateTrouble { job_id, error })) => {
                        writeln!(
                            out,
                            "@note …本轮世界状态结算失败（任务 {job_id} 已保留，将自动重试）：{error}"
                        )
                        .map_err(io_failed)?;
                        state_dump_outcome = format!("StateTrouble: {error}");
                    }
                    Some(Ok(_)) => {
                        unreachable!("wait_for_job returned a non-state outcome")
                    }
                    // A wait that ended without an answer is not a verdict on
                    // the round — it is the lane being busy or the provider
                    // being slow. The job is still on disk and still ordered, so
                    // this is a delay, not a loss. Aborting here discarded the
                    // entire session over a slow minute.
                    Some(Err(e)) => {
                        writeln!(
                            out,
                            "@note …本轮世界状态结算尚未完成（任务 {settlement_job} 仍在队列，将自动重试）：{e}"
                        )
                        .map_err(io_failed)?;
                        state_dump_outcome = format!("wait ended without a verdict: {e}");
                    }
                    // Deferred before waiting: an earlier settlement is inside
                    // its backoff, so this one is queued behind it and cannot run
                    // yet. Say so — silence here is indistinguishable from a
                    // hang — and move on. Nothing is dropped.
                    None => {
                        debug_assert!(deferred, "no outcome without a reason to skip the wait");
                        writeln!(
                            out,
                            "@note …本轮世界状态结算已排队（任务 {settlement_job} 等待前序任务重试）"
                        )
                        .map_err(io_failed)?;
                        state_dump_outcome =
                            "deferred (queued behind an earlier settlement in backoff)".to_owned();
                    }
                }

                //  The state's verdict, written once the barrier resolved.
                // Every path through the match records something — including
                // "deferred" and "no verdict" — so a round that reached this
                // point always leaves a section behind, and a missing section
                // means the settlement was never submitted at all.
                //
                //  A dump that cannot be written is reported and swallowed:
                // losing an instrument must not lose a turn.
                if let Some(dump_path) = args.dump_chat.as_deref().map(std::path::Path::new) {
                    let body = format!(
                        "{state_dump_body}job: {settlement_job}\noutcome: {state_dump_outcome}\n"
                    );
                    if let Err(err) = crate::dump_chat::append_section(dump_path, "state", &body) {
                        let _ = writeln!(out, "!! state dump write failed: {err}");
                    }
                }

                //  debt-2 phase 10: the divergence trigger's call site.
                //
                // Placed here, immediately after the settlement barrier and
                // before the next user turn, for one reason: the counters
                // compare a character's *current* state against its card
                // baseline, so they must be advanced after the round's state
                // has settled and not before. Sampling mid-round would count a
                // half-finished round as a whole observation, and the streak
                // would stop meaning "consecutive settled rounds".
                //
                //  **S1: one observation is one user turn.** This block sits
                // outside the inner director loop, so it runs once per turn
                // however many characters replied inside it — which is the unit
                // the threshold counts. It was already per-turn rather than
                // per-reply; what was wrong was the number (50) and the fact
                // that it was larger than a session. Both are fixed in
                // `DEFAULT_DIVERGENCE_THRESHOLD`.
                //
                // It runs per character, over the kernel's own state, and reads
                // nothing but the roster. It decides only *when to look*: a
                // fired trigger submits one `StateLongTerm` job and clears that
                // field's counter, and no card, state, or relationship is
                // touched here.
                //
                // A store or queue refusal is reported and the round
                // continues — losing a streak is a lost interval, and
                // aborting a conversation over one would be a worse failure
                // than the one it prevents.
                for (id, card, _, _) in &characters {
                    //  Both sides of the comparison come from this session's
                    // instance: the state is projected with the instance's
                    // identity fields, and the baseline is the instance card
                    // itself (the roster was converged onto it at bind).
                    //
                    // Reading the instance rather than the chain head is what
                    // keeps a global revision this session has not adopted from
                    // registering as drift — the character is compared against
                    // the card this conversation is actually talking to. It also
                    // keeps "a new baseline clears the streak" true: when the
                    // instance's card is replaced, the next observation compares
                    // the new value against the new baseline and matches.
                    //
                    //  The card-aware read fills in only the four fields
                    // nothing else can write. The three evolvable fields come
                    // from the state, which is what makes this comparison
                    // falsifiable: re-projecting them from the card here is
                    // what made every counter in this loop a mathematical
                    // certainty rather than an observation.
                    let Ok(state) = kernel.character_state_with_identity(id, card) else {
                        continue;
                    };
                    match crate::divergence::observe_divergence(
                        &repo,
                        queue,
                        &resolved.session,
                        id,
                        card,
                        &state,
                        &mut divergence_watcher,
                        &self_written_fields,
                    ) {
                        Ok(submitted) => {
                            for request in submitted {
                                writeln!(
                                    out,
                                    "@note …{} 的 {} 已持续偏离 {} 次，已安排一次长期评估",
                                    request.character, request.field, request.observations
                                )
                                .map_err(io_failed)?;
                            }
                        }
                        Err(why) => {
                            writeln!(out, "@note ⚠ 偏离计数未能保存（本轮跳过）: {why}")
                                .map_err(io_failed)?;
                        }
                    }
                }
            }
        }

        //  feat/worldview slice 4: the scheduled half of the role-world
        // trigger. The character calling `reconsider_the_world` is the other
        // half; both land on the same queue.
        //
        // Placed beside the cold-start counter for the same structural reasons:
        // after the round is over, per speaker, once each.
        //
        //  And the order matters — the counter is cleared **only** inside the
        // `Ok` arm below, i.e. only after the queue confirms the submit. A
        // failed submit leaves the count standing, so the next round tries
        // again. That is the opposite of what `observe_divergence` does a few
        // lines up, and the difference is deliberate: see `role_world_counter`.
        if let Some(queue) = bg_queue.as_mut() {
            for id in std::mem::take(&mut role_world_speakers) {
                role_world_counter.observe(&id);

                //  Persist the count **here**, every round, rather than when a
                // reading is finally submitted.
                //
                // Writing it only at submit time made `FIRST_INTERVAL` unreachable
                // across a restart: four rounds wrote nothing, so a user who
                // closed the app before the fifth started again from zero —
                // and nothing looked wrong until the one moment it mattered. The
                // counter's own docs already claimed this count "must survive a
                // restart", so the code was contradicting its own contract.
                //
                // Per round is the right granularity for a second reason: a count
                // durable only once it has already decided something is not a
                // count. If the process dies at nineteen, nineteen is what the
                // next run has to start from.
                //
                // `entries()` filters to `count > 0`, so a character who has not
                // spoken gets no row — this writes per speaking character, not
                // per character in the cast.
                //
                // Failure is not propagated. A count that could not be saved this
                // round is retried next round, and a read-only store must not stop
                // the conversation from happening; the memory it costs is one
                // threshold's worth of rounds, not the session.
                if let Err(e) = repo.store_role_world_count(
                    &resolved.session,
                    &id,
                    role_world_counter.count(&id),
                ) {
                    eprintln!("⚠ 无法持久化 {id} 的世界观轮次计数: {e}");
                }
                // Whether a reading exists decides the interval: 5 rounds to
                // the first, 50 between later ones. Read per character, not
                // once for the round — two characters at 4 and 41 rounds are
                // in different intervals. The threshold is named in
                // `role_world_counter::FIRST_INTERVAL` rather than repeated
                // here, because this comment said "20" for a week after the
                // constant moved to 5 and nothing failed.
                let interval = match repo.read_role_world(&resolved.session, &id) {
                    Ok(Some(_)) => RoleWorldInterval::BetweenReadings,
                    _ => RoleWorldInterval::BeforeFirst,
                };
                if !role_world_counter.is_due(&id, interval) {
                    continue;
                }

                // The prompt is assembled here, once, and travels in the
                // payload. Nothing below this point can change what was asked.
                let card = characters
                    .iter()
                    .find(|(c, ..)| c == &id)
                    .map(|(_, card, ..)| card);
                let Some(prompt) =
                    crate::role_world_tool::assemble_prompt(&repo, &resolved.session, &id, card)
                else {
                    //  没有设定可依据是常态（新世界、空设定集），不是玩家要处理的事：
                    //  只进日志。写进 `out` 时它曾被前端当成上一句台词的续行。
                    eprintln!("…{id} 没有设定集、角色卡也没有记忆，跳过这次理解更新");
                    continue;
                };

                match crate::role_world_tool::submit_role_world_depending_on(
                    queue,
                    resolved.session.as_str(),
                    id.as_str(),
                    &prompt,
                    dio_lorebook::roleworld::RoleWorldSource::Periodic,
                    recorded as i64,
                    //  The turns behind the memories the prompt was
                    //  assembled from. A reading formed from a memory that
                    //  was extracted from an edited turn is a reading about a
                    //  world that was never inhabited — so the job declares
                    //  what it rests on, and an edit of that turn invalidates
                    //  it.
                    &crate::role_world_tool::dependency_turns_of(&repo, &resolved.session, &id),
                ) {
                    Ok(_) => {
                        //  The only place the count is cleared, and the order
                        // is load-bearing.
                        //
                        // Clear in memory, then persist **that**. Persisting the
                        // pre-clear value would leave 20 in the store, so a
                        // restart would restore a character who is immediately
                        // due again and queue a second reading for a position
                        // that already exists — a duplicate nobody can see.
                        //
                        // And on a persist failure the in-memory clear is undone,
                        // so the next round tries again rather than the process
                        // holding a cleared count that nothing else knows about.
                        role_world_counter.clear_after_submit(&id);
                        if let Err(e) = repo.store_role_world_count(
                            &resolved.session,
                            &id,
                            role_world_counter.count(&id),
                        ) {
                            role_world_counter.restore(&id, interval.rounds());
                            writeln!(
                                out,
                                "@note ⚠ {id} 的世界理解计数未能保存（下一轮重试）: {e}"
                            )
                            .map_err(io_failed)?;
                        }
                    }
                    //  Deliberately *not* clearing, and deliberately not
                    // failing the round. The next round will try again, and
                    // until one lands the character keeps its current reading —
                    // which is stale, but the alternative is a position erased
                    // with nothing to restore it.
                    Err(why) => {
                        writeln!(out, "@note ⚠ {id} 的世界理解未能提交（下一轮重试）: {why}")
                            .map_err(io_failed)?;
                    }
                }
            }
        }

        //  debt-2 phase 1: the cold-start lifecycle, counted and written once
        // per round.
        //
        // Placed after the settlement barrier and the divergence sampling for
        // the same reason they are: the round is over and nothing will still
        // change who spoke. Counting earlier would be a half-finished round, and
        // counting from a single "a round happened" flag would advance every
        // character on the roster — including the ones who sat it out, whose
        // cold start would then retire before they had a chance to use it.
        //
        // Each speaker is counted once per round, however many times they spoke
        // inside it. A write failure is reported and the round continues: losing
        // a round's count is a lost interval, and aborting a conversation over it
        // would be a worse failure than the one it prevents.
        for id in std::mem::take(&mut round_speakers) {
            if let Err(e) = kernel.record_cold_start_round(&id) {
                writeln!(out, "@note ⚠ {id} 的冷启动计数未能推进: {e}").map_err(io_failed)?;
                continue;
            }
            // OnFirstRelationshipMemory: check if the character has any memories
            // in this session. If so, the relationship memory has formed and the
            // cold start should retire. This check runs alongside AfterTurns
            // (which is handled inside record_cold_start_round).
            if let Ok(true) = kernel.cold_start_is_active(&id) {
                if let Ok(true) = repo.has_memories(&resolved.session, &id) {
                    if let Err(e) = kernel.notify_relationship_memory(&id) {
                        writeln!(out, "@note ⚠ {id} 的关系记忆通知失败: {e}").map_err(io_failed)?;
                    }
                }
            }
            match kernel.cold_start_runtime(&id) {
                Ok((turns, active)) => {
                    if let Err(e) =
                        repo.save_cold_start_runtime(&resolved.session, &id, turns, active)
                    {
                        writeln!(out, "@note ⚠ {id} 的冷启动状态未能保存（本轮跳过）: {e}")
                            .map_err(io_failed)?;
                    }
                }
                Err(e) => {
                    writeln!(out, "@note ⚠ {id} 的冷启动状态读取失败（本轮跳过）: {e}")
                        .map_err(io_failed)?;
                }
            }
        }

        // Drain background tasks before exit (prevent task loss)
        if let Some(runner) = bg_runner.as_ref() {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    break;
                }
                match runner.recv_timeout(remaining.min(std::time::Duration::from_millis(100))) {
                    Ok(outcome) => match &outcome {
                        crate::bg_jobs::BgJobOutcome::WriteDone {
                            character, result, ..
                        } => match result {
                            Extracted::Committed { promoted, .. } => {
                                writeln!(out, "@note …{character} 记住了 {promoted} 条（尾扫）")
                                    .map_err(io_failed)?;
                            }
                            Extracted::Declined(why) => {
                                writeln!(out, "@note …{character} 回想过了，这一段没有值得记的（{why}）（尾扫）")
                                            .map_err(io_failed)?;
                            }
                            Extracted::NotDue | Extracted::Stale => {}
                            other => {
                                writeln!(out, "@note …{character} 回想: {other:?}（尾扫）")
                                    .map_err(io_failed)?;
                            }
                        },
                        crate::bg_jobs::BgJobOutcome::WriteTrouble {
                            character, error, ..
                        } => {
                            writeln!(out, "@note …{character} 记忆提取失败（尾扫）: {error}")
                                .map_err(io_failed)?;
                        }
                        crate::bg_jobs::BgJobOutcome::StateEvaluated { job_id, changes } => {
                            if !changes.is_empty() {
                                //  The currency check lives inside the apply,
                                //  not beside it: a settlement whose
                                //  conversation was edited must be discarded at
                                //  *every* place that applies one.
                                let (applied, fate) = crate::state_llm::apply_settlement(
                                    &mut repo,
                                    &mut kernel,
                                    &resolved.session,
                                    bg_queue.as_mut(),
                                    job_id,
                                    changes.clone(),
                                );
                                if fate == crate::state_llm::SettlementFate::Discarded {
                                    writeln!(
                                        out,
                                        "@note …本次结算结果已丢弃（对话已被修改，将按新版本重算）（尾扫）"
                                    )
                                    .map_err(io_failed)?;
                                }
                                if applied > 0 {
                                    // Same rule as the live path: the exit
                                    // drain settles a round that was deferred
                                    // behind a lane outage, and that round
                                    // changed the world too.
                                    //  结算点由 `apply_settlement` 记下（v49）。
                                    writeln!(out, "@note {WORLD_CHANGED_PREFIX}{applied} 项状态已更新（尾扫）")
                                        .map_err(io_failed)?;
                                }
                            }
                        }
                        crate::bg_jobs::BgJobOutcome::StateTrouble { error, .. } => {
                            writeln!(out, "@note …世界变化检测失败（尾扫）: {error}")
                                .map_err(io_failed)?;
                        }
                        // Discarded because the conversation was replaced while
                        // the settlement ran. Nothing is applied, and the
                        // queue has already queued a replacement against the
                        // new text.
                        crate::bg_jobs::BgJobOutcome::Superseded { .. } => {
                            writeln!(
                                out,
                                "@note …本次结算结果已丢弃（对话已被修改，将按新版本重算）（尾扫）"
                            )
                            .map_err(io_failed)?;
                        }
                        //  debt-2 phase 7: reported, never applied — same
                        // boundary as the per-turn drain. A long-term result
                        // arriving during the exit sweep is the last chance to
                        // say anything about it, so it is said here rather than
                        // dropped on the floor.
                        crate::bg_jobs::BgJobOutcome::LongTermEvaluated {
                            character,
                            evaluation,
                            applied,
                            ..
                        } => match applied {
                            Some(applied) => {
                                writeln!(out, "@note …{}（尾扫）", applied.summary())
                                    .map_err(io_failed)?;
                            }
                            None if evaluation.proposed_change() => {
                                writeln!(
                                    out,
                                    "@note …{} 的长期变更候选均未生效（{} 项）（尾扫）",
                                    character,
                                    evaluation.accepted.len()
                                )
                                .map_err(io_failed)?;
                            }
                            None => {}
                        },
                        crate::bg_jobs::BgJobOutcome::LongTermTrouble { error, .. } => {
                            writeln!(out, "@note …长期评估失败（将重试）（尾扫）: {error}")
                                .map_err(io_failed)?;
                        }
                        //  Same wording as the mid-conversation arm, with the
                        // tail-scan marker the others carry. A role-world that
                        // landed while draining on exit is the *last* thing that
                        // changed about the character, so the user leaving the
                        // session should be the one who is told.
                        crate::bg_jobs::BgJobOutcome::RoleWorldSettled {
                            character,
                            outcome,
                            ..
                        } => match **outcome {
                            crate::role_world_prompt::RoleWorldOutcome::Stored { version } => {
                                writeln!(out, "@note …{character} 重新理解了这个世界的运转方式（第 {version} 版）（尾扫）")
                                    .map_err(io_failed)?;
                            }
                            crate::role_world_prompt::RoleWorldOutcome::Declined => {}
                        },
                        crate::bg_jobs::BgJobOutcome::RoleWorldTrouble {
                            character, error, ..
                        } => {
                            writeln!(
                                out,
                                "@note …{character} 的世界理解生成失败（将重试）（尾扫）: {error}"
                            )
                            .map_err(io_failed)?;
                        }
                        crate::bg_jobs::BgJobOutcome::CardGenDone { .. } => {
                            writeln!(
                                out,
                                "@note …一张新的角色卡已生成，等待你在「车卡提案」里审批（尾扫）"
                            )
                            .map_err(io_failed)?;
                        }
                        crate::bg_jobs::BgJobOutcome::CardGenTrouble { error, .. } => {
                            writeln!(out, "@note …车卡生成失败（将重试）（尾扫）: {error}")
                                .map_err(io_failed)?;
                        }
                    },
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        }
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

    //  占位符的三档计数：走 stderr，不进台词。
    //
    //  规格要求「计数报告走 stderr 或 --dump，不进台词」。逐句打会淹掉
    //  对话本身，所以只在退出时打一次。
    if placeholder_tally.lines > 0 {
        eprintln!(
            "占位符统计：台词 {} 条 | 模型直接写对 {} 条 | 兜底转录 {} 条 | 保留纯文本 {} 条 | 降级 {} 处 | 剥掉行首前缀 {} 处",
            placeholder_tally.lines,
            placeholder_tally.direct,
            placeholder_tally.transcribed,
            placeholder_tally.plain,
            placeholder_tally.degraded,
            placeholder_tally.prefixes_stripped,
        );
    }

    Ok(recorded)
}

/// The `superseded_by` marker for a turn the user **deleted**.
///
/// The row is not physically deleted — the revision chain is preserved — so
/// the marker is how a reader tells "this text was removed" from "this text
/// was replaced by another row".
pub const DELETED_MARKER: &str = "deleted";

/// Cancellation handles for model calls currently streaming. Tauri's cancel
/// command flips these flags; the HTTP reader polls between chunks and drops
/// the response, which actually closes the connection.
type ActiveStreams = std::sync::Mutex<Vec<(u64, std::sync::Arc<std::sync::atomic::AtomicBool>)>>;
static ACTIVE_STREAMS: std::sync::OnceLock<ActiveStreams> = std::sync::OnceLock::new();
static NEXT_STREAM_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
struct ActiveStreamGuard(u64);
impl Drop for ActiveStreamGuard {
    fn drop(&mut self) {
        if let Some(slot) = ACTIVE_STREAMS.get() {
            if let Ok(mut active) = slot.lock() {
                active.retain(|(id, _)| *id != self.0);
            }
        }
    }
}
fn track_active_stream(flag: std::sync::Arc<std::sync::atomic::AtomicBool>) -> ActiveStreamGuard {
    let id = NEXT_STREAM_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    ACTIVE_STREAMS
        .get_or_init(|| std::sync::Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((id, flag));
    ActiveStreamGuard(id)
}
/// Called by the host's cancel button; signals in-flight streams to stop reading.
pub fn cancel_active_stream() {
    if let Some(slot) = ACTIVE_STREAMS.get() {
        if let Ok(active) = slot.lock() {
            for (_, flag) in active.iter() {
                flag.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
}

/// The `superseded_by` marker for a turn the user asked to **regenerate**.
///
/// The replacement does not exist yet: a regenerated turn is re-spoken in the
/// *next* round, so at the moment the marker is written there is no row to
/// name. The marker therefore says "nothing replaced this — something else
/// will" rather than naming a row that is not there.
///
/// # Why this marker is not a successor
///
/// `superseded_by` carries two kinds of value: the **id of the row** that
/// took this one's place (an edit), and a **literal marker** saying that
/// nothing did. A literal that reached the dependency list as if it were an
/// id would name a row the store never minted — and
/// [`crate::state_llm::result_is_still_current`] cannot read a row that does
/// not exist, so it would answer "not current" and the replacement's result
/// would be discarded **every single time**. That is not a rare edge: it is
/// every regeneration.
pub const REGENERATED_MARKER: &str = "regenerated";

/// The `superseded_by` marker for a turn that was **withdrawn with its round**.
///
/// # What it says
///
/// `/retry` and `/edit` act on a whole *round* — the user's line plus every
/// character reply the director drove out of it. The character's lines in that
/// round are not *replaced* by anything: the round is taken back and will be
/// spoken again, so there is no successor row to point at. The marker says
/// "this line was withdrawn as part of a round that was redone".
///
/// # Why it is not `DELETED_MARKER`
///
/// The two mean different things to a reader of the record, and the record is
/// the thing that outlives the conversation:
///
/// - `deleted` — the user deleted **this line** on its own.
/// - `retracted` — the user took back **the round**, and this line went with
///   it. The user's own line in that round is *not* gone: it is rewritten in
///   place, and the round is spoken again.
///
/// Collapsing the two would make the history say the user deleted a reply
/// when what actually happened is that they re-asked the question. That is
/// the difference between "nobody said that any more" and "that was said and
/// then said again differently", and the transcript is the evidence of which
/// one happened.
///
/// # Why it must be in `is_removal_marker`
///
/// The marker is not a row id. If it reaches the dependency list as if it
/// were one, the replacement settlement rests on a row the store never
/// minted — and every result computed against it is discarded. See
/// [`successor_of`].
pub const RETRACTED_MARKER: &str = "retracted";

/// Regenerate: mark the current turn as superseded so the next chat round regenerates.
///
/// The turn is NOT deleted. Its `superseded_by` is set to `"regenerated"`,
/// which causes the conversation window to skip it. The next time the user
/// sends a message, the model generates a fresh reply.
///
/// # The queue is invalidated too
///
/// A turn that is replaced takes every background job that read it with it.
/// The jobs are marked `superseded` and re-queued against the new version —
/// see [`invalidate_jobs_depending_on`].
pub fn regenerate_turn(
    repo: &mut SqliteCharacterMemoryRepository,
    turn_id: &str,
) -> Result<(), String> {
    regenerate_turn_with(repo, turn_id, RetractOnDelete::default())
}

/// [`regenerate_turn`]，按给定的撤回设置：重生成 = 删除这条回复 + 生成新的一条，
/// 换下的回复带来的变化照删除一样撤回（契约 §5.4）。
pub fn regenerate_turn_with(
    repo: &mut SqliteCharacterMemoryRepository,
    turn_id: &str,
    retract: RetractOnDelete,
) -> Result<(), String> {
    let id = TurnId::new(turn_id);
    // Confirm the turn exists
    let old_turn = repo
        .turn(&id)
        .map_err(|e| format!("cannot read turn: {e}"))?;

    // Mark as superseded with a special marker
    let marker = TurnId::new(REGENERATED_MARKER);
    repo.supersede_turn(&id, &marker)
        .map_err(|e| format!("cannot mark turn as regenerated: {e}"))?;

    // The premise of every job that read this turn is gone.
    invalidate_jobs_depending_on(repo, &old_turn.session, &[old_turn.id.as_str().to_string()])?;
    retract_turns(
        repo,
        &old_turn.session,
        &[old_turn.id.as_str().to_string()],
        retract,
        "重新生成：撤回换下的回复带来的变化",
    )?;

    Ok(())
}

/// Edit a line **in place**: the new version reads where the old one read.
///
/// The old turn is superseded by the new one, and the new one takes over its
/// position, so a reader sees `1, 2′, 3` rather than `1, 3, 2′`. The version
/// chain is preserved — the old body remains readable.
///
/// # The queue is invalidated too
///
/// A turn that is replaced takes every background job that read it with it.
/// The jobs are marked `superseded` and re-queued against the new version —
/// see [`invalidate_jobs_depending_on`].
pub fn edit_turn(
    repo: &mut SqliteCharacterMemoryRepository,
    turn_id: &str,
    new_text: &str,
) -> Result<(), String> {
    let id = TurnId::new(turn_id);
    let old_turn = repo
        .turn(&id)
        .map_err(|e| format!("cannot read turn: {e}"))?;

    // Same session / speaker / kind, new body, **the old turn's position**.
    let new_turn = NewTurn::new(
        old_turn.session.clone(),
        old_turn.speaker.clone(),
        old_turn.kind,
        new_text,
    )
    .map_err(|e| format!("cannot create new turn: {e}"))?;

    repo.replace_turn_in_place(new_turn, &id)
        .map_err(|e| format!("cannot edit turn: {e}"))?;

    // The premise of every job that read this turn is gone.
    invalidate_jobs_depending_on(repo, &old_turn.session, &[old_turn.id.as_str().to_string()])?;

    Ok(())
}

/// One **round** of a conversation: the user's line, and every character reply
/// the director drove out of it.
///
/// # What a round is
///
/// The owner's definition: for a character, a round is complete as soon as
/// that character has **finished** a reply; for the user, a round is complete
/// as soon as *some* character has finished one — even if the round was cut
/// short afterwards by a network failure.
///
/// "Finished" needs no field of its own. A reply the network truncated was
/// never written to the `turns` table, so it is not in the round at all; a
/// reply that *was* written is, by construction, complete.
///
/// This is the same unit the frontend groups by — see
/// [`SqliteCharacterMemoryRepository::turn_groups`], which this reads rather
/// than re-deriving.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Round {
    /// The user's line, if the round has one. `None` for a story that opened
    /// with a cold start: the character spoke before the human did.
    pub user_turn_id: Option<String>,
    /// The character's replies in this round, in speaking order.
    pub reply_turn_ids: Vec<String>,
}

impl Round {
    /// The turns this round consists of, the user's line first.
    ///
    /// One list, because the two commands that act on a round need the same
    /// list for the same reasons: to write the round's premise off, and to
    /// tell the queue which of its jobs rested on it.
    pub fn turn_ids(&self) -> Vec<String> {
        let mut ids = Vec::with_capacity(self.reply_turn_ids.len() + 1);
        if let Some(user) = &self.user_turn_id {
            ids.push(user.clone());
        }
        ids.extend(self.reply_turn_ids.iter().cloned());
        ids
    }
}

/// What `/retry` and `/edit` found.
///
/// Three answers, not two: the third one is a **refusal**, and a refusal is
/// a different kind of thing from "there is nothing to redo".
///
/// # Why the refusal exists
///
/// A redo always targets the **newest** user line. If the newest line has
/// not been answered yet and the marker does not name it, then the newest
/// line *is* the round — and there is nothing wrong with it. The refusal
/// exists for the case where the newest line and the **marker disagree**
/// about whether it was answered — see [`latest_round`].
///
/// Note what the refusal is *not* for: it is not the "the director chose
/// nobody" case. That case leaves the marker in place, and the marker branch
/// above already handles it (the line is the round by itself). The refusal is
/// for an inconsistent state, and the test that reaches it says so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoundLookup {
    /// The round the commands act on.
    Found(Round),
    /// There is no round at all: the user has not spoken yet.
    Empty,
    /// There is a round, but it may not be redone — and the text says why.
    Refused(String),
}

/// The round `/retry` and `/edit` act on: the most recent one.
///
/// # Which round this is
///
/// **The newest user line, always.** A redo is about the line the user is
/// looking at, and the user is looking at the last thing they said. There is
/// no "walk back to an earlier round" case: a rewrite that lands *behind*
/// the conversation leaves the newer line in front of it, and the story
/// reads backwards.
///
/// That makes the answer one of three:
///
/// - **The newest user line was answered** and the user is unhappy with the
///   answer. The round is that line plus every reply the director drove
///   out of it.
/// - **The newest user line was not answered.** The `unanswered_user_turns`
///   marker names it, and it is consulted **first** because it is the only
///   record that says "the user is looking at this line because nothing
///   answered".
/// - **The newest user line was not answered and the marker does not name
///   it.** Then the marker is gone (it is cleared the moment a character
///   answers), and the line really has no answer. Refusing is the honest
///   answer here — see below.
///
/// # Why the third case refuses instead of reaching back
///
/// The old rule was "the last group **with replies**", which meant the
/// search walked *backwards* past a group that had no reply in it. That is
/// wrong the moment the newest line has no answer and the marker is not on
/// it — the director selected nobody, or everybody on stage was unconscious,
/// so the marker was never cleared and the newest line was never answered.
/// The old rule then found an **earlier** round and rewrote it, while the
/// newer line stayed where it was: the story's order was broken, and
/// nothing said so.
///
/// So the search looks at the last group that has a user line, whether or
/// not it was answered. If that group is not the marked one and has no
/// replies, the redo is refused with the reason — the newest line has to
/// be answered before it can be redone.
pub fn latest_round(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
) -> Result<RoundLookup, String> {
    let groups = repo
        .turn_groups(session, 200)
        .map_err(|e| format!("cannot read the conversation's rounds: {e}"))?;

    //  The newest group that has a user line — answered or not.
    //
    //  Not "the last group with a reply": that walked backwards past a
    //  group whose line nobody answered, and rewrote the wrong round.
    let newest = groups
        .iter()
        .rev()
        .find(|group| group.user_turn_id.is_some());

    //  The marked line: the one nobody answered.
    //
    //  Read it back: the marker may name a row that has since been
    //  replaced. `unanswered::current` already drops those, so this read
    //  only confirms the row is a user line.
    let marked = crate::unanswered::current(repo, session).and_then(|pending| {
        let record = repo.turn(&pending).ok()?;
        (record.kind == SourceType::UserMessage).then_some(pending)
    });

    //  A: the newest line, and nobody answered it.
    //
    //  The marker names it, which is the only record that says "the user
    //  is looking at this line because nothing came back". The round is
    //  that line and whatever replies the director drove out of it — a
    //  round that was cut short after some answers still has them
    //  withdrawn with it.
    if let (Some(group), Some(pending)) = (newest, &marked) {
        if group.user_turn_id.as_deref() == Some(pending.as_str()) {
            return Ok(RoundLookup::Found(Round {
                user_turn_id: group.user_turn_id.clone(),
                reply_turn_ids: group.turn_ids.clone(),
            }));
        }
    }

    //  A': the marked line opens no round of its own — it is the round by
    //  itself. The user spoke and nothing came back.
    //
    //  Only when there is **no** newer round: a redo targets the newest
    //  line, and a marked line that is older than the story's last round
    //  does not get to pull the redo backwards.
    if let (None, Some(pending)) = (newest, &marked) {
        return Ok(RoundLookup::Found(Round {
            user_turn_id: Some(pending.as_str().to_string()),
            reply_turn_ids: Vec::new(),
        }));
    }

    //  B: the newest round the user took part in.
    //
    //  It has to be the newest one, not "the newest one that was
    //  answered" — see the note on this function.
    let Some(group) = newest else {
        return Ok(RoundLookup::Empty);
    };

    //  The newest line has no answer, and the marker does not name it.
    //
    //  This is a guard against the marker and the record **disagreeing**. The
    //  marker is written when the user's line is recorded and cleared when a
    // character answers it, so "no answer and no marker" is a state the
    // ordinary flow does not produce: if the director chose nobody, or
    // everybody on stage was unconscious, the marker is still there and the
    // case above (A') already handled it.
    //
    //  So the disagreement is the thing worth refusing: the record says the
    //  line was answered and the marker says it was not (or the marker was
    //  cleared while no answer landed). There is nothing to take back — the
    //  line has no answer to withdraw — and the round before it is not the
    //  round the user is looking at. Rewriting it would put the rewritten
    //  text *behind* the newer line, and the story would read backwards. So:
    //  refuse, and say why.
    if group.reply_count == 0 {
        return Ok(RoundLookup::Refused(
            "最新一句话还没有被回答，没有回答可以撤回；改写更早的一轮会把顺序弄乱，\
             所以没有改写任何东西。"
                .to_owned(),
        ));
    }

    Ok(RoundLookup::Found(Round {
        user_turn_id: group.user_turn_id.clone(),
        reply_turn_ids: group.turn_ids.clone(),
    }))
}

/// What a redo did, and what happened to the queued work that rested on it.
///
/// Two things, because they can fail independently: the conversation is
/// rewritten in one database, and the queued work is invalidated in
/// another. A failure in the second does **not** undo the first — the
/// conversation really was rewritten — so the outcome has to be able to say
/// "the rewrite landed, and N jobs could not be invalidated".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RedoOutcome {
    /// The id of the rewritten user line — the **new** row, not the one it
    /// replaced.
    pub user_turn_id: String,
    /// What the queue did about the work that rested on the round.
    pub invalidation: InvalidationOutcome,
    /// What the queue could not do.
    ///
    /// `None` means the queue was told and had nothing to say.
    /// `Some(failure)` means the conversation was rewritten and the queued
    /// work that rested on it is stranded. It is **not** a failure of the
    /// rewrite — the conversation really was rewritten.
    pub stranded: Option<QueueFailure>,
}

/// How many queued jobs are still resting on text that no longer exists.
///
/// A count, and the count can be **unknown**: the queue is a separate
/// database, and if it cannot be opened at all then nobody knows how many
/// jobs it holds. An unknown count is not zero — saying "0" would claim a
/// thing nobody checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrandedJobs {
    /// Exactly this many jobs could not be invalidated.
    Count(usize),
    /// The queue could not be read, so the number is unknown.
    Unknown,
}

/// What the queue could not do.
///
/// # Why this is not an error of the rewrite
///
/// The rewrite happens in the conversation's database; the queue is
/// **another** file. So the queue cannot be part of the rewrite's
/// transaction, and a queue failure happens *after* the conversation has
/// already been rewritten.
///
/// Reporting that as a failed rewrite would be a lie about the
/// conversation: the user's line **is** rewritten, and the round **is**
/// about to be spoken again. What is broken is the background work that
/// rested on the old text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueFailure {
    /// The jobs that read the round could not be invalidated at all — they
    /// are still queued against text that no longer exists.
    NotInvalidated {
        /// How many of them there are.
        count: StrandedJobs,
        /// Why it failed.
        why: String,
    },
    /// The jobs were invalidated, but their replacements could not be
    /// queued — so the work is not lost, but it is not re-queued either.
    NotRequeued {
        /// How many replacements are missing.
        ///
        /// This counts the jobs that are **still missing a replacement** — not
        /// the jobs that were invalidated. The two differ once some
        /// replacements have already been queued: a failure on the third job
        /// of five leaves two replacements in the queue and one missing, so
        /// the honest count is one, not five. The user is told how much work
        /// is not running; telling them "five" when two are running would
        /// overstate the damage.
        count: usize,
        /// The jobs whose replacement **did** make it into the queue.
        ///
        /// Kept so the caller can report the partial success instead of
        /// throwing it away: a failure halfway through the loop must not make
        /// the outcome say that nothing was re-queued.
        requeued: Vec<String>,
        /// Why it failed.
        why: String,
    },
}

impl std::fmt::Display for QueueFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotInvalidated { count, why } => {
                write!(f, "cannot invalidate the jobs that read this turn ({why})")?;
                match count {
                    StrandedJobs::Count(n) => write!(f, ": {n} jobs"),
                    StrandedJobs::Unknown => write!(f, ": an unknown number of jobs"),
                }
            }
            Self::NotRequeued {
                count,
                requeued,
                why,
            } => {
                write!(f, "cannot re-queue the invalidated job ({why})")?;
                if requeued.is_empty() {
                    write!(f, ": {count} jobs")
                } else {
                    write!(
                        f,
                        ": {count} jobs ({} were re-queued before it failed)",
                        requeued.len()
                    )
                }
            }
        }
    }
}

impl From<QueueFailure> for String {
    /// The queue failure as a plain message.
    ///
    /// The three single-turn commands (`/edit` on a line, `/regenerate`,
    /// `/delete`) have no conversation to protect: their write has already
    /// landed by the time the queue is told, so they can only report the
    /// failure as text. The redo path keeps the structure and says both
    /// halves.
    fn from(failure: QueueFailure) -> Self {
        failure.to_string()
    }
}

/// Redo a whole round: withdraw the round's replies, and put the user's line
/// back in place with new text.
///
/// # What this does, in order
///
/// 1. **The round's replies are withdrawn.** They are marked with
///    [`RETRACTED_MARKER`] rather than deleted: the rows stay on disk (a
///    memory's `source_excerpt` quotes them), and the window stops showing
///    them. They have no successor — the round is being spoken again, so
///    there is no row to point at.
/// 2. **The user's line is rewritten in place.** Not appended: the round
///    keeps its position in the story. A line that jumps to the end of the
///    transcript is a different line, and the round it belonged to would then
///    have two user lines.
/// 3. **The queue is told.** Every job that read any turn of this round rests
///    on a premise that no longer exists, so it is superseded and re-queued
///    against the new version.
///
/// # Why the first two steps are one transaction
///
/// Steps 1 and 2 used to be two separate writes, with a check in between to
/// make sure step 2 would not fail. **The check cannot prevent a failure
/// halfway through**: if the replacement failed after the withdrawal, the
/// round lost its answers and kept its old question — a state no reader
/// could make sense of. So the two steps now happen in **one** `IMMEDIATE`
/// transaction on the store (see
/// [`SqliteCharacterMemoryRepository::redo_round_atomically`]): either both
/// land or neither does.
///
/// # What it deliberately does not do
///
/// It does not withdraw the world's state, and it does not un-write a memory.
/// The owner ruled that already-recorded facts are not automatically taken
/// back — the cost of getting that wrong (a character forgetting something
/// that actually happened) is higher than the cost of leaving it — and that
/// the queued work that has not happened yet is the part that can be cheaply
/// removed. So the queue is invalidated and the record is left alone.
pub fn redo_round(
    repo: &mut SqliteCharacterMemoryRepository,
    session: &SessionId,
    round: &Round,
    new_user_text: &str,
    defer_jobs: bool,
) -> Result<RedoOutcome, String> {
    let Some(user_turn_id) = round.user_turn_id.as_ref() else {
        return Err("this round has no line of yours to rewrite".to_owned());
    };

    //  The user's line, as it reads now. The rewrite keeps the speaker and
    //  the kind, and only the body changes.
    let old_user = repo
        .turn(&TurnId::new(user_turn_id))
        .map_err(|e| format!("cannot read what you said: {e}"))?;

    //  The line must still be the current version of itself.
    //
    //  Checked **before** anything is written, because the check is about
    //  what the user asked for, not about protecting the writes: the
    //  withdrawal and the rewrite now share one transaction, so a write
    //  that fails takes both back. What this check refuses is a redo of a
    //  line that is already history — there is no round left to redo.
    if !old_user.superseded_by.is_empty() {
        return Err("this line has already been rewritten — nothing to redo".to_owned());
    }

    //  1 + 2, in one transaction on the store: withdraw the round's replies,
    //  rewrite the user's line where it stands, and mark the rewritten line
    //  as the line nobody has answered.
    //
    //  The marker's job: the round's replies were just withdrawn, so nobody
    //  has answered the rewritten line — and without the marker a second
    //  `/retry` would not find this round. The marker names the **new** row;
    //  the old row is history now.
    let replacement = NewTurn::new(
        old_user.session.clone(),
        old_user.speaker.clone(),
        old_user.kind,
        new_user_text,
    )
    .map_err(|e| format!("cannot record what you said: {e}"))?;
    let reply_ids: Vec<TurnId> = round
        .reply_turn_ids
        .iter()
        .map(|id| TurnId::new(id.clone()))
        .collect();
    let new_user_id = repo
        .redo_round_atomically(
            replacement,
            &TurnId::new(user_turn_id),
            &reply_ids,
            RETRACTED_MARKER,
        )
        .map_err(|e| format!("cannot rewrite the round: {e}"))?;

    //  3. Tell the queue.
    //
    //  Every id in the round, not just the user's line: a settlement that read
    //  the replies rested on them too, and its premise is gone whether it
    //  named them or not. The list is what `invalidate_jobs_depending_on`
    //  matches the queue's dependency lists against.
    //
    //  The queue is **another database**, so it cannot share the transaction
    //  above. A failure here does not undo the rewrite — the conversation has
    //  changed — so it is reported as stranded work rather than as a failed
    //  redo.
    let invalidated: Vec<String> = round.turn_ids();
    // #81.3：重跑的显示版先当“待定稿”。旧任务必须作废，但**不立刻按新版本重排**；
    // 等用户带着下一句继续（或下次重启把当前显示版当定稿）后，由正常触发路径结算。
    // 只作废不重排在这里是安全的：新回合会用同一份 store 载荷重新提交。
    let (invalidation, stranded) = if defer_jobs {
        //  #81.3：改写一落库，显示版就是「待定稿」。标记先写（尽力而为）：
        //  用户带着下一句继续时由正常触发路径结算；就此关掉应用时由下次
        //  启动补结算 —— 承诺必须比这个进程活得久。
        mark_deferred_settlement(repo, session);
        let mut queue_outcome = InvalidationOutcome::default();
        let mut queue_failure = None;
        match open_queue_for(repo, session) {
            Ok(Some(mut queue)) => match queue.supersede_jobs_depending_on(&invalidated) {
                Ok(superseded) => {
                    queue_outcome.superseded = superseded.iter().map(|j| j.id.clone()).collect()
                }
                Err(e) => {
                    queue_failure = Some(QueueFailure::NotInvalidated {
                        count: StrandedJobs::Unknown,
                        why: format!("cannot supersede the jobs that read this turn: {e}"),
                    });
                }
            },
            Ok(None) => {}
            Err(e) => {
                queue_failure = Some(QueueFailure::NotInvalidated {
                    count: StrandedJobs::Unknown,
                    why: e.to_string(),
                });
            }
        }
        if let Some(failure) = queue_failure {
            eprintln!("⚠ 队列作废失败：{failure}");
            (InvalidationOutcome::from_failure(&failure), Some(failure))
        } else {
            (queue_outcome, None)
        }
    } else {
        match invalidate_jobs_depending_on(repo, session, &invalidated) {
            Ok(outcome) => (outcome, None),
            Err(failure) => {
                eprintln!("⚠ 队列作废失败：{failure}");
                (InvalidationOutcome::from_failure(&failure), Some(failure))
            }
        }
    };
    Ok(RedoOutcome {
        user_turn_id: new_user_id.as_str().to_string(),
        invalidation,
        stranded,
    })
}

/// Tell the user what happened to the queued work that rested on the round.
///
/// # Why it is said out loud
///
/// The owner ruled that the invalidated work must be re-queued against the new
/// version rather than dropped, so the jobs are not lost — but "not lost" is
/// invisible to somebody watching the screen. Saying how many were superseded
/// and re-queued makes the rule observable, and a count of zero is itself
/// information: nothing was waiting.
fn report_invalidation<W: Write>(
    out: &mut W,
    outcome: &InvalidationOutcome,
) -> Result<(), AppError> {
    if outcome.superseded.is_empty() {
        return Ok(());
    }
    writeln!(
        out,
        "@note …队列里依赖这一轮的 {} 个任务已作废，按新版本重排。",
        outcome.superseded.len()
    )
    .map_err(io_failed)?;
    Ok(())
}

/// Tell the user that the conversation was rewritten but some queued work
/// could not be invalidated.
///
/// # Why this is not "the rewrite failed"
///
/// The rewrite and the queue are two databases. The rewrite landed; the
/// queue could not be told. Reporting that as a failed rewrite would be a
/// lie about the conversation — the user's line **is** rewritten, and the
/// round **is** about to be spoken again.
///
/// So the message says both halves: the conversation was rewritten, and N
/// background tasks could not be invalidated. The user can then decide what
/// to do about the stranded work — and nobody is left believing the
/// conversation is still the old one.
fn report_stranded<W: Write>(out: &mut W, stranded: &Option<QueueFailure>) -> Result<(), AppError> {
    let Some(stranded) = stranded else {
        return Ok(());
    };
    match stranded {
        QueueFailure::NotInvalidated {
            count: StrandedJobs::Count(n),
            ..
        } => {
            writeln!(out, "@note ⚠ 对话已改写，但有 {n} 个后台任务没能作废。").map_err(io_failed)?
        }
        QueueFailure::NotInvalidated {
            count: StrandedJobs::Unknown,
            ..
        } => writeln!(
            out,
            "@note ⚠ 对话已改写，但有若干后台任务没能作废（队列读不到，不知道具体几个）。",
        )
        .map_err(io_failed)?,
        //  These were invalidated — so they will not run. What is missing is
        //  their replacement, which means the work is not lost but not
        //  re-queued either. Saying "not invalidated" here would be wrong.
        //
        //  The count says how many are **missing** a replacement, so when
        //  some of them did make it into the queue, the message says so
        //  instead of implying that none did.
        QueueFailure::NotRequeued {
            count, requeued, ..
        } => {
            if requeued.is_empty() {
                writeln!(
                    out,
                    "@note ⚠ 对话已改写，但有 {count} 个后台任务没能重新排队。"
                )
                .map_err(io_failed)?
            } else {
                writeln!(
                    out,
                    "@note ⚠ 对话已改写，但有 {count} 个后台任务没能重新排队（另有 {} 个已经排上）。",
                    requeued.len(),
                )
                .map_err(io_failed)?
            }
        }
    }
    Ok(())
}

///
/// Returned rather than logged, so the caller can report it and a test can
/// assert on it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InvalidationOutcome {
    /// The jobs that were marked `superseded`.
    pub superseded: Vec<String>,
    /// The jobs that were re-queued against the new version.
    pub requeued: Vec<String>,
}

impl InvalidationOutcome {
    /// The outcome a **failed** invalidation can still report.
    ///
    /// The queue is a separate database, so a failure there cannot be rolled
    /// back into the rewrite — and the rewrite is not undone by it either.
    /// What the failure carries is what the queue managed to do before it
    /// failed: some replacements may already be queued, and throwing that
    /// away would make the report claim that nothing was re-queued when some
    /// of it was.
    ///
    /// The superseded list is empty here on purpose: the failure does not say
    /// which jobs it had already marked, and a list that guesses would be
    /// worse than no list.
    fn from_failure(failure: &QueueFailure) -> Self {
        let requeued = match failure {
            QueueFailure::NotRequeued { requeued, .. } => requeued.clone(),
            QueueFailure::NotInvalidated { .. } => Vec::new(),
        };
        Self {
            superseded: Vec::new(),
            requeued,
        }
    }
}

/// Supersede every queued job that depends on `turn_ids`, and queue a
/// replacement for each.
///
/// # What this is for
///
/// The owner ruled that a user edit must invalidate the background work that
/// rested on the edited text — and that the invalidated work must be
/// re-queued against the *new* version, not merely dropped. Dropping it
/// would lose the settlement entirely; the world would simply stop being
/// evaluated for that round.
///
/// # The three states, and what happens to each
///
/// | state | what happens |
/// |---|---|
/// | pending (not yet claimed) | marked `superseded`; never runs |
/// | frozen (payload fixed, not yet run) | marked `superseded`; never runs |
/// | running | **not interrupted**; the lane discards the result when it returns |
/// | executed but not consumed | marked `superseded`; the result is not applied |
///
/// The running case is the delicate one: the lane is mid-flight and cannot be
/// told to stop, so it finishes its work and then finds out its premise is
/// gone. That check happens in the lane, not here — see
/// [`crate::bg_jobs`].
///
/// # Idempotence
///
/// The same edit must not queue two replacements. The guard is the payload
/// itself: a replacement is only queued for a job whose payload names the
/// edited turn, and the edited turn's id is in the *superseded* row — not in
/// the replacement. So a second call finds no job still depending on the
/// edited turn, and queues nothing.
///
/// The replacement's payload is the old payload with its dependency list
/// rewritten to the new turns. Everything else — the roster, the character
/// cards, the world — travels unchanged, because none of it was invalidated.
///
/// # What a failure means
///
/// The queue is **another database**, so a failure here cannot undo a write
/// that already landed in the conversation's database. The failure is
/// therefore reported as [`QueueFailure`], which says what the queue could
/// not do — and the caller decides what to tell the user, because "the
/// conversation was rewritten and the queue was not told" and "nothing
/// happened" are different sentences.
/// 打开这个会话的任务队列；没有队列文件时返回 `None`。
///
/// 队列住在记忆库旁边、按会话命名，与对话循环里解析的是同一个文件（#53 之后
/// 每个世界一个）。抽出来是因为现在有**两个**调用方：轮次改写要「作废并重排」，
/// 换一句台词要「取消没开始的」—— 两条路必须看同一个文件，各写一份解析逻辑
/// 迟早会分叉。
///
/// 打开时**跳过崩溃恢复**：恢复会把 running / failed 的行翻回 pending，那会把
/// 正在跑的任务再排一遍，跑两次。
pub(crate) fn open_queue_for(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
) -> Result<Option<dio_bg_queue::Queue>, String> {
    let queue_path = store::resolve_bg_queue_path_for(
        Some(&repo.database_path().to_string_lossy()),
        session.as_str(),
    )
    .map_err(|e| format!("cannot locate the job queue: {e}"))?;
    if !queue_path.exists() {
        return Ok(None);
    }
    dio_bg_queue::Queue::open_without_recovery(dio_bg_queue::QueueConfig {
        db_path: queue_path,
        ..Default::default()
    })
    .map(Some)
    .map_err(|e| format!("cannot open the job queue: {e}"))
}

/// #81.3 延后结算的持久标记：队列文件旁的 `{session}.db.deferred`。
///
/// 重跑（/retry）把显示版留在「待定稿」：旧结算任务已作废，新结算**不立刻**
/// 重排。用户带着下一句继续时由正常触发路径结算；若用户就此关掉应用，
/// 下次打开同一世界时把当前显示版当定稿补结算 —— 标记是这个承诺的持久
/// 形态，重启后还看得见。随队列文件放（每世界一份，#53），推导用同一条
/// [`store::resolve_bg_queue_path_for`] 路径，测试与实现不会分叉。
fn deferred_settlement_marker_path(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
) -> Option<std::path::PathBuf> {
    let queue_path = store::resolve_bg_queue_path_for(
        Some(&repo.database_path().to_string_lossy()),
        session.as_str(),
    )
    .ok()?;
    let mut name = queue_path.file_name()?.to_os_string();
    name.push(".deferred");
    Some(queue_path.with_file_name(name))
}

/// 重跑后写「待定稿」标记。尽力而为：写失败只报日志 —— 重跑本身已经成功，
/// 标记丢失的代价是重启后少一次补结算，不该让它把改写连坐成失败。
fn mark_deferred_settlement(repo: &SqliteCharacterMemoryRepository, session: &SessionId) {
    let Some(path) = deferred_settlement_marker_path(repo, session) else {
        return;
    };
    //  队列文件可能还没被创建过（这一场从未跑过后台通道），此时
    //  `memory.jobs/` 目录也不存在 —— 写标记先把目录立起来，而不是让
    //  「目录不存在」把承诺吞成一行没人看见的日志。
    if let Some(parent) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            eprintln!("⚠ 无法创建待定稿标记目录：{e}");
            return;
        }
    }
    if let Err(e) = std::fs::write(&path, session.as_str()) {
        eprintln!("⚠ 无法记录待定稿标记（重启后不会补结算）：{e}");
    }
}

/// 启动时的待定稿补结算：按当前名册与当前回合提交一次状态结算。
///
/// 依赖列表与结算读的是**同一份** current turns（见 [`state_settlement_payload`]），
/// 所以重跑后的显示版在这里就是定稿。提交成功返回 `Ok(true)`，调用方据此清
/// 标记；`Ok(false)` = 没有队列可提交；`Err` = 提交失败 —— 标记保留，下次
/// 重启再试，与「确认后才清」同一规则。
fn settle_deferred_on_startup(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    characters: &[(CharacterId, CharacterCard, CharacterPosition, HealthStatus)],
    max_retries: u32,
    queue: &mut dio_bg_queue::Queue,
) -> Result<bool, String> {
    let transcript = current_turns(repo, session)
        .map_err(|e| format!("cannot read the deferred settlement transcript: {e}"))?;
    let payload = state_settlement_payload(session, characters, &transcript);
    queue
        .submit(dio_bg_queue::JobKind::StateLlm, payload, Some(max_retries))
        .map(|_| true)
        .map_err(|e| format!("cannot queue the deferred settlement: {e}"))
}

/// 取消依赖这些 turn 的「还没开始」的任务。
///
/// 与 [`invalidate_jobs_depending_on`] 的区别见 `Queue::cancel_unstarted_depending_on`：
/// 那个是「对话变了，读过它的结果都不作数，按新版本重排」；这个是「换了一句
/// 台词，下一次别再花钱」—— 已经在跑的不按停，也不重排。
///
/// 队列是另一个数据库，所以这里失败不能回滚已经落库的改写：调用方把它报成
/// 「改写成功，但队列没通知到」，而不是改写失败。
pub fn cancel_unstarted_jobs(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    turn_ids: &[String],
) -> Result<dio_bg_queue::CancelOutcome, String> {
    let Some(mut queue) = open_queue_for(repo, session)? else {
        return Ok(dio_bg_queue::CancelOutcome::default());
    };
    queue
        .cancel_unstarted_depending_on(turn_ids)
        .map_err(|e| format!("cannot cancel the queued work: {e}"))
}

/// 作废依赖这些 turn 的任务，并按新版本重排一份。
///
/// 这是**整轮改写**（`/retry`、`/edit`）用的：那一轮的每条台词都换了，读过它们的
/// 后台任务全部失去前提，所以要作废**并且**重排 —— 工作不能丢，只是要按新文本
/// 再做一遍。想「只取消、不重排」的调用方看 [`cancel_unstarted_jobs`]。
pub fn invalidate_jobs_depending_on(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    turn_ids: &[String],
) -> Result<InvalidationOutcome, QueueFailure> {
    let mut outcome = InvalidationOutcome::default();
    if turn_ids.is_empty() {
        return Ok(outcome);
    }

    // 没有队列文件就是没有排队中的活儿，不是错误。
    let Some(mut queue) =
        open_queue_for(repo, session).map_err(|why| QueueFailure::NotInvalidated {
            count: StrandedJobs::Unknown,
            why,
        })?
    else {
        return Ok(outcome);
    };

    let superseded =
        queue
            .supersede_jobs_depending_on(turn_ids)
            .map_err(|e| QueueFailure::NotInvalidated {
                count: StrandedJobs::Unknown,
                why: format!("cannot supersede the jobs that read this turn: {e}"),
            })?;
    outcome.superseded = superseded.iter().map(|job| job.id.clone()).collect();

    // One replacement per superseded job.
    //
    // The replacement's payload is the old one with the dependency list
    // rewritten. The new list is the turn ids the *new* transcript carries —
    // which is the old list with the edited turn replaced by its successor.
    for job in &superseded {
        //  The count is the same on both failure paths: how many jobs are
        //  **still missing** a replacement, not how many were invalidated.
        //  They differ once some replacements are already queued, and the
        //  user is told about the work that is *not running*.
        let replacement = replacement_payload(repo, session, job, turn_ids).map_err(|e| {
            QueueFailure::NotRequeued {
                count: superseded.len() - outcome.requeued.len(),
                requeued: outcome.requeued.clone(),
                why: e,
            }
        })?;
        queue
            .submit(job.kind.clone(), replacement, job.max_retries)
            .map_err(|e| QueueFailure::NotRequeued {
                count: superseded.len() - outcome.requeued.len(),
                requeued: outcome.requeued.clone(),
                why: format!("cannot re-queue the invalidated job: {e}"),
            })?;
        outcome.requeued.push(job.id.clone());
    }

    Ok(outcome)
}

/// The payload a replacement job carries.
///
/// # What changes and what does not
///
/// The dependency list is rewritten — that is the whole point, since the old
/// list names turns that no longer exist. Everything else is copied: the
/// roster, the character cards, the world description. None of it was
/// invalidated by a turn edit, and re-deriving it would be a second opinion
/// about the world rather than the world the job was queued for.
///
/// The one thing that *is* re-read is the settlement's transcript, because
/// the transcript is exactly what the edit changed. A settlement frozen
/// against the old text would settle the wrong world.
fn replacement_payload(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    job: &dio_bg_queue::Job,
    edited_turn_ids: &[String],
) -> Result<serde_json::Value, String> {
    let mut payload = job.payload.clone();

    // The new dependency list: the turns that are still current, plus the
    // successor of each edited turn.
    //
    // A turn that was *deleted* has no successor, so it simply drops out of
    // the list. A turn that was *regenerated* has none either — the row that
    // will hold the re-spoken text does not exist yet — so it drops out the
    // same way, rather than putting the literal marker into the list and
    // making the replacement rest on a row that was never minted (see
    // [`successor_of`]). A turn that was *edited* has a successor — the new
    // row that took its place — and the settlement must depend on that one
    // instead.
    let mut depends: Vec<String> = Vec::new();
    for turn_id in dio_bg_queue::dependencies_of(&payload) {
        if edited_turn_ids.contains(&turn_id) {
            // Replaced: the successor takes its place.
            if let Some(successor) = successor_of(repo, &turn_id) {
                depends.push(successor);
            }
            continue;
        }
        depends.push(turn_id);
    }
    // The edited turn's *successor* is already in the transcript, so the list
    // above is complete. Deduplicated because two turns can share a successor
    // (an edit that replaces a turn which two jobs both read).
    depends.sort();
    depends.dedup();
    payload[dio_bg_queue::types::TURN_DEPENDENCY_FIELD] = serde_json::json!(depends);

    // A settlement's transcript is re-read, because the edit changed exactly
    // that. Other kinds keep their frozen payload: a role-world's prompt was
    // assembled from the character's memories, and a turn edit does not change
    // what the character remembers.
    if job.kind == dio_bg_queue::JobKind::StateLlm {
        if let Some(transcript) = current_transcript(repo, session) {
            payload["transcript"] = transcript;
        }
    }

    Ok(payload)
}

/// The turn that replaced `turn_id`, if it was replaced rather than removed.
///
/// # Why this reads the store rather than the payload
///
/// The successor is a fact about the transcript, not about the job. A turn
/// that was edited has a successor that points back at it (`superseded_by`),
/// and a turn that was deleted or regenerated has a *marker* rather than a
/// successor id.
///
/// So the marker is what tells the two apart: `"deleted"` and `"regenerated"`
/// mean the text is gone and nothing has replaced it *yet*, and anything else
/// that names a row is the successor.
///
/// # Why the markers must not be mistaken for ids
///
/// `superseded_by` holds two kinds of value — the id of the row that took
/// this one's place, and a literal saying that nothing did. Treating a
/// literal as an id is not a small mistake: the dependency list would then
/// name a row the store never minted, and
/// [`crate::state_llm::result_is_still_current`] cannot read a row that does
/// not exist — it answers "not current", and the replacement's result is
/// thrown away. Every time.
///
/// That is exactly what happened to the `"regenerated"` marker: the
/// replacement of a regenerated turn depended on the literal string
/// `"regenerated"`, so **100%** of regenerated settlements were discarded and
/// the world stopped updating for those rounds.
fn successor_of(repo: &SqliteCharacterMemoryRepository, turn_id: &str) -> Option<String> {
    let record = repo.turn(&TurnId::new(turn_id)).ok()?;
    let marker = record.superseded_by.as_str();
    if marker.is_empty() || is_removal_marker(marker) {
        // Not replaced, removed with nothing in its place, or waiting for a
        // replacement that does not exist yet.
        return None;
    }
    Some(marker.to_string())
}

/// Whether `superseded_by` holds a marker rather than the id of a row.
///
/// A marker says "nothing replaced this": `"deleted"` (the text was removed
/// and will not come back), `"regenerated"` (the text will be re-spoken, but
/// the row that will hold it does not exist yet) and `"retracted"` (the line
/// went back with the round it belonged to, and the round will be spoken
/// again).
///
/// # Why this is a list and not a check for one marker
///
/// The three markers mean different things to a *reader* — one is gone for
/// good, one is coming back, one went back with its round — but they mean the
/// same thing to the dependency list: none of them names a row, so none of
/// them may go into it. A check that only knew about `"deleted"` would let the
/// others through, and the result would be silently discarded every time.
///
/// The list is checked here, in one place, because the writers and this
/// reader have to agree: a marker added without being listed here would be
/// written into the dependency list as if it were a turn id.
fn is_removal_marker(marker: &str) -> bool {
    matches!(
        marker,
        DELETED_MARKER | REGENERATED_MARKER | RETRACTED_MARKER
    )
}

/// The turns of a session that are still **current** — the ones a reader of
/// "now this version of the conversation" would see.
///
/// # Why the filter lives here and not in each caller
///
/// A superseded turn is history: the user edited it, deleted it, or asked for
/// it again, and the row survives as the evidence of what was said. The
/// conversation *window* already skips those rows (see [`dio_core::window`]), and the settlement has to skip exactly the same
/// ones — the settlement is the state LLM reading the conversation, and a
/// reader that shows two versions of one sentence is reading a conversation
/// that never happened.
///
/// The dependency list follows from the same filter, and it is not optional:
///
/// - A settlement whose dependency list names a superseded turn is
///   **permanently** discarded by
///   [`crate::state_llm::result_is_still_current`] — the turn it names is
///   gone, so the result describes a version of the world that does not
///   exist. If the filter were missing, one edit would freeze *every*
///   later settlement: the world would stop updating for the rest of the
///   session.
/// - A replacement job re-queued after an edit carries the transcript it
///   was re-read from. A transcript that still held the old line would show
///   the model two versions of the same sentence, and would rest the new
///   job on a row that no longer exists — so its result would be thrown
///   away too.
///
/// One function, both callers, so the two can never drift apart.
///
/// Public because it is the answer to a question a reader of this crate has
/// a right to ask: "which lines of this conversation are still current?".
pub fn current_turns(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
) -> Result<Vec<dio_core::transcript::TurnRecord>, dio_core::transcript::TranscriptError> {
    use dio_core::transcript::TranscriptStore;
    let fetched = repo.recent_turns(session, 10_000)?;
    Ok(fetched
        .into_iter()
        .filter(|turn| turn.superseded_by.is_empty())
        .collect())
}

/// The current transcript of a session, in the payload's own shape.
///
/// The same shape the chat loop writes: a list of `{turn_id, speaker, body}`.
/// Only the **current** turns are in it — a superseded turn is history, not
/// part of "now this version of the conversation", and the settlement reads
/// the world as it is now, not as it was. See [`current_turns`] for why the
/// filter is not optional.
fn current_transcript(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
) -> Option<serde_json::Value> {
    let turns = current_turns(repo, session).ok()?;
    let rendered: Vec<serde_json::Value> = turns
        .iter()
        .map(|turn| {
            serde_json::json!({
                "turn_id": turn.id.as_str(),
                "speaker": turn.speaker.as_str(),
                "body": settlement_body(turn),
            })
        })
        .collect();
    Some(serde_json::Value::Array(rendered))
}

/// Delete: soft-delete a turn by marking it as superseded.
///
/// The turn is NOT physically deleted. Its `superseded_by` is set to "deleted",
/// which causes the conversation window to skip it. The revision chain is
/// preserved.
///
/// # The queue is invalidated too
///
/// A turn that is removed takes every background job that read it with it.
/// The jobs are marked `superseded` and re-queued against what is left —
/// see [`invalidate_jobs_depending_on`].
pub fn delete_turn(
    repo: &mut SqliteCharacterMemoryRepository,
    turn_id: &str,
) -> Result<(), String> {
    delete_turn_with(repo, turn_id, RetractOnDelete::default())
}

/// [`delete_turn`]，按给定的撤回设置（契约 §5.3）。
pub fn delete_turn_with(
    repo: &mut SqliteCharacterMemoryRepository,
    turn_id: &str,
    retract: RetractOnDelete,
) -> Result<(), String> {
    let id = TurnId::new(turn_id);
    // Confirm the turn exists
    let old_turn = repo
        .turn(&id)
        .map_err(|e| format!("cannot read turn: {e}"))?;

    // Mark as superseded with a special marker
    let marker = TurnId::new(DELETED_MARKER);
    repo.supersede_turn(&id, &marker)
        .map_err(|e| format!("cannot mark turn as deleted: {e}"))?;

    // The premise of every job that read this turn is gone.
    invalidate_jobs_depending_on(repo, &old_turn.session, &[old_turn.id.as_str().to_string()])?;
    retract_turns(
        repo,
        &old_turn.session,
        &[old_turn.id.as_str().to_string()],
        retract,
        "删除消息：撤回这条发言带来的变化",
    )?;

    Ok(())
}

/// 多选删除的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeleteReport {
    /// 删掉的条数。
    pub deleted: usize,
    /// 删除区段是不是「一路连到最后一条、中间没有跳过」。
    pub tail: bool,
    /// 角色状态是否因为这次删除变了（撤回流水，或退回旧快照）。
    pub state_restored: bool,
    /// 按流水重算后真的变了的字段数。
    pub retracted: usize,
    /// 删掉的发言名下没有流水（流水上线前的旧发言，或这些发言本来就没改过
    /// 状态）。
    pub unjournaled: bool,
    /// 是否撤掉了这一轮重跑留下的「待定稿」结算（#81.3）。
    pub deferred_cleared: bool,
}

/// 删除发言时撤不撤它带来的变化（高级设置，契约 §5.3.1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetractOnDelete {
    /// 「删除发言时撤回它带来的变化」。关 = 只删发言，派生数据一律不动。
    pub enabled: bool,
    /// 「位置也一并撤回」。只在上一级开着时起作用。
    pub positions: bool,
}

impl Default for RetractOnDelete {
    fn default() -> Self {
        Self {
            enabled: true,
            positions: true,
        }
    }
}

impl RetractOnDelete {
    /// 从运行时设置读。
    pub fn from_settings(settings: &crate::config::Settings) -> Self {
        Self {
            enabled: settings.retract_on_delete,
            positions: settings.retract_positions,
        }
    }

    /// 从 `env.conf` 的键值对读（桌面端的删除命令不经过聊天进程，自己读）。
    /// 规则与 [`crate::config::Settings`] 相同：缺键与写错都按「开」。
    pub fn from_entries(entries: &[(String, String)]) -> Self {
        let on = |key: &str| {
            entries
                .iter()
                .rev()
                .find(|(k, _)| k == key)
                .map_or(true, |(_, v)| !v.trim().eq_ignore_ascii_case("false"))
        };
        Self {
            enabled: on(crate::config::ENV_RETRACT_ON_DELETE),
            positions: on(crate::config::ENV_RETRACT_POSITIONS),
        }
    }

    /// 撤回要用的策略；关着时为 `None`。
    pub fn policy(self) -> Option<dio_store::RetractPolicy> {
        self.enabled.then_some(dio_store::RetractPolicy {
            include_positions: self.positions,
        })
    }
}

/// 撤掉这几句发言带来的状态变化（契约 §5.3），再让追随者跟上玩家。
///
/// 删除、`/retry` / `/edit` 撤下的那一轮、重生成换下的回复都走这里。返回
/// `None` = 设置关着，什么都没动。
pub fn retract_turns(
    repo: &SqliteCharacterMemoryRepository,
    session: &SessionId,
    turn_ids: &[String],
    retract: RetractOnDelete,
    reason: &str,
) -> Result<Option<dio_store::RetractReport>, String> {
    let Some(policy) = retract.policy() else {
        return Ok(None);
    };
    let report = repo
        .retract_turns(session, turn_ids, policy, reason)
        .map_err(|e| format!("cannot retract the state these lines changed: {e}"))?;
    //  追随者 / 寄宿者的位置由玩家推导，不记账：谁的位置被重算了，就再对齐一次。
    if !report.moved.is_empty() {
        if let Err(e) = crate::companion::reconcile_from_store(repo, session) {
            eprintln!("⚠ 追随者没能跟上：{e}");
        }
    }
    if report.changed_fields > 0 {
        let _ = repo.note_state_change(session);
    }
    Ok(Some(report))
}

/// 多选删除（作者 2026-12-17；契约 §五 2026-12-27）。删除本身是软删除，后台任务照
/// [`delete_turn`] 作废；状态按流水账撤回：
///
/// * 删掉的发言记过的账全部撤回，受影响的字段按剩余流水重算 —— 不论删的是
///   末尾、中间还是跳着删，也不论先删哪句。主人手改不撤，但会挡住撤回。
/// * 删掉的发言名下一条流水都没有、且删除连续到末尾时，退回旧做法：状态回到
///   区段第一条之前的快照（只有流水上线前的旧发言有快照）。没有快照就不动。
/// * 区段包含最近一轮的用户发言时，那一轮重跑留下的「待定稿」结算一并撤掉。
///
/// 只认「用户发言 / 角色发言」两类做末尾判断：夹在末尾的系统行不算没删的消息。
pub fn delete_turns(
    repo: &mut SqliteCharacterMemoryRepository,
    turn_ids: &[String],
) -> Result<DeleteReport, String> {
    delete_turns_with(repo, turn_ids, RetractOnDelete::default())
}

/// [`delete_turns`]，按给定的撤回设置。
pub fn delete_turns_with(
    repo: &mut SqliteCharacterMemoryRepository,
    turn_ids: &[String],
    retract: RetractOnDelete,
) -> Result<DeleteReport, String> {
    let mut ids: Vec<String> = Vec::new();
    for id in turn_ids {
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    if ids.is_empty() {
        return Ok(DeleteReport::default());
    }
    let mut records = Vec::with_capacity(ids.len());
    for id in &ids {
        let turn = repo
            .turn(&TurnId::new(id.as_str()))
            .map_err(|e| format!("cannot read turn {id}: {e}"))?;
        if !turn.superseded_by.is_empty() {
            return Err(format!("{id} 已经不是当前版本；刷新之后再删"));
        }
        records.push(turn);
    }
    let session = records[0].session.clone();
    if records.iter().any(|t| t.session != session) {
        return Err("只能删除同一个世界里的消息".to_string());
    }
    records.sort_by_key(|t| t.seq);
    let earliest = records[0].id.clone();

    let is_message =
        |k: &SourceType| matches!(k, SourceType::UserMessage | SourceType::CharacterMessage);
    let selected_messages: Vec<&str> = records
        .iter()
        .filter(|t| is_message(&t.kind))
        .map(|t| t.id.as_str())
        .collect();
    let recent = repo
        .recent_turns(&session, ids.len() + 256)
        .map_err(|e| format!("cannot read the conversation: {e}"))?;
    let recent_messages: Vec<&dio_core::transcript::TurnRecord> =
        recent.iter().filter(|t| is_message(&t.kind)).collect();
    let tail = !selected_messages.is_empty()
        && recent_messages.len() >= selected_messages.len()
        && recent_messages[recent_messages.len() - selected_messages.len()..]
            .iter()
            .all(|t| selected_messages.contains(&t.id.as_str()));
    let last_user_line = recent_messages
        .iter()
        .rev()
        .find(|t| t.kind == SourceType::UserMessage)
        .map(|t| t.id.as_str().to_string());

    let marker = TurnId::new(DELETED_MARKER);
    for turn in &records {
        repo.supersede_turn(&turn.id, &marker)
            .map_err(|e| format!("cannot mark turn as deleted: {e}"))?;
    }
    if let Ok(Some(unanswered)) = repo.unanswered_user_turn(&session) {
        if ids.iter().any(|id| id == unanswered.as_str()) {
            let _ = repo.clear_unanswered_user_turn(&session);
        }
    }
    invalidate_jobs_depending_on(repo, &session, &ids)?;

    let mut report = DeleteReport {
        deleted: records.len(),
        tail,
        ..DeleteReport::default()
    };
    if let Some(outcome) = retract_turns(
        repo,
        &session,
        &ids,
        retract,
        "删除消息：撤回这些发言带来的变化",
    )
    .map_err(|e| format!("已删除，但状态没能撤回：{e}"))?
    {
        report.retracted = outcome.changed_fields;
        report.state_restored = outcome.changed_fields > 0;
        report.unjournaled = !outcome.journaled;
        //  流水上线前的旧发言：没有账可撤，按旧规矩退回快照（§5.7）。只在
        //  连续到末尾、位置也撤、而且这一场没有仍然生效的发言流水时才退 ——
        //  整场覆盖会把那些账一起冲掉。
        let legacy = !outcome.journaled
            && tail
            && retract.positions
            && !repo.has_live_turn_journal(&session).unwrap_or(true);
        if legacy {
            let restored = repo
                .restore_state_before_turn(&earliest, "删除消息：状态回到删除前")
                .map_err(|e| format!("已删除，但状态没能回滚：{e}"))?;
            if restored {
                report.state_restored = true;
                if let Err(e) = crate::companion::reconcile_from_store(repo, &session) {
                    eprintln!("⚠ 追随者没能跟上：{e}");
                }
            }
        }
    }
    if tail {
        let removed_last_round = last_user_line
            .as_deref()
            .is_some_and(|id| ids.iter().any(|d| d == id));
        if removed_last_round {
            if let Some(path) =
                deferred_settlement_marker_path(repo, &session).filter(|p| p.exists())
            {
                report.deferred_cleared = std::fs::remove_file(&path).is_ok();
            }
        }
    }
    Ok(report)
}

// ---------------------------------------------------------------------------
// 落库前的占位符校验
//
//  台词正文里的 `{{id:名字}}` 是**身份标记**：id 是身份，名字是快照。
//  落库前必须校验一遍，因为：
//
//  * 存储层原样存占位符原文（改名之后由读时的 cast 纠正）；
//  * 但模型可能写出**它这一回合没有感知到**的人 —— 那是越界的知识，
//    而越界的知识一旦落库，后面的检索、结算、关系更新都会当真；
//  * 也可能写出坏语法（跨行残片、旧写法）—— 那会让用户看到半截 `{{`。
//
//  规格定的顺序是：**合并换行 → 扫描 → 降级/转录 → 剥残片 → 计数**。
//  先合并再扫描，是因为 `{{char_0000\n0003:鬼差}}` 这种跨行残片，
//  先扫就会看见一个不闭合的 `{{`，用户会看到半截。
// ---------------------------------------------------------------------------

/// 本回合说话人**能指代**的人。
///
/// # 为什么是一份数据而不是三个集合
///
/// 「能保留占位符」和「能被裸名字兜底转录」是两个判断，但问的是同一个
/// 问题的两个面：这个人是不是说话人这一回合够得着的人。拆成两个结构体
/// 只会在两处各写一遍名字表，然后有一天它们不一致。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReferableCast {
    entries: Vec<ReferableEntry>,
}

/// 一个人，以及他能不能被裸名字转录。
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReferableEntry {
    /// 他的身份。
    id: CharacterId,
    /// 他的显示名（快照）。
    name: String,
    /// 裸名字能不能被转录成 `{{id:名字}}`。
    transcribable: bool,
}

impl ReferableCast {
    /// 一个空的候选集：没有谁能被指代。
    pub fn empty() -> Self {
        Self::default()
    }

    /// 全部已知显示名（含不能转录的人）。
    ///
    /// 行首「名字：」的剧本体标注范围不止说话人本人：模型分饰多角时会把
    /// 别人的台词也写进自己的回复里（「加百列：……」），每一处都要剥。
    pub fn known_names(&self) -> Vec<&str> {
        self.entries.iter().map(|e| e.name.as_str()).collect()
    }

    /// 把一个人加进候选集。
    ///
    /// `transcribable` 为假的人仍然可以保留模型**已经写好的**占位符
    /// （那是模型明确指代，不是猜的），只是不参与裸名字的兜底转录。
    ///
    /// 没有名字的人不加进来：空名字写不成 `{{id:名字}}`，而
    /// [`dio_core::placeholder::scan`] 会拒绝空名字的引用。
    pub fn add(&mut self, id: CharacterId, name: impl Into<String>, transcribable: bool) {
        let name = name.into();
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        self.entries.push(ReferableEntry {
            id,
            name: name.to_owned(),
            transcribable,
        });
    }

    /// 这个人能不能被指代。
    pub fn contains(&self, id: &CharacterId) -> bool {
        self.entries.iter().any(|e| &e.id == id)
    }

    /// 这个人的显示名（如果有）。
    pub fn name_of(&self, id: &CharacterId) -> Option<&str> {
        self.entries
            .iter()
            .find(|e| &e.id == id)
            .map(|e| e.name.as_str())
    }

    /// 可以被裸名字转录的（名字，身份）。
    ///
    /// 三道过滤，各有各的理由：
    ///
    /// * **重名不转** —— 同一个名字对应两个人，就无法确定说的是谁；
    ///   转错比不转坏得多（不转只是少一个 id，转错是把一句话安到
    ///   别人头上）。
    /// * **名字是另一个人的名字的一部分不转** —— 候选里有「苏晚」和
    ///   「苏晚娘」时，「苏晚」这两个字说的是谁是不确定的。
    /// * **玩家不转** —— 「旅人」「鬼差」这类词本身就是泛称，模型写
    ///   一个「旅人」多半指的不是玩家本人。模型真要指代玩家，可以直接
    ///   写占位符 —— 那个形式是明确的，裸名字不是。
    fn transcribable_names(&self) -> Vec<(String, CharacterId)> {
        let mut out = Vec::new();
        for entry in self.entries.iter().filter(|e| e.transcribable) {
            let same = self.entries.iter().filter(|o| o.name == entry.name).count();
            if same > 1 {
                continue;
            }
            if self
                .entries
                .iter()
                .any(|o| o.name != entry.name && o.name.contains(&entry.name))
            {
                continue;
            }
            out.push((entry.name.clone(), entry.id.clone()));
        }
        out
    }
}

/// 一句台词的占位符校验结果。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlaceholderAudit {
    /// 模型自己写对、**原样保留**的占位符。
    pub kept: usize,
    /// 兜底转录成功的裸名字（写成了 `{{id:名字}}`）。
    pub transcribed: usize,
    /// 降级成纯文本（或整段丢弃）的引用。
    pub degraded: usize,
    /// 剥掉的**行首称呼前缀**（`{{id:名字}}：`）。
    ///
    /// 单独一档，因为它不是「写错了」而是「多写了」：模型把占位符当成了
    /// 称呼的开头。混进别的档会让统计说不清模型到底错在哪。
    pub prefixes_stripped: usize,
}

impl PlaceholderAudit {
    /// 这句台词落在三档里的哪一档。
    ///
    /// 三档是给报告看的：模型直接写对 / 兜底转录成功 / 保留纯文本。
    /// 优先级是「写对 > 转录 > 纯文本」—— 一句里既写对了又被转录的，
    /// 算「写对」，因为那说明模型本来就会写。
    pub fn tier(&self) -> PlaceholderTier {
        if self.kept > 0 {
            PlaceholderTier::Direct
        } else if self.transcribed > 0 {
            PlaceholderTier::Transcribed
        } else {
            PlaceholderTier::Plain
        }
    }
}

/// 一句台词在三档里的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceholderTier {
    /// 模型直接写对了占位符。
    Direct,
    /// 模型写了裸名字，系统兜底转录成了占位符。
    Transcribed,
    /// 整句保留纯文本。
    Plain,
}

/// 一场对话的占位符统计。
///
/// 三档的**条数**，不是引用数 —— 一句里可以有五个占位符，但那还是一句。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlaceholderTally {
    /// 校验过的台词条数。
    pub lines: usize,
    /// 模型直接写对占位符的条数。
    pub direct: usize,
    /// 兜底转录成功的条数。
    pub transcribed: usize,
    /// 保留纯文本的条数。
    pub plain: usize,
    /// 降级（越界 id / 坏语法）的引用处数。
    pub degraded: usize,
    /// 剥掉的行首称呼前缀处数。
    pub prefixes_stripped: usize,
}

impl PlaceholderTally {
    /// 记一句台词。
    pub fn record(&mut self, audit: &PlaceholderAudit) {
        self.lines += 1;
        self.degraded += audit.degraded;
        self.prefixes_stripped += audit.prefixes_stripped;
        match audit.tier() {
            PlaceholderTier::Direct => self.direct += 1,
            PlaceholderTier::Transcribed => self.transcribed += 1,
            PlaceholderTier::Plain => self.plain += 1,
        }
    }
}

/// 校验一句台词里的占位符，返回**可以落库的正文**和计数。
///
/// # 顺序
///
/// 1. **合并换行** —— 跨行的残片先拼起来（`{{char_0000\n0003:鬼差}}`）；
/// 2. **剥残片** —— 坏语法的整段剥掉（有名字的留名字，没有的整段丢）；
/// 3. **扫描** —— [`dio_core::placeholder::scan`] 认得唯一一种写法；
/// 4. **降级/转录** —— 越界的 id 降成纯文本，候选集里唯一的裸名字补成
///    占位符。
///
/// 为什么剥残片排在扫描前面：残片不是「引用」，它没有可校验的 id，
/// 只能丢掉；而一个**合法**的引用才有 id 可校验。
///
/// # 存什么
///
/// 返回的正文里，占位符是**原文**（`{{id:名字}}`）。id 是身份，名字是
/// 快照，改名之后由读时的 cast 纠正；人看到名字是在渲染的那一步。
pub fn audit_placeholders(
    body: &str,
    cast: &ReferableCast,
    speaker_label: Option<&str>,
) -> (String, PlaceholderAudit) {
    let merged = merge_placeholder_newlines(body);
    let (repaired, repairs, degraded_fragments) = repair_malformed_spans(&merged, cast);

    //  剥掉**行首的称呼前缀**。
    //
    //  模型把占位符当成了称呼的开头：`{{char_00000003:鬼差}}：我把琴往
    //  膝上搁稳……`。上一轮实测里 28 条台词有 12 条这样写，而其中 8 条的
    //  前缀**不是说话人自己** —— 读者会以为那是别人在说话。
    //
    //  为什么在这里剥而不在提示里解决：提示里已经写了「不要放在行首」，模型
    //  照样 100% 犯。**光靠提示不够**，所以这一层兜住。
    //
    //  为什么剥掉的是**称呼**而不是修好它：前缀是称呼，不是内容 —— 说话人
    //  框架已经说明了谁在说，前缀没有信息量。而它指的多半是「我」，所以
    //  它还常常是**错的**。
    //
    //  剥的范围是**全部已知角色名**，不止说话人本人：分饰多角时模型会把
    //  别人的台词也写进来（「米迦勒：上前一步……」出现在别人的回复里），
    //  每一处标注都要剥。只剥标记、保留内容 —— 内容归属的错是模型的，
    //  删内容可能连真话一起丢。
    //
    //  范围只在**说话人已知**时放宽：没有说话人框架（caller 不明）时，
    //  行首「名字：」可能是对白引子（内容），维持旧裁决不碰。
    let mut labels: Vec<&str> = Vec::new();
    if let Some(name) = speaker_label.map(str::trim).filter(|n| !n.is_empty()) {
        labels.push(name);
        for known in cast.known_names() {
            if !labels.contains(&known) {
                labels.push(known);
            }
        }
    }
    let (stripped, prefixes_stripped) = strip_leading_vocative_prefix(&repaired, &labels);

    //  剥过一遍之后一定是能扫出来的；扫不出来说明残片处理没走完，
    //  那时正文已经被剥干净了（`strip_all_reference_shaped`）。
    let found = dio_core::placeholder::scan(&stripped).unwrap_or_default();

    let mut out = String::with_capacity(stripped.len());
    let mut cursor = 0usize;
    let mut audit = PlaceholderAudit {
        degraded: degraded_fragments,
        prefixes_stripped,
        ..Default::default()
    };
    for p in &found {
        out.push_str(&transcribe_prose(
            &stripped[cursor..p.start],
            cast,
            &mut audit,
        ));
        if cast.contains(&p.id) {
            // 够得着的人：原样落库。
            out.push_str(&stripped[p.start..p.end]);
            audit.kept += 1;
        } else {
            // 够不着的人：**降级为纯文本**。用户看到的是模型写的那个名字，
            // 不是 id —— 一个用户看不懂的 `char_00000099` 不该出现在故事里。
            //
            // 降级出来的名字**不参与兜底转录**：它是「已经降级过的东西」，
            // 再转成占位符就把「降级」这一档抹掉了，统计会说谎。
            out.push_str(&p.display);
            audit.degraded += 1;
        }
        cursor = p.end;
    }
    out.push_str(&transcribe_prose(&stripped[cursor..], cast, &mut audit));
    (restore_repairs(&out, &repairs), audit)
}

/// 剥掉正文**行首**的「占位符 + 冒号」称呼前缀。
///
/// 返回剥过之后的正文，和剥掉了几处。
///
/// # 只剥行首
///
/// 行首的那一处在语法上是**称呼**（「鬼差：把琴搁稳」），不是内容。
/// 句子中间出现的同一个引用是**指代**（「我看见鬼差在弹琴」），剥掉它就
/// 把一句话挖空了 —— 所以只动行首。
///
/// # 只剥「占位符 + 冒号」
///
/// 必须是**占位符**：裸名字的「鬼差：」是模型自己写的对白引子（角色说话
/// 时的称呼），那属于内容，剥掉会改变句子。而占位符 + 冒号**只**可能是
/// 那个错误的称呼前缀 —— 正文里没有别的东西会长这样。
///
/// # 前缀是谁的都一样剥
///
/// 指的多半是「我」，但也常常是别人（实测 12 条里 8 条指错了人）。既然它
/// 常常是错的，而它又没有信息量（说话人框架已经说了谁在说），那就没有
/// 理由留着它 —— 留着它，读者会以为那是另一个人说的。
fn strip_leading_vocative_prefix(text: &str, labels: &[&str]) -> (String, usize) {
    let mut out = text.to_owned();
    let mut stripped = 0usize;
    //  行首「已知角色名：」都剥：说话人重复标注自己（多角色回合里正文中间
    //  又写「加百列：」开头的第二段），或者分饰多角把别人的台词写进来
    //  （「米迦勒：……」出现在别人的回复里）。说话人框架已经说明了谁在说，
    //  这些前缀没有信息量，留着会被当成正文渲染成裸文本段。只剥标记、
    //  保留内容 —— 内容归属的错是模型的，删内容可能连真话一起丢。
    if !labels.is_empty() {
        //  逐**行**剥：模型重复标注说话人的位置是段落开头（前面常有空行），
        //  不在全文开头 —— 只看 out.trim_start() 会漏掉中间的段落。
        let mut rebuilt = String::with_capacity(out.len());
        for line in out.split_inclusive('\n') {
            let trimmed = line.trim_start();
            let matched = labels.iter().find(|name| trimmed.starts_with(*name));
            let Some(name) = matched else {
                rebuilt.push_str(line);
                continue;
            };
            let after = &trimmed[name.len()..];
            let after_trimmed = after.trim_start();
            let Some(colon) = after_trimmed
                .chars()
                .next()
                .filter(|c| matches!(c, '：' | ':'))
            else {
                rebuilt.push_str(line);
                continue;
            };
            if after_trimmed[colon.len_utf8()..].trim().is_empty() {
                rebuilt.push_str(line);
                continue;
            }
            let lead = line.len() - trimmed.len();
            rebuilt.push_str(&line[..lead]);
            rebuilt.push_str(&after_trimmed[colon.len_utf8()..]);
            stripped += 1;
        }
        out = rebuilt;
    }
    loop {
        // 行首（允许前面有空白，因为模型有时会先空一行）。
        let trimmed = out.trim_start();
        let lead_len = out.len() - trimmed.len();
        if !trimmed.starts_with("{{") {
            break;
        }
        let Some(close) = trimmed.find("}}") else {
            break;
        };
        // 前缀后面必须紧跟一个冒号（中文或英文），中间可以有空格。
        let after = &trimmed[close + 2..];
        let after_trimmed = after.trim_start();
        let ws_len = after.len() - after_trimmed.len();
        let Some(colon) = after_trimmed
            .chars()
            .next()
            .filter(|c| matches!(c, '：' | ':'))
        else {
            break;
        };
        // 冒号后面必须还有内容 —— `{{x:y}}：` 后面什么都没有的话，那是一个
        // 空的称呼，不该被当成前缀剥掉（剥掉之后正文就空了）。
        if after_trimmed[colon.len_utf8()..].trim().is_empty() {
            break;
        }
        // 剥掉：行首的空白 + 占位符 + 冒号。
        //
        //  每一个偏移都在**字符边界**上：中文冒号是三个字节，按字节数 +1
        //  会切进它中间，Rust 会在那一刻 panic。
        let cut = lead_len + close + 2 + ws_len + colon.len_utf8();
        out = out[cut..].trim_start().to_owned();
        stripped += 1;
    }
    (out, stripped)
}

/// 把跨行的引用残片拼起来。
///
/// `{{char_0000\n0003:鬼差}}` 里的换行是模型排版时断开的，**不是**内容。
/// 拼回来之后它就是一个正常的引用，可以走正常的校验；不拼的话用户会
/// 看到半截 `{{`。
///
/// 只在**引用内部**合并：正文里的换行是模型的分段，前端和 CLI 都靠它，
/// 全局合并会把一句台词压成一行。
fn merge_placeholder_newlines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    while let Some(rel) = text[cursor..].find("{{") {
        let start = cursor + rel;
        out.push_str(&text[cursor..start]);
        let after_open = &text[start + 2..];
        let Some(rel_close) = after_open.find("}}") else {
            // 没有闭合的 `}}`：剩下的一切照抄，交给残片处理收拾。
            out.push_str(&text[start..]);
            return out;
        };
        let body_end = 2 + rel_close;
        let inner = &after_open[..rel_close];
        out.push_str("{{");
        if inner.contains('\n') {
            out.push_str(&collapse_newline_runs(inner));
        } else {
            out.push_str(inner);
        }
        out.push_str("}}");
        cursor = start + 2 + body_end;
    }
    out.push_str(&text[cursor..]);
    out
}

/// 把**含换行**的空白段压掉，普通空格留着。
///
/// `char_0000\n0003` 要拼成 `char_00000003`，而 `苏 晚`（作者自己打的
/// 空格）不该被改动 —— 只压掉含换行的那一段。
fn collapse_newline_runs(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut rest = inner;
    while let Some(idx) = rest.find('\n') {
        let head = &rest[..idx];
        let trimmed = head.trim_end_matches([' ', '\t', '\r']);
        out.push_str(trimmed);
        let after = &rest[trimmed.len()..];
        let ws_len = after.len() - after.trim_start_matches([' ', '\t', '\r', '\n']).len();
        rest = &after[ws_len..];
    }
    out.push_str(rest);
    out
}

/// 把正文里所有不合法的引用残片收拾干净。
///
/// 返回三样东西：修好的正文、每个被修掉的片段留下的**替代文本**、
/// 以及修掉了几个片段。
///
/// # 为什么替代文本要先藏起来
///
/// 修掉一个片段，替代文本是一段**普通散文**（一个名字，或者空）。如果
/// 直接把它放进正文，后面的兜底转录会把它当成模型写的裸名字再转一次 ——
/// 于是「模型用了旧写法」这件事在落库后就看不出来了，统计会说谎。
///
/// 所以替代文本先放进一个**占位记号**，等转录做完再换回去：转录看不见
/// 它，它也就不再是一次转录。
///
/// 记号用 Unicode 私用区的两个字符夹一个序号：正文里不会出现这种字符，
/// 而它又不是 `{{`，所以扫描器与转录器都当它是普通文字。
fn repair_malformed_spans(text: &str, cast: &ReferableCast) -> (String, Vec<String>, usize) {
    let mut current = text.to_owned();
    let mut repairs: Vec<String> = Vec::new();
    let mut degraded = 0usize;
    // 上限是残片数量级的防 runaway：每一轮至少吃掉两个字符。
    for _ in 0..32 {
        match dio_core::placeholder::scan(&current) {
            Ok(_) => break,
            Err(err) => {
                let at = placeholder_error_at(&err);
                let Some((replacement, consumed)) = repair_span_at(&current, at, cast) else {
                    break;
                };
                if consumed == 0 {
                    break;
                }
                let marker = repair_marker(repairs.len());
                repairs.push(replacement);
                degraded += 1;
                current.replace_range(at..at + consumed, &marker);
            }
        }
    }
    // 剥过一轮还是扫不出来：剩下的、看起来像引用的东西整段剥掉。
    if dio_core::placeholder::scan(&current).is_err() {
        current = strip_all_reference_shaped(&current);
        degraded += 1;
    }
    (current, repairs, degraded)
}

/// 替代文本的占位记号。
fn repair_marker(index: usize) -> String {
    format!("\u{e000}{index}\u{e001}")
}

/// 把替代文本换回正文。
fn restore_repairs(text: &str, repairs: &[String]) -> String {
    let mut out = text.to_owned();
    for (index, replacement) in repairs.iter().enumerate() {
        out = out.replace(&repair_marker(index), replacement);
    }
    out
}

/// 错误落在正文里的哪个字节。
///
/// [`dio_core::placeholder::PlaceholderError`] 是 `#[non_exhaustive]`，
/// 所以这里必须留一个兜底分支 —— 将来多一种错误时，这里不会编译失败，
/// 但它会**从 at = 0 开始重扫**，慢一点，不会错。
fn placeholder_error_at(err: &dio_core::placeholder::PlaceholderError) -> usize {
    use dio_core::placeholder::PlaceholderError as E;
    match err {
        E::Unterminated { at }
        | E::Nested { at }
        | E::MissingNamespace { at, .. }
        | E::MissingDisplay { at, .. }
        | E::LegacySpelling { at, .. }
        | E::BadId { at, .. } => *at,
        _ => 0,
    }
}

/// 一个坏掉的引用残片能给出的名字，以及它吃掉多少字符。
///
/// 三种坏法，三种结果：
///
/// * **旧写法** `{{char:char_00000002}}` —— 里面是一个合法的 id。降级成
///   **纯文本名字**（cast 里有就用 cast 的名字，没有就整段丢）；
/// * **非法 id** `{{char_0000:苏晚}}` —— 名字那一半是好的，留名字；
/// * **什么都没有** `{{` —— 整段丢。
///
/// 名字那一半是 id 片段（`char_00000002`）时**整段丢**：留着它等于把
/// `char_00000002` 露给用户，而那正是这个模块要挡住的东西。
fn repair_span_at(text: &str, at: usize, cast: &ReferableCast) -> Option<(String, usize)> {
    let rest = text.get(at..)?;
    if !rest.starts_with("{{") {
        return None;
    }
    let after_open = &rest[2..];
    if let Some(rel_close) = after_open.find("}}") {
        let inner = &after_open[..rel_close];
        let consumed = 2 + rel_close + 2;
        return Some((replacement_for(inner, cast), consumed));
    }
    // 没有闭合的 `}}`：残片一路写下去了。
    let word_end = after_open
        .find(|c: char| c.is_whitespace() || "，。！？；、,.!?;".contains(c))
        .unwrap_or(after_open.len());
    let word = &after_open[..word_end];
    let name = word.rsplit_once(':').map(|(_, n)| n).unwrap_or(word);
    let name = name.trim();
    let replacement = if name.is_empty() || looks_like_character_id(name) {
        String::new()
    } else {
        name.to_owned()
    };
    Some((replacement, 2 + word_end))
}

/// 一个引用残片降级之后剩下的纯文本。
fn replacement_for(inner: &str, cast: &ReferableCast) -> String {
    let Some((left, right)) = inner.split_once(':') else {
        // 没有 `:`：这不是引用的形状。
        let trimmed = inner.trim();
        return if trimmed.is_empty() || looks_like_character_id(trimmed) {
            String::new()
        } else {
            trimmed.to_owned()
        };
    };
    let left = left.trim();
    let right = right.trim();

    // 新写法 `{{char_00000002:苏晚}}` 的左边是一个 id。
    if let Ok(id) = CharacterId::try_new(left) {
        if right.is_empty() {
            // 空名字：cast 知道这个人叫什么就用 cast 的，否则整段丢。
            return cast.name_of(&id).unwrap_or_default().to_owned();
        }
        return right.to_owned();
    }

    // 旧写法 `{{char:char_00000002}}`：左边是标签，右边才是 id。
    if (left == "char" || left == "user") && looks_like_character_id(right) {
        let Ok(id) = CharacterId::try_new(right) else {
            return String::new();
        };
        // 只有够得着的人才能留名字：越界的人连名字都不该出现在这句话里。
        return cast.name_of(&id).unwrap_or_default().to_owned();
    }

    // 其余情况：左边不是 id也不是标签，右边当名字用。
    if right.is_empty() || looks_like_character_id(right) {
        String::new()
    } else {
        right.to_owned()
    }
}

/// 这串字是不是一个角色 id。
fn looks_like_character_id(text: &str) -> bool {
    let text = text.trim();
    (text.starts_with("char_") || text.starts_with("user_")) && CharacterId::try_new(text).is_ok()
}

/// 把剩下的、看起来像引用的东西整段剥掉。
///
/// 走到这里说明正文里有扫不出来的 `{{`。它要么是作者自己的标点，要么是
/// 一个坏到没法救的残片 —— 两种情况都不该让用户看到 `{{`。
fn strip_all_reference_shaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    while let Some(rel) = text[cursor..].find("{{") {
        let start = cursor + rel;
        out.push_str(&text[cursor..start]);
        let after_open = &text[start + 2..];
        let consumed = match after_open.find("}}") {
            Some(rel_close) => 2 + rel_close + 2,
            // 没闭合：后面剩下的全部算这个残片。
            None => text.len() - start,
        };
        cursor = start + consumed;
    }
    out.push_str(&text[cursor..]);
    out
}

/// 把散文里的裸名字补成占位符。
///
/// 规格（#12 补充条）：模型没写占位符、写了裸名字时，系统在落库前
/// **兜底转录**。候选集里**恰好**匹配一个 → 转成 `{{char_id:名字}}`；
/// 匹配多个（重名）或零个 → 保留纯文本，不转。
///
/// 三道额外的拦门，都是「宁可少转，不可转错」：
///
/// * **泛称前缀**（「一个旅人」「那些鬼差」）不转 —— 那是一类人，不是某个人；
/// * **复数/敬称后缀**（「苏晚们」）不转；
/// * 名字前面已经有占位符的地方不重复处理 —— 散文区之间被占位符隔开，
///   所以这里根本看不到它们。
fn transcribe_prose(prose: &str, cast: &ReferableCast, audit: &mut PlaceholderAudit) -> String {
    let names = cast.transcribable_names();
    if names.is_empty() {
        return prose.to_owned();
    }
    let mut out = String::with_capacity(prose.len());
    let mut rest = prose;
    loop {
        // 最早出现的那个名字。
        let mut hit: Option<(usize, &str, &CharacterId)> = None;
        for (name, id) in &names {
            if let Some(idx) = rest.find(name.as_str()) {
                if hit.map_or(true, |(i, _, _)| idx < i) {
                    hit = Some((idx, name.as_str(), id));
                }
            }
        }
        let Some((idx, name, id)) = hit else {
            out.push_str(rest);
            return out;
        };
        let before = &rest[..idx];
        let after = &rest[idx + name.len()..];
        out.push_str(before);
        if is_generic_mention(before) || is_plural_suffix(after) || is_vocative(after) {
            //  「药师：」是**称呼**，不是指代 —— 不转。
            //
            //  这一条挡住的是一个反馈回路：裸名字被转成占位符之后，正文里
            //  就会出现 `{{id:名字}}：` —— 那个形状与「模型把占位符当称呼
            //  前缀」的坏写法一模一样，于是模型从历史里学到了它。
            out.push_str(name);
        } else {
            out.push_str(&dio_core::placeholder::reference(id, Some(name)));
            audit.transcribed += 1;
        }
        rest = after;
    }
}

/// 泛称前缀：这些词说明说的是「一类人」。
const GENERIC_PREFIXES: [&str; 16] = [
    "一个",
    "一位",
    "一名",
    "一只",
    "一匹",
    "那位",
    "这个",
    "这位",
    "这些",
    "那些",
    "某位",
    "某个",
    "每名",
    "每位",
    "几名",
    "好几位",
];

/// 前一个字是不是泛称前缀。
fn is_generic_mention(before: &str) -> bool {
    GENERIC_PREFIXES
        .iter()
        .any(|prefix| before.ends_with(prefix))
}

/// 名字后面紧跟一个冒号：那是**称呼**，不是指代。
///
/// 「药师：把伞递过来」是在叫某个人，不是在提到某个人。
///
/// 不转的另一个理由是**反馈**：转出来的 `{{id:名字}}：` 与「模型把占位符
/// 当称呼前缀」的坏写法形状一模一样，模型从历史里看到它就会照抄。
fn is_vocative(after: &str) -> bool {
    after.starts_with('：') || after.starts_with(':')
}

/// 复数与敬称后缀：这些字说明说的不是那一个人。
fn is_plural_suffix(after: &str) -> bool {
    after
        .chars()
        .next()
        .is_some_and(|c| matches!(c, '们' | '等' | '氏' | '君' | '俩'))
}

/// 本回合说话人**能指代**的人。
///
/// # 候选集是怎么判定的
///
/// 规格说得很死：**本回合该角色确实感知到的人** —— 不是整个世界，
/// 更不是角色库。
///
/// 「感知到」在这里就是 [`crate::chat_tools`] 判定的那两档：同场景看得清，
/// 同区域隔一道墙见身影，更远感知不到。所以候选集 =
/// 与说话人**同区域**的其他人，加上说话人自己，再加上玩家。
///
/// 为什么用「同区域」而不是「同场景」：同区域那一档也确实是感知到了
/// （看得见一个身影），而且那正是 `perceive_nearby` 会报出来的人。
/// 候选集比工具报出来的**更宽**是危险的（越宽越容易放过越界引用），
/// 比它**更窄**同样是危险的（模型明明刚被告知有这么个人，却因为系统的
/// 位置判断把同一个人的引用降级了）。
///
/// 位置取自 **roster**（与 `perceive_nearby` 读的是同一份），而不是
/// kernel：工具报给模型的是 roster 里的位置，候选集必须和它一致，
/// 否则模型刚被告知「有这么个人」，系统却把同一个人的引用降级了。
///
/// 说话人自己的位置取自 kernel —— 工具也是这么取的（自己站在哪儿是
/// 此刻的事，不是开局时的事）。
///
/// # 玩家为什么在候选集里、却不参与转录
///
/// 玩家不在 `character_states`（那张表记的是角色的状态，玩家没有），
/// 但玩家是每个人都在说话的那一方，模型当然可以指代他。
/// 只是**裸名字**不转：「旅人」「鬼差」这类词本身就是泛称，转过去等于
/// 把一句泛指安到一个具体的人身上。
///
/// # 一屋
///
/// `one_room`（地图完全为空，见 [`dio_core::session::scene_map`]）时名册上的
/// 每个人都够得着：没有地点就没有「隔一道墙」。站位列为空（`shares_zone`
/// 对空位置一律不认）或写着地图之外的地点，都不能把人从可指代的名单里拿掉。
fn referable_cast(
    one_room: bool,
    roster: &[(CharacterId, CharacterCard, CharacterPosition, HealthStatus)],
    speaker_pos: Option<&CharacterPosition>,
    speaker: &CharacterId,
    user: &CharacterId,
    persona_name: &str,
) -> ReferableCast {
    let mut cast = ReferableCast::empty();
    for (id, card, pos, _) in roster {
        if id == speaker {
            continue;
        }
        let perceived = one_room
            || match speaker_pos {
                Some(sp) => sp.shares_zone(pos),
                None => false,
            };
        if perceived {
            cast.add(id.clone(), card.core.name.clone(), true);
        }
    }
    // 说话人自己：当然可以指代自己。
    if let Some((_, card, ..)) = roster.iter().find(|(id, ..)| id == speaker) {
        cast.add(speaker.clone(), card.core.name.clone(), true);
    }
    // 玩家：占位符可以留，裸名字不转录。
    cast.add(user.clone(), persona_name, false);
    cast
}

/// 本回合说话人能指代的人 —— 给测试用的公开入口。
///
/// 生产代码里这个函数由 [`run_chat_multi_char`] 直接调用；测试需要一个
/// 不必跑整场对话就能拿到候选集的入口，所以这里把它暴露出来。名字带
/// `_for_test` 后缀，是因为它是**给外部调用者**的入口，而不是一个
/// 「顺便公开」的内部函数。
pub fn referable_cast_for_test(
    roster: &[(CharacterId, CharacterCard, CharacterPosition, HealthStatus)],
    speaker_pos: Option<&CharacterPosition>,
    speaker: &CharacterId,
    user: &CharacterId,
    persona_name: &str,
) -> ReferableCast {
    referable_cast(false, roster, speaker_pos, speaker, user, persona_name)
}

#[cfg(test)]
mod phase_and_leak_tests {
    use super::*;

    const TOOLS: &[&str] = &["get_own_state", "perceive_nearby"];

    #[test]
    fn a_reply_naming_a_tool_or_echoing_the_prompt_is_a_leak() {
        assert!(leaks_prompt(
            "先读自己的卡，再用 get_own_state 看状态。",
            TOOLS
        ));
        assert!(leaks_prompt("现在请你作为米迦勒，对墨隐做出回应。", TOOLS));
        assert!(!leaks_prompt("（抬起头）这酒……是你酿的", TOOLS));
    }

    #[test]
    fn only_the_leaked_lines_are_dropped() {
        let text = "请根据以下场景开始你的回复：\n（抬起头）是你啊";
        assert_eq!(drop_leaked_paragraphs(text, TOOLS), "（抬起头）是你啊");
        assert_eq!(drop_leaked_paragraphs("调用 get_own_state", TOOLS), "");
    }

    #[test]
    fn error_labels_name_the_rate_limit_and_the_status() {
        let limited = dio_llm::ChatModelError::Rejected {
            status: Some(429),
            message: "HTTP 429".into(),
        };
        assert_eq!(chat_error_label(&limited), "限流（HTTP 429）");
        let down = dio_llm::ChatModelError::Rejected {
            status: Some(503),
            message: "HTTP 503".into(),
        };
        assert_eq!(chat_error_label(&down), "服务端出错（HTTP 503）");
        assert_eq!(
            chat_error_label(&dio_llm::ChatModelError::Transport("x".into())),
            "网络中断或超时"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 开局地图 seed：角色一旦填了位置，那个位置必须已经是地图节点，
    // 否则场景树只能凭空造节点来兜底 —— 那正是在未知场景上站着。
    #[test]
    fn seeding_a_world_places_the_cast_positions_on_the_map() {
        use dio_store::map_path::{resolve_path, MapPath};

        let store = std::env::temp_dir().join(format!(
            "dio-seed-positions-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut repo = store::open(&store).expect("store opens");
        let session = dio_core::session::SessionId::new("story_seed_test");
        dio_core::transcript::TranscriptStore::ensure_session(&mut repo, &session, "世界1")
            .expect("the world is written");

        let positions = vec![
            CharacterPosition::new("终南", "山门", "后山石阶"),
            CharacterPosition::new("终南", "山门", "藏经阁"),
        ];
        seed_the_first_map(&repo, &session, &positions);

        // 界按角色位置里的 realm 名字建；两个角色同界，只建一个。
        let roots: Vec<_> = repo
            .list_map_nodes(session.as_str())
            .unwrap()
            .into_iter()
            .filter(|node| node.parent_id.is_empty())
            .collect();
        assert_eq!(roots.len(), 1, "两个角色都在同一个界里");
        assert_eq!(roots[0].name, "终南");
        assert_eq!(roots[0].layer, 1);

        // 两个角色的 zone/scene 都在地图上，且 resolve_path 判定完整。
        // 只断言「落在地图上的完整路径」，不绑节点 id 的生成方式。
        for position in &positions {
            let path = resolve_path(&repo, session.as_str(), position).unwrap();
            assert!(
                matches!(path, MapPath::Complete { .. }),
                "{} resolves on the map, got {path:?}",
                position
            );
            if let MapPath::Complete {
                realm_id,
                zone_id,
                scene_id,
            } = path
            {
                assert_eq!(realm_id, roots[0].id, "解析到同一个界");
                let nodes = repo.list_map_nodes(session.as_str()).unwrap();
                let name_of = |id: &str| {
                    nodes
                        .iter()
                        .find(|n| n.id == id)
                        .map(|n| n.name.clone())
                        .unwrap_or_default()
                };
                assert_eq!(name_of(&zone_id), position.zone.as_str());
                assert_eq!(name_of(&scene_id), position.scene.as_str());
            }
        }

        let _ = std::fs::remove_file(&store);
    }

    #[test]
    fn seeding_with_unplaced_cast_leaves_an_empty_map() {
        let store = std::env::temp_dir().join(format!(
            "dio-seed-empty-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut repo = store::open(&store).expect("store opens");
        let session = dio_core::session::SessionId::new("story_seed_empty");
        dio_core::transcript::TranscriptStore::ensure_session(&mut repo, &session, "世界1")
            .expect("the world is written");

        seed_the_first_map(&repo, &session, &[CharacterPosition::new("", "", "")]);
        assert!(
            repo.list_map_nodes(session.as_str()).unwrap().is_empty(),
            "no position means no map at all — not even a seeded root"
        );
        let _ = std::fs::remove_file(&store);
    }

    /// 界可以有很多个：两个角色分处仙界与人界，就该长出两个顶层节点。
    #[test]
    fn two_realms_grow_two_roots() {
        let store = std::env::temp_dir().join(format!(
            "dio-seed-realms-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut repo = store::open(&store).expect("store opens");
        let session = dio_core::session::SessionId::new("story_seed_realms");
        dio_core::transcript::TranscriptStore::ensure_session(&mut repo, &session, "三界")
            .expect("the world is written");

        seed_the_first_map(
            &repo,
            &session,
            &[
                CharacterPosition::new("仙界", "瑶池", "蟠桃园"),
                CharacterPosition::new("人界", "长安", "东市"),
            ],
        );

        let mut roots: Vec<String> = repo
            .list_map_nodes(session.as_str())
            .unwrap()
            .into_iter()
            .filter(|node| node.parent_id.is_empty())
            .map(|node| node.name)
            .collect();
        roots.sort();
        assert_eq!(roots, ["人界", "仙界"], "两个界各是一个顶层节点");
        let _ = std::fs::remove_file(&store);
    }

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

    /// 位置写进 `--characters` 的那一格；没有位置就只写 id。
    #[test]
    fn a_placed_character_carries_its_position_in_the_arg() {
        let placed = CharacterPosition::new("冥界", "渡口", "石阶").with_detail("北岸");
        assert_eq!(
            format_character_spec("char_00000002", Some(&placed)),
            "char_00000002@冥界:渡口:石阶:北岸"
        );
        assert_eq!(
            format_character_spec("char_00000002", Some(&CharacterPosition::new("", "", ""))),
            "char_00000002"
        );
        assert_eq!(
            format_character_spec("char_00000002", None),
            "char_00000002"
        );
        assert_eq!(
            MultiCharSpec {
                character_id: CharacterId::new("char_00000002"),
                position: placed,
                health: HealthStatus::Normal,
            }
            .to_arg(),
            "char_00000002@冥界:渡口:石阶:北岸"
        );
    }

    // -----------------------------------------------------------------------
    // ❶ 自我介绍句 + 身份事实段：名字/种族/设定进 handshake 一句，
    //    事实段只装锚点/原则/健康。缺席就不写，不编。
    // -----------------------------------------------------------------------

    #[test]
    fn the_role_identity_line_says_name_id_species_and_identity_once() {
        let state = CharacterState {
            name: Some("苏晚".to_owned()),
            species: Some("人类".to_owned()),
            core_identity: Some("灯塔镇的守夜人，替整座镇子记着每一个夜里发生过的事".to_owned()),
            ..Default::default()
        };
        assert_eq!(
            role_identity_line(&state, "char_00000001").as_deref(),
            Some("从现在起，你的名字是苏晚，id是char_00000001，种族是人类，你的设定是灯塔镇的守夜人，替整座镇子记着每一个夜里发生过的事。")
        );
    }

    #[test]
    fn the_role_identity_line_needs_a_name_and_skips_blank_fields() {
        let mut state = CharacterState::default();
        assert_eq!(role_identity_line(&state, "char_x"), None, "没名字 → 不编");
        state.name = Some("苏晚".to_owned());
        // 种族/设定缺席 —— 句子短一些，但不撒谎。
        assert_eq!(
            role_identity_line(&state, "char_x").as_deref(),
            Some("从现在起，你的名字是苏晚，id是char_x。")
        );
    }

    #[test]
    fn the_identity_section_carries_facts_not_the_introduction() {
        let state = CharacterState {
            name: Some("吟游诗人".to_owned()),
            species: Some("亡魂".to_owned()),
            core_identity: Some("流浪的琴师".to_owned()),
            ..Default::default()
        };
        // 名字/种族/设定都在 handshake 一句里了 —— 只有三样时，事实段为空。
        assert_eq!(identity_summary(&state), None, "介绍不重复第二遍");
    }

    #[test]
    fn the_identity_section_is_absent_when_every_fact_is_absent_or_blank() {
        let mut state = CharacterState::default();
        assert_eq!(identity_summary(&state), None, "全 None → 不给这个段");
        // 卡上的空字段被投影成空白 —— 空白与「没写过」是同一件事，不编。
        state.role_anchors = vec!["  ".to_owned()];
        state.principles = vec![String::new()];
        assert_eq!(identity_summary(&state), None, "全空白 → 不给这个段");
    }

    /// #45 的现场：鬼差的卡里写的是「手里那本翻旧了的簿子」，而它演了一个
    /// 拨弦弹琴的鬼差 —— 因为锚点只出现在 `get_own_state` 的返回里，一个不
    /// 觉得自己有疑问的模型没有理由去查。
    ///
    /// 锚点必须在**每一轮**的提示里，和名字一样。
    #[test]
    fn the_identity_section_says_what_the_character_is_carrying() {
        let mut state = CharacterState {
            name: Some("鬼差".to_owned()),
            species: Some("亡魂".to_owned()),
            core_identity: Some("冥界渡口的当值鬼差。".to_owned()),
            ..Default::default()
        };
        state.role_anchors = vec![
            "渡口石阶上那个不动的人影".to_owned(),
            "手里那本翻旧了的簿子".to_owned(),
            "井水一样冷的声音".to_owned(),
        ];

        let summary = identity_summary(&state).expect("there is a section");
        // 锚点在里面，而且是作为"你身上有的是"陈述的。
        assert!(summary.contains("手里那本翻旧了的簿子"), "{summary}");
        assert!(summary.contains("你身上有的是"), "{summary}");
        // 介绍句不在这里 —— 它在 handshake 一句里。
        assert!(!summary.contains("你叫鬼差"), "{summary}");
    }

    /// 吟游诗人的锚点是「那把旧琴」—— 这才是琴应该出现的地方。
    #[test]
    fn the_anchors_of_two_characters_do_not_mix() {
        let ghost = CharacterState {
            name: Some("鬼差".to_owned()),
            role_anchors: vec!["手里那本翻旧了的簿子".to_owned()],
            ..Default::default()
        };

        let minstrel = CharacterState {
            name: Some("吟游诗人".to_owned()),
            role_anchors: vec!["那把旧琴".to_owned()],
            ..Default::default()
        };

        let ghost_text = identity_summary(&ghost).expect("a section");
        let minstrel_text = identity_summary(&minstrel).expect("a section");

        assert!(ghost_text.contains("簿子"), "{ghost_text}");
        assert!(!ghost_text.contains("琴"), "鬼差手里没有琴: {ghost_text}");
        assert!(minstrel_text.contains("那把旧琴"), "{minstrel_text}");
        assert!(!minstrel_text.contains("簿子"), "{minstrel_text}");
    }

    /// 锚点是唯一的内容时，这一段也要在 —— 一个只有锚点、没有名字的
    /// 角色仍然是"知道自己手里有什么"的角色。
    #[test]
    fn anchors_alone_are_enough_for_the_section() {
        let state = CharacterState {
            role_anchors: vec!["一把旧琴".to_owned()],
            ..Default::default()
        };
        let summary = identity_summary(&state).expect("there is a section");
        assert!(summary.contains("一把旧琴"), "{summary}");
    }

    /// 空白锚点不写 —— 没有事实就没有段，介绍留在 handshake 一句里。
    #[test]
    fn blank_anchors_are_not_written() {
        let state = CharacterState {
            name: Some("鬼差".to_owned()),
            role_anchors: vec!["  ".to_owned(), String::new()],
            ..Default::default()
        };
        assert_eq!(identity_summary(&state), None, "只有空白锚点 → 没有段");
    }

    #[test]
    fn the_identity_section_carries_principles_as_well_as_anchors() {
        let state = CharacterState {
            core_identity: Some("在冥界渡口弹琴的亡魂。".to_owned()),
            principles: vec!["不替人写曲子".to_owned()],
            ..Default::default()
        };
        assert_eq!(
            identity_summary(&state).as_deref(),
            Some("你做事的原则：不替人写曲子。"),
            "设定在 handshake 一句里；事实段装原则"
        );
    }

    /// 一个最小的渲染结果：handshake、状态段、当前用户输入 —— 与
    /// Composer 实际给出的段名一致。
    fn rendered_prompt_fixture() -> dio_core::render::RenderedInput {
        dio_core::render::RenderedInput {
            segments: vec![
                dio_core::render::RenderedSegment {
                    label: "system.handshake_protocol".into(),
                    text: "这是一场角色扮演对话。运行时替你保存状态与记忆，你负责演。从现在起，你就是那个人。下面给出你的设定、此刻的状态和想起来的记忆；要读更多、要记下新的，办法在下面那份工具清单里。"
                        .to_owned(),
                    speaker: None,
                },
                dio_core::render::RenderedSegment {
                    label: "character.character_state".into(),
                    text: "Health: 正常".to_owned(),
                    speaker: None,
                },
                dio_core::render::RenderedSegment {
                    label: dio_llm::chat::CURRENT_USER_INPUT_LABEL.into(),
                    text: "你好".to_owned(),
                    speaker: None,
                },
            ],
        }
    }

    /// ❶+❷：身份段插在状态段之前（slot 60 的位置），handshake 被真名替换。
    #[test]
    fn inject_role_identity_puts_the_section_before_the_state_and_names_the_speaker() {
        let mut rendered = rendered_prompt_fixture();
        let mut state = CharacterState {
            name: Some("吟游诗人".to_owned()),
            species: Some("亡魂".to_owned()),
            core_identity: Some("在冥界渡口弹琴。".to_owned()),
            ..Default::default()
        };

        state.role_anchors = vec!["那把旧琴".to_owned()];
        inject_role_identity(&mut rendered, Some(&state), "char_00000001");

        let handshake = rendered
            .segments
            .iter()
            .find(|s| s.label == "system.handshake_protocol")
            .expect("handshake 在提示里");
        //  核对三件事：marker 没了、合并介绍句在了、品牌前缀没了。
        assert!(!handshake.text.contains("你就是那个人"));
        assert!(handshake.text.contains(
            "从现在起，你的名字是吟游诗人，id是char_00000001，种族是亡魂，你的设定是在冥界渡口弹琴。"
        ));
        assert!(!handshake.text.contains("Diorama："), "品牌前缀已删");

        //  事实段（锚点）插在状态段之前。
        let labels: Vec<&str> = rendered.segments.iter().map(|s| s.label.as_str()).collect();
        let core_at = labels
            .iter()
            .position(|l| *l == IDENTITY_SEGMENT_LABEL)
            .expect("事实段在提示里");
        let state_at = labels
            .iter()
            .position(|l| *l == "character.character_state")
            .expect("状态段在提示里");
        assert!(core_at < state_at, "事实段排在状态段之前：{labels:?}");
        assert_eq!(rendered.segments[core_at].text, "你身上有的是：那把旧琴。");
    }

    /// 状态读不到（角色未绑定）就整个跳过 —— 不编一个身份。
    #[test]
    fn inject_role_identity_writes_nothing_when_the_state_is_unreadable() {
        let mut rendered = rendered_prompt_fixture();

        inject_role_identity(&mut rendered, None, "char_00000001");

        let labels: Vec<&str> = rendered.segments.iter().map(|s| s.label.as_str()).collect();
        assert!(
            !labels.contains(&IDENTITY_SEGMENT_LABEL),
            "读不到状态就不给身份段：{labels:?}"
        );
        let handshake = rendered
            .segments
            .iter()
            .find(|s| s.label == "system.handshake_protocol")
            .expect("handshake 在提示里");
        assert!(
            handshake.text.contains("你就是那个人"),
            "名字缺席时保持原文，不编一个：{}",
            handshake.text
        );
    }

    // -----------------------------------------------------------------------
    // ❹ 当前用户输入带着说话人 —— 前缀形状与历史用户句统一
    // -----------------------------------------------------------------------

    #[test]
    fn the_current_user_input_carries_the_speaker_that_writes_its_prefix() {
        let mut rendered = rendered_prompt_fixture();
        let user = CharacterId::new("user_00000002");

        apply_user_speaker_to_current_input(&mut rendered, &user);

        let input = rendered
            .segments
            .iter()
            .find(|s| s.label == dio_llm::chat::CURRENT_USER_INPUT_LABEL)
            .expect("当前用户输入在提示里");
        assert_eq!(
            input.speaker,
            Some(TurnSpeaker::User { id: user }),
            "说话人在场，后端才会渲染 {{id:名字}}： 前缀"
        );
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
    fn an_absent_window_flag_is_not_the_same_as_the_default_value() {
        // The flag and the setting are two different answers, and collapsing
        // them here is how a stored preference gets silently ignored: `--window
        // 20` must stay distinguishable from no flag at all, because only the
        // second one may fall back to `Settings::history_window`.
        let parsed = ChatArgs::parse(&ok_args()).expect("parses");
        assert_eq!(parsed.window, None, "no flag, so the setting decides");
        assert_eq!(
            crate::Settings::default().history_window,
            DEFAULT_WINDOW_TURNS,
            "and the setting's default is the documented number"
        );
    }

    #[test]
    fn a_zero_window_is_allowed_because_it_is_a_real_choice() {
        let mut args = ok_args();
        args.push("--window".to_owned());
        args.push("0".to_owned());
        assert_eq!(ChatArgs::parse(&args).expect("parses").window, Some(0));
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
        //  The arm that keeps the confirmation from being a trap. If the key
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
        //  Why every scripted test and every pipe in the tree is unaffected by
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

    // -----------------------------------------------------------------------
    //  候选池：判的是「用户那句话说出时」，不是「此刻」。
    // -----------------------------------------------------------------------

    fn a_user_line(seq: u64, scene: &str) -> dio_core::transcript::TurnRecord {
        dio_core::transcript::TurnRecord {
            id: TurnId::new(format!("T-{seq}")),
            session: SessionId::new("story_00000001"),
            speaker: CharacterId::new("user_00000001"),
            kind: SourceType::UserMessage,
            body: "你刚才在吗？".to_owned(),
            attempt: None,
            seq,
            created_at: None,
            superseded_by: String::new(),
            tool_calls: Vec::new(),
            scene_id: scene.to_owned(),
            user_round: 1,
            actor_round: 1,
        }
    }

    /// 离开又回来的人：此刻在石阶上，但用户说那句话时它在岸边。
    /// 旧的 `hears_now` 只看「此刻」，会把它叫起来回答一句它没听见的话。
    #[test]
    fn a_character_that_left_and_came_back_did_not_hear_the_line_said_while_away() {
        let character = CharacterId::new("char_00000002");
        let record = a_user_line(10, "冥界/渡口/石阶");
        let trail = dio_core::memory::SceneTrail::new(
            vec![
                (2, "冥界/渡口/石阶".to_owned(), true),
                (8, "冥界/渡口/岸边".to_owned(), true),
                // 第 12 条时才回到石阶 —— 用户那句话在第 10 条。
                (12, "冥界/渡口/石阶".to_owned(), true),
            ],
            "",
        );

        assert!(
            !heard_when_user_spoke(false, &character, Some(&record), Some(&trail), None, None),
            "此刻在场不等于那句话说出时在场"
        );
    }

    /// 反过来：那句话说出时在场，之后走开也不影响它听见了。
    #[test]
    fn a_character_present_when_the_line_was_said_still_hears_it_after_leaving() {
        let character = CharacterId::new("char_00000002");
        let record = a_user_line(10, "冥界/渡口/石阶");
        let trail = dio_core::memory::SceneTrail::new(
            vec![
                (2, "冥界/渡口/石阶".to_owned(), true),
                (12, "冥界/渡口/岸边".to_owned(), true),
            ],
            "",
        );

        assert!(
            heard_when_user_spoke(false, &character, Some(&record), Some(&trail), None, None),
            "听见了就是听见了，后来的移动不能改写这一点"
        );
    }

    /// 没有用户那条消息、或没有轨迹：退回旧判据，不整池清空。
    #[test]
    fn a_missing_user_line_or_trail_falls_back_to_the_hear_now_rule() {
        let character = CharacterId::new("char_00000002");
        let here = CharacterPosition::new("冥界", "渡口", "石阶");
        let record = a_user_line(10, "冥界/渡口/石阶");

        assert!(
            heard_when_user_spoke(false, &character, None, None, Some(&here), Some(&here)),
            "找不到用户那条消息 → 旧判据说此刻听得见"
        );
        assert!(
            heard_when_user_spoke(
                false,
                &character,
                Some(&record),
                None,
                Some(&here),
                Some(&here)
            ),
            "没有轨迹 → 旧判据说此刻听得见"
        );
        let elsewhere = CharacterPosition::new("冥界", "渡口", "岸边");
        assert!(
            !heard_when_user_spoke(false, &character, None, None, Some(&here), Some(&elsewhere)),
            "旧判据仍然区分两个场景"
        );
    }

    /// owner 2026-12-08：用户说那句话时米迦勒在别处，之后才来到同一场景。
    /// 重发 / 改写 / 接着说重答的是那句旧话，按此刻判 —— 米迦勒能接；新说的话
    /// 仍按说出时判，它听不见。
    #[test]
    fn a_redone_line_is_heard_by_whoever_is_present_now() {
        let character = CharacterId::new("char_00000001");
        let house = CharacterPosition::new("人间", "荒野", "荒废古宅");
        let record = a_user_line(3, "人间/荒野/荒废古宅");
        // 移动记在第 3 条之后：那句话说出时它还不在古宅。
        let trail = dio_core::memory::SceneTrail::new(
            vec![
                (1, "天界/云海/圣殿".to_owned(), true),
                (3, "人间/荒野/荒废古宅".to_owned(), true),
            ],
            "人间/荒野/荒废古宅",
        );

        assert!(
            !can_answer_line(
                false,
                false,
                &character,
                Some(&record),
                Some(&trail),
                Some(&house),
                Some(&house)
            ),
            "新说的话：说出时不在场就没听见"
        );
        assert!(
            can_answer_line(
                false,
                true,
                &character,
                Some(&record),
                Some(&trail),
                Some(&house),
                Some(&house)
            ),
            "重答旧话：此刻同场就能接"
        );
        let elsewhere = CharacterPosition::new("天界", "云海", "圣殿");
        assert!(
            !can_answer_line(
                false,
                true,
                &character,
                Some(&record),
                Some(&trail),
                Some(&house),
                Some(&elsewhere)
            ),
            "重答旧话：此刻不在场的人照样接不了"
        );
        // 缺口不算缺席（owner 2026-12-08 复盘）：stub 会话里角色没有位置
        // 记录，(Some, None) 落进 hears_now 的 `_ => false` 把池子清空，
        // 重答全部死在「此刻没有可回应的角色」。任一侧没写过位置按「一屋」
        // 放行 —— 重答总得有人接。
        assert!(
            can_answer_line(
                false,
                true,
                &character,
                Some(&record),
                Some(&trail),
                Some(&house),
                None
            ),
            "重答旧话：角色没有位置记录就按「一屋」放行"
        );
        // 空落点也不算缺席：无地图会话把位置写成 `Some("")`，shares_scene
        // 判「未落点不同场」，同样把池子清空。
        let blank = CharacterPosition::new("", "", "");
        assert!(
            can_answer_line(
                false,
                true,
                &character,
                Some(&record),
                Some(&trail),
                Some(&blank),
                Some(&blank)
            ),
            "重答旧话：两侧都是空落点（无地图会话）照样一屋"
        );
    }

    /// 地图完全为空（一屋）：站位列里写着地图之外的地点也不隔人。
    ///
    /// 复现：玩家没落位，角色被状态结算挪到了「人间/长安/酒馆」—— 地图上没有
    /// 这个地方。修之前新说的话判成 `Unknown`（一侧落位一侧没有），重答判成
    /// 不同场，两条路都把它挤出候选池：「此刻没有可回应的角色」。
    #[test]
    fn an_empty_map_lets_everyone_answer_whatever_the_position_columns_say() {
        let character = CharacterId::new("char_00000002");
        let record = a_user_line(5, "");
        let off_map = CharacterPosition::new("人间", "长安", "酒馆");
        let player = CharacterPosition::new("", "", "");
        let trail =
            || dio_core::memory::SceneTrail::new(vec![(1, "人间/长安/酒馆".to_owned(), true)], "");

        //  修之前的规则（不标一屋）：两条路都听不见。
        assert!(!can_answer_line(
            false,
            false,
            &character,
            Some(&record),
            Some(&trail()),
            Some(&player),
            Some(&off_map)
        ));
        let elsewhere = CharacterPosition::new("人间", "洛阳", "客栈");
        assert!(!can_answer_line(
            false,
            true,
            &character,
            Some(&record),
            Some(&trail()),
            Some(&elsewhere),
            Some(&off_map)
        ));

        //  一屋：新说的话、重答、兜底，三条路都放行。
        let one_room_trail = trail().with_one_room(true);
        assert!(can_answer_line(
            true,
            false,
            &character,
            Some(&record),
            Some(&one_room_trail),
            Some(&player),
            Some(&off_map)
        ));
        assert!(can_answer_line(
            true,
            true,
            &character,
            Some(&record),
            Some(&one_room_trail),
            Some(&elsewhere),
            Some(&off_map)
        ));
        assert!(heard_when_user_spoke(
            true,
            &character,
            None,
            None,
            Some(&elsewhere),
            Some(&off_map)
        ));
    }

    /// 一屋不绕过心声：整句心声只有寄宿者「听见」—— 轨迹带着的私密闸照旧。
    #[test]
    fn an_empty_map_does_not_open_the_inner_voice() {
        use dio_core::memory::privacy::{PrivacyRow, TurnPrivacy};
        let character = CharacterId::new("char_00000002");
        let record = a_user_line(5, "");
        let privacy = TurnPrivacy::new([(
            record.id.as_str().to_owned(),
            PrivacyRow {
                audience: Some(vec![CharacterId::new("char_00000009")]),
                inner_readers: Vec::new(),
            },
        )]);
        let trail = dio_core::memory::SceneTrail::new(vec![], "")
            .with_privacy(privacy)
            .with_one_room(true);
        assert!(!can_answer_line(
            true,
            false,
            &character,
            Some(&record),
            Some(&trail),
            None,
            None
        ));
    }

    /// 一屋里名册上的人都可指代：空站位不再把 `{{id:名字}}` 降级。
    #[test]
    fn an_empty_map_makes_the_whole_roster_referable() {
        let speaker = CharacterId::new("char_00000002");
        let other = CharacterId::new("char_00000003");
        let card: CharacterCard = serde_json::from_value(serde_json::json!({
            "schema_version": "v0",
            "character_id": "char_00000003",
            "core": {
                "name": "药师",
                "species": "人类",
                "core_identity": "游方药师",
                "core_personality": ["沉静"],
                "core_principles": ["不伤人"],
                "role_anchors": ["药师"]
            }
        }))
        .unwrap();
        let nowhere = CharacterPosition::new("", "", "");
        let roster = vec![(other.clone(), card, nowhere.clone(), HealthStatus::Normal)];
        let user = CharacterId::new("user_00000001");
        let walled = referable_cast(false, &roster, Some(&nowhere), &speaker, &user, "旅人");
        let open = referable_cast(true, &roster, Some(&nowhere), &speaker, &user, "旅人");
        assert!(!walled.contains(&other), "原规则：空站位够不着任何人");
        assert!(open.contains(&other), "一屋：名册上的人都够得着");
    }

    /// 系统提示只属于「池子空且没人说话」这一种沉默。
    #[test]
    fn the_no_reply_notice_is_only_for_an_empty_pool_with_no_speaker() {
        let mut settings = Settings::default();
        let default = settings.no_reply_notice.clone();
        assert_eq!(
            no_reply_notice(&settings, true, false),
            Some(default.as_str()),
            "空池 + 没人说话 → 显示默认那句"
        );
        assert_eq!(
            no_reply_notice(&settings, true, true),
            None,
            "有人说过话就不是「没有回应」"
        );
        assert_eq!(
            no_reply_notice(&settings, false, false),
            None,
            "模型报错 / 衰减 / 正常结束不走这条提示"
        );

        settings.no_reply_notice = String::new();
        assert_eq!(
            no_reply_notice(&settings, true, false),
            None,
            "空串 = 不显示"
        );
        settings.no_reply_notice = "   ".to_owned();
        assert_eq!(
            no_reply_notice(&settings, true, false),
            None,
            "只有空白也等于不显示"
        );
    }

    // -----------------------------------------------------------------------
    //  去掉「本轮正在回答的用户话」：按行，不按位置（@ 远程的坑）。
    // -----------------------------------------------------------------------

    fn a_conversation_turn(speaker: &str, text: &str) -> dio_core::scope::ConversationTurn {
        let id = CharacterId::new(speaker);
        let speaker = if speaker.starts_with("user_") {
            dio_core::scope::TurnSpeaker::User { id }
        } else {
            dio_core::scope::TurnSpeaker::Character { id }
        };
        dio_core::scope::ConversationTurn {
            speaker,
            text: text.to_owned(),
            scene: String::new(),
            scene_opened_by: String::new(),
            cluster_id: String::new(),
        }
    }

    /// 常规情形：用户话是窗口最后一条，按 id 去掉它，历史保持原样。
    #[test]
    fn the_answering_user_line_is_dropped_from_the_window() {
        let turns = vec![
            a_conversation_turn("user_00000001", "一"),
            a_conversation_turn("char_00000002", "二"),
            a_conversation_turn("user_00000001", "三"),
        ];
        let visible = vec![
            a_user_line(1, "城/钟楼/夜"),
            a_user_line(2, "城/钟楼/夜"),
            a_user_line(3, "城/钟楼/夜"),
        ];
        let out = without_answering_turn(&turns, &visible, Some(&visible[2].id));
        assert_eq!(
            out.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(),
            vec!["一", "二"],
            "正在回答的那条去掉，其余不动"
        );
    }

    /// `@` 远程的坑（story11）：正在回答的用户话对观察者不可见（不同场景），
    /// 窗口的最后一条是角色**自己的上一句**。按位置砍最后一条会把它吃掉；
    /// 按 id 去掉则什么都不该少。
    #[test]
    fn a_window_that_never_held_the_answering_line_is_left_whole() {
        let turns = vec![a_conversation_turn("char_00000003", "酒馆这边没事")];
        let visible = vec![a_user_line(4, "城/酒馆/夜")];
        let answering = TurnId::new("T-5"); // 用户那条说在钟楼，不在 visible 里
        let out = without_answering_turn(&turns, &visible, Some(&answering));
        assert_eq!(
            out.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(),
            vec!["酒馆这边没事"],
            "自己的上一句不能被当成用户话砍掉"
        );
    }

    /// 每轮开口前把库里的状态读回 kernel（契约 §五：删除撤回、设置页手改只写库）。
    ///
    /// 两半都要钉住：库被别处改过时 kernel 跟上；库与 kernel 一致时（正常的
    /// 每一轮）读回什么都不动，导演的轮换名单也不变。
    #[test]
    fn resync_reads_back_what_only_the_store_changed_and_leaves_a_normal_round_alone() {
        let store = std::env::temp_dir().join(format!(
            "dio-resync-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut repo = store::open(&store).expect("store opens");
        let session = SessionId::new("story_resync_test");
        dio_core::transcript::TranscriptStore::ensure_session(&mut repo, &session, "世界1")
            .expect("the world is written");

        let a = CharacterId::new("char_0000RSA1");
        let b = CharacterId::new("char_0000RSB2");
        let hall = CharacterPosition::new("城", "钟楼", "大厅");
        let mut ids = SequentialIds::new();
        let mut kernel = SessionKernel::new(session.as_str(), &mut ids);
        kernel.start().unwrap();
        for id in [&a, &b] {
            kernel
                .bind_character(id.clone(), LifecycleMode::Manual, hall.clone())
                .unwrap();
            repo.save_character_state(&session, id, Some(&hall), Some(HealthStatus::Normal))
                .unwrap();
        }
        kernel.set_emotional_state(&a, "平静").unwrap();
        repo.save_emotional_state(&session, &a, "平静").unwrap();
        kernel.set_relationship(&a, &b, "老朋友").unwrap();
        repo.save_relationship(&session, &a, &b, "老朋友").unwrap();
        let mut director = MultiCharDirector::new(vec![a.clone(), b.clone()]);

        //  正常的一轮：库与 kernel 一致，读回什么都不动。
        let before = format!("{director:?}");
        resync_kernel_from_store(&repo, &session, &mut kernel, &mut director);
        assert_eq!(kernel.health(&a).unwrap(), HealthStatus::Normal);
        assert_eq!(kernel.position(&a).unwrap(), hall);
        assert_eq!(
            kernel.binding(&a).unwrap().emotional_state.as_deref(),
            Some("平静")
        );
        assert_eq!(kernel.binding(&a).unwrap().relationships.len(), 1);
        assert_eq!(format!("{director:?}"), before, "一致时导演不变");

        //  库被别处改了（撤回 / 手改）：健康、位置、心情、关系都读回来。
        let cellar = CharacterPosition::new("城", "钟楼", "地窖");
        repo.save_character_state(&session, &a, Some(&cellar), Some(HealthStatus::Sleeping))
            .unwrap();
        repo.save_emotional_state(&session, &a, "警惕").unwrap();
        repo.delete_relationship(&session, &a, &b).unwrap();
        resync_kernel_from_store(&repo, &session, &mut kernel, &mut director);
        assert_eq!(kernel.health(&a).unwrap(), HealthStatus::Sleeping);
        assert_eq!(kernel.position(&a).unwrap(), cellar);
        assert_eq!(
            kernel.binding(&a).unwrap().emotional_state.as_deref(),
            Some("警惕")
        );
        assert!(
            kernel.binding(&a).unwrap().relationships.is_empty(),
            "库里没有的关系从 kernel 去掉"
        );
        assert_ne!(format!("{director:?}"), before, "睡着的角色退出轮换");
        //  b 没被改过，原样。
        assert_eq!(kernel.health(&b).unwrap(), HealthStatus::Normal);
        assert_eq!(kernel.position(&b).unwrap(), hall);

        //  醒来：回到轮换。
        repo.save_character_state(&session, &a, None, Some(HealthStatus::Normal))
            .unwrap();
        resync_kernel_from_store(&repo, &session, &mut kernel, &mut director);
        assert_eq!(kernel.health(&a).unwrap(), HealthStatus::Normal);
        assert!(format!("{director:?}").contains("char_0000RSA1"));

        let _ = std::fs::remove_file(&store);
    }
}
