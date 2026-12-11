//! `remember` and `recall` — the memory module, finally run against a file
//! that outlives the process.
//!
//! # Why these two commands arrived together
//!
//! `remember` alone cannot prove anything. A write that is never read back is
//! indistinguishable from a write that silently went nowhere, and every
//! existing test of this stack wrote into a `tempfile::tempdir()` that was
//! deleted before any second process could look. The one property the suite
//! has never checked is **"close the program, open it again, is it still
//! there"** — and checking it needs a reader.
//!
//! So the pair is the smallest thing that can fail honestly.
//!
//! # What is deliberately not here
//!
//! * **No source-subset gate.** Refusing a second write whose provenance is a
//!   subset of what has already been consumed is a real design, but it is a
//!   *new* one, and it would land on top of a module that has never been run
//!   once. It waits until there is something live to test it against.
//! * **No widened provenance columns.** Same reason: those change the record
//!   shape, and the record shape is cheapest to change while the database is
//!   still empty — but only once we know the empty database actually gets
//!   written to.
//! * **No minted attempt ids.** There is no dialogue loop, so there is no
//!   attempt to name. Rather than invent one, the provenance carries the
//!   idempotency key, which is the genuine unique handle for *this*
//!   authorization (see [`RememberArgs::idempotency_key`]).
//!
//! Each of those is a gap on purpose, in the JI-8 sense: reserved, not faked.

use dio_core::memory::{
    Categories, CharacterMemoryRepository, CharacterMemoryScope, ForceWrite,
    ForceWriteIdempotencyKey, MemoryContent, SourceRef, SubjectRef, WriteAuthority,
};
use dio_core::placeholder;
use dio_core::session::{CharacterId, OutputAttemptId, SessionId};
use dio_core::turn_render::TurnInputs;
use dio_core::{
    CharacterCard, LifecycleMode, RuntimeInput, SequentialIds, SessionKernel, TurnRender,
};
use dio_retrieval::{
    embedding::real::OnnxE5SmallBackend, retrieve_and_render, retrieve_and_render_alpha,
    RetrievalQuery,
};

use crate::prompt_templates::{
    template, CHAT_HANDSHAKE, CHAT_OUTPUT_FORMAT, CHAT_RESPONSE_POLICY, CHAT_ROLE_CONTRACT,
};
use crate::{cards, store, AppError, DEFAULT_SESSION};
use dio_store::SqliteCharacterMemoryRepository;

/// Content schema version stamped on a memory written from the CLI.
const CONTENT_SCHEMA_VERSION: u32 = 1;

/// The runtime-input skeleton a CLI recall is rendered through.
///
/// A real turn's `RuntimeInput` is assembled by the caller that owns the
/// conversation. The CLI owns no conversation, so it carries a scaffold and
/// overwrites the three fields it genuinely knows: who the character is, what
/// they are, and what was asked. Everything else is a placeholder and is
/// labelled as one in the file.
/// The scaffold runtime input for `chat` — the full roleplay instructions.
const CHAT_RUNTIME_INPUT_SCAFFOLD: &str = include_str!("../assets/cli_chat_runtime_input.json");

/// The scaffold runtime input for `recall` — minimal, no roleplay instructions.
const RECALL_RUNTIME_INPUT_SCAFFOLD: &str = include_str!("../assets/cli_runtime_input.json");

// ---------------------------------------------------------------------------
// remember
// ---------------------------------------------------------------------------

/// Parsed arguments for the `remember` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RememberArgs {
    /// The memory body, in placeholder form.
    pub body: String,
    /// Session (one story) the memory belongs to.
    pub session: String,
    /// Whose memory this becomes.
    pub character: CharacterId,
    /// Who said the thing being remembered.
    pub speaker: CharacterId,
    /// Caller-supplied idempotency key; derived from the write when absent.
    pub key: Option<String>,
    /// Database path override.
    pub store: Option<String>,
}

