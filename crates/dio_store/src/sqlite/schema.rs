//! Schema definition and hand-managed `PRAGMA user_version` migration (D4).

use rusqlite::{params, Connection, OptionalExtension};

use super::StoreError;

/// The current on-disk schema version. `0` = empty database, `1` = initial B6b
/// Character Memory schema, `2` = additive semantic mapping metadata table,
/// `3` = additive retrieval category anchors on content-bearing rows,
/// `4` = additive memory-layer subject reference plus version-layer audit
/// provenance, `5` = additive verbatim turn transcript plus the memory-to-turn
/// provenance link, `6` = additive per-scope extraction watermark,
/// `7` = additive character states (health, position),
/// `8` = additive marked memories plus state history,
/// `9` = additive map states plus pending map changes,
/// `10` = additive directed character relationships (debt-2 phase 5),
/// `11` = additive per-character-per-field divergence counters (debt-2 phase 6),
/// `12` = additive character-card revision chain (debt-2 phase 8),
/// `13` = additive cold-start lifecycle runtime on `character_states`
/// (debt-2 phase 1),
/// `14` = additive owner emotional state on `character_states` (debt-2 phase 2),
/// `15` = additive owner evolvable interior on `character_states`,
/// `16` = additive lorebook revision chain,
/// `17` = additive per-character role-world,
/// `18` = additive lore replay flags plus the `turns.superseded_by` column,
/// `19` = additive `character_states.evolved_role_anchors`,
/// `20` = additive `turns.tool_calls`,
/// `21` = additive retrieval-attribution audit log,
/// `22` = additive `retrieval_attributions.similarity`,
/// `23` = additive story structure — acts, the world clock, settlement points.
/// `24` = additive witness-visibility matrix (`turn_visibility`).
/// `25` = rename `cold_start_turns` to `cold_start_rounds`.
/// `26` = additive `sessions` table — world name + two wall-clock timestamps.
/// `28` = additive `pending_map_changes.kind` plus
/// `pending_map_changes.requested_by` — a pending change is either a world-map
/// proposal or a character's request to move somewhere.
/// `29` = additive `state_history.at_seq` — the transcript seq a state change
/// happened at, so a perspective can say "before I got here" without a clock.
/// `30` = additive per-session card instance on `character_states`
/// (`instance_card_json`, `instance_base_version`) — a session's own card
/// snapshot, decoupled from the global revision chain.
/// `31` = the lorebook becomes chapters and entries; `enabled` moves to the
/// runtime `lore_entry_enabled` table and out of the version chain.
/// `32` = additive `turns.scene_id` (the speaker's own position, rendered
/// `realm/zone/scene`) plus `turns.user_round` and `turns.actor_round` — the
/// three frozen coordinates that turn perspective filtering into a predicate.
/// Written once at append time; see [`apply_v32`] for why they are frozen and
/// why the scene is a name path rather than a map node id.
/// `47` = the state journal (`state_journal` + `state_journal_sources`): one
/// write entry point for character state, relationships and position, so a
/// deleted turn's changes can be retracted. See [`apply_v47`].
/// `48` = `card_revisions.retracted_at`: memories, card versions and the
/// session card instance join the journal; a card version whose write was
/// retracted is hidden rather than deleted. See [`apply_v48`].
/// `49` = `lore_revisions.retracted_at`: world settlements, the world clock,
/// acts, the map, pending proposals, chapters and the lorebook join the
/// journal; a lorebook version whose write was retracted is hidden. See
/// [`apply_v49`].
/// `39` = the lorebook is **per session** — `lore_revisions` and
/// `lore_entry_enabled` gain a `session` key, each world gets its own version
/// chain and its own entry switches. See [`apply_v39`] for where the old
/// chain goes.
///
/// v15 is what makes the divergence counters for personality, principles and
/// long-term goals capable of reading anything. Until these three columns
/// existed, the only value the state ever held for those fields was a per-round
/// copy of the card, so every comparison was a copy against its own source.
///
/// v23 answers a question the transcript cannot: *where in the story are we*.
/// A session can run for hundreds of turns, and nothing recorded said which
/// act the story is in, what time it is inside the fiction, or where the last
/// settlement fell. Those three tables are the only place that answer lives,
/// which is why they are new tables rather than columns on `turns`.
///
/// v26 adds the `sessions` table: every session gets a row with a non-empty
/// world name and two wall-clock timestamps (last user message, last reply).
/// The name exists because a session that shows as a bare `story_00000031` in
/// the picker is unrecognisable; the wall-clock timestamps exist because the
/// transcript's `created_at` is in-world time and has never been recorded, so
/// nothing in the library can currently answer "which story was I in last".
pub const SCHEMA_VERSION: i64 = 49;

/// Initial (v1) schema. Structured columns for identity/content/status (D6);
/// nested collections and idempotency replay evidence held as canonical JSON.
/// `ON DELETE RESTRICT` everywhere — B6b never hard-deletes (soft-delete only).
const SCHEMA_V1: &str = "\
CREATE TABLE id_counters (
    kind  TEXT NOT NULL PRIMARY KEY,
    value INTEGER NOT NULL
) STRICT;

CREATE TABLE batches (
    id              TEXT NOT NULL PRIMARY KEY,
    idempotency_key TEXT NOT NULL UNIQUE,
    input_json      TEXT NOT NULL
) STRICT;

CREATE TABLE proposals (
    id             TEXT NOT NULL PRIMARY KEY,
    batch          TEXT NOT NULL REFERENCES batches(id) ON DELETE RESTRICT,
    session        TEXT NOT NULL,
    character      TEXT NOT NULL,
    content_body   TEXT NOT NULL,
    content_schema INTEGER NOT NULL,
    cites_json     TEXT NOT NULL,
    status_kind    TEXT NOT NULL,
    status_memory  TEXT,
    status_reason  TEXT
) STRICT;
CREATE INDEX idx_proposals_scope ON proposals(session, character);
CREATE INDEX idx_proposals_batch ON proposals(batch);

CREATE TABLE memories (
    id                  TEXT NOT NULL PRIMARY KEY,
    session             TEXT NOT NULL,
    character           TEXT NOT NULL,
    status              TEXT NOT NULL,
    head                TEXT NOT NULL,
    write_authority     TEXT NOT NULL,
    recipient_authority TEXT NOT NULL,
    origin_kind         TEXT NOT NULL,
    origin_ref          TEXT NOT NULL,
    sources_json        TEXT NOT NULL
) STRICT;
CREATE INDEX idx_memories_scope ON memories(session, character);

CREATE TABLE revisions (
    id              TEXT NOT NULL PRIMARY KEY,
    memory          TEXT NOT NULL REFERENCES memories(id) ON DELETE RESTRICT,
    effective_label INTEGER,
    archive_label   TEXT,
    parent          TEXT,
    content_body    TEXT NOT NULL,
    content_schema  INTEGER NOT NULL,
    seq             INTEGER NOT NULL,
    authority       TEXT NOT NULL
) STRICT;
CREATE INDEX idx_revisions_memory ON revisions(memory);

CREATE TABLE force_keys (
    key          TEXT NOT NULL PRIMARY KEY,
    request_json TEXT NOT NULL,
    result_json  TEXT NOT NULL
) STRICT;

CREATE TABLE archive_counts (
    memory TEXT NOT NULL,
    label  INTEGER NOT NULL,
    count  INTEGER NOT NULL,
    PRIMARY KEY (memory, label)
) STRICT;

CREATE TABLE changes (
    seq        INTEGER PRIMARY KEY AUTOINCREMENT,
    session    TEXT NOT NULL,
    character  TEXT NOT NULL,
    event_json TEXT NOT NULL
) STRICT;

INSERT INTO id_counters(kind, value) VALUES
    ('batch', 0), ('proposal', 0), ('memory', 0), ('revision', 0), ('seq', 0);
";

/// Additive v2 schema for the frozen Persistence Slice 1 semantic mapping
/// metadata contract. Ownership, provenance, active state, timestamps, payload
/// paths, and vector bytes remain outside this table.
const SCHEMA_V2: &str = "\
CREATE TABLE semantic_mappings (
    revision_id    TEXT    NOT NULL,
    contract_id    TEXT    NOT NULL,
    vector_key     TEXT    NOT NULL UNIQUE,
    content_sha256 BLOB    NOT NULL,
    dimension      INTEGER NOT NULL,
    PRIMARY KEY (revision_id, contract_id),
    FOREIGN KEY (revision_id) REFERENCES revisions(id) ON DELETE RESTRICT,
    CHECK (
        length(contract_id) = 64
        AND contract_id NOT GLOB '*[^0-9a-f]*'
    ),
    CHECK (
        length(vector_key) = 64
        AND vector_key NOT GLOB '*[^0-9a-f]*'
    ),
    CHECK (
        typeof(content_sha256) = 'blob'
        AND length(content_sha256) = 32
    ),
    CHECK (dimension >= 0 AND dimension <= 4294967295)
) STRICT;
";

/// Additive v3 schema: retrieval **category anchors** on the two content-bearing
/// tables.
///
/// Anchors are stored space-delimited (`"体质 眷属"`), which is legal because a
/// category may not itself contain whitespace — the domain type rejects that,
/// so the encoding is unambiguous without JSON. The empty string means "no
/// categories", and that is a *real* value, not a null: an unsure writer is
/// required to assign none, since a wrong category measured worse than no
/// category at all.
///
/// `DEFAULT ''` is what makes this migration free: every pre-existing row
/// becomes "no categories" with no backfill pass and no rewrite, and because an
/// empty anchor prefix is the empty string, those rows also embed
/// byte-identically to how they did before this column existed.
///
/// `STRICT` tables accept only `TEXT/INTEGER/REAL/BLOB/ANY`, hence `TEXT`.
const SCHEMA_V3: &str = "\
ALTER TABLE proposals ADD COLUMN content_categories TEXT NOT NULL DEFAULT '';
ALTER TABLE revisions ADD COLUMN content_categories TEXT NOT NULL DEFAULT '';
";

/// Additive v4 schema: the **subject** a memory is about, plus the seven audit
/// provenance fields.
///
/// # The split these columns encode
///
/// `subject_ref` is a **memory-layer** field: it rides on `MemoryContent`, so it
/// comes back with every recall and a future MCP "what is known about X" query
/// reaches it in one hop. The other seven are **version-layer** audit data with
/// no read-path consumer at all — retrieval never loads a `Revision`.
///
/// Both sets are added to `proposals` as well as `revisions`, because a Lazy
/// write records them at intake and must carry them across the pending-gate hop;
/// reconstructing provenance at promotion time would be exactly the after-the
/// -fact guessing that `created_at` exists to forbid.
///
/// # Why this migration is free
///
/// `DEFAULT ''` / `DEFAULT 0` means every pre-existing row becomes "not
/// recorded" with no backfill pass and no rewrite. More importantly,
/// **`subject_ref` does not enter `MemoryContent::embedding_text()`** (a
/// measured `NO_EFFECT` on both shipped models — see
/// `dio_core::memory::subject`), so every existing row still embeds
/// byte-identically, `PREPROCESSING_SCHEMA_VERSION_V2` does not move, and **no
/// stored vector is invalidated by v4**.
///
/// # Encoding
///
/// Empty string means "not recorded" for every `TEXT` column here, and `0` means
/// "not recorded" for the two version counters. That is unambiguous because a
/// blank subject, a blank in-world timestamp, and version `0` are all rejected
/// by the domain types, so an empty column can only have come from "absent".
///
/// `STRICT` tables accept only `TEXT/INTEGER/REAL/BLOB/ANY`, hence `TEXT` for
/// the enum tokens rather than a CHECK-constrained domain.
const SCHEMA_V4: &str = "\
ALTER TABLE proposals ADD COLUMN subject_ref     TEXT    NOT NULL DEFAULT '';
ALTER TABLE proposals ADD COLUMN source_excerpt  TEXT    NOT NULL DEFAULT '';
ALTER TABLE proposals ADD COLUMN source_type     TEXT    NOT NULL DEFAULT '';
ALTER TABLE proposals ADD COLUMN write_mode      TEXT    NOT NULL DEFAULT '';
ALTER TABLE proposals ADD COLUMN write_reason    TEXT    NOT NULL DEFAULT '';
ALTER TABLE proposals ADD COLUMN created_at      TEXT    NOT NULL DEFAULT '';
ALTER TABLE proposals ADD COLUMN vocab_version   INTEGER NOT NULL DEFAULT 0;
ALTER TABLE proposals ADD COLUMN prompt_version  INTEGER NOT NULL DEFAULT 0;

ALTER TABLE revisions ADD COLUMN subject_ref     TEXT    NOT NULL DEFAULT '';
ALTER TABLE revisions ADD COLUMN source_excerpt  TEXT    NOT NULL DEFAULT '';
ALTER TABLE revisions ADD COLUMN source_type     TEXT    NOT NULL DEFAULT '';
ALTER TABLE revisions ADD COLUMN write_mode      TEXT    NOT NULL DEFAULT '';
ALTER TABLE revisions ADD COLUMN write_reason    TEXT    NOT NULL DEFAULT '';
ALTER TABLE revisions ADD COLUMN created_at      TEXT    NOT NULL DEFAULT '';
ALTER TABLE revisions ADD COLUMN vocab_version   INTEGER NOT NULL DEFAULT 0;
ALTER TABLE revisions ADD COLUMN prompt_version  INTEGER NOT NULL DEFAULT 0;

CREATE INDEX idx_revisions_subject ON revisions(subject_ref);
";

