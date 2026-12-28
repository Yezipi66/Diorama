//! Letting a character record its own memory, and refusing the ones that are
//! not memory (M1's payload, M3's repairs, M4's refusals).
//!
//! # Why the character writes at all
//!
//! Until this module the only writer of a long-term memory was the write LLM,
//! reading a transcript after the fact. That path is a *backstop*, not a
//! narrator: it sees a segment of turns and is asked what was worth keeping,
//! so what it keeps is what reads well in retrospect. A character that was
//! there cannot get the emphasis wrong, because it is writing from inside the
//! moment rather than summarising it afterwards.
//!
//! But the same door lets three specific failures through, and each is
//! handled by a different mechanism, which is why the two verdicts below are
//! not interchangeable:
//!
//! * **Mechanical faults** — a truncated JSON object, a field written in an
//!   unexpected order, a doubled space, a single-quoted string. The model
//!   meant the right thing and mangled the container. Throwing that away
//!   teaches the model the tool is unreliable and it will try again exactly
//!   the same way, so [`salvage_call`] repairs the container and executes it.
//!   See [`AuditOutcome::Repaired`].
//! * **Substantive faults** — 「今天发生了很多事」, 「他是个勇敢的人」,
//!   「我很感动」. The container is perfect and the *content* is not memory:
//!   no subject, or a judgement where an event belongs, or a feeling with no
//!   event attached. Repairing these is impossible because there is nothing
//!   there to recover — the model has to decide what actually happened, which
//!   is the one thing only the model can do. So they go back as a refusal that
//!   says which of the three is missing. See [`AuditOutcome::Refused`].
//!
//! # The body carries ids, because "who did it" is the least forgiving part
//!
//! A memory body names its actors by [`CharacterId`], never by name. Names
//! repeat — the roster may hold two characters called 阿宁 — and they change,
//! through the global card chain, with nothing in the store updated. A body that
//! said 「那个背弓的人」 is therefore ambiguous across two characters' worth of
//! retrieval and silently wrong after a rename. The id has exactly one
//! referent for the life of the story.
//!
//! The cost is that the stored text is no longer something a human wants to
//! read, which is what [`crate::display::for_user`] is for. That is a
//! **display** concern and is deliberately not applied here: the model reads
//! these bodies through `recall_memories`, and a global substitution would
//! quietly strip the ids out of the side of the system that depends on them.

use std::fmt;

use dio_core::memory::CharacterMemoryScope;
use dio_core::session::{CharacterId, SessionId};

/// How long one field of a self-write may be, in `char`s.
///
/// A size cap and not a count of fields, for the reason
/// [`crate::chat_tools::EMOTIONAL_STATE_MAX_CHARS`] gives: the model handed one
/// of these tools a whole paragraph and a length cap is the only backstop that
/// catches a run-on with no punctuation in it. The cap is loose on purpose —
/// this is a *state*, not a mood, so 120 characters leaves room for a real
/// event with a subject, an action and an outcome in it.
pub const SELF_WRITE_FIELD_MAX_CHARS: usize = 120;

/// The most of one field that survives a trim.
const MIN_FIELD_CHARS: usize = 2;

/// A self-write as the model handed it over, before any gate has run.
///
/// Field order is irrelevant and is *structurally* so: every reader looks a
/// field up by name. That is what makes 「字段顺序不对」 a non-event here rather
/// than a repair — there is no order to get wrong.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RawSelfWrite {
    /// Who the character is writing about. Required.
    pub actor_id: String,
    /// What that character did. Required.
    pub action: String,
    /// What could be observed as a result. Required.
    pub outcome: String,
}

impl RawSelfWrite {
    /// Read the three fields out of a parsed argument object.
    ///
    /// Anything absent or not a string arrives empty, and emptiness is a
    /// refusal ([`AuditOutcome::Refused`]) rather than a default: inventing a
    /// placeholder actor would put `char_00000000` into a permanent memory.
    pub fn from_args(args: &serde_json::Map<String, serde_json::Value>) -> Self {
        let field = |key: &str| {
            args.get(key)
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        Self {
            actor_id: field("actor_id"),
            action: field("action"),
            outcome: field("outcome"),
        }
    }
}

/// A validated self-write, with its storage form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfWrite {
    /// Whose memory this becomes. Always the calling character.
    pub owner: CharacterId,
    /// The storage body: `char_… {action}，{outcome}`.
    pub body: String,
}

/// Why a self-write was sent back rather than repaired or stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// No usable actor, or an actor that is not in this session.
    NoSubject,
    /// The action field carries no event.
    NoBehaviour,
    /// The outcome field names nothing that could have been seen.
    NoObservableResult,
    /// The action field is a judgement about a person rather than something
    /// that happened to them.
    SubjectiveEvaluation,
    /// The action field is a feeling with no event attached.
    BareAffect,
    /// The action field is a placeholder for an event nobody wrote down.
    Vague,
}

/// What the gate decided about one self-write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditOutcome {
    /// Conformant as written.
    Accepted(SelfWrite),
    /// Conformant after a **mechanical** repair; the repair is named.
    ///
    /// The body is the same fact the model meant, and the note says what was
    /// fixed so a reader can tell a repaired write from a clean one.
    Repaired {
        /// The write, ready to store.
        write: SelfWrite,
        /// What was mechanically corrected.
        note: Repair,
    },
    /// Substantively not memory. Sent back for the model to rewrite.
    Refused {
        /// Which of the three required parts is missing or wrong.
        reason: Refusal,
        /// Bilingual-ready: the text the *model* reads, so it has to be able
        /// to act on it. Never shown to a user.
        message: String,
    },
}

/// A mechanical defect that was corrected, as opposed to a content decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repair {
    /// The JSON object was never closed.
    UnclosedObject,
    /// An element or key ended with a comma.
    TrailingComma,
    /// A string was written with `'` instead of `"`.
    SingleQuotes,
    /// Runs of whitespace where one space belongs.
    Whitespace,
}

/// The tool a character calls to record one of its own memories.
///
/// The name lives here rather than as a bare literal in three places — the
/// spec, the dispatcher and the protocol scrubber — because the scrubber treats
/// an unrecognised name as *speech*, and a typo in one of the three would put
/// protocol back into the transcript while every test still passed.
pub const WRITE_OWN_MEMORY: &str = "write_own_memory";