impl RememberArgs {
    /// Parse `remember`'s arguments (everything after the subcommand).
    pub fn parse(args: &[String]) -> Result<Self, AppError> {
        let mut body: Option<String> = None;
        let mut session = DEFAULT_SESSION.to_owned();
        let mut character: Option<String> = None;
        let mut speaker: Option<String> = None;
        let mut key: Option<String> = None;
        let mut store: Option<String> = None;

        let mut i = 0;
        while i < args.len() {
            let flag = args[i].as_str();
            match flag {
                "--body" => body = Some(crate::value_after(args, i, "--body")?),
                "--session" => session = crate::value_after(args, i, "--session")?,
                "--character" => character = Some(crate::value_after(args, i, "--character")?),
                "--speaker" => speaker = Some(crate::value_after(args, i, "--speaker")?),
                "--key" => key = Some(crate::value_after(args, i, "--key")?),
                "--store" => store = Some(crate::value_after(args, i, "--store")?),
                other if other.starts_with('-') => {
                    return Err(AppError::Usage(format!(
                        "unknown option '{other}' for remember (try --help)"
                    )))
                }
                other => {
                    return Err(AppError::Usage(format!(
                        "unexpected argument '{other}' — did you forget to quote the body?"
                    )))
                }
            }
            i += 2;
        }

        let body =
            body.ok_or_else(|| AppError::Usage("remember requires --body <TEXT>".to_owned()))?;
        if body.trim().is_empty() {
            return Err(AppError::Usage("--body must not be blank".to_owned()));
        }

        let character = character.ok_or_else(|| {
            AppError::Usage(
                "remember requires --character <ID>: a memory has to belong to somebody, \
                 and there is no such thing as a default person"
                    .to_owned(),
            )
        })?;
        let character = CharacterId::try_new(&character)
            .map_err(|e| AppError::Usage(format!("--character: {e}")))?;

        // Required, not defaulted. The runtime field that will eventually
        // supply it (`runtime_state.active_speaker`) is a reserved slot in the
        // composer contract, so there is nothing to read it from yet — and
        // guessing "the speaker is the owner" would quietly file every quoted
        // line under the person being quoted at.
        let speaker = speaker.ok_or_else(|| {
            AppError::Usage(
                "remember requires --speaker <ID>: provenance records who said the thing, \
                 which is not the same question as whose memory it becomes"
                    .to_owned(),
            )
        })?;
        let speaker = CharacterId::try_new(&speaker)
            .map_err(|e| AppError::Usage(format!("--speaker: {e}")))?;

        if session.trim().is_empty() {
            return Err(AppError::Usage("--session must not be blank".to_owned()));
        }

        Ok(RememberArgs {
            body,
            session,
            character,
            speaker,
            key,
            store,
        })
    }

    /// The idempotency key for this write.
    ///
    /// Derived from the write itself when `--key` is absent, so that repeating
    /// the identical command replays the original memory instead of filing a
    /// second copy of the same sentence. That is not the source-subset gate —
    /// it is narrower, and it only catches an exact repeat — but it is the
    /// behaviour the existing `force_write` contract already guarantees, and
    /// getting it for free is better than shipping a duplicate-maker.
    ///
    /// Length-prefixed rather than delimiter-joined: memory bodies are prose,
    /// and any delimiter chosen would eventually appear inside one, at which
    /// point two different writes could share a key and the second would be
    /// silently swallowed as a replay of the first.
    pub fn idempotency_key(&self) -> String {
        match &self.key {
            Some(k) => k.clone(),
            None => {
                let ch = self.character.to_string();
                let sp = self.speaker.to_string();
                format!(
                    "cli/1:{}:{}:{}:{}:{}:{}:{}:{}",
                    self.session.len(),
                    self.session,
                    ch.len(),
                    ch,
                    sp.len(),
                    sp,
                    self.body.len(),
                    self.body,
                )
            }
        }
    }
}