/// Additive v5 schema: the **transcript** — what was actually said — plus the
/// provenance link from a memory back to the turn it came out of.
///
/// # Why a table for this at all
///
/// The session ledger records that a generation happened and how it ended; it
/// stores no text, and says so deliberately. Until now nothing did. That is why
/// "it remembers what I just said" was unimplementable while every other piece
/// of the memory system was in place: `ConversationScope::recent_context` has
/// been a `Vec<ConversationTurn>` since B1 with **no producer behind it**, and
/// `turns` is that producer.
///
/// # Why the link is a turn id and not an attempt id
///
/// `source_turn` could not have been an `OutputAttemptId`. An attempt is a
/// *generation*; a `/remember` is a **user** turn and generates nothing, so the
/// most deliberate writes in the system — the ones a player asked for out loud
/// — would have been exactly the unattributable ones. A turn id covers both
/// speakers because both speak.
///
/// It sits beside `source_excerpt` rather than replacing it. The excerpt is
/// captured bytes and cannot rot; the link can, and is worth having anyway
/// because only the link can be followed to what surrounded the utterance.
/// Kept on `proposals` as well as `revisions`, for the v4 reason: a Lazy write
/// learns this at intake and must carry it across the pending-gate hop.
///
/// # Why this migration is free
///
/// `CREATE TABLE` touches nothing existing, and `DEFAULT ''` makes every
/// pre-v5 row read back as "no turn recorded" — the truth about them — with no
/// backfill. As with v4, **nothing here enters
/// `MemoryContent::embedding_text()`**: `source_turn` is version-layer audit
/// data, so `PREPROCESSING_SCHEMA_VERSION_V2` does not move and **no stored
/// vector is invalidated by v5**.
///
/// # Encoding
///
/// `''` means "not recorded" in every `TEXT` column here, the same convention
/// v4 established. It is unambiguous for the same reason: a blank turn body, a
/// blank id and a blank in-world timestamp are all rejected by the domain
/// types, so an empty column can only have come from "absent".
///
/// `seq` is store-wide and `UNIQUE`, not per-session, so two sessions can never
/// claim one stamp and ordering never has to fall back on `created_at` — which
/// is blank by policy today.
const SCHEMA_V5: &str = "\
CREATE TABLE turns (
    id         TEXT    NOT NULL PRIMARY KEY,
    session    TEXT    NOT NULL,
    speaker    TEXT    NOT NULL,
    kind       TEXT    NOT NULL,
    body       TEXT    NOT NULL,
    attempt    TEXT    NOT NULL DEFAULT '',
    seq        INTEGER NOT NULL UNIQUE,
    created_at TEXT    NOT NULL DEFAULT ''
) STRICT;
CREATE INDEX idx_turns_session ON turns(session, seq);

ALTER TABLE proposals ADD COLUMN source_turn TEXT NOT NULL DEFAULT '';
ALTER TABLE revisions ADD COLUMN source_turn TEXT NOT NULL DEFAULT '';

INSERT INTO id_counters(kind, value) VALUES ('turn', 0);
";

/// v6: per-scope extraction watermark — the highest `seq` a write has been
/// extracted for `(session, character)`. Prevents re-extracting the same
/// turns on every cold start.
const SCHEMA_V6: &str = "\
CREATE TABLE extraction_watermarks (
    session   TEXT    NOT NULL,
    character TEXT    NOT NULL,
    through   INTEGER NOT NULL,
    PRIMARY KEY (session, character)
) STRICT;
";

/// v7: per-character state — health and position, persisted across restarts.
///
/// State persistence (Slice 2D). The kernel's in-memory state is the source
/// of truth during a session, but it is lost on restart. This table records the
/// authoritative `health` and `position` per `(session, character)` so that
/// `kernel_bound_to` can restore cold-start facts from the database.
///
/// `health` is the enum name (Normal/Injured/Unconscious/Dead/Sleeping/Absent),
/// stored as TEXT so migrations can rename freely. `position` is the structured
/// `realm:zone:scene:detail` string from `CharacterPosition::to_string`.
///
/// Detail may contain `:`; the column stores the structured string as-is.
/// The primary key is `(session, character)` — there is one state per binding.
const SCHEMA_V7: &str = "\
CREATE TABLE character_states (
    session    TEXT NOT NULL,
    character  TEXT NOT NULL,
    health     TEXT NOT NULL DEFAULT 'Normal',
    realm      TEXT NOT NULL DEFAULT '',
    zone       TEXT NOT NULL DEFAULT '',
    scene      TEXT NOT NULL DEFAULT '',
    detail     TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (session, character)
) STRICT;
";

/// v8: Chat→Memory marks and the state-LLM audit trail (feat/llm-tools).
///
/// `marked_memories` is the Chat LLM's "this is worth remembering" channel:
/// the chat LLM marks a span during play, the write LLM sees the marks in its
/// next extraction pass and weighs them (final judgement stays with the write
/// LLM — a mark is a hint, never an order). `consumed` flips when a pass has
/// seen the mark, so marks are delivered exactly once.
///
/// `state_history` is the append-only log behind `character_states`: every
/// applied state change (keyword trigger, chat proposal, manual `/set`) appends
/// a row with its reason. The state LLM reads it back via `get_state_history`
/// so "heal" decisions can see what the character has been through, and users
/// can audit why a state moved.
///
/// Append-only on purpose — no UPDATE path. History that can be rewritten
/// is not history.
const SCHEMA_V8: &str = "\
CREATE TABLE marked_memories (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    session    TEXT    NOT NULL,
    character  TEXT    NOT NULL,
    body       TEXT    NOT NULL,
    reason     TEXT    NOT NULL,
    turn_seq   INTEGER NOT NULL,
    created_at TEXT    NOT NULL,
    consumed   INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX idx_marked_scope ON marked_memories(session, character, consumed);

CREATE TABLE state_history (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    session    TEXT    NOT NULL,
    character  TEXT    NOT NULL,
    health     TEXT    NOT NULL,
    realm      TEXT    NOT NULL,
    zone       TEXT    NOT NULL,
    scene      TEXT    NOT NULL,
    detail     TEXT    NOT NULL DEFAULT '',
    reason     TEXT    NOT NULL DEFAULT '',
    changed_at TEXT    NOT NULL
) STRICT;
CREATE INDEX idx_state_history_scope ON state_history(session, character);
";

/// v9 — map state tables (L1-L3) + pending map change queue.
///
/// `map_states` stores the map hierarchy: realm(1) / zone(2) / scene(3).
/// `pending_map_changes` stores L1-L2 changes proposed by the State LLM (require user approval).
const SCHEMA_V9: &str = "\
CREATE TABLE map_states (
    layer       INTEGER NOT NULL,
    id          TEXT PRIMARY KEY,
    parent_id   TEXT,
    name        TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    status      TEXT NOT NULL DEFAULT 'active',
    source      TEXT NOT NULL DEFAULT 'tmpl',
    created_at  TEXT NOT NULL DEFAULT (datetime('now'))
) STRICT;
CREATE INDEX idx_map_parent ON map_states(parent_id);

CREATE TABLE pending_map_changes (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    layer       INTEGER NOT NULL,
    action      TEXT NOT NULL,
    parent_id   TEXT,
    name        TEXT NOT NULL,
    reason      TEXT,
    proposed_at TEXT NOT NULL DEFAULT (datetime('now'))
) STRICT;
";

/// v10 — directed character relationships (debt-2 phase 5).
///
/// The owner is part of the primary key, and that is no coincidence: A's view of B and B's view of A
/// are two facts. Storing them as one row indexed by (owner, target) is the only shape that
/// keeps the two directions from overwriting each other. `character_states` health/position are
/// objective world facts, while `summary` here is the character's own words — written only by that
/// character's own Chat LLM; neither the State LLM nor the Director has a code path that writes this table.
const SCHEMA_V10: &str = "\
CREATE TABLE character_relationships (
    session    TEXT NOT NULL,
    owner      TEXT NOT NULL,
    target     TEXT NOT NULL,
    summary    TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (session, owner, target),
    CHECK (owner <> target)
) STRICT;
CREATE INDEX idx_relationship_owner ON character_relationships(session, owner);
";

/// v11 — long-term evaluation divergence counters (debt-2 phase 6).
///
/// One row is the **current consecutive count** for (session, character, field), not a historical total:
/// when a character returns to baseline, `count` resets to zero rather than decrementing, so the question
/// "how long has this been going on" is what this table answers. `ON CONFLICT DO UPDATE` rather than
/// increment, because the value written is the current one — writing the same key twice must leave one row
/// with one value.
/// This table only answers "when to take a look". It does not judge whether the character has truly changed,
/// nor does it write the character card — that is the State LLM's long-term evaluation, later. Putting the
/// judgment into the counter would make the mechanism both untestable and untrustworthy.
///
/// `count = 0` rows are kept: "never observed" and "observed but reset to zero" are two different things;
/// deleting the row would collapse them into one.
const SCHEMA_V11: &str = "\
CREATE TABLE divergence_counters (
    session    TEXT    NOT NULL,
    character  TEXT    NOT NULL,
    field      TEXT    NOT NULL,
    count      INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT    NOT NULL DEFAULT '',
    PRIMARY KEY (session, character, field)
) STRICT;
CREATE INDEX idx_divergence_scope ON divergence_counters(session, character);
";

/// v12 — character card revision chain (debt-2 phase 8).
///
/// One row is one version of one character's one card. `version` starts at 0, `parent` points to the
/// version it replaced (version 0 has no parent). **No branches, no merges**: one chain is one line, and a
/// new version's parent is always the current head, so "which version is current" is a question answerable
/// from the data itself (the one with the highest version), not a flag beside it that could contradict the content.
///
/// `card_json` stores the entire card, not just diff fields: a rollback must restore content, and content
/// is the card. Storing diffs would mean a rollback must replay every diff from v0 to v_target in order —
/// both a rewrite and a silent production of a card that cannot be reassembled if any diff is lost.
///
/// `recorded_at` is epoch milliseconds, the same convention as `state_history.changed_at` and
/// `divergence_counters.updated_at`.
///
/// `PRIMARY KEY (character, version)` is not decoration: it makes "two versions claiming the same number"
/// impossible at the storage layer, rather than relying on every caller to remember to check the head.
const SCHEMA_V12: &str = "\
CREATE TABLE card_revisions (
    character  TEXT NOT NULL,
    version    INTEGER NOT NULL,
    parent     INTEGER,
    content_hash TEXT NOT NULL,
    card_json  TEXT NOT NULL,
    diff_json  TEXT NOT NULL,
    reason     TEXT NOT NULL,
    source_turns_json TEXT NOT NULL,
    recorded_at INTEGER NOT NULL,
    PRIMARY KEY (character, version)
) STRICT;
CREATE INDEX idx_card_revisions_character ON card_revisions(character, version);
";

/// v13 — cold-start lifecycle runtime (debt-2 phase 1).
///
/// Lifecycle state previously lived only in `SessionKernel`'s in-memory binding; `character_states` had no
/// corresponding column, so there was nowhere to write it at round end and it was lost on restart: a character
/// whose `AfterTurns(3)` had already completed three rounds would, after restart, go back to zero rounds and
/// the cold-start text would fire again.
/// Only the **state** is stored here, not the text. Cold-start text stays in `card.cold_start`, read on
/// demand at render time; these two columns answer only two questions: is it still in force, and which round.
/// Copying the text in would create a second source of truth that can disagree with the character card.
///
/// `DEFAULT 0` / `DEFAULT 1` are honest defaults, not placeholders: rows written before the upgrade truly
/// "have no lifecycle recorded", and "recorded as still in force" is the only choice that does not invent a
/// retirement — backfilling from the `turns` table would be guessing how many rounds a character spoke, and
/// backfilling `active` from the card would make this table a second source of truth for the runtime.
const SCHEMA_V13: &str = "\
ALTER TABLE character_states ADD COLUMN cold_start_rounds INTEGER NOT NULL DEFAULT 0;
ALTER TABLE character_states ADD COLUMN cold_start_active INTEGER NOT NULL DEFAULT 1;
";

/// v14 — the character's own emotional state (debt-2 phase 2).
///
/// `default_emotional_state` has long been written in the character card's `adaptive_interface`, but the
/// runtime had nothing that could record the "current value", so the divergence counter could only ever judge
/// emotional_state as Undefined. This column is the landing point for that missing write side: the character's
/// Chat LLM writes its own words via `set_own_emotional_state`, persisted at round end, read back on restart.
///
/// An empty string means "no emotion", not "blank emotion": empty values are trimmed before writing, so this
/// column holds either the character's actual words or `''`. This is the same reason `CharacterState::emotional_state`
/// uses `Option<String>` — "has not spoken yet" and "spoke but could not say" are two different things.
const SCHEMA_V14: &str = "\
ALTER TABLE character_states ADD COLUMN emotional_state TEXT NOT NULL DEFAULT '';
";

/// v15 — the character's own "current self" (three evolvable fields).
///
/// `core_personality` / `core_principles` / `long_term_goals` have always had card baselines,
/// but no non-card writer: each round copies the card's value into state, then compares state against card, so the
/// divergence counter could never be false. These three columns are the landing point for that missing write
/// side — the character's own Chat LLM writes its own words via `set_own_personality` / `set_own_principles` /
/// `set_own_long_term_goals`, persisted at round end, read back on restart; synced by the unified card-writing
/// entry point when the card is revised.
/// The three columns are independent because they evolve independently: writing personality should not clear goals.
///
/// An empty string means "no value", not "empty value": blanks are trimmed and dropped before writing, so this
/// column holds either elements the character actually wrote or `''`. All three being `''` means this character
/// has not been baselined yet — which is different from "the baseline is empty", and is the reason
/// `initialize_evolved` writes only once.
const SCHEMA_V15: &str = "\
ALTER TABLE character_states ADD COLUMN evolved_personality  TEXT NOT NULL DEFAULT '';
ALTER TABLE character_states ADD COLUMN evolved_principles   TEXT NOT NULL DEFAULT '';
ALTER TABLE character_states ADD COLUMN evolved_long_term_goals TEXT NOT NULL DEFAULT '';
";

/// v16: the lorebook — the world's own rules, and their version chain.
///
/// **No character column, and that is the whole point.** The lorebook is one
/// world's canon, shared: two people standing in the same room are reading the
/// same laws. A per-character key here would be a design that a test written
/// against one character could not catch, and the failure it invites is
/// different laws in one room rather than an error anywhere.
///
/// The chain is a single line: `version` 0, 1, 2, … with `parent` naming the
/// version each replaced, exactly as `card_revisions` does per character. A
/// world has one history, so a second line would leave "which version is
/// current" unanswerable — the same reason the card's chain is one line.
///
/// `recorded_at`/`reason` are kept rather than inferred, so an audit can say
/// why a world's rules changed without a diff of the prose.
/// v19 — role positioning becomes the fourth evolvable field.
///
/// This column fixes the second defect reported by the Goose review, and **only half of it**.
/// `role_anchors` used to be re-projected from the card every round alongside `core_identity`, so
/// comparing state against card was always the same value, and the divergence counter could never trigger.
///
/// The fix is **to give role positioning a non-card writer**: round 1 seeds it from the card via
/// `initialize_evolved`, after which the State LLM writes it and the card no longer overwrites it. This way it
/// can actually change, and the change can be observed.
///
/// `core_identity` deliberately gets no column, and deliberately stays in the per-round re-projection list:
/// that is the author's setting (profession, backstory), and the story should not rewrite it. Its divergence
/// check has been changed to `Undefined`; see `divergence.rs` `is_observed` for the reasoning.
const SCHEMA_V19: &str = "\
ALTER TABLE character_states ADD COLUMN evolved_role_anchors TEXT NOT NULL DEFAULT '';
";