impl Repair {
    /// The note shown alongside a repaired write, so a reader can tell a
    /// write the model produced cleanly from one that needed a hand.
    ///
    /// Bilingual-ready: this is read by the **model**, which has to be able
    /// to act on it. It is never shown to a user — the user sees a line from
    /// [`crate::voice`], not a report about the container.
    pub fn note(self) -> &'static str {
        match self {
            Repair::UnclosedObject => "未闭合的 JSON 对象已补齐 / unclosed JSON object closed",
            Repair::TrailingComma => "多余的逗号已去掉 / stray trailing comma removed",
            Repair::SingleQuotes => "单引号已改为双引号 / single quotes normalized",
            Repair::Whitespace => "多余空格已压缩 / repeated whitespace collapsed",
        }
    }
}

/// A word that names a feeling and nothing else.
///
/// The list is short on purpose. It exists to catch 「我很感动」, which is
/// the observed shape: a mood with the event stripped out of it. A long list
/// would start refusing real memories, because a memory is *allowed* to name a
/// feeling as long as it also names what happened — and the length rule below
/// already refuses the one-word version on its own.
const BARE_AFFECT: &[&str] = &[
    "感动",
    "开心",
    "高兴",
    "难过",
    "伤心",
    "害怕",
    "恐惧",
    "生气",
    "愤怒",
    "恼火",
    "紧张",
    "兴奋",
    "激动",
    "悲伤",
    "失望",
    "委屈",
    "后悔",
    "感激",
    "安心",
    "烦躁",
    "郁闷",
    "痛苦",
    "开心极了",
    "难过极了",
];

/// A phrase standing in for an event nobody wrote down.
///
/// 「今天发生了很多事」 is the observed example. It is not vague by accident —
/// it is what a model writes when it has noticed that *something* happened and
/// has not decided what, and it is worse than useless in a memory store: it
/// matches every lexical query in the scene, so it surfaces in every recall
/// and contributes nothing.
const VAGUE_PHRASES: &[&str] = &[
    "发生了很多事",
    "发生了不少事",
    "发生了很多",
    "发生了不少",
    "发生了一些事",
    "一切如常",
    "无事发生",
    "诸如此类",
    "等等",
    "很多事",
];

/// Bilingual-ready: one refusal text per [`Refusal`].
///
/// A model that is told only 「不合格」 will produce the same sentence again;
/// each message names the missing part and shows a body that has it, because
/// the failure is a missing part and not a wrong tone.
fn refusal_message(reason: Refusal) -> String {
    match reason {
        Refusal::NoSubject => {
            "actor_id 必须是你确实认识、且此刻在这个场景里的角色 ID（如 char_00000102）：\
             记忆要写清「谁做的」，重名或改过名的角色只能靠 ID 区分。 \
             actor_id must be the id of a character you actually witnessed: a memory has to \
             say who did it, and a name cannot say it twice."
                .into()
        }
        Refusal::NoBehaviour => "action 写的是发生了什么，不是性格或评价：\
             写「char_00000102 挡下了一箭」这样有动作的句子。 \
             action must be something somebody did, not how they are: \
             \"char_00000102 caught the arrow\", not \"char_00000102 is brave\"."
            .into(),
        Refusal::NoObservableResult => "outcome 写一个能被看见或听见的结果（箭擦着肩膀钉进木柱），\
             不能只写情绪。 \
             outcome must be something that could have been seen or heard, not a feeling."
            .into(),
        Refusal::SubjectiveEvaluation => {
            "action 是一句对人的评价，不是一件事；评价不入记忆，请改写成他做了什么。 \
             action judged a person instead of recording an event — \
             rewrite it as something they did."
                .into()
        }
        Refusal::BareAffect => "action 只有一个情绪，没有事件；请写清楚当时发生了什么。 \
             action was a feeling with no event attached — write what happened."
            .into(),
        Refusal::Vague => {
            "action 太笼统（「今天发生了很多事」），这种句子每次召回都会命中却什么都不贡献；\
             请写具体是哪一个人、做了什么、结果如何。 \
             action was too vague to be worth storing: say who did what, and what came of it."
                .into()
        }
    }
}

/// Run the gate over one self-write.
///
/// `known` is the set of character ids that actually exist in this session; a
/// body naming anybody else is refused rather than stored, because an id that
/// resolves to nothing is a memory about a person who was never there.
///
/// Order is deliberate and is the order the messages are written in: subject,
/// then behaviour, then result. A memory missing two of them is told about
/// the first, because fixing that one is the step that changes what the model
/// writes next.
pub fn audit(
    raw: &RawSelfWrite,
    owner: &CharacterId,
    known: &dyn Fn(&str) -> bool,
) -> AuditOutcome {
    let actor_id = normalize_id(&raw.actor_id);
    let action = normalize_text(&raw.action);
    let outcome = normalize_text(&raw.outcome);

    let refuse = |reason: Refusal| AuditOutcome::Refused {
        reason,
        message: refusal_message(reason),
    };

    if actor_id.is_empty() || !known(&actor_id) {
        return refuse(Refusal::NoSubject);
    }
    if too_short(&action) {
        return refuse(Refusal::NoBehaviour);
    }
    if is_subjective_evaluation(&action) {
        return refuse(Refusal::SubjectiveEvaluation);
    }
    if is_bare_affect(&action) {
        return refuse(Refusal::BareAffect);
    }
    if is_vague(&action) {
        return refuse(Refusal::Vague);
    }
    if too_short(&outcome) {
        return refuse(Refusal::NoObservableResult);
    }

    let write = SelfWrite {
        owner: owner.clone(),
        body: format!("{actor_id} {action}，{outcome}"),
    };
    // Whitespace collapse is reported as a repair rather than done silently,
    // so a reader can tell a body the model wrote cleanly from one it did not.
    if write.body != raw_unnormalized(raw) {
        return AuditOutcome::Repaired {
            write,
            note: Repair::Whitespace,
        };
    }
    AuditOutcome::Accepted(write)
}