/// Execute `remember`: force-write one memory into a store on disk.
///
/// [`WriteAuthority::SlashCommand`] rather than `ExplicitIntentConfirmed`: this
/// *is* the slash path. Nothing judged the body's worth, and the record should
/// say so rather than imply a confirmation dialogue that never happened.
pub fn run_remember(args: &RememberArgs) -> Result<String, AppError> {
    let path = store::resolve(args.store.as_deref())?;
    let mut repo = store::open(&path)?;

    let scope = CharacterMemoryScope::new(
        SessionId::new(args.session.as_str()),
        args.character.clone(),
    );
    let key = args.idempotency_key();

    // The body is scanned **before** anything is written, and a body the
    // reader cannot read is refused rather than stored.
    //
    // The reader has exactly one grammar — `{{id:名字}}` — and a body in
    // the old spelling is refused by it, and the refusal drops the whole
    // memory from the model's half rather than handing it over with its
    // braces. So a body that landed unreadable would be a body that is
    // stored and never seen: the command would report "stored", the count
    // would go up, and the model would never learn the fact happened.
    //
    // This is the same scanner the reader uses, and the same one the
    // extraction path gates on (`dio_llm::extract`), so the write gate and
    // the read gate cannot disagree about what a legal body is.
    crate::self_write::check_body(args.body.as_str())
        .map_err(|e| AppError::Usage(format!("--body: {e}")))?;

    // Counted before and after because `force_write` reports a replay and a
    // fresh write with the same shape: both hand back a `ForceWriteResult`
    // naming a memory. The count is the only honest signal available, and
    // saying "stored" for a write that stored nothing is exactly the class of
    // lie this whole exercise exists to stop telling.
    let before = count_in_scope(&repo, &scope, &path)?;

    let source = SourceRef::new(
        SessionId::new(args.session.as_str()),
        OutputAttemptId::new(key.clone()),
        args.speaker.clone(),
    );
    let subject_ref = placeholder::participants(args.body.as_str())
        .ok()
        .and_then(|ids| ids.first().cloned())
        .and_then(|id| SubjectRef::new(id.as_str()).ok());

    let write = ForceWrite::new(
        scope.clone(),
        MemoryContent::with_subject_ref(
            args.body.as_str(),
            CONTENT_SCHEMA_VERSION,
            Categories::empty(),
            subject_ref,
        ),
        WriteAuthority::SlashCommand,
        vec![source],
    );

    let result = repo
        .force_write(write, ForceWriteIdempotencyKey::new(key.clone()))
        .map_err(|e| AppError::Memory(format!("the write was refused: {e}")))?;

    let after = count_in_scope(&repo, &scope, &path)?;
    let outcome = if after > before {
        "stored"
    } else {
        "replayed — this exact authorization was already on file, nothing was added"
    };

    Ok(format!(
        "store:      {}\n         session:    {}\n         character:  {}\n         speaker:    {}\n         authority:  SlashCommand\n         memory:     {}\n         outcome:    {}\n         in scope:   {} memor{}\n",
        path.display(),
        args.session,
        args.character,
        args.speaker,
        result.memory.as_str(),
        outcome,
        after,
        if after == 1 { "y" } else { "ies" },
    ))
}

fn count_in_scope(
    repo: &dio_store::SqliteCharacterMemoryRepository,
    scope: &CharacterMemoryScope,
    path: &std::path::Path,
) -> Result<usize, AppError> {
    repo.memories_for(scope)
        .map(|v| v.len())
        .map_err(|e| AppError::Memory(format!("cannot read {}: {e}", path.display())))
}

// ---------------------------------------------------------------------------
// recall
// ---------------------------------------------------------------------------

/// Parsed arguments for the `recall` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecallArgs {
    /// What is being asked; the lexical query and the turn's user input.
    pub query: String,
    /// Session (one story) to recall within.
    pub session: String,
    /// Whose memory is being recalled.
    pub character: CharacterId,
    /// Directory holding the cast.
    pub cards: String,
    /// Database path override.
    pub store: Option<String>,
}

