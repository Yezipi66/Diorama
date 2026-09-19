//! Multi-character conversation loop — director-driven architecture.
//!
//! ```text
//! User input → Director → Chat LLM → record → Director → Chat LLM → ... → back to user
//! Write LLM: background, per-character, flushes every 5 turns or 20 interactions
//! ```

use std::collections::HashSet;

use dio_core::character_card::CharacterCard;
use dio_core::memory::CharacterMemoryScope;
use dio_core::session::position::{filter_witness_view, is_communicative, CharacterPosition, HealthStatus};
use dio_core::session::{CharacterId, LifecycleMode, SequentialIds, SessionKernel};
use crate::chat::{ChatArgs, MultiCharSpec};
use dio_core::transcript::{NewTurn, SourceType};
use dio_core::window::{older_turns_for_summary, windowed_history, ConversationWindow, WindowedHistory};
use dio_core::scope::{ConversationTurn, TurnSpeaker};

use dio_llm::{ChatModel, ChatRequest, WriteModel};

use crate::director::parse_mentions;
use crate::multi_char::MultiCharDirector;

const WRITE_LLM_FLUSH_TURNS: usize = 5;
const WRITE_LLM_FLUSH_INTERACTIONS: usize = 20;

pub fn run<L, W, M, X>(
    args: &crate::ChatArgs,
    settings: &crate::Settings,
    source: &mut L,
    out: &mut W,
    model: &M,
    base_url: &str,
    writer: Option<X>,
    characters: Vec<(CharacterId, CharacterCard, CharacterPosition, HealthStatus)>,
) -> Result<usize, AppError>
where
    L: crate::LineSource + ?Sized,
    W: std::io::Write,
    M: ChatModel,
    X: WriteModel + Send + Sync + Clone + 'static,
{
    let _ = base_url;
    let path = crate::store::resolve(args.store.as_deref())?;
    let mut repo = crate::store::open(&path)?;

    let library = crate::cards::CardLibrary::load_dir(&args.cards)?;
    let persona = library.get(&args.user).ok_or_else(|| {
        AppError::Usage(format!(
            "no card for {} in {}: your own persona is a card like any other",
            args.user, args.cards
        ))
    })?;
    let persona_name = persona.card.core.name.clone();

    let resolved = crate::session::resolve_session(&repo, args)?;
    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new(resolved.session.as_str(), &mut ids);
    kernel.start().map_err(|e| AppError::Turn(format!("cannot start the session: {e}")))?;

    for (id, card, position, health) in &characters {
        kernel
            .bind_character(
                id.clone(),
                card.cold_start
                    .as_ref()
                    .map(|cs| LifecycleMode::from_expiry_policy(&cs.expiry_policy))
                    .unwrap_or(LifecycleMode::Manual),
                position.clone(),
            )
            .map_err(|e| AppError::Turn(format!("cannot bind {id}: {e}")))?;
        kernel.set_health(id, *health).map_err(|e| AppError::Turn(format!("cannot set health for {id}: {e}")))?;
    }

    let window = ConversationWindow::new(args.window);
    let dump = args.dump.as_deref().map(crate::dump::Dump::new);

    let mut director = MultiCharDirector::new(
        characters.iter()
            .filter(|(id, _, _, _)| kernel.binding(id).ok().map_or(true, |b| is_communicative(b.health)))
            .map(|(id, _, _, _)| id.clone())
            .collect(),
    );

    let known: Vec<(CharacterId, String)> = characters.iter()
        .map(|(id, card, _, _)| (id.clone(), card.core.name.clone()))
        .collect();

    let mut rng = rand::thread_rng();

    #[cfg(feature = "llm-http")]
    let director_llm: Option<Box<dyn crate::director_llm::DirectorLlm>> =
        if settings.director_endpoint.is_some() && settings.director_model.is_some() {
            match settings.build_hub() {
                Ok(hub) => match hub.http_chat_model(&dio_llm::Role::director(), dio_llm::ThinkingPolicy::Off) {
                    Ok(metered) => Some(Box::new(crate::director_llm::HttpDirectorLlm::new(metered))),
                    Err(_) => { writeln!(out, "⚠ 导演 LLM 不可用").map_err(crate::io_failed)?; None }
                },
                Err(e) => { writeln!(out, "⚠ 无法构建导演 Hub: {e}").map_err(crate::io_failed)?; None }
            }
        } else { None };

    #[cfg(not(feature = "llm-http"))]
    let director_llm: Option<Box<dyn crate::director_llm::DirectorLlm>> = None;

    writeln!(out, "store:      {}\nsession:    {}{}\ncharacters: {}\nuser:       {}  {}\nwindow:     {} turns\ndirector:   {}\n\n{} to leave\n",
        path.display(), resolved.session.as_str(),
        if resolved.is_new { "  (new story)" } else { "" },
        characters.iter().map(|(_, c, _, _)| c.core.name.as_str()).collect::<Vec<_>>().join(", "),
        args.user, persona_name, args.window,
        if director_llm.is_some() { "llm" } else { "round-robin" },
        crate::QUIT_COMMAND,
    ).map_err(crate::io_failed)?;

    let mut recorded = 0usize;
    let mut user_turn_count: usize = 0;
    let mut interaction_count: usize = 0;
    let mut current_participants: HashSet<CharacterId> = HashSet::new();
    let mut recent_memory_ids: Vec<(String, usize)> = Vec::new();
    let cooldown_turns: usize = 5;
    let penalty_turns: usize = 20;

    let mut bg_extraction: Option<std::thread::JoinHandle<(Result<crate::extract::Extracted, AppError>, Vec<u8>, Option<String>)>> = None;

    let leaving = loop {
        crate::interrupt::arm();

        if let Some(handle) = bg_extraction.take() {
            if handle.is_finished() {
                if let Ok((result, out_bytes, trouble)) = handle.join() {
                    if !out_bytes.is_empty() { let _ = out.write_all(&out_bytes); }
                    if let Some(why) = trouble { let _ = writeln!(out, "!! 提取记录没写成：{why}"); }
                    if let Ok(outcome) = result {
                        if let Some(line) = crate::extract::note(&outcome) { let _ = writeln!(out, "{line}"); }
                    }
                }
            } else {
                bg_extraction = Some(handle);
            }
        }

        let line = match source.next_line(crate::PROMPT, out).map_err(crate::io_failed)? {
            crate::Spoken::Line(line) => line,
            crate::Spoken::EndOfInput => { writeln!(out).map_err(crate::io_failed)?; break crate::Leaving::EndOfInput; }
            crate::Spoken::Cancelled => match crate::confirm_leaving(&mut *source, &mut *out)? {
                Some(reason) => break reason,
                None => continue,
            },
        };
        let said = line.trim();

        if said == crate::QUIT_COMMAND { break crate::Leaving::Quit; }

        if characters.len() > 1 {
            if said == "/status" {
                writeln!(out, "=== 角色状态 ===").map_err(crate::io_failed)?;
                for (id, card, _, _) in &characters {
                    let pos = kernel.position(id).ok();
                    let health = kernel.health(id).ok();
                    writeln!(out, "{} ({}) | 位置: {} | 状态: {}",
                        card.core.name, id,
                        pos.map(|p| format!("{}:{}:{}", p.realm, p.zone, p.scene)).unwrap_or_else(|| "未知".into()),
                        health.map(|h| h.to_string()).unwrap_or_else(|| "未知".into()),
                    ).map_err(crate::io_failed)?;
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
                        if let Some(d) = pos_parts.get(3) { pos = pos.with_detail(*d); }
                        kernel.set_position(&target, pos).map_err(|e| AppError::Turn(format!("cannot move {target}: {e}")))?;
                        writeln!(out, "→ {} 移动成功", parts[0]).map_err(crate::io_failed)?;
                    } else { writeln!(out, "⚠ 无效的角色 ID").map_err(crate::io_failed)?; }
                } else { writeln!(out, "⚠ 用法: /move <ID> <realm:zone:scene:detail>").map_err(crate::io_failed)?; }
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
                            _ => { writeln!(out, "⚠ 无效的状态").map_err(crate::io_failed)?; continue; }
                        };
                        kernel.set_health(&target, health).map_err(|e| AppError::Turn(format!("cannot heal {target}: {e}")))?;
                        if is_communicative(health) { director.add_character(target.clone()); }
                        else { director.remove_character(&target); }
                        writeln!(out, "→ {} 状态已更新为 {}", parts[0], health).map_err(crate::io_failed)?;
                    } else { writeln!(out, "⚠ 无效的角色 ID").map_err(crate::io_failed)?; }
                } else { writeln!(out, "⚠ 用法: /heal <ID> <状态>").map_err(crate::io_failed)?; }
                continue;
            }
        }

        if said.is_empty() { continue; }

        user_turn_count += 1;
        director.record_user_input();

        // Inner director-driven loop
        'director_loop: loop {
            let mentions = parse_mentions(said);
            let target_character: Option<CharacterId> = if !mentions.is_empty() {
                director.decide_responder(&mentions, &known, &mut rng)
            } else if characters.len() == 1 {
                Some(characters[0].0.clone())
            } else if let Some(llm) = director_llm.as_ref() {
                let candidates: Vec<_> = characters.iter()
                    .filter(|(id, _, _, _)| kernel.binding(id).ok().map_or(true, |b| is_communicative(b.health)))
                    .map(|(id, card, _, health)| (id.clone(), card.clone(), *health, kernel.relation_depth(id).ok().unwrap_or(0)))
                    .collect();
                let recent_turns: Vec<String> = repo.recent_turns(&resolved.session, 5)
                    .map_err(|e| AppError::Memory(format!("cannot read history: {e}")))?.iter()
                    .map(|t| format!("{}: {}", t.speaker, t.body)).collect();
                match llm.decide(&candidates, &recent_turns, said) {
                    Ok(id) => Some(id),
                    Err(_) => { writeln!(out, "⚠ 导演 LLM 失败，回退到 round-robin").map_err(crate::io_failed)?; director.decide_responder(&[], &known, &mut rng) }
                }
            } else {
                director.decide_responder(&[], &known, &mut rng)
            };

            let target_character = match target_character {
                Some(ch) => ch,
                None => break 'director_loop,
            };

            director.record_speaker(&target_character);
            interaction_count += 1;
            current_participants.insert(target_character.clone());

            let card = characters.iter().find(|(id, _, _, _)| id == &target_character).map(|(_, c, _, _)| c.clone()).unwrap_or_else(|| characters[0].1.clone());

            let history = windowed_history(&repo, &resolved.session, window)
                .map_err(|e| AppError::Memory(format!("cannot read the conversation: {e}")))?;

            let history = WindowedHistory {
                turns: history.turns.iter().map(|turn| match &turn.speaker {
                    TurnSpeaker::User => turn.clone(),
                    TurnSpeaker::Character { id } => {
                        let sp = kernel.character_positions().get(id).cloned();
                        let op = kernel.position(&target_character).ok();
                        match (sp, op) {
                            (Some(sp), Some(op)) => ConversationTurn { speaker: turn.speaker.clone(), text: filter_witness_view(&turn.text, &sp, &op) },
                            _ => turn.clone(),
                        }
                    }
                }).collect(),
                ..history
            };

            let history = if let Some(writer) = writer.as_ref() {
                if history.more_before && history.summary.is_none() {
                    if let Ok(older_turns) = older_turns_for_summary(&repo, &resolved.session, history.first_seq.unwrap_or(0), 20) {
                        WindowedHistory { summary: writer.summarize(&older_turns).ok(), ..history }
                    } else { history }
                } else { history }
            } else { history };

            let inputs = crate::turn_inputs(&card, said, &history)?;

            let memory_scope = CharacterMemoryScope::new(resolved.session.clone(), target_character.clone());
            let current_turn = user_turn_count;
            let cooldown_memory_ids: Vec<String> = recent_memory_ids.iter().filter(|(_, turn)| current_turn - *turn <= cooldown_turns).map(|(id, _)| id.clone()).collect();
            let penalty_memory_ids: Vec<String> = recent_memory_ids.iter().filter(|(_, turn)| { let age = current_turn - *turn; age > cooldown_turns && age <= penalty_turns }).map(|(id, _)| id.clone()).collect();

            let retrieval_query = dio_retrieval::RetrievalQuery::new(memory_scope, said, cooldown_memory_ids, penalty_memory_ids);

            let embedding = dio_retrieval::embedding::real::OnnxE5SmallBackend::shared_from_env();
            let render = match embedding {
                Ok(e5) => {
                    let alpha_outcome = dio_retrieval::semantic::orchestrate::retrieve_and_render_alpha(&repo, e5, &retrieval_query, &kernel, &target_character, &card, inputs.clone());
                    match alpha_outcome {
                        Ok(outcome) => {
                            for attr in &outcome.semantic_ranked_universe { recent_memory_ids.push((attr.memory.as_str().to_string(), current_turn)); }
                            outcome.render
                        }
                        Err(e) => {
                            writeln!(out, "!! 记忆召回失败：{e}").map_err(crate::io_failed)?;
                            dio_core::turn_render::render_binding_with_memory_candidates(&kernel, &target_character, &card, inputs, Vec::new()).map_err(|e| AppError::Turn(e.to_string()))?
                        }
                    }
                }
                Err(e) => {
                    eprintln!("⚠ 语义召回不可用（{e}），降级为词法召回");
                    let outcome = dio_retrieval::retrieve_and_render(&repo, &library, &retrieval_query, &kernel, &target_character, &card, inputs)
                        .map_err(|e| AppError::Turn(e.to_string()))?;
                    outcome.render
                }
            };

            recent_memory_ids.retain(|(_, turn)| current_turn - *turn <= penalty_turns);

            let request = ChatRequest::new(&render.rendered);

            if let Some(dump_path) = &args.dump_chat {
                if let Err(err) = crate::dump_chat::ChatDump::new(dump_path).write(&request) {
                    writeln!(out, "!! chat dump write failed: {err}").map_err(crate::io_failed)?;
                }
            }

            let reply = match model.reply(&request) {
                Ok(reply) => reply,
                Err(err) => { writeln!(out, "!! {err}").map_err(crate::io_failed)?; continue; }
            };

            if crate::interrupt::taken() { writeln!(out, "^C  (reply discarded)").map_err(crate::io_failed)?; continue; }

            writeln!(out, "[{}] {}", card.core.name, reply.text).map_err(crate::io_failed)?;

            let user_turn = NewTurn::new(resolved.session.clone(), args.user.clone(), SourceType::UserMessage, said)
                .map_err(|e| AppError::Turn(format!("cannot record what you said: {e}")))?;
            repo.append_turn(user_turn).map_err(|e| AppError::Memory(format!("cannot record what you said: {e}")))?;
            recorded += 1;

            let character_turn = NewTurn::new(resolved.session.clone(), target_character.clone(), SourceType::CharacterMessage, reply.text.as_str())
                .map_err(|e| AppError::Turn(format!("cannot record the reply: {e}")))?;
            repo.append_turn(character_turn).map_err(|e| AppError::Memory(format!("cannot record the reply: {e}")))?;
            kernel.record_turn_for(&target_character).map_err(|e| AppError::Turn(format!("cannot advance session clock: {e}")))?;
            recorded += 1;

            if let Some(writer) = writer.as_ref() {
                let repo_clone = repo.clone();
                let session = resolved.session.clone();
                let character = target_character.clone();
                let card_clone = card.clone();
                let bg_writer = writer.clone();
                let bg_dump = dump.clone();
                bg_extraction = Some(std::thread::spawn(move || {
                    let mut repo = repo_clone;
                    let mut observer = crate::extract::Observer::new(bg_dump);
                    let result = crate::extract::extract_if_due(&mut repo, &session, &character, &bg_writer, &mut observer, Some(&card_clone));
                    (result, observer.out, observer.trouble)
                }));
            }
        }

        // Write LLM flush check
        if user_turn_count % WRITE_LLM_FLUSH_TURNS == 0 || interaction_count >= WRITE_LLM_FLUSH_INTERACTIONS {
            current_participants.clear();
            interaction_count = 0;
        }
    };

    if let Some(handle) = bg_extraction { let _ = handle.join(); }

    Ok(recorded)
}