/// Why a body cannot be stored.
///
/// A separate enum from [`Refusal`] rather than another variant on it:
/// these are failures of *shape*, and which of them came back is how a
/// caller tells the two apart — a refusal is about what the body says, this
/// is about whether it can be read at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyRefusal {
    /// A placeholder in the old spelling, `{{char:ID}}`.
    ///
    /// Its own case because the fix is known and different from every other
    /// one: the id and the name are both still in the body, they are just
    /// in the wrong order and the wrong shape.
    LegacySpelling {
        /// Byte offset of the opening `{{`.
        at: usize,
    },
    /// A placeholder the reader cannot make sense of at all.
    ///
    /// An id that is not a legal identity, a reference with no `:` in it, an
    /// unclosed `{{`, a second `{{` before the first closed, or a name with
    /// nothing in it.
    Malformed {
        /// Byte offset of the opening `{{`.
        at: usize,
    },
}

impl fmt::Display for BodyRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LegacySpelling { at } => write!(
                f,
                "the old `{{{{char:ID}}}}` spelling at byte {at} is not read any more; \
                 write `{{{{ID:名字}}}}` — the id first, the name beside it"
            ),
            Self::Malformed { at } => write!(
                f,
                "the placeholder at byte {at} cannot be read; write `{{{{ID:名字}}}}` — \
                 the id first, the name beside it"
            ),
        }
    }
}

impl std::error::Error for BodyRefusal {}

/// The gate every body passes before it lands in the store.
///
/// # Why a body is scanned at all
///
/// A body is written once and read many times, and the reader has exactly
/// one grammar: `{{id:名字}}`. A body in the old spelling **cannot be read
/// at all** — the reader refuses it, and the refusal drops the whole memory
/// from the model's half rather than handing it over with its braces.
///
/// So a body that lands unreadable is a body that is stored and never seen:
/// the write reports success, the count goes up, and the model never learns
/// the fact happened. That is silent data loss, and it is why the check
/// belongs at the **write** gate — the author is still present to be told.
///
/// # Why this is the same scanner the reader uses
///
/// [`dio_core::placeholder::scan`] is the reader's own parser, and the
/// extraction path already gates on it (`dio_llm::extract`). Reusing it here
/// means the two can never disagree about what a legal body is: a shape
/// this gate accepts is a shape the reader will read.
///
/// A body with **no** placeholder at all passes. The self-write names its
/// actor by bare id — `char_00000102 替我挡下了一箭` — and that is prose,
/// not a reference: there is nothing for the reader to misread.
pub fn check_body(body: &str) -> Result<(), BodyRefusal> {
    use dio_core::placeholder::{scan, PlaceholderError};

    match scan(body) {
        Ok(_) => Ok(()),
        Err(PlaceholderError::LegacySpelling { at, .. }) => Err(BodyRefusal::LegacySpelling { at }),
        Err(e) => Err(BodyRefusal::Malformed {
            at: error_offset(&e),
        }),
    }
}

/// The byte offset an error points at, whatever its shape.
///
/// The wildcard arm is there because [`PlaceholderError`] is
/// `non_exhaustive`: a new variant must not be able to break this
/// function, and an error with no offset is still an error at byte 0.
fn error_offset(error: &dio_core::placeholder::PlaceholderError) -> usize {
    use dio_core::placeholder::PlaceholderError;
    match error {
        PlaceholderError::Unterminated { at }
        | PlaceholderError::Nested { at }
        | PlaceholderError::MissingNamespace { at, .. }
        | PlaceholderError::MissingDisplay { at, .. }
        | PlaceholderError::LegacySpelling { at, .. }
        | PlaceholderError::BadId { at, .. } => *at,
        _ => 0,
    }
}

/// The body as the model spelled it, for the repair comparison in [`audit`].
///
/// Deliberately assembled the same way as the accepted body so the comparison
/// answers exactly one question — did normalisation change anything — rather
/// than also reporting field order, which is not a property this module has.
fn raw_unnormalized(raw: &RawSelfWrite) -> String {
    format!("{} {}，{}", raw.actor_id, raw.action, raw.outcome)
}

/// Whether a field is too short to be a fact.
fn too_short(field: &str) -> bool {
    field.chars().count() < MIN_FIELD_CHARS
}

/// Collapse whitespace runs and trim, without touching anything else.
///
/// Narrow on purpose. Trimming and collapsing is reversible: the model wrote
/// these characters, and the only thing removed is space nobody meant. Case
/// folding and punctuation rewriting are not — they change the words — and
/// belong to a decision about content, which is the other verdict.
pub fn normalize_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_space = false;
    for c in raw.trim().chars() {
        if c.is_whitespace() {
            in_space = true;
            continue;
        }
        if in_space && !out.is_empty() {
            out.push(' ');
        }
        in_space = false;
        out.push(c);
    }
    out
}

/// Canonicalize a character id: trim, lowercase, and drop the spaces a model
/// puts inside a nine-digit id.
///
/// Lowercasing is the one edit here that is not pure whitespace, and it is
/// safe for the reason the id format is: `char_` plus digits has no case to
/// lose, so `CHAR_00000102` and `char_00000102` can only ever have been the
/// same referent.
pub fn normalize_id(raw: &str) -> String {
    let joined: String = raw.trim().chars().filter(|c| !c.is_whitespace()).collect();
    joined.to_lowercase()
}

/// Whether an action is a judgement about a person rather than an event.
///
/// The pattern is a copula with 「人」 as its predicate — 「是个勇敢的人」,
/// 「是一个很坏的人」. That shape is decidable without understanding the
/// sentence, and it is the shape the observed failure had. A copula with any
/// other predicate (「刀是钝的」) is left alone: that is a fact somebody could
/// have observed, and this rule is not a general ban on the word 是.
fn is_subjective_evaluation(action: &str) -> bool {
    // Copula, optional intensifier, an adjective, and 人 as the head noun.
    const PATTERN: &str = "的人";
    let Some(at) = action.find(PATTERN) else {
        return false;
    };
    let head = &action[..at + PATTERN.len()];
    // Keep the rule to short judgements. 「救过我命的人」 has the same head noun
    // and is a description of a person rather than an event too, but a long
    // sentence carrying a 具体 detail is describing something that happened and
    // the refusal would start eating real memories.
    if head.chars().count() > 8 {
        return false;
    }
    ["是", "很", "非常", "十分", "个"]
        .iter()
        .any(|marker| head.contains(marker))
}

/// Whether an action is nothing but a feeling.
fn is_bare_affect(action: &str) -> bool {
    let bare = action
        .trim_start_matches("我很")
        .trim_start_matches("我感到")
        .trim_start_matches("我心里")
        .trim();
    BARE_AFFECT.contains(&bare)
}