impl RecallArgs {
    /// Parse `recall`'s arguments (everything after the subcommand).
    pub fn parse(args: &[String]) -> Result<Self, AppError> {
        let mut query: Option<String> = None;
        let mut session = DEFAULT_SESSION.to_owned();
        let mut character: Option<String> = None;
        let mut cards_dir: Option<String> = None;
        let mut store: Option<String> = None;

        let mut i = 0;
        while i < args.len() {
            let flag = args[i].as_str();
            match flag {
                "--query" => query = Some(crate::value_after(args, i, "--query")?),
                "--session" => session = crate::value_after(args, i, "--session")?,
                "--character" => character = Some(crate::value_after(args, i, "--character")?),
                "--cards" => cards_dir = Some(crate::value_after(args, i, "--cards")?),
                "--store" => store = Some(crate::value_after(args, i, "--store")?),
                other if other.starts_with('-') => {
                    return Err(AppError::Usage(format!(
                        "unknown option '{other}' for recall (try --help)"
                    )))
                }
                other => {
                    return Err(AppError::Usage(format!(
                        "unexpected argument '{other}' — did you forget to quote the query?"
                    )))
                }
            }
            i += 2;
        }

        let query =
            query.ok_or_else(|| AppError::Usage("recall requires --query <TEXT>".to_owned()))?;
        if query.trim().is_empty() {
            return Err(AppError::Usage("--query must not be blank".to_owned()));
        }

        let character = character.ok_or_else(|| {
            AppError::Usage(
                "recall requires --character <ID>: memory is per-character, and a recall \
                 with no owner would be a search of somebody unspecified"
                    .to_owned(),
            )
        })?;
        let character = CharacterId::try_new(&character)
            .map_err(|e| AppError::Usage(format!("--character: {e}")))?;

        // No default cast directory, for the same reason `cards` has none: a
        // guess would report an empty cast for a path the caller never named,
        // and here that would silently turn every remembered identity into a
        // tombstone.
        let cards = cards_dir.ok_or_else(|| {
            AppError::Usage(
                "recall requires --cards <DIR>: stored memories name people by id, and \
                 turning those back into names needs the cast they were written against"
                    .to_owned(),
            )
        })?;

        if session.trim().is_empty() {
            return Err(AppError::Usage("--session must not be blank".to_owned()));
        }

        Ok(RecallArgs {
            query,
            session,
            character,
            cards,
            store,
        })
    }
}

/// Execute `recall`: retrieve scope-bound candidates and render one turn.
///
/// The rendered candidates are what a model would be shown. The **stored**
/// bodies are deliberately not printed: the storage form is not the model's
/// view, and a command that printed both would make the difference between
/// them look decorative.
pub fn run_recall(args: &RecallArgs) -> Result<String, AppError> {
    let path = store::resolve(args.store.as_deref())?;
    let mut repo = store::open(&path)?;

    let library = cards::CardLibrary::load_dir(&args.cards)?;
    let card = library
        .get(&args.character)
        .ok_or_else(|| {
            AppError::Usage(format!(
                "no card for {} in {}: recall renders stored ids through the cast, so the \
                 character doing the remembering has to be on file",
                args.character, args.cards
            ))
        })?
        .card
        .clone();

    let scope = CharacterMemoryScope::new(
        SessionId::new(args.session.as_str()),
        args.character.clone(),
    );
    let kernel = kernel_bound_to(&args.session, &args.character, &card, &mut repo)?;
    let query = RetrievalQuery::new(scope, args.query.as_str(), vec![], vec![]);
    let inputs = scaffold_inputs(&card, &args.query, false)?;

    // Semantic retrieval: use OnnxE5SmallBackend for real semantic matching.
    // Falls back to lexical-only if ONNX/model is not configured.
    let e5_backend = OnnxE5SmallBackend::shared_from_env();
    let (text, lexical_count, semantic_count) = match e5_backend {
        Ok(e5) => {
            let outcome = retrieve_and_render_alpha(
                &repo,
                e5,
                &library,
                &query,
                &kernel,
                &args.character,
                &card,
                inputs,
                // No reading: this is the `recall` dump, not a speaking turn.
                // Its job is to show what retrieval found, and putting a
                // character's standing opinion into that output would make the
                // dump a worse diagnostic — a reader could not tell a recalled
                // memory from a standing claim.
                None,
                // Diagnostics use the model's measured threshold.
                None,
            )
            .map_err(|e| AppError::Turn(e.to_string()))?;
            let text = candidate_text(&outcome.render);
            (
                text,
                outcome.lexical_matched_view.len(),
                outcome.semantic_ranked_universe.len(),
            )
        }
        Err(e) => {
            // Fallback to lexical-only if ONNX/model is not configured.
            // Bilingual-ready: print a one-line notice so the operator knows
            // semantic retrieval is unavailable and recall is lexical-only.
            eprintln!("⚠ 语义召回不可用（{e}），降级为词法召回");
            let outcome = retrieve_and_render(
                &repo,
                &library,
                &query,
                &kernel,
                &args.character,
                &card,
                inputs,
                // As above: a recall dump, not a speaking turn.
                None,
            )
            .map_err(|e| AppError::Turn(e.to_string()))?;
            let text = candidate_text(&outcome.render);
            (text, outcome.attributions.len(), 0)
        }
    };

    let mut out = format!(
        "store:      {}\n         session:    {}\n         character:  {}\n         query:      {}\n         lexical:    {} candidate{}\n         semantic:   {} candidate{}\n",
        path.display(),
        args.session,
 // The name, not the id the caller happened to type. The header is
        // chrome addressed to a person, and every other line of chrome in this
        // program says who somebody is. The argument is an input, not a
        // rendering of the cast.
        card.core.name,
        args.query,
        lexical_count,
        if lexical_count == 1 { "" } else { "s" },
        semantic_count,
        if semantic_count == 1 { "" } else { "s" },
    );
    if text.is_empty() {
        out.push_str(
            "\n(nothing matched — an empty recall is a turn with nothing to say, \
             not a failure)\n",
        );
    } else {
        // Both views, one after the other, from one retrieval.
        //
        // `recall` is a debugging command, and the thing worth debugging is
        // exactly this divergence — so printing only the model's view would
        // hide the question the command exists to answer, and printing only the
        // user's would make it impossible to check the retrieval itself.
        //
        // The two are built by different functions on purpose. Nothing here
        // rewrites the model's text on the way out: a global substitution would
        // also strip the ids out of everything downstream of here, which is the
        // half of the system that resolves people. `display::for_user` is
        // called at this boundary and nowhere else.
        let cast = resolver_for(&library);
        // The owner's word for somebody nobody can name, read from the same
        // `env.conf` the settings page writes. A command that prints names to
        // a person must print the person's word, not a hard-coded one.
        let unresolved = crate::Settings::from_files().unresolved_name;
        out.push_str("\nas the model would see it (ids are what it resolves against):\n");
        for line in text.lines() {
            out.push_str("  ");
            out.push_str(line);
            out.push('\n');
        }
        out.push_str("\nas the user would see it (names):\n");
        for line in text.lines() {
            out.push_str("  ");
            out.push_str(&crate::display::for_user_with(line, &cast, &unresolved));
            out.push('\n');
        }
    }
    Ok(out)
}