/// v20: tool call metadata on the `turns` table.
///
/// Stores a JSON-serialized `Vec<ToolCallMeta>` recording which tools the
/// model called during each turn, with what arguments and what result.
///
/// `DEFAULT '[]'` means every pre-existing row reads back as an empty vector —
/// the truth about turns written before tool calls were persisted.
///
/// `STRICT` tables accept only `TEXT/INTEGER/REAL/BLOB/ANY`, hence `TEXT`.
const SCHEMA_V20: &str = "\
ALTER TABLE turns ADD COLUMN tool_calls TEXT NOT NULL DEFAULT '[]';
";

/// v21 — retrieval_attributions: append-only audit log of which memories
/// were retrieved and shown to the retrieval pipeline in each turn.
///
/// One row per retrieved content item, recording its position in the
/// retrieval order, similarity score, and whether it survived the filter
/// stage. The table is `STRICT` and keyed by a caller-supplied id.
const SCHEMA_V21: &str = "\
CREATE TABLE IF NOT EXISTS retrieval_attributions (
    seq            INTEGER PRIMARY KEY AUTOINCREMENT,
    turn_id        TEXT    NOT NULL,
    memory_id      TEXT    NOT NULL,
    revision_id    TEXT    NOT NULL,
    session        TEXT    NOT NULL,
    character      TEXT    NOT NULL,
    position       INTEGER NOT NULL,
    inter          INTEGER NOT NULL,
    q_total        INTEGER NOT NULL,
    content_preview TEXT    NOT NULL,
    source         TEXT    NOT NULL,
    was_filtered   INTEGER NOT NULL,
    filter_reason  TEXT,
    UNIQUE (turn_id, memory_id)
) STRICT;
";

/// v22 — add `similarity REAL` to `retrieval_attributions`.
///
/// Stores the cosine similarity score from semantic retrieval. `None` (NULL)
/// means the row was lexical-only and has no semantic score. The column is
/// nullable so pre-existing lexical rows read back as `None` without a
/// backfill pass — the truth about them.
const SCHEMA_V22: &str = "\
ALTER TABLE retrieval_attributions ADD COLUMN similarity REAL;
";

/// v23 — the story ruler: three tables that say *where the story is*.
///
/// # Why tables and not columns on `turns`
///
/// `turns` is the hot table — every round appends to it and every window read
/// walks it. `ALTER TABLE ... ADD COLUMN` on it rewrites the schema under every
/// live cursor and takes a write lock for as long as it takes. Three tables
/// that are written once per story beat and read once per render are not worth
/// that cost, and keeping them separate also keeps them *out* of the
/// append-only contract `transcript.rs` states: nothing in this migration adds
/// an `UPDATE` or a `DELETE` to a transcript reader.
///
/// # `story_acts` — which act the story is in
///
/// Keyed `(session, act_index)`, not autoincrement, because the number has to
/// mean something outside this database: a settlement recorded at round 41
/// should still be attributable after the act numbering is corrected, and a
/// caller reading act 2 must be able to ask for act 2 without first reading
/// act 1.
///
/// `started_at_turn` is a turn id, not a `seq`. The turn id is the only key
/// that survives `/retry` and `/edit`: a `seq` points at a row the transcript
/// has stopped counting, and an act whose start points at a regenerated turn
/// would be anchored to text nobody has said.
///
/// `title` defaults to `''` rather than being nullable, following v4's
/// convention: absence is encoded as the empty string and the reader turns it
/// back into `None`, so there is exactly one way "no title" can be stored.
const SCHEMA_V23: &str = "\
CREATE TABLE IF NOT EXISTS story_acts (
    session         TEXT    NOT NULL,
    act_index       INTEGER NOT NULL,
    title           TEXT    NOT NULL DEFAULT '',
    started_at_turn TEXT    NOT NULL DEFAULT '',
    PRIMARY KEY (session, act_index)
) STRICT;

CREATE TABLE IF NOT EXISTS world_clock (
    session         TEXT NOT NULL PRIMARY KEY,
    in_story_time   TEXT NOT NULL DEFAULT '',
    updated_at_turn TEXT NOT NULL DEFAULT ''
) STRICT;

CREATE TABLE IF NOT EXISTS world_settlements (
    session     TEXT    NOT NULL,
    round_index INTEGER NOT NULL,
    turn_id     TEXT    NOT NULL,
    at_ms       INTEGER NOT NULL,
    PRIMARY KEY (session, round_index)
) STRICT;
";

/// v24 — the witness-visibility matrix: one row per (turn, observer) verdict.
///
/// # Why a table and not a second read of the transcript
///
/// `filter_witness_view` is a pure function: it takes a body and two positions
/// and returns what one character could see of it. Nothing about the call is
/// recorded, so after the fact the only way to answer "was this line visible to
/// A when it was rendered?" is to re-derive the positions of that moment — and
/// those are gone, because a character moves. The verdict is a fact about a
/// render, and it is either stored at the time or not recoverable.
///
/// # The four verdicts
///
/// - `full` — same scene (`shares_scene`), so the body was shown verbatim.
/// - `dropped` — both positions are known and at least one of the three tiers
///   differs, so **nothing** of the line entered that observer's prompt.
/// - `unknown` — the line could not be judged, because the speaker or the
///   observer has no place to judge from (not bound, or stored with empty
///   tiers). Also a whole line kept out, for the same reason as `dropped`: not
///   knowing where somebody stands is not the same as knowing they can hear.
/// - `own` — the observer is the speaker, which is the one case the filter
///   never sees (a character's own line is never filtered for itself).
///
/// There is no `filtered`. Until 步骤 3 the cross-scene row said the body had
/// been *stripped* (`*italics*` / `(parens)` narration spans removed), but the
/// prompt-side rule had already become "out of scene means out of the prompt",
/// so the verdict described work that no longer happened. Rows written before
/// the rename keep their `filtered` value — the table is not rewritten for a
/// word, and a reader that needs one honest bucket treats `filtered` as
/// `dropped`.
///
/// # Upsert, not append
///
/// The primary key is `(session, turn_id, observer_character)`, and the only
/// writer replaces. Positions change, so the *same* (turn, observer) pair is
/// judged again on a later round and may then reach a different answer —
/// "A was elsewhere when this was said" and "A was standing right there" are
/// the same render re-judged against a moved body, not two renders. An
/// append-only table would hold both and leave a reader to pick, which is a
/// guess this store refuses to make on its own. What is deliberately *not*
/// stored is a history: there is no `recorded_at` and no version, because
/// nothing reads "the last five times this pair was judged" and a row that
/// claimed one would be inventing a story about re-renders.
///
/// There is no foreign key onto `turns`. The transcript is append-only and
/// never deletes, so a referential check would only catch a corrupted
/// database at the cost of coupling a render-time audit row to a document store.
const SCHEMA_V24: &str = "\
CREATE TABLE IF NOT EXISTS turn_visibility (
    session            TEXT NOT NULL,
    turn_id            TEXT NOT NULL,
    observer_character TEXT NOT NULL,
    verdict            TEXT NOT NULL,
    PRIMARY KEY (session, turn_id, observer_character)
) STRICT;

";

/// v25 — rename `cold_start_turns` to `cold_start_rounds`.
///
/// The column was added in v13 as `cold_start_turns` but has always counted
/// *rounds* (user turns), not individual messages. The name was misleading.
/// SQLite ≥ 3.25 supports `ALTER TABLE … RENAME COLUMN`, and the bundled
/// rusqlite (0.31) ships a SQLite well above that floor.
const SCHEMA_V25: &str = "\
ALTER TABLE character_states RENAME COLUMN cold_start_turns TO cold_start_rounds;
";

/// v26 — the `sessions` table: one row per session, keyed by the session id.
///
/// # Why a table, not a wider `turns`
///
/// A session is not a turn: it has properties that hold regardless of what
/// has been said in it. The world name is one — a session that shows as a
/// bare `story_00000031` in the picker is unrecognisable. The wall-clock
/// timestamps are two more, and the transcript cannot answer for them either:
/// `turns.created_at` is **in-world time** (`GameTime`), never recorded
/// (the store refuses to invent it), so there is nothing in the library today
/// that says "which story was I in last" in the one sense that matters to a
/// human choosing a conversation.
///
/// # Why `title` is `NOT NULL` and the two timestamps are not
///
/// `title` is a domain invariant rather than a recorded fact: every session
/// must display as *something* in the picker, so the migration backfills it
/// with a default and the writer never lets it be empty. The two timestamps
/// are the opposite — they are "the last time X happened", and *nothing
/// happened yet* is a real state, not a missing one, so it is stored as NULL
/// rather than 0 (1970-01-01) or a placeholder.
///
/// # Why the wall-clock columns exist at all (not file mtime)
///
/// Every world shares one library file, so the file's modification time
/// advances when *any* session gets a turn — it cannot answer "which world
/// was active last". The two columns are per-session facts recorded in the
/// same transaction as the turn they name.
const SCHEMA_V26: &str = "\
CREATE TABLE IF NOT EXISTS sessions (
    session              TEXT    NOT NULL PRIMARY KEY,
    title                TEXT    NOT NULL CHECK (length(title) > 0),
    created_at           INTEGER NOT NULL,
    last_user_message_at INTEGER,
    last_reply_at        INTEGER
) STRICT;
";

/// v27 — one map per world (#60).
///
/// `map_states` and `pending_map_changes` were created in v9 **without** a
/// `session` column, which made them global: every world read and wrote the same
/// map, so a change proposed in one story appeared in the approval list of every
/// other story. The owner ruled 「一个世界一张地图」 in #60.
///
/// This migration rebuilds both tables with `session` in the primary key rather
/// than adding a column, because a column add cannot change a primary key and
/// `session` alone is not the key — `map_states.id` was `PRIMARY KEY` on its own
/// (`map_{:08}`), and that is exactly what made the rows collide across worlds.
///
/// The one exception is `pending_map_changes.id`: SQLite only allows
/// `AUTOINCREMENT` on a lone `INTEGER PRIMARY KEY`, so that column keeps being
/// the primary key and `(session, id)` is a `UNIQUE` constraint instead. The
/// scoping this migration is for comes from the `session` column on every read
/// and write, not from which pair of columns the engine calls the key — and the
/// rowid is still per-table, so `map_{:08}` stays unique per world because the
/// world is in the key of `map_states`, not because of how the id was minted.
///
/// # What happens to the rows that exist today
///
/// They are dropped. Not preserved, not attributed to a session. This is the
/// owner's ruling (option a in #60), and it is safe here for a reason worth
/// stating precisely rather than as "there is no data": both tables have had
/// **zero production write callers** since v9 — `insert_map_state` and
/// `add_pending_map_change` are unreachable from the runtime. So the rows on an
/// existing database are not world data the user built; they are leftovers from
/// whichever path created the tables. Keeping them would mean inventing an owner
/// for facts nobody authored.
///
/// # Why the guards are per-object
///
/// `map_states` may already be gone: `delete_session` (#54) deletes map rows with
/// the rest of a world, so a database whose only world was deleted arrives here
/// with no `map_states` table at all. The rebuild has to tolerate that — it is a
/// normal state, not damage. The `sessions` guard is not decoration either: the
/// new `map_states.session` references it, so the order of these two checks is
/// what decides whether the foreign key can be satisfied.
const SCHEMA_V27: &str = "\
CREATE TABLE map_states_new (
    session     TEXT    NOT NULL,
    layer       INTEGER NOT NULL,
    id          TEXT    NOT NULL,
    parent_id   TEXT,
    name        TEXT    NOT NULL,
    description TEXT    NOT NULL DEFAULT '',
    status      TEXT    NOT NULL DEFAULT 'active',
    source      TEXT    NOT NULL DEFAULT 'tmpl',
    created_at  TEXT    NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (session, id),
    FOREIGN KEY (session) REFERENCES sessions(session) ON DELETE CASCADE
) STRICT;
CREATE INDEX idx_map_parent_v27 ON map_states_new(session, parent_id);

CREATE TABLE pending_map_changes_new (
    session     TEXT    NOT NULL,
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    layer       INTEGER NOT NULL,
    action      TEXT    NOT NULL,
    parent_id   TEXT,
    name        TEXT    NOT NULL,
    reason      TEXT,
    proposed_at TEXT    NOT NULL DEFAULT (datetime('now')),
    UNIQUE (session, id),
    FOREIGN KEY (session) REFERENCES sessions(session) ON DELETE CASCADE
) STRICT;

";

/// v27 — one map per world (#60).
///
/// The DDL lives in `SCHEMA_V27`; this function is the rebuild itself. The old
/// tables are **not** copied into the new ones, by the owner's ruling — see the
/// constant's doc comment for why the dropped rows are not user data.
///
/// The rename happens after the drop rather than by creating the final table
/// name directly, so that a database interrupted between the two batches still
/// has exactly one `map_states` table (the old one) and the migration simply
/// runs again on the next open.
fn apply_v27(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    // Both guards mean "nothing to do", not an error. A database whose map table
    // was already rebuilt fails the first one; one that predates v26's
    // `sessions` table fails the second, and rebuilding the map tables against a
    // missing parent table is not something this function should paper over.
    if !table_exists(tx, "map_states")? || !table_exists(tx, "sessions")? {
        return Ok(());
    }
    // The third guard is the one that matters: "map_states exists" is not the
    // same as "map_states still has the v9 shape". `column_exists` is the real
    // test, because `user_version` can be wound back without the table going
    // back with it — the v19→v20 regression test does exactly that, and the
    // first version of this migration (guarding on table existence only) failed
    // there with "index idx_map_parent_v27 already exists". Rebuilding an
    // already-rebuilt table would also drop rows a world had legitimately
    // written since v27.
    if column_exists(tx, "map_states", "session")? {
        return Ok(());
    }
    tx.execute_batch(SCHEMA_V27)
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    tx.execute_batch("DROP TABLE map_states; DROP TABLE pending_map_changes;")
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    tx.execute_batch(
        "ALTER TABLE map_states_new RENAME TO map_states;
         ALTER TABLE pending_map_changes_new RENAME TO pending_map_changes;",
    )
    .map_err(|e| StoreError::Migration(e.to_string()))?;
    Ok(())
}