/// Whether an action is a placeholder for an unwritten event.
fn is_vague(action: &str) -> bool {
    VAGUE_PHRASES.iter().any(|p| action.contains(p))
}

/// Recover a self-write from a tool line whose container is broken.
///
/// # Why a salvage pass at all
///
/// [`crate::tool_call::parse_tool_calls`] is strict by design: a line that does
/// not parse is prose, and prose must survive untouched. That is the right rule
/// for *transcript* hygiene and the wrong one for *this* tool, because here the
/// container and the content are separable. A model that closed its object one
/// brace early meant a real event by a real character; refusing it teaches
/// nothing except that the tool is unreliable, and a model that believes that
/// stops using it — which is the failure this whole batch exists to fix.
///
/// So the repairs are exactly the mechanical ones, and they stop at the first
/// one that would change a *word*:
///
/// * an unclosed object or array gets its closers appended;
/// * a comma directly before a closer is dropped;
/// * a `'`-quoted string is re-quoted with `"` — only when the line has no
///   unescaped `"` inside that string, because a memory body quoting somebody's
///   own words is common and rewriting those quotes would corrupt it.
///
/// Anything still unparseable afterwards returns `None`, and the line stays
/// what it was: prose.
///
/// `note` is `None` when the line parsed as it stood, which is the common case
/// and means no repair was needed.
pub fn salvage_call(line: &str) -> Option<(RawSelfWrite, Option<Repair>)> {
    let trimmed = line.trim();
    if !trimmed.contains("write_own_memory") {
        return None;
    }
    match serde_json::from_str::<serde_json::Value>(trimmed) {
        Ok(value) => {
            let args = value.get("args").and_then(serde_json::Value::as_object)?;
            Some((RawSelfWrite::from_args(args), None))
        }
        Err(_) => {
            let (repaired, note) = repair_json(trimmed)?;
            let value: serde_json::Value = serde_json::from_str(&repaired).ok()?;
            let args = value.get("args").and_then(serde_json::Value::as_object)?;
            Some((RawSelfWrite::from_args(args), Some(note)))
        }
    }
}

/// Apply the mechanical repairs, returning the repaired line and the first
/// repair that was needed.
fn repair_json(line: &str) -> Option<(String, Repair)> {
    let mut candidate = line.to_owned();
    let mut note: Option<Repair> = None;

    if let Some(fixed) = normalize_single_quotes(&candidate) {
        candidate = fixed;
        note = Some(Repair::SingleQuotes);
    }
    if let Some(fixed) = drop_trailing_commas(&candidate) {
        candidate = fixed;
        note.get_or_insert(Repair::TrailingComma);
    }
    if let Some(fixed) = close_open_brackets(&candidate) {
        candidate = fixed;
        note.get_or_insert(Repair::UnclosedObject);
    }
    // A dropped trailing comma is the cheaper of the two container fixes, so it
    // may have to run again on the text the bracket pass produced.
    if let Some(fixed) = drop_trailing_commas(&candidate) {
        candidate = fixed;
        note.get_or_insert(Repair::TrailingComma);
    }
    note.map(|n| (candidate, n))
}

/// Re-quote `'`-delimited strings as `"`-delimited ones.
///
/// Refuses when the segment between two apostrophes already contains a double
/// quote: that string was quoting dialogue, and the apostrophes are part of it.
fn normalize_single_quotes(line: &str) -> Option<String> {
    if !line.contains('\'') {
        return None;
    }
    let bytes: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != '\'' {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        let Some(end) = (i + 1..bytes.len()).find(|&j| bytes[j] == '\'') else {
            // An unpaired apostrophe is not a string; leave the line alone
            // rather than inventing a closing quote.
            return None;
        };
        let inner: String = bytes[i + 1..end].iter().collect();
        if inner.contains('"') {
            return None;
        }
        out.push('"');
        out.push_str(&inner);
        out.push('"');
        i = end + 1;
    }
    Some(out)
}

/// Drop a comma that sits immediately before a closing bracket.
fn drop_trailing_commas(line: &str) -> Option<String> {
    if !line.contains(",}") && !line.contains(",]") {
        return None;
    }
    Some(
        line.replace(",}", "}")
            .replace(",]", "]")
            .replace(",\n}", "\n}"),
    )
}

/// Append the closers an unterminated object or array needs.
///
/// Counted with the same string awareness the protocol scanner uses: a brace
/// inside a memory body is text, and treating it as structure would append
/// closers the model never asked for and turn a recoverable line into a
/// different one.
fn close_open_brackets(line: &str) -> Option<String> {
    let mut stack: Vec<char> = Vec::new();
    let mut in_string = false;
    let mut escaped = false;
    for c in line.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' => stack.push('}'),
            '[' => stack.push(']'),
            // An unbalanced closer is not a missing-closer fault; the line is
            // damaged in a way no append can fix, and `?` says so in one line.
            '}' | ']' => {
                stack.pop()?;
            }
            _ => {}
        }
    }
    if in_string {
        // The model was still inside a string: the missing character is a
        // quote, and closing the quote is the same mechanical repair.
        let mut out = line.to_owned();
        out.push('"');
        while let Some(closer) = stack.pop() {
            out.push(closer);
        }
        return Some(out);
    }
    if stack.is_empty() {
        return None;
    }
    let mut out = line.to_owned();
    while let Some(closer) = stack.pop() {
        out.push(closer);
    }
    Some(out)
}