/// The id → name map for a loaded cast, for the display layer.
///
/// Built from the library rather than re-read per line so that every id in
/// one command's output resolves against one snapshot of the cast. Resolving
/// per line would mean a rename landing mid-render could show two spellings
/// of the same person in a single block of output.
fn resolver_for(library: &cards::CardLibrary) -> crate::display::BoxedResolver<'_> {
    let names: std::collections::BTreeMap<CharacterId, String> = library
        .entries()
        .map(|(id, card)| (id.clone(), card.core.name.clone()))
        .collect();
    crate::display::resolver_from(names)
}

/// A session kernel bound to the one character being recalled.
///
/// The lifecycle comes off the card when the card declares a cold start,
/// because that is where the project already decided cold start retires.
/// A card with no cold start has nothing to retire, so `Manual` is the honest
/// answer rather than an invented turn count.
/// Visible to the crate because `chat` needs the same kernel, built the same
/// way. A second copy of it in `chat.rs` would be a second place for the
/// lifecycle rule above to be got right.
pub(crate) fn kernel_bound_to(
    session: &str,
    character: &CharacterId,
    card: &CharacterCard,
    repo: &mut SqliteCharacterMemoryRepository,
) -> Result<SessionKernel, AppError> {
    let mode = match &card.cold_start {
        Some(cs) => LifecycleMode::from_expiry_policy(&cs.expiry_policy),
        None => LifecycleMode::Manual,
    };
    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new(session, &mut ids);

    // Restore state from DB if it exists (persistence across restarts)
    let saved_state = repo
        .load_character_state(&SessionId::new(session), character)
        .map_err(|e| AppError::Turn(format!("cannot load state for {character}: {e}")))?;

    let (health, position) = if let Some((h, p)) = saved_state {
        (Some(h), p)
    } else {
        //  没有行 = 这个世界从没说过它站在哪。绑定仍然要一个值，但那个值必须
        //  是"没有位子"（三级皆空），不是 `realm/zone/scene` —— 后者会让每个
        //  没被放置过的角色都站在同一个场景里，于是它们互相听得见对方。
        (
            None,
            dio_core::session::position::CharacterPosition::new("", "", ""),
        )
    };

    kernel
        .bind_character(character.clone(), mode, position)
        .map_err(|e| AppError::Turn(format!("cannot bind {character}: {e}")))?;

    // Apply restored health AFTER bind (bind resets to Normal)
    if let Some(h) = health {
        kernel
            .set_health(character, h)
            .map_err(|e| AppError::Turn(format!("cannot restore health for {character}: {e}")))?;
    }

    kernel
        .start()
        .map_err(|e| AppError::Turn(format!("cannot start the session: {e}")))?;
    Ok(kernel)
}