/// v28 — a pending map change is either a map proposal or a move request.
///
/// # Why two columns and not a new table
///
/// `pending_map_changes` already is "something about the map that a human has
/// to answer before it happens". The move request is the same kind of thing:
/// a character asked to stand somewhere, and the place may not exist yet, so a
/// human has to say yes before the character goes there. Putting both in one
/// table keeps one queue, one list, one approve/reject path — and the two kinds
/// are told apart by `kind`, not by which table a row happens to live in.
///
/// # Why `ALTER TABLE` and not another rebuild
///
/// v27 rebuilt these tables, and it did so by dropping the old ones: the
/// rows it dropped were leftovers with no world behind them, and the owner
/// ruled that they were not user data. The rows written *since* v27 are
/// different — they are map nodes a human approved, in a world that exists.
/// Rebuilding the table again to add two columns would throw those away, so
/// this migration adds columns in place.
///
/// A column that already exists means the work is done, and the guard is
/// per column rather than per version for the same reason v27's is: a
/// `user_version` can be wound back without the table going back with it.
///
/// # `kind` and `requested_by` are both optional in the old rows' terms
///
/// `kind` defaults to `'map'`, which is what every row written before this
/// version was. `requested_by` is empty for those rows, and stays empty for
/// every `'map'` row: only a move request has an author.
fn apply_v28(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    if !table_exists(tx, "pending_map_changes")? {
        return Ok(());
    }
    if !column_exists(tx, "pending_map_changes", "kind")? {
        tx.execute(
            "ALTER TABLE pending_map_changes ADD COLUMN kind TEXT NOT NULL DEFAULT 'map'",
            [],
        )
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    if !column_exists(tx, "pending_map_changes", "requested_by")? {
        tx.execute(
            "ALTER TABLE pending_map_changes ADD COLUMN requested_by TEXT NOT NULL DEFAULT ''",
            [],
        )
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    Ok(())
}

/// v29 — a state change remembers which turn it happened at.
///
/// # Why a seq and not a timestamp
///
/// The question this answers is "what had happened before this character got
/// here", and it has to be answered inside the window the prompt is built
/// from. A wall clock cannot answer it: `turns.created_at` is empty on every
/// row the current code writes (the transcript is ordered by `seq` precisely
/// so it never depends on a timestamp, and `TurnRecord`'s own documentation
/// says so), so a position recorded "at 1792691675 ms" cannot be placed
/// against a transcript that carries no time at all.
///
/// `turns.seq` is store-wide and monotonic, which makes it the one ordering
/// two tables can agree on. `at_seq` is the seq of the newest turn that had
/// been written when the state changed; `0` means "before anything was said",
/// which is the honest value for the seeded row and for any writer that
/// predates this column.
///
/// # Why nullable-by-default rather than a rebuild
///
/// Same reason as v28: the rows already there are a record of what happened,
/// and rewriting the table to add a column would throw them away. An old row
/// reads `0`, and `0` is true of it in the only sense that matters — nobody
/// recorded which turn it belonged to.
fn apply_v29(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    if !table_exists(tx, "state_history")? {
        return Ok(());
    }
    if column_exists(tx, "state_history", "at_seq")? {
        return Ok(());
    }
    tx.execute(
        "ALTER TABLE state_history ADD COLUMN at_seq INTEGER NOT NULL DEFAULT 0",
        [],
    )
    .map_err(|e| StoreError::Migration(e.to_string()))?;
    Ok(())
}

/// v30 — a session's own card snapshot, on `character_states`.
///
/// # Why columns here and not a new table
///
/// The instance is one more fact about a `(session, character)` binding, with
/// the same key and the same lifetime as the health, position and interior
/// already in this table. A separate table would be a second place a binding's
/// state lives, and a deletion path that forgets it would leave an instance
/// behind for a character the world no longer has.
///
/// # Why nullable rather than a default
///
/// NULL is the truth about every row written before this version: no instance
/// was ever taken for it. A default card would be inventing a snapshot — and a
/// `base_version` of 0 would be claiming a provenance nobody established. The
/// instance is taken lazily, at a session's first dialogue, so "not yet" is a
/// real state the reader must be able to see.
///
/// # Why no hash column
///
/// The content hash is derived from the card, and a stored copy could disagree
/// with the content it claims to describe. The reader recomputes it from
/// `instance_card_json` on load, so there is exactly one source for it.
///
/// Guarded per column rather than per version, the way v28/v29 are: a
/// `user_version` can be wound back without the table going back with it, and
/// SQLite has no `ADD COLUMN IF NOT EXISTS` — running a bare batch on a
/// database that already has one of the columns raises `duplicate column
/// name`, which is also what a genuinely wrong table raises.
fn apply_v30(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    if !table_exists(tx, "character_states")? {
        return Ok(());
    }
    if !column_exists(tx, "character_states", "instance_card_json")? {
        tx.execute(
            "ALTER TABLE character_states ADD COLUMN instance_card_json TEXT",
            [],
        )
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    if !column_exists(tx, "character_states", "instance_base_version")? {
        tx.execute(
            "ALTER TABLE character_states ADD COLUMN instance_base_version INTEGER",
            [],
        )
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    Ok(())
}

/// v31 — the world's rules become chapters and entries, and `enabled` moves out
/// of the chain into its own runtime table.
///
/// # Why the row is rebuilt
///
/// v16's `lore_revisions` stored `canon` and `rules` as two columns. The world
/// is now `Lorebook { chapters }`, which is not a pair of strings, and there is
/// no column that can hold it. The shape has to change, so the table is.
///
/// # Why the old rows are dropped rather than migrated
///
/// This is the one migration in this file that loses data, and it is worth
/// saying why rather than leaving it to look like an oversight.
///
/// The old row holds `canon` and `rules`. Mapping it to the new model is
/// *possible* — one untitled chapter, two entries — and doing so would put a
/// book the author never wrote on screen: an entry named after its position, a
/// chapter id derived from nothing, and `keys` empty because there was nowhere
/// to put them. The author's canon would survive as prose and every structure
/// around it would be invented.
///
/// The alternative is losing the chain and keeping the current version. That is
/// chosen here: the world's *rules* are what the model is told, and a history
/// whose entries have ids nobody chose is worse than no history. An existing
/// installation opens with an empty chain and writes v0 again.
///
/// # Why `lore_entry_enabled` is a table and not a column
///
/// The flag is runtime state. A revision is history: append-only, versioned,
/// and the answer to "what did we change our minds about". A toggle is not an
/// edit — nothing was rewritten — and putting it in `lore_json` would make
/// every switch a version. So it lives in a table keyed by entry id, which a
/// write, a rollback and a reopen all leave alone.
///
/// An absent row means **enabled**. Only the entries someone has toggled are
/// here, so a book nobody has touched reads as entirely on, and no migration
/// has to invent a row per entry to say so.
/// An empty table is a database nobody has written to, not a schema error, and
/// the migration below distinguishes the two by shape rather than by version
/// number — the same reason v18/v19's checks ask `pragma_table_info` rather
/// than trusting the stamp.
fn apply_v31(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    // Rebuilt rather than altered: the two columns this table had are not a
    // subset of the new one, and `ALTER TABLE ... DROP COLUMN` on a STRICT table
    // would leave a table whose shape no reader expects.
    //
    // A pre-v31 table always has `canon` and never has `lore_json`, so the
    // guard is the column rather than the table. On a fresh database the table
    // does not exist at all, and creating it is the whole of the stage.
    let needs_rebuild = match table_exists(tx, "lore_revisions")? {
        false => false,
        true => !column_exists(tx, "lore_revisions", "lore_json")?,
    };
    if needs_rebuild {
        tx.execute_batch(
            "DROP TABLE IF EXISTS lore_revisions;
             CREATE TABLE lore_revisions (
                 version     INTEGER PRIMARY KEY,
                 parent      INTEGER,
                 lore_json   TEXT    NOT NULL,
                 reason      TEXT    NOT NULL,
                 recorded_at INTEGER NOT NULL
             ) STRICT;
             CREATE INDEX lore_revisions_parent ON lore_revisions(parent);",
        )
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    }

    // The runtime switch. Created here rather than in the version chain, and
    // deliberately outside the rebuild above: an existing book's toggles are
    // not carried over — the old model had no toggles — but a *fresh* create of
    // the chain table must not be the thing that decides whether this table
    // exists.
    if !table_exists(tx, "lore_entry_enabled")? {
        tx.execute_batch(
            "CREATE TABLE lore_entry_enabled (
                 entry_id TEXT    NOT NULL PRIMARY KEY,
                 enabled  INTEGER NOT NULL
             ) STRICT;",
        )
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    Ok(())
}

/// The objects v31 promises, checked by the fast path.
///
/// Both are asked about rather than the table alone. A database can have the
/// table with the pre-v31 columns — which is what an export restored at the
/// current number looks like — and every read would then fail on a missing
/// `lore_json` long after the open that should have caught it.
fn v31_objects_present(conn: &Connection) -> Result<bool, StoreError> {
    let has_revisions: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'lore_revisions'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if has_revisions == 0 {
        return Ok(false);
    }
    let cols: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('lore_revisions') \
             WHERE name IN ('lore_json', 'recorded_at')",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if cols != 2 {
        return Ok(false);
    }
    let has_enabled: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master \
             WHERE type = 'table' AND name = 'lore_entry_enabled'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    Ok(has_enabled > 0)
}

/// v32 — every turn records the scene it was said in, and its round numbers.
///
/// Three columns, all written **once, at append time**, and never recomputed:
///
/// * `scene_id` — the speaker's own position at that moment, rendered
///   `realm/zone/scene`, the same string [`CharacterPosition`]'s `Display`
///   produces and the same three tiers `character_states` holds in three
///   columns. A node id (`map_s1`) was the alternative; it was declined because
///   nothing in this store has ever persisted one, `map_path::ensure_named_path`
///   is find-or-create so a name path is already stable within a session, and a
///   name path needs no join to be read by a human in a `sqlite3` shell. If a
///   rename ever lands, adding a node-id column is *adding* a column, not
///   changing this one.
/// * `user_round` / `actor_round` — the count of user turns in the session, and
///   of this speaker's own turns, **including this one, at the moment it was
///   written**.
///
/// # Why the round numbers are frozen rather than counted on read
///
/// Counting on read answers a different question than the one being asked.
/// `/retry` and `/edit` mark the old row `superseded_by` and append a new one;
/// a count taken today therefore shifts every later round down by one, so the
/// same line reports "round 7" before an edit and "round 6" after it. Interface
/// wants the current view; a record of what was said needs the number it had
/// when it was said. Two questions, two numbers — `turn_groups.round_index`
/// stays the current view, these columns are the frozen coordinate.
///
/// # What the columns are for
///
/// `scene_id` is what makes perspective filtering a predicate instead of a
/// table: a character sees a line when the line's scene equals the character's
/// own scene at that seq (or when the character said it). Without it, the only
/// available filter is "compare every line against where the speaker stands
/// *now*", which re-judges the past by the present — a character who moves has
/// its older lines re-read as if it had always been in the new room.
///
/// `user_round` is the axis the two readers meet on: the window counts user
/// rounds, and a scene question is asked "where was X at round r". `actor_round`
/// is the per-character ordinal, so a model can be told "this is your third
/// line" without the reader counting the whole transcript.
///
/// An empty `scene_id` means **recorded before this column existed**, not "no
/// scene". Nothing reads that as agreement: absence is not presence anywhere
/// else in this store, and it is not here either.
fn apply_v32(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    // A database that has not got `turns` yet has nothing to widen, and
    // `ALTER TABLE` on it would be the error rather than the migration. Same
    // guard as v29's, for the same reason.
    if !table_exists(tx, "turns")? {
        return Ok(());
    }
    // Guarded per column rather than per version, the same way v18/v19/v32's
    // neighbours are: an export restored at the current stamp can be missing
    // one of the three, and a whole-stage guard would then skip all three.
    for (name, decl) in [
        ("scene_id", "TEXT NOT NULL DEFAULT ''"),
        ("user_round", "INTEGER NOT NULL DEFAULT 0"),
        ("actor_round", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        if !column_exists(tx, "turns", name)? {
            tx.execute_batch(&format!("ALTER TABLE turns ADD COLUMN {name} {decl}"))
                .map_err(|e| StoreError::Migration(e.to_string()))?;
        }
    }
    // The predicate's own index: "this session's lines in this scene, in order".
    // Declared with `IF NOT EXISTS` because the stage is re-run on databases
    // that already have the columns.
    //
    // Guarded on `seq`, which this stage does **not** add and therefore cannot
    // assume: it arrives in v5, twenty-seven versions back. A `turns` table
    // from before it — and every fixture that reconstructs one, `v10_relationships`
    // being the one that caught this — has no such column, and `CREATE INDEX`
    // naming it fails with "no such column", taking the whole open down with
    // it. v26 meets the same wall for its `MIN(seq)` backfill and answers it
    // the same way: do what can be done here, do not invent what cannot be
    // done. A database in that state is unreadable for turns either way; the
    // place to say so is the read that needs the column, not the open.
    if column_exists(tx, "turns", "seq")? {
        tx.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_turns_scene ON turns(session, scene_id, seq);",
        )
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    Ok(())
}

/// v33 — the clusters: one place, one set of people, one stretch of time.
///
/// The definition lives in `dio_core::cluster`; this stage only gives it a home
/// and fills in the history. A **cluster** starts and ends at an *event* — the
/// user moves, somebody enters the user's place, somebody leaves — never at a
/// length and never at a round. Two speakers in one cluster hear each other;
/// that is the whole rule.
///
/// # Why the column is denormalised onto `turns`
///
/// A turn belongs to exactly one cluster, and every reader that asks "was this
/// heard" asks it per turn. Storing the id on the row keeps that a column read
/// instead of a range query per turn. `path` stays on the turn as well: it is
/// what was written at the time, and a rename of the place must not rewrite
/// history.
///
/// # Why the backfill is allowed to guess
///
/// The history was written before clusters existed, so the borders have to be
/// re-derived from `state_history` (who moved when) and `turns.scene_id` (where
/// each line was said). That is exactly the function the runtime uses, so the
/// backfilled borders are the borders the runtime would have drawn. Nothing is
/// invented: a database with no moves gets one cluster, which is the truth
/// about it.
fn apply_v33(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    tx.execute_batch(SCHEMA_V33)
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    if !table_exists(tx, "turns")? {
        return Ok(());
    }
    if !column_exists(tx, "turns", "cluster_id")? {
        tx.execute_batch("ALTER TABLE turns ADD COLUMN cluster_id TEXT NOT NULL DEFAULT ''")
            .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    if !table_exists(tx, "state_history")? {
        return Ok(());
    }
    //  `CREATE TABLE IF NOT EXISTS` 在一个已经有 `clusters` 的库上什么都不做，
    //  而那个表可能来自 v33 时代——那时还没有 `opened_by`。补列，否则下面的
    //  回填第一条 INSERT 就死在 `no column named opened_by`。
    //
    //  补在这里而不是只靠 v37 重建：v37 只在 `turns` 存在时才跑，而 v33 的
    //  回填在同一把锁里、跑在它前面。一条 `ALTER TABLE ADD COLUMN` 加在
    //  v33 头上，两种形状的库走的是同一条路。
    if table_exists(tx, "clusters")? && !column_exists(tx, "clusters", "opened_by")? {
        tx.execute_batch("ALTER TABLE clusters ADD COLUMN opened_by TEXT NOT NULL DEFAULT ''")
            .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    backfill_clusters(tx)
}

/// Re-derive the borders for every session that has turns but no clusters.
///
/// Runs once per database: a store that already has clusters is left alone, so
/// re-opening a migrated file does not renumber anything.
fn backfill_clusters(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    //  没有 turns 就没有「消息属于哪一段」这回事。调用方各有各的 guard，
    //  这里再挡一次：漏一个 guard 的代价是 open 直接失败（v18 那条用例就这样红过）。
    if !table_exists(tx, "turns")? {
        return Ok(());
    }
    let already: i64 = tx
        .query_row("SELECT COUNT(*) FROM clusters", [], |row| row.get(0))
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if already > 0 {
        return Ok(());
    }
    //  这条 INSERT 要写 `opened_by`，而表可能是 v33 时代的形状（没有这一列）。
    //  三个调用方里两个（v33 / v34）在版本上早于 v37 重建，所以它们看到的表
    //  是旧的。补列而不是要求调用方先补：回填是这段数据的唯一来源，它自己
    //  保证能写，才不会出现「表建好了、数据没进去、下次 open 再炸」。
    if !column_exists(tx, "clusters", "opened_by")? {
        tx.execute_batch("ALTER TABLE clusters ADD COLUMN opened_by TEXT NOT NULL DEFAULT ''")
            .map_err(|e| StoreError::Migration(e.to_string()))?;
    }

    let sessions: Vec<String> = {
        let mut stmt = tx
            .prepare("SELECT DISTINCT session FROM turns ORDER BY session ASC")
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?
    };

    for session in sessions {
        let turns: Vec<(u64, String)> = {
            let mut stmt = tx
                .prepare("SELECT seq, scene_id FROM turns WHERE session = ?1 ORDER BY seq ASC")
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            let rows = stmt
                .query_map(params![session.as_str()], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            rows.map(|row| {
                let (seq, scene) = row.map_err(|e| StoreError::Sqlite(e.to_string()))?;
                Ok((seq.max(0) as u64, scene))
            })
            .collect::<Result<Vec<_>, StoreError>>()?
        };
        if turns.is_empty() {
            continue;
        }
        let events: Vec<dio_core::cluster::PresenceEvent> = {
            let mut stmt = tx
                .prepare(
                    "SELECT at_seq, character, realm, zone, scene, health FROM state_history \
                     WHERE session = ?1 ORDER BY at_seq ASC, id ASC",
                )
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            let rows = stmt
                .query_map(params![session.as_str()], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                })
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            rows.map(|row| {
                let (at_seq, character, realm, zone, scene, health) =
                    row.map_err(|e| StoreError::Sqlite(e.to_string()))?;
                let path = if realm.is_empty() || zone.is_empty() || scene.is_empty() {
                    String::new()
                } else {
                    format!("{realm}/{zone}/{scene}")
                };
                let character = dio_core::session::CharacterId::new(character);
                //  回填与运行时同一句：昏过去 = 离开对话，醒来 = 回来；
                //  用户永远算能参与。
                let active = character.is_user()
                    || dio_core::session::position::is_communicative(super::health_from_str(
                        &health,
                    ));
                Ok(dio_core::cluster::PresenceEvent {
                    at_seq: at_seq.max(0) as u64,
                    character,
                    path,
                    active,
                })
            })
            .collect::<Result<Vec<_>, StoreError>>()?
        };

        for span in dio_core::cluster::derive_spans(&turns, &events, None).iter() {
            //  `C-{since_seq}`：seq 是**全库**递增的，所以这个 id 在整张表里
            //  唯一，不需要会话前缀（`T-{seq}` 也没有）。同一个数字空间还带来
            //  一个方便：`T-12` 是第 12 条消息，`C-12` 是从第 12 条开始的那段。
            let id = format!("C-{}", span.since_seq);
            tx.execute(
                "INSERT OR REPLACE INTO clusters \
                 (id, session, path, since_seq, until_seq, opened_by) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    id,
                    session.as_str(),
                    span.path,
                    span.since_seq as i64,
                    span.until_seq.map(|until| until as i64),
                    span.opened_by.as_str(),
                ],
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            tx.execute(
                "UPDATE turns SET cluster_id = ?1 \
                 WHERE session = ?2 AND seq >= ?3 AND seq <= ?4",
                params![
                    id,
                    session.as_str(),
                    span.since_seq as i64,
                    span.until_seq.unwrap_or(span.since_seq) as i64,
                ],
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        }
    }
    Ok(())
}

const SCHEMA_V33: &str = "\
CREATE TABLE IF NOT EXISTS clusters (
    id        TEXT    NOT NULL PRIMARY KEY,
    session   TEXT    NOT NULL,
    path      TEXT    NOT NULL,
    since_seq INTEGER NOT NULL,
    until_seq INTEGER,
    --  v37 补的：因何开出来（start / cast / scene / both）。放在 v33 的建表
    --  语句里，回填才有一个完整的表可写；已经有表的库由 v37 重建。
    opened_by TEXT    NOT NULL DEFAULT ''
) STRICT;
CREATE INDEX IF NOT EXISTS idx_clusters_session ON clusters(session, since_seq);
";

/// v34 — 簇的 id 改成由 seq 派生（`C-12` = 从第 12 条开始的那一段）。
///
/// v33 用的是 `{session}#c{n}`（第几段）。三个问题：编号不可复现（回填按序号、
/// 运行时按「已有几条 + 1」）、删过行会撞主键、字符串排序也不对（`#c10` 排在
/// `#c9` 前面）。`seq` 是全库递增的，由它派生的 id 天然唯一、可复现、可排序。
///
/// 重建而不是改名：编号与顺序绑定，改名要逐行映射；而这段数据完全可以从
/// `state_history` + `turns` 重推出来，重推一遍就是最干净的迁移。
fn apply_v34(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    if !table_exists(tx, "clusters")? {
        return Ok(());
    }
    tx.execute_batch("DELETE FROM clusters")
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    if table_exists(tx, "turns")? && column_exists(tx, "turns", "cluster_id")? {
        tx.execute("UPDATE turns SET cluster_id = ''", [])
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    }
    if !table_exists(tx, "state_history")? {
        return Ok(());
    }
    backfill_clusters(tx)
}

/// v35 — 簇的两条查询索引。
///
/// 簇会一直堆积：每次有人进出、每次用户换地方都是一条。行很小（id + 会话 +
/// 路径 + 两个整数），一万条不到一兆，所以「堆积」本身不是问题；**没有索引的
/// 查询**才是。
///
/// 两个真正会跑热的形状：
///
/// * **这一段里有哪些消息** —— `WHERE cluster_id = ?`。窗口按簇取之后每次组装
///   都要走它。`turns` 上没有这个索引，就是全表扫。
/// * **现在开着的是哪一段** —— `WHERE session = ? AND until_seq IS NULL`。
///   每次写入都要问一次。部分索引（只索引还开着的那几行）比全表索引更小，
///   而且正好只服务这一种问法。
fn apply_v35(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    if table_exists(tx, "turns")? {
        tx.execute_batch("CREATE INDEX IF NOT EXISTS idx_turns_cluster ON turns(cluster_id);")
            .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    if table_exists(tx, "clusters")? {
        tx.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_clusters_open \
             ON clusters(session) WHERE until_seq IS NULL;",
        )
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    Ok(())
}

/// v36 — `idx_turns_cluster` 带上 `seq`，把排序也吃掉。
///
/// 量出来的：一万条消息、一百条簇，`WHERE cluster_id = ? ORDER BY seq` 在单列
/// 索引下要 `USE TEMP B-TREE FOR ORDER BY`（0.224 ms），换成 `(cluster_id, seq)`
/// 之后那一行消失（0.165 ms）。取一段话必然要按顺序读，索引就该按顺序存。
///
/// 重建而不是并存：旧索引完全被新索引覆盖（同一个前缀），留着只是多一份写入
/// 成本。
fn apply_v36(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    if !table_exists(tx, "turns")? {
        return Ok(());
    }
    tx.execute_batch("DROP INDEX IF EXISTS idx_turns_cluster;")
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    //  两条列都要在。`seq` 属 v5、`cluster_id` 属 v33：更早的 `turns` 表可能
    //  一条都没有（`v10_relationships` 的夹具就是），索引建不起来 —— 与 v32
    //  的 `idx_turns_scene` 同一面墙，同一个处理：能建就建，建不了不编。
    if column_exists(tx, "turns", "cluster_id")? && column_exists(tx, "turns", "seq")? {
        tx.execute_batch("CREATE INDEX IF NOT EXISTS idx_turns_cluster ON turns(cluster_id, seq);")
            .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    Ok(())
}

/// v37 — 每条簇记下「因何开出来」：成员变 / 场景变 / 都变 / 第一条。
///
/// 三种变化本来就是簇的全部边界成因，只是从前要靠两段现算。记下来之后，拼接
/// 上下文时按它选标记，筛簇时也变成一个条件。
///
/// 重建而不是加列：`opened_by` 要靠「两段的成员集合」比出来，而成员不落库
/// （它是轨迹的投影）。加一列却算不出历史值，只能把边界重推一遍——重推本来就是
/// 这份数据的来源。
fn apply_v37(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    if !table_exists(tx, "turns")? {
        return Ok(());
    }
    tx.execute_batch(
        "DROP TABLE IF EXISTS clusters; \
         CREATE TABLE clusters ( \
             id        TEXT    NOT NULL PRIMARY KEY, \
             session   TEXT    NOT NULL, \
             path      TEXT    NOT NULL, \
             since_seq INTEGER NOT NULL, \
             until_seq INTEGER, \
             opened_by TEXT    NOT NULL DEFAULT '' \
         ) STRICT; \
         CREATE INDEX IF NOT EXISTS idx_clusters_session ON clusters(session, since_seq); \
         CREATE INDEX IF NOT EXISTS idx_clusters_open \
             ON clusters(session) WHERE until_seq IS NULL;",
    )
    .map_err(|e| StoreError::Migration(e.to_string()))?;
    if column_exists(tx, "turns", "cluster_id")? {
        tx.execute("UPDATE turns SET cluster_id = ''", [])
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    }
    if !table_exists(tx, "state_history")? {
        return Ok(());
    }
    backfill_clusters(tx)
}

/// v38：簇的边界把「能不能参与」也算进去 —— 昏迷/死亡/睡着 = 暂时离开对话，
/// 醒来 = 回来。
///
/// 与 v37 同理，重建而不是加列：成员不落库（它是轨迹的投影），旧库的段是按
/// 旧判据推的，只能把边界重推一遍。重推是幂等的，所以不判断「这个库到底有
/// 没有状态变化」—— 一律重推，与 v37 同一做法。
fn apply_v38(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    if !table_exists(tx, "turns")? || !table_exists(tx, "state_history")? {
        return Ok(());
    }
    if !table_exists(tx, "clusters")? {
        return Ok(());
    }
    if column_exists(tx, "turns", "cluster_id")? {
        tx.execute("UPDATE turns SET cluster_id = ''", [])
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    }
    tx.execute("DELETE FROM clusters", [])
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    backfill_clusters(tx)
}

/// v39：设定集按世界（会话）拆开 —— 每个世界一条版本链、一套条目开关。
///
/// # 为什么不要再共用
///
/// 「世界设定」这个页面的左栏列的是世界，用户看到的是一个世界一份设定；
/// 而链是库级一条，点哪个世界都不会换内容。要让它可点，链就必须有归属。
/// 位置、轨迹、簇边界早已按会话分开，设定集是最后一块共用的。
///
/// # 旧链归谁
///
/// 归**最早建的那个世界**（`sessions.created_at` 最小）。一个世界都没有时
/// 归 CLI 的默认会话 `story_00000001`：空库上的 `dio lore set` 写的就是这个
/// 会话，等第一个世界以同一 id 建起来时，那份设定还在。
///
/// 这不是「猜一个所有者」，而是「这条链在升级前本来就没有所有者」——它属于
/// 整个项目。归给第一个世界是最小惊讶的选择：那个世界里的人本来就一直在读它。
fn apply_v39(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    let owner = earliest_session(tx)?.unwrap_or_else(|| "story_00000001".to_owned());
    let owner = owner.replace('\'', "''");

    if table_exists(tx, "lore_revisions")? && !column_exists(tx, "lore_revisions", "session")? {
        // 改名会把旧索引一起带过去（索引名不变），先删掉再建新形状的索引。
        tx.execute_batch(&format!(
            "DROP INDEX IF EXISTS lore_revisions_parent;
             ALTER TABLE lore_revisions RENAME TO lore_revisions_v38;
             CREATE TABLE lore_revisions (
                 session     TEXT    NOT NULL,
                 version     INTEGER NOT NULL,
                 parent      INTEGER,
                 lore_json   TEXT    NOT NULL,
                 reason      TEXT    NOT NULL,
                 recorded_at INTEGER NOT NULL,
                 PRIMARY KEY (session, version)
             ) STRICT;
             INSERT INTO lore_revisions (session, version, parent, lore_json, reason, recorded_at)
                 SELECT '{owner}', version, parent, lore_json, reason, recorded_at
                   FROM lore_revisions_v38;
             DROP TABLE lore_revisions_v38;
             CREATE INDEX lore_revisions_parent ON lore_revisions(session, parent);"
        ))
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    }

    if table_exists(tx, "lore_entry_enabled")?
        && !column_exists(tx, "lore_entry_enabled", "session")?
    {
        tx.execute_batch(&format!(
            "ALTER TABLE lore_entry_enabled RENAME TO lore_entry_enabled_v38;
             CREATE TABLE lore_entry_enabled (
                 session  TEXT    NOT NULL,
                 entry_id TEXT    NOT NULL,
                 enabled  INTEGER NOT NULL,
                 PRIMARY KEY (session, entry_id)
             ) STRICT;
             INSERT INTO lore_entry_enabled (session, entry_id, enabled)
                 SELECT '{owner}', entry_id, enabled FROM lore_entry_enabled_v38;
             DROP TABLE lore_entry_enabled_v38;"
        ))
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    Ok(())
}

/// v40：状态变更事件与 StateLLM 的静默触发计数。
///
/// # 为什么是一张新表而不是数 state_history
///
/// 状态变更不只写 `state_history`：情绪、关系、内在字段、记忆都改状态，
/// 却不在那张表里；而「开场位置」种子行在表里却不是变更。拿行数当事件
/// 会既漏又多，所以事件必须显式记。
///
/// 表按世界（session）存一个静默轮数：每个用户回合结束若无任何状态变更
/// 就 +1；发生了变更就清零；StateLLM 因静默满阈值被触发时也清零 —— 后者
/// 是「触发即算变更」，避免一次都没判出东西却每轮重复触发。
fn apply_v40(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS state_llm_quiet_rounds (
             session      TEXT    NOT NULL PRIMARY KEY,
             quiet_rounds INTEGER NOT NULL DEFAULT 0,
             updated_at   INTEGER NOT NULL
         ) STRICT;",
    )
    .map_err(|e| StoreError::Migration(e.to_string()))?;
    Ok(())
}

/// v41：角色对他人状态的提议，等主人审核后才落地。
///
/// 提议自带 before / after：主人点「允许」就把 after 写进客观状态层，
/// 不必再让 StateLLM 猜一遍；点「交由状态模型」则把提议塞进 job payload
/// 交给 StateLLM 重新审理。提议本身不是状态变更，所以不碰静默计数 ——
/// 只有审核真正落地时才由审批路径调用 note_state_change。
fn apply_v41(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS pending_state_changes (
             id           INTEGER PRIMARY KEY AUTOINCREMENT,
             session      TEXT    NOT NULL,
             target_id    TEXT    NOT NULL,
             field        TEXT    NOT NULL CHECK (field IN ('health','position')),
             before_value TEXT    NOT NULL,
             after_value  TEXT    NOT NULL,
             reason       TEXT    NOT NULL DEFAULT '',
             proposed_by  TEXT    NOT NULL,
             proposed_at  TEXT    NOT NULL DEFAULT (datetime('now'))
         ) STRICT;
         CREATE INDEX IF NOT EXISTS idx_pending_state_changes_session
             ON pending_state_changes(session);",
    )
    .map_err(|e| StoreError::Migration(e.to_string()))?;
    Ok(())
}

/// v41 快路径守卫：user_version 已是 41，但表被外力删掉时仍需重建。
fn v41_objects_present(conn: &rusqlite::Connection) -> Result<bool, StoreError> {
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='pending_state_changes'",
            [],
            |r| r.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    Ok(n > 0)
}

/// v42：图片附件。
///
/// 图片是**一条发言的附件**，不是独立实体 —— 表里只有「哪条发言带了哪张图」，
/// 没有自己的场景与簇。可见性因此只有一份判定源（发言那份），不需要第二套规则。
///
/// `path` 是相对世界目录的路径，不是绝对路径：世界目录可以整体搬走（便携包、
/// 换机器），绝对路径搬完就失效。`sha256` 用来去重与校验，`ordinal` 保住同一
/// 条发言里多张图的顺序 —— 用户贴图的先后有意义，靠主键排序而不是插入顺序。
fn apply_v42(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS turn_attachments (
             turn       TEXT    NOT NULL,
             ordinal    INTEGER NOT NULL,
             path       TEXT    NOT NULL,
             sha256     TEXT    NOT NULL,
             media_type TEXT    NOT NULL,
             width      INTEGER NOT NULL DEFAULT 0,
             height     INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY (turn, ordinal)
         ) STRICT;",
    )
    .map_err(|e| StoreError::Migration(e.to_string()))?;
    Ok(())
}

/// v42 快路径守卫：user_version 已是 42，但表被外力删掉时仍需重建。
fn v42_objects_present(conn: &rusqlite::Connection) -> Result<bool, StoreError> {
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='turn_attachments'",
            [],
            |r| r.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    Ok(n > 0)
}

/// v43：追随 / 寄宿 / 现身，以及发言的私密记录（私语名单、心声读者）。
///
/// # 随身关系是 `character_states` 上的列，不是新表
///
/// 理由与 v30 一样：它是 `(session, character)` 这一绑定的又一个事实，键与寿命
/// 都和健康、位置相同。另开一张表就是绑定状态的第二个住处，删角色的路径漏掉
/// 它，就会给一个不在这个世界里的人留下一条「正在追随」。
///
/// 五列都带默认值（空串 = 没有、0 = 关），所以旧行一律读成「什么关系都没有」，
/// 不需要回填。
///
/// # 私密记录是一张新表
///
/// 它是**一条发言**的属性（谁听得见、谁读得到心声），冻结在写入那一刻 —— 和
/// `turns.scene_id` 同一性质。不放进 `turns` 是因为绝大多数发言没有这一行：
/// 只有隐身寄宿者的话与带 `#…#` 的玩家发言才写，表里没有就是公开、无心声读者。
/// `is_private = 0` 时 `audience` 不读；`= 1` 时 `audience` 是空格分隔的 id
/// 名单（可以为空：整句心声又没有寄宿者时，谁都听不见）。
///
/// 按列与按表各自守卫，理由同 v28/v30：`user_version` 可以被倒回去而表不跟着回去。
/// v45 — 版本链只认手改：`turn_version_links` 记下「旧行 → 新行」这一环是
/// 一次手改（留版本）。`/retry`、重新生成也让旧行 `superseded_by` 指向新行，
/// 但不记在这里，读版本时不连。旧库里已有的链一律不记 —— 宁可少一页，
/// 不把重发当成版本。
fn apply_v45(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS turn_version_links (
             old TEXT NOT NULL PRIMARY KEY,
             new TEXT NOT NULL
         ) STRICT;
         CREATE INDEX IF NOT EXISTS idx_turn_version_links_new ON turn_version_links(new);",
    )
    .map_err(|e| StoreError::Migration(e.to_string()))?;
    Ok(())
}

/// v46 — 第四级地点（处）的隔音开关。所有者 2026-12-27：处默认与上层互相
/// 听不见，单个地点可以打开「与上层互通」。表里只记打开的；没有一行 = 隔音。
/// 按名字路径（`界/域/场/处`）记，与 `turns.scene_id`、`clusters.path` 同一
/// 口径，改名时由 `rename_place` 一并级联。`id` 只为复用按路径改名的那段代码。
fn apply_v46(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS place_acoustics (
             id             TEXT    NOT NULL PRIMARY KEY,
             session        TEXT    NOT NULL,
             path           TEXT    NOT NULL,
             open_to_parent INTEGER NOT NULL DEFAULT 0
         ) STRICT;
         CREATE UNIQUE INDEX IF NOT EXISTS idx_place_acoustics_path ON place_acoustics(session, path);",
    )
    .map_err(|e| StoreError::Migration(e.to_string()))?;
    Ok(())
}

/// v47 — 状态流水账。所有者 2026-12-27（契约 §五）：角色状态、关系、位置只有
/// 一个写入口，每次写入同事务追加一行流水，记下谁写的、因为哪几条发言、哪个
/// 字段从什么改成了什么。删除发言 = 撤掉它们记的账，再按剩余流水重算。
///
/// 来源发言单开一张链接表：StateLLM 一次结算读的是一段证据窗口，一次写入可以
/// 有多条来源；按发言找流水要走索引，JSON 列做不到。
///
/// 列名用 `before_json` / `after_json` 而不是契约里的 `before` / `after`：后两个
/// 是 SQLite 关键字。
///
/// `pending_state_changes.source_turn`：提议是哪一句回复提的，批准落地时那次
/// 写入的来源就是它（空串 = 迁移前的旧提议，批准后不随删除撤回）。
///
/// 迁移前的状态不补流水：没有流水的旧发言被删除时，派生数据不撤回（§5.7）。
fn apply_v47(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS state_journal (
             id           INTEGER PRIMARY KEY AUTOINCREMENT,
             session      TEXT    NOT NULL,
             actor        TEXT    NOT NULL,
             table_name   TEXT    NOT NULL,
             row_key      TEXT    NOT NULL,
             field        TEXT    NOT NULL,
             before_json  TEXT,
             after_json   TEXT,
             created_at   INTEGER NOT NULL,
             retracted_at INTEGER
         ) STRICT;
         CREATE INDEX IF NOT EXISTS idx_state_journal_key
             ON state_journal(session, table_name, row_key, field);
         CREATE TABLE IF NOT EXISTS state_journal_sources (
             journal_id INTEGER NOT NULL,
             turn       TEXT    NOT NULL,
             PRIMARY KEY (journal_id, turn)
         ) STRICT;
         CREATE INDEX IF NOT EXISTS idx_state_journal_sources_turn
             ON state_journal_sources(turn);",
    )
    .map_err(|e| StoreError::Migration(e.to_string()))?;
    if table_exists(tx, "pending_state_changes")?
        && !column_exists(tx, "pending_state_changes", "source_turn")?
    {
        tx.execute(
            "ALTER TABLE pending_state_changes ADD COLUMN source_turn TEXT NOT NULL DEFAULT ''",
            [],
        )
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    Ok(())
}

/// v47 快路径守卫：版本号已是 47，但流水表被外力删掉时仍需重建。
fn v47_objects_present(conn: &rusqlite::Connection) -> Result<bool, StoreError> {
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' \
             AND name IN ('state_journal', 'state_journal_sources')",
            [],
            |r| r.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    Ok(n == 2)
}

/// v48 — 记忆、卡片修订、会话卡实例进流水账（契约 §5.3 第 3 点）。
///
/// 记忆与会话卡实例不需要新列：记忆撤回 = 重算 `memories.head` / `status`，
/// 卡实例是 `character_states` 的两列。卡片修订链只追加、头 = 最大版本号，
/// 撤回一次写入要能把那一版藏起来又能恢复，所以加一列 `retracted_at`：
/// 非空 = 这一版的写入已撤回，读链时跳过。
///
/// 迁移前的记忆与修订没有流水，删除旧发言不撤它们（§5.7）。
fn apply_v48(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    if table_exists(tx, "card_revisions")? && !column_exists(tx, "card_revisions", "retracted_at")?
    {
        tx.execute(
            "ALTER TABLE card_revisions ADD COLUMN retracted_at INTEGER",
            [],
        )
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    Ok(())
}

/// v48 快路径守卫：版本号已是 48，但 `card_revisions.retracted_at` 不在时仍需补。
fn v48_objects_present(conn: &rusqlite::Connection) -> Result<bool, StoreError> {
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('card_revisions') WHERE name = 'retracted_at'",
            [],
            |r| r.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    Ok(n == 1)
}

/// v49 — 世界结算、世界时钟、幕、地图、待审提议、章节、设定集进流水账（契约 §5.12）。
///
/// 按行的世界数据撤回 = 按流水把行删掉 / 退回上一版 / 放回来，不需要新列。设定集
/// 版本链与卡片修订链一样只追加、头 = 最大露出版本号，撤回一次写入要能把那一版藏起
/// 又能恢复，所以加一列 `retracted_at`。迁移前的世界数据没有流水，删除旧发言不撤（§5.7）。
fn apply_v49(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    if table_exists(tx, "lore_revisions")? && !column_exists(tx, "lore_revisions", "retracted_at")?
    {
        tx.execute(
            "ALTER TABLE lore_revisions ADD COLUMN retracted_at INTEGER",
            [],
        )
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    Ok(())
}

/// v49 快路径守卫：版本号已是 49，但 `lore_revisions.retracted_at` 不在时仍需补。
fn v49_objects_present(conn: &rusqlite::Connection) -> Result<bool, StoreError> {
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('lore_revisions') WHERE name = 'retracted_at'",
            [],
            |r| r.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    Ok(n == 1)
}

/// v44 — 章节（章 / 节 / 小节）、章节记忆来源、世界背景。见 `chapters.rs`。
fn apply_v44(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS chapters (
             id            TEXT    NOT NULL PRIMARY KEY,
             session       TEXT    NOT NULL,
             level         INTEGER NOT NULL,
             parent        TEXT    NOT NULL DEFAULT '',
             title         TEXT    NOT NULL DEFAULT '',
             summary       TEXT    NOT NULL DEFAULT '',
             summary_basis TEXT    NOT NULL DEFAULT '',
             memory_basis  TEXT    NOT NULL DEFAULT '',
             created_at    INTEGER NOT NULL DEFAULT 0
         ) STRICT;
         CREATE INDEX IF NOT EXISTS idx_chapters_session ON chapters(session);
         CREATE TABLE IF NOT EXISTS chapter_turns (
             chapter TEXT NOT NULL,
             turn    TEXT NOT NULL,
             PRIMARY KEY (chapter, turn)
         ) STRICT;
         CREATE TABLE IF NOT EXISTS chapter_memories (
             memory          TEXT    NOT NULL PRIMARY KEY,
             chapter         TEXT    NOT NULL,
             session         TEXT    NOT NULL,
             character       TEXT    NOT NULL,
             mode            TEXT    NOT NULL,
             include_private INTEGER NOT NULL DEFAULT 0,
             written_at      INTEGER NOT NULL DEFAULT 0
         ) STRICT;
         CREATE INDEX IF NOT EXISTS idx_chapter_memories_session ON chapter_memories(session, chapter);
         CREATE TABLE IF NOT EXISTS world_settings (
             session    TEXT NOT NULL PRIMARY KEY,
             background TEXT NOT NULL DEFAULT ''
         ) STRICT;",
    )
    .map_err(|e| StoreError::Migration(e.to_string()))?;
    Ok(())
}

fn apply_v43(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    if table_exists(tx, "character_states")? {
        for (column, decl) in [
            ("follow_target", "TEXT NOT NULL DEFAULT ''"),
            ("reside_host", "TEXT NOT NULL DEFAULT ''"),
            ("manifested", "INTEGER NOT NULL DEFAULT 0"),
            ("may_leave", "INTEGER NOT NULL DEFAULT 0"),
            ("may_manifest", "INTEGER NOT NULL DEFAULT 0"),
        ] {
            if !column_exists(tx, "character_states", column)? {
                tx.execute(
                    &format!("ALTER TABLE character_states ADD COLUMN {column} {decl}"),
                    [],
                )
                .map_err(|e| StoreError::Migration(e.to_string()))?;
            }
        }
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS turn_privacy (
             turn          TEXT    NOT NULL PRIMARY KEY,
             session       TEXT    NOT NULL,
             is_private    INTEGER NOT NULL DEFAULT 0,
             audience      TEXT    NOT NULL DEFAULT '',
             inner_readers TEXT    NOT NULL DEFAULT ''
         ) STRICT;
         CREATE INDEX IF NOT EXISTS idx_turn_privacy_session ON turn_privacy(session);",
    )
    .map_err(|e| StoreError::Migration(e.to_string()))?;
    Ok(())
}

/// v43 快路径守卫：版本已是 43，但表或列被外力删掉时仍需补回。
fn v43_objects_present(conn: &rusqlite::Connection) -> Result<bool, StoreError> {
    let table: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='turn_privacy'",
            [],
            |r| r.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    let states: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='character_states'",
            [],
            |r| r.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    let column: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('character_states') WHERE name = 'may_manifest'",
            [],
            |r| r.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    Ok(table > 0 && (states == 0 || column > 0))
}

/// 最早建的世界，没有就 `None`。迁移用它决定旧链的归属。
fn earliest_session(tx: &rusqlite::Transaction<'_>) -> Result<Option<String>, StoreError> {
    if !table_exists(tx, "sessions")? {
        return Ok(None);
    }
    tx.query_row(
        "SELECT session FROM sessions ORDER BY created_at ASC, session ASC LIMIT 1",
        [],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .map_err(|e| StoreError::Sqlite(e.to_string()))
}

/// v39 承诺的对象，供只读快路径检查：两张 lore 表都带 session 列。
fn v39_objects_present(conn: &rusqlite::Connection) -> Result<bool, StoreError> {
    let has = |table: &str| -> Result<bool, StoreError> {
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = 'session'",
                [table],
                |row| row.get(0),
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(n > 0)
    };
    Ok(has("lore_revisions")? && has("lore_entry_enabled")?)
}

/// The objects v35 promises, checked by the fast path.
fn v35_objects_present(conn: &Connection) -> Result<bool, StoreError> {
    let count = |name: &str| -> Result<i64, StoreError> {
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
            [name],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))
    };
    //  没有对应的表就没有对应的索引：只查表存在时的那一个。
    let has_turns: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'turns'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if has_turns > 0 {
        //  没有 `cluster_id` / `seq` 就建不了这个索引，也就不该在这里要它 ——
        //  否则每次 open 都判「未就绪」、每次开写事务，那正是快路径要避开的自锁。
        let columns: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('turns') \
                 WHERE name IN ('cluster_id', 'seq')",
                [],
                |row| row.get(0),
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        if columns == 2 && count("idx_turns_cluster")? == 0 {
            return Ok(false);
        }
    }
    let has_clusters: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'clusters'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if has_clusters > 0 && count("idx_clusters_open")? == 0 {
        return Ok(false);
    }
    Ok(true)
}

/// The objects v33 promises, checked by the fast path.
fn v33_objects_present(conn: &Connection) -> Result<bool, StoreError> {
    //  Raw lookups, the same shape as v32's: the `table_exists` helpers take a
    //  transaction, and the fast path deliberately runs outside one.
    let table = |name: &str| -> Result<i64, StoreError> {
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))
    };
    if table("clusters")? == 0 {
        return Ok(false);
    }
    if table("turns")? > 0 {
        let columns: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('turns') WHERE name = 'cluster_id'",
                [],
                |row| row.get(0),
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        if columns == 0 {
            return Ok(false);
        }
    }
    //  v37 也在这张表里加了一列，所以这个判据替它一起问。不问的话，一个
    //  v33 时代建的 `clusters`（有表、没 `opened_by`）会在这里答「就绪」，
    //  走快路径跳过整段迁移，然后死在第一次读簇上 —— 正是这条判据存在的
    //  理由：版本号说不了表长什么样。
    let opened_by: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('clusters') WHERE name = 'opened_by'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if opened_by == 0 {
        return Ok(false);
    }
    Ok(true)
}

/// The objects v32 promises, checked by the fast path.
fn v32_objects_present(conn: &Connection) -> Result<bool, StoreError> {
    // No `turns` table, nothing promised — the same convention the caller
    // already uses for that table (`has_turns == 0 -> up to date`).
    let has_turns: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'turns'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if has_turns == 0 {
        return Ok(true);
    }
    let cols: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('turns') \
             WHERE name IN ('scene_id', 'user_round', 'actor_round')",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if cols != 3 {
        return Ok(false);
    }
    // No `seq`, no index to promise. The stage above declines to build it on a
    // table that has no such column, so demanding it here would report "not up
    // to date" on every single open — which is not merely slow: it takes a
    // write transaction each time and contends with the caller's own writer,
    // which is the deadlock this whole fast path exists to avoid. Nothing is
    // being hidden by answering `true`: what v32 can promise on that table, it
    // has delivered.
    let has_seq: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('turns') WHERE name = 'seq'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if has_seq == 0 {
        return Ok(true);
    }
    let idx: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master \
             WHERE type = 'index' AND name = 'idx_turns_scene'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    Ok(idx > 0)
}

const SCHEMA_V16: &str = "\
CREATE TABLE lore_revisions (
    version     INTEGER PRIMARY KEY,
    parent      INTEGER,
    canon       TEXT    NOT NULL,
    rules       TEXT,
    reason      TEXT    NOT NULL,
    recorded_at INTEGER NOT NULL
) STRICT;
CREATE INDEX lore_revisions_parent ON lore_revisions(parent);
";