/// Commit one validated self-write to the store.
///
/// A **force write**, and the authority is [`WriteAuthority::SlashCommand`]
/// — the tier that means "somebody asked for this deliberately and nothing
/// arbitrated its worth". That is exactly the situation: the character was
/// there, the gate has decided the body is a real event, and the only thing
/// between the model and the store is [`audit`]. Routing it through
/// [`WriteAuthority::Lazy`] instead would file it as a `PendingGate` proposal
/// for a second opinion, and there is no second opinion available for something
/// the character witnessed.
///
/// The idempotency key is derived from the scope and the body, so a model that
/// repeats an identical write replays the first one instead of filing a second
/// copy of the same sentence — the same contract `run_remember` relies on, and
/// the reason a retry after a timeout cannot double a memory.
///
/// # The body is scanned before it lands
///
/// [`check_body`] runs here, on the **whole assembled body**, and a body
/// that cannot be read is refused rather than stored. The reason is not
/// tidiness: the reader refuses an unreadable body, and the refusal drops
/// the whole memory from the model's half. A body that lands unreadable is
/// therefore a body that is stored and never seen — the write reports
/// success and the model never learns the fact happened.
///
/// The scan is on the **assembled** body rather than on the fields, because
/// the fields are the model's to write and the body is what the store keeps:
/// `actor_id` is normalised on the way in, and the action and outcome are
/// free prose that may carry a reference of their own.
///
/// Returns whether a **new** memory was filed. A replay is a success that
/// stored nothing, and reporting it as a fresh write would be a small lie a
/// caller could act on.
pub fn commit<S>(
    repo: &mut S,
    session: &SessionId,
    write: &SelfWrite,
    turn_seq: u64,
) -> Result<bool, String>
where
    S: dio_core::memory::CharacterMemoryRepository,
{
    commit_from(repo, session, write, turn_seq, None)
}

/// [`commit`] with the reply turn the write rests on (contract §5.2 / §5.3).
///
/// The chat loop commits a self-write after the reply has landed, so the reply's
/// id is known; it is stamped as the genesis revision's `source_turn`, which is
/// what the store journals as the write's source. Deleting or regenerating that
/// reply then retracts the memory. `None` (no reply on disk) journals the write
/// with no source, and deleting turns never retracts it.
pub fn commit_from<S>(
    repo: &mut S,
    session: &SessionId,
    write: &SelfWrite,
    turn_seq: u64,
    source_turn: Option<&str>,
) -> Result<bool, String>
where
    S: dio_core::memory::CharacterMemoryRepository,
{
    use dio_core::memory::{
        Categories, CharacterMemoryScope, ForceWrite, ForceWriteIdempotencyKey, MemoryContent,
        SourceRef, WriteAuthority,
    };
    use dio_core::placeholder;
    use dio_core::session::OutputAttemptId;

    // Before anything is counted or written: a body the reader cannot read
    // must not reach the store, and must not leave a trace of having been
    // considered.
    check_body(&write.body).map_err(|e| format!("the self-write was refused: {e}"))?;

    let scope = CharacterMemoryScope::new(session.clone(), write.owner.clone());
    let key = idempotency_key(&scope, &write.body, turn_seq);

    // Counted before and after, for the reason `run_remember` gives: a replay
    // and a fresh write have the same shape and only the count tells them
    // apart.
    let before = repo
        .memories_for(&scope)
        .map_err(|e| format!("cannot read this character's memories: {e}"))?
        .len();

    let source = SourceRef::new(
        session.clone(),
        // The turn, not a minted attempt id. The character wrote this while
        // answering turn `turn_seq`, and the turn is the finest-grained source
        // identity that exists here — a minted number would resolve to nothing.
        OutputAttemptId::new(format!("{key}:{}", write.owner.as_str())),
        write.owner.clone(),
    );
    // The subject is read out of the body rather than passed in, because the
    // gate has already established that the body names its actor by id. A body
    // the scanner cannot read a participant out of gets no subject rather than
    // a wrong one.
    let subject = placeholder::participants(&write.body)
        .ok()
        .and_then(|ids| ids.into_iter().next())
        .and_then(|id| dio_core::memory::SubjectRef::new(id.as_str()).ok());

    let mut request = ForceWrite::new(
        scope.clone(),
        MemoryContent::with_subject_ref(
            &write.body,
            CONTENT_SCHEMA_VERSION,
            Categories::empty(),
            subject,
        ),
        WriteAuthority::SlashCommand,
        vec![source],
    );
    if let Some(turn) = source_turn.filter(|t| !t.trim().is_empty()) {
        request.provenance.source_turn = Some(dio_core::transcript::TurnId::new(turn));
    }
    repo.force_write(request, ForceWriteIdempotencyKey::new(key))
        .map_err(|e| format!("the self-write was refused: {e}"))?;

    let after = repo
        .memories_for(&scope)
        .map_err(|e| format!("cannot read this character's memories: {e}"))?
        .len();
    Ok(after > before)
}

/// The content schema version stamped on a self-written body.
///
/// The same number `extract` and `remember` stamp, and deliberately a copy
/// rather than a shared import: they agree today because nothing has changed the
/// body grammar, not because one path defines the other's meaning.
const CONTENT_SCHEMA_VERSION: u32 = 1;

