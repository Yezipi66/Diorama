//! Stage 0 of the auto character-card generation system: the read-only tools
//! the card LLM uses to see the scene it is writing into.
//!
//! # Why a trait
//!
//! The card LLM must not be able to move anything. Design §5 gives it exactly
//! two read tools — `scene_snapshot` and `character_roster` — and no write tool
//! but the card writer itself. A trait is what makes that a boundary rather
//! than a convention: the generation handler is generic over [`CardGenTool`],
//! so a test can hand it a fixture and a production build hands it
//! [`SqliteCardGenTool`], and neither can reach a write path through this
//! interface.
//!
//! # What "read-only" means here
//!
//! [`SqliteCardGenTool`] reads the transcript, the persisted character states,
//! the story ruler, and the card directory. It never writes. In particular it
//! does **not** touch the cold-start lifecycle counters or the memory write
//! lane — the hard boundary from design §1 — and it never calls
//! `save_character_state` / `save_emotional_state`, even though it reads the
//! columns they wrote.
//!
//! # Why the snapshot is shaped like this
//!
//! A card is written *into* a scene, so the model needs to know what the scene
//! is: what was just said, who is standing where, and what the world's ruler
//! says the current act and time are. Everything here is a fact the store
//! already holds; nothing is inferred or invented. A character with no position
//! is reported with an empty [`CharacterPosition`] (unplaced), not a
//! synthesized "somewhere".

use std::path::PathBuf;

use dio_core::memory::{ActiveMemoryHeadSource, CharacterMemoryScope};
use dio_core::session::position::CharacterPosition;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::TranscriptStore;
use dio_store::SqliteCharacterMemoryRepository;
use serde::Serialize;

use crate::cards::CardLibrary;

/// How many recent turns a scene snapshot carries.
pub const SCENE_TURN_LIMIT: usize = 10;

/// How many recent memories a roster entry summarizes.
pub const ROSTER_MEMORY_LIMIT: usize = 3;

/// The read-only surface the card LLM is allowed to call.
///
/// Both methods take a session id rather than a live kernel: a card generation
/// call is not part of a turn, so it has no `SessionKernel` in hand, and
/// requiring one would make the tool unusable from the manual entry point.
pub trait CardGenTool {
    /// What the scene looks like right now: recent turns, positions, events.
    fn scene_snapshot(&self, session: &SessionId) -> Result<SceneSnapshot, String>;

    /// The cast the new character would join.
    fn character_roster(&self, session: &SessionId) -> Result<Vec<RosterEntry>, String>;
}

/// One turn in a scene snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SceneTurn {
    /// Who spoke, as a canonical character id.
    pub speaker_id: String,
    /// That character's name, or empty when the cast has no card for them (a
    /// user with no authored persona, say). Empty is honest; a guessed name
    /// would be a second source of truth.
    pub speaker_name: String,
    /// The utterance, verbatim.
    pub text: String,
}

/// One character's current position in the scene.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScenePosition {
    /// The character's canonical id.
    pub character_id: String,
    /// The character's name, or empty when no card is on file.
    pub name: String,
    /// Where they stand. Unplaced (empty tiers) when the session never said.
    pub position: CharacterPosition,
}

/// One thing the world's ruler or a character's state history records.
///
/// `kind` is a stable, lower-case identifier (`"act"`, `"in_story_time"`,
/// `"settlement"`, `"state_change"`); `text` is the human-readable line the
/// card LLM sees. Keeping the two apart lets a renderer group by kind without
/// parsing prose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SceneEvent {
    /// Stable identifier of the event's kind.
    pub kind: String,
    /// Human-readable description.
    pub text: String,
}

/// The scene as the card LLM sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SceneSnapshot {
    /// The session this snapshot is of.
    pub session_id: String,
    /// The most recent turns, oldest first, up to [`SCENE_TURN_LIMIT`].
    pub recent_turns: Vec<SceneTurn>,
    /// Every character whose state the session has recorded.
    pub positions: Vec<ScenePosition>,
    /// World-ruler facts and recent state changes, in a stable order.
    pub events: Vec<SceneEvent>,
    /// 设定集的世界总纲（没有这一章时取前几条），新角色要贴合这个世界的题材。
    /// 没有设定集时为空串。
    #[serde(skip_serializing_if = "String::is_empty")]
    pub world_overview: String,
}