/// v18: the `/lore` replay flag — a one-shot request to put the world back into
/// the next turn's context.
///
/// **Keyed by session, and consumed on read.** The lorebook itself is not
/// per-session — two people in one room read the same laws — but whether it
/// needs replaying is a property of a conversation: the user typed `/lore`
/// because *this* conversation drifted, and a flag that survived into the next
/// story would replay a world nobody asked about.
///
/// Consuming on read rather than clearing later is deliberate. The window that
/// decides whether the world goes in is chosen a few lines above the injection
/// point, so a flag cleared afterwards could be missed by a turn that returned
/// early, and the next turn would replay instead. A read that returns the row
/// removes it in the same transaction, so "armed" and "armed and this turn used
/// it" cannot disagree.
///
/// No `recorded_at`: a flag that is consumed within one turn has no history
/// worth auditing, and a timestamp would imply one.
///
/// Keyed `(session, character)` so one character can be put back on the
/// world without the whole cast re-reading it. `character` holds the reserved
/// value `'*'` for the session-wide case the world page uses.
///
/// `payload` distinguishes the two kinds of replay, and they must not
/// collapse: NULL means "inject the lorebook as it stands", while a value means
/// "inject exactly this, for this turn only". A column that stored an empty
/// string for the second case would make "no payload" and "an empty injection"
/// indistinguishable — and the second is not a thing worth distinguishing from
/// the first.
/// v17: role-world — a character's own understanding of the world's rules.
///
/// Keyed `(session, character)`, the same key as `character_states`, and
/// deliberately **not** keyed by character alone. A character's reading of the
/// world is a product of what happened to them: the soldier who watched the
/// city fall and the one who never left home are the same character in two
/// stories, and the second must not inherit the first's conclusion. Nor is it a
/// column on `character_states` — everything in that table is a fact an
/// observer could check, and this is a reading that may be wrong.
///
/// No `version` chain and no parent: a reading is current state, and what a
/// character used to believe is held by the memory system, derived from the
/// events that caused it. Keeping a second history here would be one nothing
/// queries and that could disagree with the memories behind it.
const SCHEMA_V17: &str = "\
CREATE TABLE role_worlds (
    session      TEXT    NOT NULL,
    character    TEXT    NOT NULL,
    content      TEXT    NOT NULL,
    version      INTEGER NOT NULL DEFAULT 0,
    source       TEXT    NOT NULL,
    generated_at INTEGER NOT NULL,
    PRIMARY KEY (session, character)
) STRICT;
";