/// The idempotency key for one self-write.
///
/// Length-prefixed rather than delimiter-joined, for the reason
/// [`crate::memory::RememberArgs::idempotency_key`] gives: memory bodies are
/// prose, and any delimiter would eventually appear inside one, at which point
/// two different writes would share a key and the second would be swallowed as
/// a replay of the first.
///
/// The turn is in the key, so the *same sentence* written at two different
/// moments is two memories rather than one. A character can genuinely write
/// 「他把伞递了过来」 twice, in two different scenes, and those are two facts;
/// collapsing them would lose the fact that it happened again, and a memory
/// store that cannot hold a recurring event is a memory store that has quietly
/// started lying about frequency.
fn idempotency_key(scope: &CharacterMemoryScope, body: &str, turn_seq: u64) -> String {
    format!(
        "self_write/1:{}:{}:{}:{}:{}:{}:{}",
        scope.session().as_str().len(),
        scope.session().as_str(),
        scope.character().as_str().len(),
        scope.character().as_str(),
        turn_seq,
        body.len(),
        body
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_core::memory::{ActiveMemoryHeadSource, CharacterMemoryRepository};

    fn owner() -> CharacterId {
        CharacterId::new("char_00000101")
    }

    /// A roster of two ids, so "not in this scene" is testable.
    fn known(id: &str) -> bool {
        matches!(id, "char_00000101" | "char_00000102")
    }

    fn good() -> RawSelfWrite {
        RawSelfWrite {
            actor_id: "char_00000102".into(),
            action: "替我挡下了一箭".into(),
            outcome: "箭擦着肩膀钉进木柱".into(),
        }
    }

    // ---- M1: the body carries ids -----------------------------------------

    #[test]
    fn the_body_names_its_actor_by_id_and_reads_as_a_sentence() {
        let outcome = audit(&good(), &owner(), &known);
        let write = match outcome {
            AuditOutcome::Accepted(w) => w,
            other => panic!("a conformant write was not accepted: {other:?}"),
        };
        assert_eq!(
            write.body, "char_00000102 替我挡下了一箭，箭擦着肩膀钉进木柱",
            "the id is what makes the body retrievable and rename-proof"
        );
    }

    /// The reason ids are in the body at all: two characters may share a name,
    /// and a body that said the name would be one string standing for two
    /// people. Ids cannot collide, so neither can these bodies.
    #[test]
    fn two_characters_with_the_same_name_produce_distinguishable_bodies() {
        let mut a = good();
        a.actor_id = "char_00000102".into();
        a.action = "把伞递了过来".into();
        let mut b = good();
        b.actor_id = "char_00000103".into();
        b.action = "把伞递了过来".into();

        let any_known = |_: &str| true;
        let body = |raw: &RawSelfWrite| match audit(raw, &owner(), &any_known) {
            AuditOutcome::Accepted(w) => w.body,
            AuditOutcome::Repaired { write, .. } => write.body,
            other => panic!("{other:?}"),
        };
        assert_ne!(
            body(&a),
            body(&b),
            "same name, same act, different people: the body has to tell them apart"
        );
    }

    // ---- M4: the three refusals -------------------------------------------

    #[test]
    fn an_unknown_actor_is_refused() {
        let mut raw = good();
        raw.actor_id = "char_00000999".into();
        match audit(&raw, &owner(), &known) {
            AuditOutcome::Refused { reason, message } => {
                assert_eq!(reason, Refusal::NoSubject);
                assert!(message.contains("actor_id"), "{message}");
            }
            other => panic!("a stranger must not be written into memory: {other:?}"),
        }
    }

    #[test]
    fn a_blank_actor_is_refused_rather_than_defaulted() {
        let mut raw = good();
        raw.actor_id = "   ".into();
        assert!(matches!(
            audit(&raw, &owner(), &known),
            AuditOutcome::Refused {
                reason: Refusal::NoSubject,
                ..
            }
        ));
    }

    /// The observed failure: a judgement where an event belongs.
    #[test]
    fn a_judgement_of_a_person_is_refused() {
        let mut raw = good();
        raw.action = "他是个勇敢的人".into();
        match audit(&raw, &owner(), &known) {
            AuditOutcome::Refused { reason, .. } => {
                assert_eq!(reason, Refusal::SubjectiveEvaluation)
            }
            other => panic!("a judgement is not an event: {other:?}"),
        }
    }

    /// The observed failure: a feeling with the event stripped out of it.
    #[test]
    fn a_bare_feeling_is_refused() {
        for feeling in ["我很感动", "我感到害怕", "感动"] {
            let mut raw = good();
            raw.action = feeling.into();
            assert!(
                matches!(
                    audit(&raw, &owner(), &known),
                    AuditOutcome::Refused {
                        reason: Refusal::BareAffect,
                        ..
                    }
                ),
                "'{feeling}' is a mood, not a memory"
            );
        }
    }

    /// The observed failure: a placeholder that matches every query and
    /// contributes nothing.
    #[test]
    fn a_vague_placeholder_is_refused() {
        let mut raw = good();
        raw.action = "今天发生了很多事".into();
        assert!(matches!(
            audit(&raw, &owner(), &known),
            AuditOutcome::Refused {
                reason: Refusal::Vague,
                ..
            }
        ));
    }

    #[test]
    fn an_action_with_no_event_is_refused() {
        let mut raw = good();
        raw.action = "。".into();
        assert!(matches!(
            audit(&raw, &owner(), &known),
            AuditOutcome::Refused {
                reason: Refusal::NoBehaviour,
                ..
            }
        ));
    }

    #[test]
    fn an_outcome_naming_nothing_observable_is_refused() {
        let mut raw = good();
        raw.outcome = "  ".into();
        assert!(matches!(
            audit(&raw, &owner(), &known),
            AuditOutcome::Refused {
                reason: Refusal::NoObservableResult,
                ..
            }
        ));
    }

    /// A feeling is allowed **as part of** a memory. The refusal is aimed at a
    /// feeling that is the whole of it, so a real event that happens to mention
    /// one still gets stored.
    #[test]
    fn a_feeling_inside_a_real_event_is_still_accepted() {
        let mut raw = good();
        raw.action = "看见我回来时高兴得把碗摔了".into();
        raw.outcome = "碗碎在地上，她先看的是我".into();
        assert!(matches!(
            audit(&raw, &owner(), &known),
            AuditOutcome::Accepted(_) | AuditOutcome::Repaired { .. }
        ));
    }

    /// 「救过我命的人」 has the same head noun as the refusal above and is a
    /// description rather than an event, but a long sentence carrying a concrete
    /// detail is describing something that happened. The rule must not eat it.
    #[test]
    fn a_long_clause_ending_in_ren_is_not_mistaken_for_a_judgement() {
        let mut raw = good();
        raw.action = "在箭雨里替我挡下了一箭的那个背弓的人".into();
        raw.outcome = "肩膀上多了一道血口".into();
        assert!(matches!(
            audit(&raw, &owner(), &known),
            AuditOutcome::Accepted(_) | AuditOutcome::Repaired { .. }
        ));
    }

    // ---- M3: mechanical repairs -------------------------------------------

    #[test]
    fn a_complete_call_needs_no_repair() {
        let line = r#"{"tool": "write_own_memory", "args": {"actor_id": "char_00000102", "action": "挡下了一箭", "outcome": "箭钉进木柱"}}"#;
        let (raw, note) = salvage_call(line).expect("a well-formed call salvages");
        assert_eq!(note, None, "nothing was wrong, so nothing was repaired");
        assert_eq!(raw.actor_id, "char_00000102");
    }

    #[test]
    fn an_unclosed_object_is_closed_and_the_write_still_lands() {
        let line = r#"{"tool": "write_own_memory", "args": {"actor_id": "char_00000102", "action": "挡下了一箭", "outcome": "箭钉进木柱""#;
        let (raw, note) = salvage_call(line).expect("one missing brace is mechanical");
        assert_eq!(note, Some(Repair::UnclosedObject));
        assert_eq!(raw.outcome, "箭钉进木柱");
        assert!(matches!(
            audit(&raw, &owner(), &known),
            AuditOutcome::Accepted(_) | AuditOutcome::Repaired { .. }
        ));
    }

    #[test]
    fn a_trailing_comma_is_dropped() {
        let line = r#"{"tool": "write_own_memory", "args": {"actor_id": "char_00000102", "action": "挡下一箭", "outcome": "箭落地",}}"#;
        let (raw, note) = salvage_call(line).expect("a stray comma is mechanical");
        assert_eq!(note, Some(Repair::TrailingComma));
        assert_eq!(raw.action, "挡下一箭");
    }

    #[test]
    fn a_single_quoted_string_is_requoted() {
        let line = r#"{"tool": "write_own_memory", "args": {'actor_id': 'char_00000102', 'action': '挡下一箭', 'outcome': '箭落地'}}"#;
        let (raw, note) = salvage_call(line).expect("quote style is mechanical");
        assert_eq!(note, Some(Repair::SingleQuotes));
        assert_eq!(raw.actor_id, "char_00000102");
    }

    /// A memory body quoting somebody's own words is common, and rewriting
    /// those apostrophes would corrupt the memory — 「说'我不去'」 has to come
    /// out of the gate as the sentence that went in.
    #[test]
    fn apostrophes_inside_a_value_survive_to_the_stored_body() {
        let line = r#"{"tool": "write_own_memory", "args": {"actor_id": "char_00000102", "action": "说'我不去'", "outcome": "转身走了"}}"#;
        let (raw, note) = salvage_call(line).expect("the line is well-formed");
        assert_eq!(note, None, "nothing was broken, so nothing was repaired");
        assert_eq!(raw.action, "说'我不去'");
        match audit(&raw, &owner(), &known) {
            AuditOutcome::Accepted(w) | AuditOutcome::Repaired { write: w, .. } => assert!(
                w.body.contains("说'我不去'"),
                "quoted dialogue was rewritten: {}",
                w.body
            ),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn doubled_spaces_are_reported_as_a_repair_rather_than_done_silently() {
        let mut raw = good();
        raw.action = "替我  挡下了一箭".into();
        match audit(&raw, &owner(), &known) {
            AuditOutcome::Repaired { write, note } => {
                assert_eq!(note, Repair::Whitespace);
                assert!(!write.body.contains("  "), "got: {}", write.body);
            }
            other => panic!("a doubled space must be visible as a repair: {other:?}"),
        }
    }

    #[test]
    fn a_line_that_is_not_about_this_tool_is_never_salvaged() {
        assert!(salvage_call(r#"{"tool": "recall_memories", "args": {"query": "x""#).is_none());
        assert!(salvage_call("他说：今天发生了很多事").is_none());
    }

    /// A repair fixes the container; it never invents the event. A line whose
    /// content is a judgement stays a judgement after every mechanical pass.
    #[test]
    fn a_repair_does_not_rescue_substantively_invalid_content() {
        let line = r#"{"tool": "write_own_memory", "args": {"actor_id": "char_00000102", "action": "他是个勇敢的人", "outcome": "大家都很佩服他""#;
        let (raw, note) = salvage_call(line).expect("the container was repairable");
        assert_eq!(note, Some(Repair::UnclosedObject));
        assert!(
            matches!(audit(&raw, &owner(), &known), AuditOutcome::Refused { .. }),
            "a closed brace does not make a judgement into an event"
        );
    }

    // ---- field reading ----------------------------------------------------

    #[test]
    fn fields_are_read_by_name_so_order_never_matters() {
        let a: serde_json::Map<String, serde_json::Value> = serde_json::from_str(
            r#"{"outcome": "箭落地", "actor_id": "char_00000102", "action": "挡下一箭"}"#,
        )
        .unwrap();
        let b: serde_json::Map<String, serde_json::Value> = serde_json::from_str(
            r#"{"actor_id": "char_00000102", "action": "挡下一箭", "outcome": "箭落地"}"#,
        )
        .unwrap();
        assert_eq!(RawSelfWrite::from_args(&a), RawSelfWrite::from_args(&b));
    }

    #[test]
    fn an_id_with_odd_spacing_and_case_resolves_to_the_same_character() {
        let mut raw = good();
        raw.actor_id = " CHAR_00000102 ".into();
        assert!(matches!(
            audit(&raw, &owner(), &known),
            AuditOutcome::Accepted(_) | AuditOutcome::Repaired { .. }
        ));
    }

    // ---- committing to the store ------------------------------------------

    /// A real store, so the commit path is exercised end to end rather than
    /// against a mock that agrees with whatever the test hopes.
    fn repo() -> dio_store::SqliteCharacterMemoryRepository {
        let dir = tempfile::tempdir().unwrap();
        let repo =
            dio_store::SqliteCharacterMemoryRepository::open(dir.path().join("m.db")).unwrap();
        // The pool outlives the dir handle; leak it so the connection is not
        // closed underneath the repository.
        std::mem::forget(dir);
        repo
    }

    fn session() -> SessionId {
        SessionId::new("s1")
    }

    fn accepted() -> SelfWrite {
        SelfWrite {
            owner: owner(),
            body: "char_00000102 替我挡下了一箭，箭擦着肩膀钉进木柱".into(),
        }
    }

    #[test]
    fn a_committed_write_lands_in_the_stores_memories() {
        let mut r = repo();
        let fresh = commit(&mut r, &session(), &accepted(), 7).expect("the write is legal");
        assert!(fresh, "a first write is a new memory");

        let scope = dio_core::memory::CharacterMemoryScope::new(session(), owner());
        let bodies: Vec<String> = r
            .active_memory_heads_for(&scope)
            .unwrap()
            .into_iter()
            .map(|h| h.content.body)
            .collect();
        assert_eq!(
            bodies,
            vec!["char_00000102 替我挡下了一箭，箭擦着肩膀钉进木柱"],
            "the stored body is the one the gate approved, ids and all"
        );
    }

    /// The stored body keeps the id **because** recall and dedup resolve by
    /// it. This is the half of the two-path split that lives in the store, and
    /// it is asserted on the row that was actually written rather than on the
    /// string the gate produced.
    #[test]
    fn the_stored_row_carries_the_id_and_recall_reads_it_back() {
        let mut r = repo();
        commit(&mut r, &session(), &accepted(), 7).unwrap();
        let scope = dio_core::memory::CharacterMemoryScope::new(session(), owner());
        let heads = r.active_memory_heads_for(&scope).unwrap();
        assert!(
            heads[0].content.body.contains("char_00000102"),
            "the model side reads the id: {}",
            heads[0].content.body
        );
    }

    /// A retry after a timeout must not double the memory. `force_write`'s
    /// idempotency contract is what makes that true, and it only holds if the
    /// key is derived from the write rather than minted fresh.
    #[test]
    fn an_identical_retry_replays_instead_of_filing_a_second_copy() {
        let mut r = repo();
        assert!(commit(&mut r, &session(), &accepted(), 7).unwrap());
        assert!(
            !commit(&mut r, &session(), &accepted(), 7).unwrap(),
            "the same write at the same turn is a replay, and a replay stored nothing"
        );
        let scope = dio_core::memory::CharacterMemoryScope::new(session(), owner());
        assert_eq!(r.memories_for(&scope).unwrap().len(), 1);
    }

    /// The same sentence at two different turns is two facts. A character can
    /// hand over the same umbrella twice in a long story, and a store that
    /// collapsed those would quietly stop being able to say how often something
    /// happened.
    #[test]
    fn the_same_sentence_at_two_turns_is_two_memories() {
        let mut r = repo();
        assert!(commit(&mut r, &session(), &accepted(), 7).unwrap());
        assert!(
            commit(&mut r, &session(), &accepted(), 40).unwrap(),
            "it happened again, which is a second fact"
        );
        let scope = dio_core::memory::CharacterMemoryScope::new(session(), owner());
        assert_eq!(r.memories_for(&scope).unwrap().len(), 2);
    }

    #[test]
    fn a_write_lands_in_the_writers_own_memory_and_nobody_elses() {
        let mut r = repo();
        commit(&mut r, &session(), &accepted(), 7).unwrap();
        let theirs = dio_core::memory::CharacterMemoryScope::new(
            session(),
            CharacterId::new("char_00000102"),
        );
        assert!(
            r.memories_for(&theirs).unwrap().is_empty(),
            "the owner is the caller, so nothing landed in the actor's memory"
        );
    }

    #[test]
    fn a_field_longer_than_the_cap_is_still_read_but_the_write_is_checked() {
        // The cap is enforced at the tool boundary; here we only assert the gate
        // does not silently truncate a long body into a different memory. The
        // expected count subtracts the `a` in `char_`, which is part of the id
        // and not of the field under test.
        let mut raw = good();
        let long = "a".repeat(SELF_WRITE_FIELD_MAX_CHARS + 10);
        raw.action = long.clone();
        match audit(&raw, &owner(), &known) {
            AuditOutcome::Accepted(w) | AuditOutcome::Repaired { write: w, .. } => {
                assert!(
                    w.body.contains(&long),
                    "a long field was truncated into a different memory"
                )
            }
            other => panic!("{other:?}"),
        }
    }

    // ---- the body is scanned before it lands ------------------------------

    /// The bug this is the fix for: a body in the old spelling used to be
    /// stored, and the reader — which refuses that spelling — then dropped
    /// the whole memory from the model's half. The write reported success
    /// and the model never saw the fact. That is silent data loss.
    #[test]
    fn a_legacy_spelling_body_is_refused_and_nothing_is_stored() {
        let mut r = repo();
        let write = SelfWrite {
            owner: owner(),
            body: "{{char:char_00000102}}替我挡下了一箭".into(),
        };

        let err = commit(&mut r, &session(), &write, 7)
            .expect_err("the old spelling is not read any more");
        assert!(err.contains("char:"), "{err}");

        // The count is the assertion, not the error message: a refused write
        // must leave the store exactly as it found it.
        let scope = dio_core::memory::CharacterMemoryScope::new(session(), owner());
        assert!(
            r.memories_for(&scope).unwrap().is_empty(),
            "a refused body must not be in the store"
        );
    }

    /// A body in the current spelling is stored, as before.
    #[test]
    fn a_current_spelling_body_is_stored() {
        let mut r = repo();
        let write = SelfWrite {
            owner: owner(),
            body: "{{char_00000102:药师}}替我挡下了一箭".into(),
        };

        assert!(commit(&mut r, &session(), &write, 7).expect("the write is legal"));
        let scope = dio_core::memory::CharacterMemoryScope::new(session(), owner());
        assert_eq!(r.memories_for(&scope).unwrap().len(), 1);
    }

    /// A body with no placeholder at all is stored, as before.
    ///
    /// The self-write names its actor by bare id, and that is prose: there
    /// is nothing for the reader to misread.
    #[test]
    fn a_body_with_no_placeholder_is_stored() {
        let mut r = repo();
        assert!(commit(&mut r, &session(), &accepted(), 7).expect("the write is legal"));
        let scope = dio_core::memory::CharacterMemoryScope::new(session(), owner());
        assert_eq!(r.memories_for(&scope).unwrap().len(), 1);
    }

    /// A body whose placeholder is malformed is refused too.
    #[test]
    fn a_malformed_placeholder_body_is_refused() {
        let mut r = repo();
        for body in [
            "{{char_0000012:药师}}替我挡下了一箭",
            "{{char_00000102:药师替我挡下了一箭",
            "{{char_00000102:}}替我挡下了一箭",
        ] {
            let write = SelfWrite {
                owner: owner(),
                body: body.into(),
            };
            commit(&mut r, &session(), &write, 7).expect_err("a malformed body is refused");
        }
        let scope = dio_core::memory::CharacterMemoryScope::new(session(), owner());
        assert!(
            r.memories_for(&scope).unwrap().is_empty(),
            "a refused body must not be in the store"
        );
    }

    // ---- the scanner on its own -------------------------------------------

    #[test]
    fn the_scanner_accepts_a_body_with_no_placeholder() {
        assert!(check_body("char_00000102 替我挡下了一箭").is_ok());
    }

    #[test]
    fn the_scanner_names_the_old_spelling_as_the_old_spelling() {
        match check_body("{{char:char_00000102}}替我挡下了一箭") {
            Err(BodyRefusal::LegacySpelling { at }) => assert_eq!(at, 0),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_scanner_reports_a_malformed_reference_as_malformed() {
        assert!(matches!(
            check_body("{{char_0000012:药师}}"),
            Err(BodyRefusal::Malformed { .. })
        ));
    }
}