/// One member of the cast, as the card LLM sees them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RosterEntry {
    /// Canonical character id.
    pub character_id: String,
    /// The character's name.
    pub name: String,
    /// The character's species, verbatim from the card.
    pub species: String,
    /// The character's core identity, verbatim from the card.
    pub core_identity: String,
    /// Current health. `Normal` when the session has no row for them.
    pub health: dio_core::session::position::HealthStatus,
    /// Current position. Unplaced when the session has no row for them.
    pub position: CharacterPosition,
    /// The character's own current emotional state, or empty when they have
    /// never said.
    pub emotional_state: String,
    /// A short summary of the character's most recent memories, when they have
    /// any. `None` means no active memories — not an empty summary.
    pub recent_memory_summary: Option<String>,
}

/// The SQLite-backed [`CardGenTool`]: transcript + character states + story
/// ruler + the card directory.
pub struct SqliteCardGenTool {
    repo: SqliteCharacterMemoryRepository,
    cards_dir: PathBuf,
}

impl SqliteCardGenTool {
    /// Bind the tool to one store and one card directory.
    pub fn new(repo: SqliteCharacterMemoryRepository, cards_dir: impl Into<PathBuf>) -> Self {
        Self {
            repo,
            cards_dir: cards_dir.into(),
        }
    }

    /// The card directory this tool reads the cast from.
    pub fn cards_dir(&self) -> &std::path::Path {
        &self.cards_dir
    }

    fn library(&self) -> Result<CardLibrary, String> {
        CardLibrary::load_dir(&self.cards_dir).map_err(|e| e.to_string())
    }

    fn name_of(library: &CardLibrary, id: &CharacterId) -> String {
        library
            .get(id)
            .map(|loaded| loaded.card.core.name.clone())
            .unwrap_or_default()
    }
}

impl CardGenTool for SqliteCardGenTool {
    fn scene_snapshot(&self, session: &SessionId) -> Result<SceneSnapshot, String> {
        let library = self.library()?;

        let turns = self
            .repo
            .recent_turns(session, SCENE_TURN_LIMIT)
            .map_err(|e| e.to_string())?;
        let recent_turns = turns
            .into_iter()
            .map(|turn| SceneTurn {
                speaker_id: turn.speaker.as_str().to_string(),
                speaker_name: Self::name_of(&library, &turn.speaker),
                text: turn.body,
            })
            .collect();

        let states = self
            .repo
            .all_character_states(session)
            .map_err(|e| e.to_string())?;
        let positions = states
            .iter()
            .map(|(id, _health, position)| ScenePosition {
                character_id: id.as_str().to_string(),
                name: Self::name_of(&library, id),
                position: position.clone(),
            })
            .collect::<Vec<_>>();

        let mut events = Vec::new();
        let ruler = self.repo.story_ruler(session);
        if let Some(act) = &ruler.act {
            let mut text = format!("第 {} 幕", act.index);
            if !act.title.trim().is_empty() {
                text.push('：');
                text.push_str(act.title.trim());
            }
            events.push(SceneEvent {
                kind: "act".to_string(),
                text,
            });
        }
        if let Some(time) = &ruler.in_story_time {
            if !time.trim().is_empty() {
                events.push(SceneEvent {
                    kind: "in_story_time".to_string(),
                    text: format!("故事内时间：{}", time.trim()),
                });
            }
        }
        if let Some(settlement) = &ruler.last_settlement {
            events.push(SceneEvent {
                kind: "settlement".to_string(),
                text: format!(
                    "上一处落脚点：第 {} 轮（turn {}）",
                    settlement.round_index, settlement.turn_id
                ),
            });
        }

        // 每个角色最近一条状态历史，只收有理由的——没有理由的行是机械写入，
        // 对车卡 LLM 不是「事件」。
        for (id, _health, _position) in &states {
            let history = self
                .repo
                .state_history_for(session, id, 1)
                .map_err(|e| e.to_string())?;
            if let Some(entry) = history.into_iter().next() {
                if !entry.reason.trim().is_empty() {
                    let place = if entry.detail.trim().is_empty() {
                        format!("{}/{}/{}", entry.realm, entry.zone, entry.scene)
                    } else {
                        format!(
                            "{}/{}/{}/{}",
                            entry.realm, entry.zone, entry.scene, entry.detail
                        )
                    };
                    events.push(SceneEvent {
                        kind: "state_change".to_string(),
                        text: format!(
                            "{} 的状态变化：{} @ {}（{}）",
                            Self::name_of(&library, id),
                            entry.health,
                            place,
                            entry.reason.trim()
                        ),
                    });
                }
            }
        }

        use dio_lorebook::lorebook::LorebookStore as _;
        let world_overview = match self.repo.read_lorebook(session) {
            Ok(lore) => crate::director_cast::render_world(Some(&lore), None),
            Err(_) => String::new(),
        };

        Ok(SceneSnapshot {
            session_id: session.as_str().to_string(),
            recent_turns,
            positions,
            events,
            world_overview,
        })
    }