///
/// Supported paths are `0 -> 6` … `5 -> 6`, and `6 -> 6` (no-op). Stages
/// are applied **cumulatively** inside one transaction and `user_version` is
/// stamped only after every stage succeeds, so an interrupted migration leaves
/// the database at its previous version rather than half-upgraded. Any other
/// version is unsupported (no downgrade/legacy support, D4).
/// The v18 stage, applied idempotently.
///
/// Every object is guarded on its own. A guard on the stage as a whole would
/// be simpler and wrong: a database can be missing the column while already
/// having the table, which is what a restored export plus a partial rollback
/// looks like.
///
/// `pragma_table_info` rather than catching the error. A migration that
/// swallows `duplicate column name` also swallows a *different* `duplicate
/// column name` — one that means the table is not the table this stage
/// expects — and turns a loud failure into a schema that is quietly wrong.
/// v19 — one more evolvable column, guarded the way v18 is.
///
/// Same reasoning as [`apply_v18`], and the reason it is a function rather
/// than a version number: SQLite has no `ADD COLUMN IF NOT EXISTS`, so running
/// this on a database that already has the column raises `duplicate column
/// name`. That error is also what a genuinely wrong table raises, so it is
/// checked against `pragma_table_info` instead of being swallowed.
fn apply_v19(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    if !table_exists(tx, "character_states")? {
        return Ok(());
    }
    let has: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('character_states') WHERE name = ?1",
            ["evolved_role_anchors"],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if has == 0 {
        tx.execute_batch(SCHEMA_V19)
            .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    Ok(())
}

/// v20 — tool call metadata on `turns`, guarded the way v18/v19 are.
///
/// Same reasoning as [`apply_v19`]: SQLite has no `ADD COLUMN IF NOT EXISTS`,
/// so running this on a database that already has the column raises
/// `duplicate column name`. That error is also what a genuinely wrong table
/// raises, so it is checked against `pragma_table_info` instead of being
/// swallowed.
fn apply_v20(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    if !table_exists(tx, "turns")? {
        return Ok(());
    }
    let has: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('turns') WHERE name = ?1",
            ["tool_calls"],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if has == 0 {
        tx.execute_batch(SCHEMA_V20)
            .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    Ok(())
}

/// v24 — the witness-visibility table.
///
/// Guarded per table rather than per version, for the reason v18/v19/v20 are:
/// `CREATE TABLE IF NOT EXISTS` is already idempotent here, but the *skip* path
/// (`v18_objects_present`, which is what avoids taking a write lock on every
/// open) has to check the same name. A database that was stamped 24 and
/// restored without it would otherwise take the fast path and fail at the
/// first read of the visibility matrix.
fn apply_v24(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    if !table_exists(tx, "turn_visibility")? {
        tx.execute_batch(SCHEMA_V24)
            .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    Ok(())
}

/// v25 — rename `cold_start_turns` → `cold_start_rounds`.
///
/// The column was introduced in v13 as `cold_start_turns` but has always
/// counted **rounds** (user turns), not individual messages. SQLite ≥ 3.25
/// supports `ALTER TABLE … RENAME COLUMN`; the bundled rusqlite (0.31) ships
/// a SQLite well above that floor.
///
/// Guarded so this is a no-op on a database that already has the new name
/// (e.g. one created after the v13 definition was updated).
fn apply_v25(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    if column_exists(tx, "character_states", "cold_start_turns")? {
        tx.execute_batch(SCHEMA_V25)
            .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    Ok(())
}

/// v26 — the `sessions` table: world name + two wall-clock timestamps.
///
/// # What the migration backfills, and what it refuses to
///
/// Every session that already has turns gets a row. The name is a default in
/// creation order — 「世界1」「世界2」…, ordered by `MIN(seq)` ascending,
/// because `seq` is the store-wide append counter and the first turn of a
/// session is therefore the moment it came into existence. `created_at` is
/// the migration instant: the wall-clock birth of a session was never
/// recorded anywhere before this table existed (`turns.created_at` is
/// **in-world time**, and is blank by policy), so the migration moment is
/// the closest known lower bound rather than an invented history.
///
/// The two wall-clock columns are left NULL, deliberately. They name "the
/// last time X happened", and no such fact was recorded before v26 —
/// backfilling them from anything would be writing a timestamp about a moment
/// nobody measured. From this version on, [`super::transcript`] writes them
/// in the same transaction as the turn they describe, so they grow forward
/// from NULL and never backwards from a guess.
///
/// `INSERT OR IGNORE` keeps this idempotent: a database that already has the
/// rows (one stamped 26 by an earlier open, then rewound) is not overwritten.
fn apply_v26(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    if !table_exists(tx, "sessions")? {
        tx.execute_batch(SCHEMA_V26)
            .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    // Nothing to backfill without turns; the `sessions` rows for a brand-new
    // session are written by the runtime, not here.
    if !table_exists(tx, "turns")? {
        return Ok(());
    }
    // `seq` was introduced in v5; a pre-v5 database has a `turns` table
    // without it. The backfill's ordering relies on `MIN(seq)`, so on a
    // database that predates the column there is no honest order to number
    // the sessions by — the table is created (so the schema is current) but
    // no rows are backfilled. Those sessions get their rows from the runtime
    // the next time they are opened.
    if !column_exists(tx, "turns", "seq")? {
        return Ok(());
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    // `ROW_NUMBER()` needs SQLite ≥ 3.25; the bundled rusqlite (0.31) ships
    // well above that floor. Numbering the backfill by first-appearance order
    // is what makes 「世界N」 match the order the sessions were created in.
    tx.execute(
        "INSERT OR IGNORE INTO sessions \
            (session, title, created_at, last_user_message_at, last_reply_at) \
         SELECT session, \
                '世界' || ROW_NUMBER() OVER (ORDER BY first_seq ASC), \
                ?1, NULL, NULL \
         FROM (SELECT session, MIN(seq) AS first_seq FROM turns GROUP BY session)",
        params![now_ms],
    )
    .map_err(|e| StoreError::Migration(e.to_string()))?;
    Ok(())
}

/// v23 — the story-ruler tables.
///
/// Guarded per table rather than per version, for the reason v18/v19/v20 are:
/// `CREATE TABLE IF NOT EXISTS` is already idempotent here, but the *skip* path
/// (`v18_objects_present`, which is what avoids taking a write lock on every
/// open) has to check the same three names. A database that was stamped 23 and
/// restored without one of them would otherwise take the fast path and fail at
/// the first read that touches the missing table.
fn apply_v23(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    for table in ["story_acts", "world_clock", "world_settlements"] {
        if !table_exists(tx, table)? {
            tx.execute_batch(SCHEMA_V23)
                .map_err(|e| StoreError::Migration(e.to_string()))?;
            // The batch creates all three, so the first missing one was the
            // only reason to run it. Anything else is left for the next open
            // rather than being re-run in a loop.
            return Ok(());
        }
    }
    Ok(())
}

/// v22 — add `similarity REAL` to `retrieval_attributions`, guarded the way
/// v18/v19/v20 are.
///
/// Same reasoning as [`apply_v20`]: SQLite has no `ADD COLUMN IF NOT EXISTS`,
/// so running this on a database that already has the column raises
/// `duplicate column name`. That error is also what a genuinely wrong table
/// raises, so it is checked against `pragma_table_info` instead of being
/// swallowed.
fn apply_v22(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    if !table_exists(tx, "retrieval_attributions")? {
        return Ok(());
    }
    let has: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('retrieval_attributions') WHERE name = ?1",
            ["similarity"],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if has == 0 {
        tx.execute_batch(SCHEMA_V22)
            .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    Ok(())
}

fn apply_v18(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    // `IF NOT EXISTS` alone is not enough: a database that predates v18 has the
    // table with only (session, armed_at), so the create is skipped and the
    // widened columns never appear. Rebuild when the shape is wrong.
    //
    // A pre-v18 flag row has no character, so it cannot be carried over — the
    // row's whole purpose is "this character has a replay armed", and there is
    // no character to attribute it to. Such rows are dropped rather than
    // guessed at; an armed replay that is lost is a flag the user can set
    // again, and inventing an owner would spend it on the wrong character.
    let needs_rebuild = match table_exists(tx, "lore_replay_flags")? {
        false => true,
        true => {
            let cols: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('lore_replay_flags') \
                     WHERE name IN ('character', 'payload')",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            cols != 2
        }
    };

    if needs_rebuild {
        tx.execute_batch(
            "DROP TABLE IF EXISTS lore_replay_flags;
             CREATE TABLE lore_replay_flags (
                 session    TEXT NOT NULL,
                 character  TEXT NOT NULL,
                 armed_at   INTEGER NOT NULL,
                 payload    TEXT,
                 PRIMARY KEY (session, character)
             ) STRICT",
        )
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    }

    // A turn that was replaced, by /retry or /edit, points at its
    // replacement. The old row stays: a transcript that can be rewritten is
    // not evidence, and a memory's source_excerpt quotes these bodies — so the
    // text the user first typed is still readable, it simply is not what the
    // conversation is made of.
    //
    // `NOT NULL DEFAULT ''` keeps the read side free of NULL checks, which is
    // why `NewTurn` has no such field: a turn nobody replaced is not a case.
    // Guarded on the table as well as the column: a v7 database has no
    // `turns` yet, and asking a table that does not exist what columns it has
    // is a query error, not an answer of "no such column".
    //
    // Skipping is correct rather than a papering-over. `turns` is created by a
    // later stage, and a fresh row is already `''` because that is the column's
    // default — a turn that has never been replaced cannot be marked as one.
    if table_exists(tx, "turns")? && !column_exists(tx, "turns", "superseded_by")? {
        tx.execute_batch("ALTER TABLE turns ADD COLUMN superseded_by TEXT NOT NULL DEFAULT ''")
            .map_err(|e| StoreError::Migration(e.to_string()))?;
    }

    // The last user line that nobody answered.
    //
    // `/retry` and `/edit` act on this and nothing else — they change what the
    // user said before the reply landed, not any sentence in the story. One row
    // per session, cleared the moment a character answers, so it cannot outlive
    // the reply it was waiting for.
    if !table_exists(tx, "unanswered_user_turns")? {
        tx.execute_batch(
            "CREATE TABLE unanswered_user_turns (
                 session    TEXT NOT NULL PRIMARY KEY,
                 turn_id    TEXT NOT NULL,
                 created_at TEXT NOT NULL DEFAULT ''
             ) STRICT",
        )
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    }
    Ok(())
}

/// Whether v18's objects are all present, read without taking a write lock.
///
/// The connection, not a `Transaction`: this is the check that decides
/// whether to *skip* the write transaction, so it must be answerable while
/// another connection holds the write lock. Asking through a transaction would
/// mean starting one, which is the thing being avoided.
///
/// `turns` is checked for the column rather than the table. A v7 database
/// has no `turns` at all and does not need the column, so its absence is not a
/// missing object — and `pragma_table_info` on a table that does not exist
/// returns no rows, which reads the same as "the column is missing". The two
/// cases are told apart by whether the table is there at all.
/// Whether the objects v19 promises are already in place.
///
/// The table is checked as well as the column, and for the reason v18's
/// check is: `pragma_table_info` on an absent table returns no rows, which is
/// the same answer as "the column is missing" and would send the migration
/// after a table that is not there.
fn v19_objects_present(conn: &Connection) -> Result<bool, StoreError> {
    let has_table: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'character_states'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if has_table == 0 {
        return Ok(true);
    }
    let has_column: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('character_states') \
             WHERE name = 'evolved_role_anchors'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    Ok(has_column > 0)
}

/// Whether the objects v20 promises are already in place.
///
/// The table is checked as well as the column, and for the reason v19's
/// check is: `pragma_table_info` on an absent table returns no rows, which is
/// the same answer as "the column is missing" and would send the migration
/// after a table that is not there.
fn v20_objects_present(conn: &Connection) -> Result<bool, StoreError> {
    let has_table: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'turns'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if has_table == 0 {
        return Ok(true);
    }
    let has_column: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('turns') WHERE name = 'tool_calls'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    Ok(has_column > 0)
}

/// Whether the objects v22 promises are already in place.
///
/// The table is checked as well as the column, and for the reason v19's and
/// v20's checks do: `pragma_table_info` on an absent table returns no rows,
/// which is the same answer as "the column is missing" and would send the
/// migration after a table that is not there.
fn v22_objects_present(conn: &Connection) -> Result<bool, StoreError> {
    let has_table: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'retrieval_attributions'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if has_table == 0 {
        return Ok(true);
    }
    let has_column: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('retrieval_attributions') WHERE name = 'similarity'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    Ok(has_column > 0)
}

/// Whether the table v24 promises are in place.
fn v24_objects_present(conn: &Connection) -> Result<bool, StoreError> {
    let has_table: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'turn_visibility'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    Ok(has_table > 0)
}

/// Whether the table v26 promises is in place.
///
/// The table alone is what v26 adds, so the check is a single name. The
/// backfill is not guarded on anything: `INSERT OR IGNORE` makes it a no-op
/// on rows that are already there, and a database with no turns has nothing
/// to backfill — the runtime writes the rows for sessions it opens from now
/// on, which is the v26 contract for new sessions.
fn v26_objects_present(conn: &Connection) -> Result<bool, StoreError> {
    let has_table: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'sessions'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    Ok(has_table > 0)
}

/// Whether the three tables v23 promises are all in place.
///
/// The count is checked against the three names rather than three separate
/// queries for the same reason v19/v20/v22 check the table as well as the
/// column: `pragma_table_info` on an absent table returns no rows, which reads
/// exactly like "the column is missing", and a migration that trusts that
/// answer goes looking for a table that is not there.
fn v23_objects_present(conn: &Connection) -> Result<bool, StoreError> {
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' \
             AND name IN ('story_acts', 'world_clock', 'world_settlements')",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    Ok(n >= 3)
}

fn v18_objects_present(conn: &Connection) -> Result<bool, StoreError> {
    // v19's, v20's, and v21's objects are checked here too, and the name is
    // now a misnomer. The fast path means "everything the current version
    // promises is already here"; a check that only knew about v18 would let
    // a database stamped 19, 20, or 21 open without the objects they added,
    // and the failure would surface as a query against a missing column
    // much later rather than here.
    if !v19_objects_present(conn)? {
        return Ok(false);
    }
    if !v20_objects_present(conn)? {
        return Ok(false);
    }
    if !v22_objects_present(conn)? {
        return Ok(false);
    }
    if !v23_objects_present(conn)? {
        return Ok(false);
    }
    if !v24_objects_present(conn)? {
        return Ok(false);
    }
    if !v26_objects_present(conn)? {
        return Ok(false);
    }
    if !v31_objects_present(conn)? {
        return Ok(false);
    }
    if !v32_objects_present(conn)? {
        return Ok(false);
    }
    if !v33_objects_present(conn)? {
        return Ok(false);
    }
    if !v35_objects_present(conn)? {
        return Ok(false);
    }

    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' \
             AND name IN ('lore_replay_flags', 'unanswered_user_turns', 'retrieval_attributions')",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if n < 3 {
        return Ok(false);
    }
    let has_turns: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'turns'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if has_turns == 0 {
        return Ok(true);
    }
    let col: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('turns') WHERE name = 'superseded_by'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if col == 0 {
        return Ok(false);
    }

    // `lore_replay_flags` was created before v18 with only (session, armed_at);
    // v18 widened it to (session, character, armed_at, payload). Checking only
    // that the *table* exists let a pre-v18 database pass as up to date: the
    // version was already 25, so the migration short-circuited, the table kept
    // its two columns, and every turn printed
    //   no such column: character in DELETE FROM lore_replay_flags
    // while world replay silently stopped working.
    //
    // Ask the column, not the table — the same reason `turns.superseded_by` is
    // asked about above.
    let lore_cols: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('lore_replay_flags') \
             WHERE name IN ('character', 'payload')",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    Ok(lore_cols == 2)
}

fn table_exists(tx: &rusqlite::Transaction<'_>, name: &str) -> Result<bool, StoreError> {
    let n: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    Ok(n > 0)
}

fn column_exists(
    tx: &rusqlite::Transaction<'_>,
    table: &str,
    column: &str,
) -> Result<bool, StoreError> {
    let n: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = ?2",
            [table, column],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    Ok(n > 0)
}

pub(super) fn ensure_schema(conn: &mut Connection) -> Result<(), StoreError> {
    let current: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;

    // Ranges are expressed against `SCHEMA_VERSION` rather than a literal
    // `0..=5`: adding a v7 must mean appending one stage below, never editing
    // these match arms. A literal here would silently exclude v6 databases from
    // the upgrade path the day `SCHEMA_VERSION` becomes 7. The v5 -> v6 bump is
    // the third consecutive proof: the constant moved and four lines were
    // appended, and no arm here was touched.
    // There is no `v == SCHEMA_VERSION => Ok(())` short-circuit here, and
    // there was never supposed to be one.
    //
    // The version number says how far a migration ran. It does not say the
    // database has every object that version introduces: a build can ship
    // objects into an already-published version block, an export can be
    // restored with the number intact and a table missing, and a fixture can
    // rewind the number while the objects stay. Every one of those databases
    // reports "already v18", gets skipped, and then fails at the first query
    // that touches what it never got.
    //
    // The stages are individually guarded and cumulative, so running them on
    // an up-to-date database costs three `pragma` lookups and changes nothing.
    // That is the trade: an open that is marginally slower, or a file that does
    // not open at all.
    match current {
        // Read-only fast path, and it is a correctness requirement rather than
        // a speed one.
        //
        // The version being current says nothing about the objects, so this arm
        // cannot simply be "already v18, done" — but it can check that v18's
        // objects are all present, which is a read that takes no write lock.
        //
        // Without it, every `open` on an up-to-date database begins a write
        // transaction. Writers contend on it, and a caller that already holds
        // the write lock — `BEGIN IMMEDIATE` from another connection, which is
        // exactly how the SQLite pool serializes writers — deadlocks against
        // its own reader. That surfaced as `database is locked` on open rather
        // than on the write that was blocked in the first place, which points
        // at the wrong line entirely.
        v if v == SCHEMA_VERSION
            && v18_objects_present(conn)?
            && v39_objects_present(conn)?
            && v41_objects_present(conn)?
            && v42_objects_present(conn)?
            && v43_objects_present(conn)?
            && v47_objects_present(conn)?
            && v48_objects_present(conn)?
            && v49_objects_present(conn)? =>
        {
            Ok(())
        }
        v if (0..SCHEMA_VERSION).contains(&v) || v == SCHEMA_VERSION => {
            let tx = conn
                .transaction()
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            // Re-check inside the write transaction to avoid a migration race.
            let inner: i64 = tx
                .pragma_query_value(None, "user_version", |row| row.get(0))
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            match inner {
                inner if (0..=SCHEMA_VERSION).contains(&inner) => {
                    // Cumulative: each stage runs iff the database predates it.
                    // Adding a v7 later means appending one block here, not
                    // editing the arms above.
                    if inner < 1 {
                        tx.execute_batch(SCHEMA_V1)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    if inner < 2 {
                        tx.execute_batch(SCHEMA_V2)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    if inner < 3 {
                        tx.execute_batch(SCHEMA_V3)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    if inner < 4 {
                        tx.execute_batch(SCHEMA_V4)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    if inner < 5 {
                        tx.execute_batch(SCHEMA_V5)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    if inner < 6 {
                        tx.execute_batch(SCHEMA_V6)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    if inner < 7 {
                        tx.execute_batch(SCHEMA_V7)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    if inner < 8 {
                        tx.execute_batch(SCHEMA_V8)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    if inner < 9 {
                        tx.execute_batch(SCHEMA_V9)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    if inner < 10 {
                        tx.execute_batch(SCHEMA_V10)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    if inner < 11 {
                        tx.execute_batch(SCHEMA_V11)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    if inner < 12 {
                        tx.execute_batch(SCHEMA_V12)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    if inner < 13 {
                        tx.execute_batch(SCHEMA_V13)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    if inner < 14 {
                        tx.execute_batch(SCHEMA_V14)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    if inner < 15 {
                        tx.execute_batch(SCHEMA_V15)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    if inner < 16 {
                        tx.execute_batch(SCHEMA_V16)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    if inner < 17 {
                        tx.execute_batch(SCHEMA_V17)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    // Not `if inner < 18`. Every earlier stage is skipped when
                    // the database is newer than they are, and that is correct —
                    // they would re-create what is already there. This one is
                    // different: it is guarded per object rather than per
                    // version, so running it on a current database is a handful
                    // of lookups that finds nothing to do.
                    //
                    // Skipping it at version 18 is what made the file not open.
                    apply_v18(&tx)?;
                    apply_v19(&tx)?;
                    apply_v20(&tx)?;
                    tx.execute_batch(SCHEMA_V21)
                        .map_err(|e| StoreError::Migration(e.to_string()))?;
                    apply_v22(&tx)?;
                    apply_v23(&tx)?;
                    apply_v24(&tx)?;
                    apply_v25(&tx)?;
                    apply_v26(&tx)?;
                    apply_v27(&tx)?;
                    apply_v28(&tx)?;
                    apply_v29(&tx)?;
                    apply_v30(&tx)?;
                    apply_v31(&tx)?;
                    apply_v32(&tx)?;
                    apply_v33(&tx)?;
                    apply_v34(&tx)?;
                    apply_v35(&tx)?;
                    apply_v36(&tx)?;
                    apply_v37(&tx)?;
                    apply_v38(&tx)?;
                    apply_v39(&tx)?;
                    apply_v40(&tx)?;
                    apply_v41(&tx)?;
                    apply_v42(&tx)?;
                    apply_v43(&tx)?;
                    apply_v44(&tx)?;
                    apply_v45(&tx)?;
                    apply_v46(&tx)?;
                    apply_v47(&tx)?;
                    apply_v48(&tx)?;
                    apply_v49(&tx)?;
                    tx.pragma_update(None, "user_version", SCHEMA_VERSION)
                        .map_err(|e| StoreError::Migration(e.to_string()))?;
                }
                other => {
                    return Err(StoreError::Migration(format!(
                        "unsupported on-disk schema version {other}; expected {SCHEMA_VERSION}"
                    )));
                }
            }
            tx.commit().map_err(|e| StoreError::Sqlite(e.to_string()))?;
            Ok(())
        }
        other => Err(StoreError::Migration(format!(
            "unsupported on-disk schema version {other}; expected {SCHEMA_VERSION}"
        ))),
    }
}