/// The scaffold runtime input, with the three fields the CLI actually knows.
///
/// Visible to the crate because `chat` renders through the same skeleton and
/// then fills in the one scope `recall` has nothing to put in. Two copies of
/// the scaffold would be two things to update when it changes, and the one that
/// was forgotten would still pass its own tests.
pub(crate) fn scaffold_inputs(
    card: &CharacterCard,
    query: &str,
    for_chat: bool,
) -> Result<TurnInputs, AppError> {
    let scaffold = if for_chat {
        CHAT_RUNTIME_INPUT_SCAFFOLD
    } else {
        RECALL_RUNTIME_INPUT_SCAFFOLD
    };
    let mut ri: RuntimeInput = serde_json::from_str(scaffold).map_err(|e| {
        AppError::Turn(format!(
            "the CLI's runtime-input scaffold does not parse: {e}"
        ))
    })?;
    if for_chat {
        // 四段的文字都来自可改写的模板；优先级与压缩语义仍由脚手架定。
        ri.system.handshake_protocol.node = template::render(&CHAT_HANDSHAKE, &[]);
        ri.system.rp_system_contract.node = template::render(&CHAT_ROLE_CONTRACT, &[]);
        ri.system.response_policy.node = template::render(&CHAT_RESPONSE_POLICY, &[]);
        ri.system.output_format_contract.node = template::render(&CHAT_OUTPUT_FORMAT, &[]);
    }
    ri.character.character_id = card.character_id.clone();
    ri.character.name = card.core.name.clone();
    // No card content here. The scaffold used to write `core_identity` into
    // `character_core`, which put the character's long-term model in every base
    // prompt whether or not it was asked for — and made `get_own_card` a tool
    // the model never needed. The character slot is re-filled from the kernel
    // by B5b projection anyway; what belongs in a dialogue prompt is the
    // current state, not the card.
    ri.character.character_core = None;
    ri.user.current_user_input.text = query.to_owned();
    Ok(TurnInputs::from_runtime_input(ri))
}

/// The memory-candidate segments of a render, joined.
fn candidate_text(render: &TurnRender) -> String {
    render
        .rendered
        .segments
        .iter()
        .filter(|s| s.label.contains("character_memory_candidates"))
        .map(|s| s.text.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn remember_needs_a_speaker_because_provenance_is_not_ownership() {
        let err = RememberArgs::parse(&argv(&["--body", "x", "--character", "char_00000001"]))
            .expect_err("no speaker");
        assert!(matches!(err, AppError::Usage(_)));
    }

    #[test]
    fn the_derived_key_separates_writes_that_differ_only_in_where_a_colon_falls() {
        let a = RememberArgs::parse(&argv(&[
            "--body",
            "b",
            "--character",
            "char_00000001",
            "--speaker",
            "char_00000001",
            "--session",
            "a:b",
        ]))
        .expect("a");
        let b = RememberArgs::parse(&argv(&[
            "--body",
            "b",
            "--character",
            "char_00000001",
            "--speaker",
            "char_00000001",
            "--session",
            "a",
        ]))
        .expect("b");
        assert_ne!(a.idempotency_key(), b.idempotency_key());
    }

    #[test]
    fn an_identical_command_derives_an_identical_key() {
        let flags = argv(&[
            "--body",
            "家里的猫叫豆包",
            "--character",
            "char_00000001",
            "--speaker",
            "char_00000002",
        ]);
        let a = RememberArgs::parse(&flags).expect("a");
        let b = RememberArgs::parse(&flags).expect("b");
        assert_eq!(a.idempotency_key(), b.idempotency_key());
    }

    #[test]
    fn recall_refuses_to_guess_a_cast_directory() {
        let err = RecallArgs::parse(&argv(&["--query", "q", "--character", "char_00000001"]))
            .expect_err("no cards");
        assert!(matches!(err, AppError::Usage(_)));
    }
}