    fn character_roster(&self, session: &SessionId) -> Result<Vec<RosterEntry>, String> {
        let library = self.library()?;
        let states = self
            .repo
            .all_character_states(session)
            .map_err(|e| e.to_string())?;

        let mut roster = Vec::new();
        for (id, card) in library.entries() {
            let (health, position) = states
                .iter()
                .find(|(sid, ..)| sid == id)
                .map(|(_, health, position)| (*health, position.clone()))
                .unwrap_or_else(|| {
                    (
                        dio_core::session::position::HealthStatus::Normal,
                        CharacterPosition::new("", "", ""),
                    )
                });
            let emotional_state = self
                .repo
                .load_emotional_state(session, id)
                .map_err(|e| e.to_string())?
                .unwrap_or_default();

            let scope = CharacterMemoryScope::new(session.clone(), id.clone());
            let heads = self
                .repo
                .active_memory_heads_for(&scope)
                .map_err(|e| e.to_string())?;
            // heads 是 `(seq asc, memory asc)`，即最旧在前；「近期」取最后 N 条。
            let start = heads.len().saturating_sub(ROSTER_MEMORY_LIMIT);
            let recent = &heads[start..];
            let summary = if recent.is_empty() {
                None
            } else {
                let joined = recent
                    .iter()
                    .map(|head| head.content.body.trim())
                    .filter(|body| !body.is_empty())
                    .collect::<Vec<_>>()
                    .join("; ");
                if joined.is_empty() {
                    None
                } else {
                    Some(joined)
                }
            };

            roster.push(RosterEntry {
                character_id: id.as_str().to_string(),
                name: card.core.name.clone(),
                species: card.core.species.clone(),
                core_identity: card.core.core_identity.clone(),
                health,
                position,
                emotional_state,
                recent_memory_summary: summary,
            });
        }
        Ok(roster)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use dio_core::memory::SourceType;
    use dio_core::session::position::HealthStatus;
    use dio_core::transcript::NewTurn;

    use super::*;

    struct Fixture {
        _dir: tempfile::TempDir,
        repo: SqliteCharacterMemoryRepository,
        cards: PathBuf,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = SqliteCharacterMemoryRepository::open(dir.path().join("store.db"))
            .expect("store opens");
        let cards = dir.path().join("cards");
        std::fs::create_dir_all(&cards).expect("cards dir");
        Fixture {
            _dir: dir,
            repo,
            cards,
        }
    }

    fn write_card(dir: &Path, id: &str, name: &str) {
        let card = serde_json::json!({
            "schema_version": "v2",
            "character_id": id,
            "core": {
                "name": name,
                "species": "人类",
                "core_identity": "测试角色",
                "core_personality": [],
                "core_principles": [],
                "role_anchors": [],
                "long_term_goals": [],
                "gender": "unspecified"
            }
        });
        std::fs::write(
            dir.join(format!("{id}.json")),
            serde_json::to_string(&card).expect("card json"),
        )
        .expect("write card");
    }

    fn say(
        repo: &mut SqliteCharacterMemoryRepository,
        session: &SessionId,
        speaker: &CharacterId,
        body: &str,
    ) {
        let turn = NewTurn::new(
            session.clone(),
            speaker.clone(),
            SourceType::UserMessage,
            body,
        )
        .expect("turn");
        repo.append_turn(turn).expect("append");
    }

    #[test]
    fn an_empty_session_yields_an_empty_snapshot_and_roster() {
        let f = fixture();
        let tool = SqliteCardGenTool::new(f.repo, &f.cards);
        let session = SessionId::new("story_00000001");

        let snapshot = tool.scene_snapshot(&session).expect("snapshot");
        assert_eq!(snapshot.session_id, "story_00000001");
        assert!(snapshot.recent_turns.is_empty());
        assert!(snapshot.positions.is_empty());
        assert!(snapshot.events.is_empty());

        let roster = tool.character_roster(&session).expect("roster");
        assert!(roster.is_empty());
    }

    #[test]
    fn a_session_with_turns_and_a_character_reports_them() {
        let mut f = fixture();
        let session = SessionId::new("story_00000001");
        let who = CharacterId::new("char_00000001");
        write_card(&f.cards, who.as_str(), "林晚");

        say(&mut f.repo, &session, &who, "雪下了一夜。");
        f.repo
            .save_character_state(
                &session,
                &who,
                Some(&CharacterPosition::new("长安", "驿站", "大厅")),
                Some(HealthStatus::Normal),
            )
            .expect("state");

        let tool = SqliteCardGenTool::new(f.repo, &f.cards);
        let snapshot = tool.scene_snapshot(&session).expect("snapshot");
        assert_eq!(snapshot.recent_turns.len(), 1);
        assert_eq!(snapshot.recent_turns[0].speaker_id, who.as_str());
        assert_eq!(snapshot.recent_turns[0].speaker_name, "林晚");
        assert_eq!(snapshot.recent_turns[0].text, "雪下了一夜。");
        assert_eq!(snapshot.positions.len(), 1);
        assert_eq!(snapshot.positions[0].name, "林晚");
        assert_eq!(snapshot.positions[0].position.to_string(), "长安/驿站/大厅");

        let roster = tool.character_roster(&session).expect("roster");
        assert_eq!(roster.len(), 1);
        assert_eq!(roster[0].character_id, who.as_str());
        assert_eq!(roster[0].name, "林晚");
        assert_eq!(roster[0].species, "人类");
        assert_eq!(roster[0].core_identity, "测试角色");
        assert_eq!(roster[0].health, HealthStatus::Normal);
        assert_eq!(roster[0].position.to_string(), "长安/驿站/大厅");
        assert!(roster[0].emotional_state.is_empty());
        assert!(roster[0].recent_memory_summary.is_none());
    }

    #[test]
    fn a_character_with_no_state_is_unplaced_and_normal() {
        let f = fixture();
        let session = SessionId::new("story_00000001");
        let who = CharacterId::new("char_00000002");
        write_card(&f.cards, who.as_str(), "无位置的人");

        let tool = SqliteCardGenTool::new(f.repo, &f.cards);
        let roster = tool.character_roster(&session).expect("roster");
        assert_eq!(roster.len(), 1);
        assert!(!roster[0].position.is_placed());
        assert_eq!(roster[0].health, HealthStatus::Normal);
    }

    #[test]
    fn the_turn_limit_is_respected() {
        let mut f = fixture();
        let session = SessionId::new("story_00000001");
        let who = CharacterId::new("char_00000003");
        write_card(&f.cards, who.as_str(), "话多的人");

        for i in 0..(SCENE_TURN_LIMIT + 5) {
            say(&mut f.repo, &session, &who, &format!("第 {i} 句"));
        }

        let tool = SqliteCardGenTool::new(f.repo, &f.cards);
        let snapshot = tool.scene_snapshot(&session).expect("snapshot");
        assert_eq!(snapshot.recent_turns.len(), SCENE_TURN_LIMIT);
        // Oldest first: the earliest of the retained window.
        assert_eq!(snapshot.recent_turns[0].text, format!("第 {} 句", 5));
    }
}
