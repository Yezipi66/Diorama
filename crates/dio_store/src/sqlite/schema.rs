//! Schema definition and hand-managed `PRAGMA user_version` migration (D4).

use rusqlite::Connection;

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
/// `15` = additive owner evolvable interior on `character_states`.
///
/// ⭐ v15 is what makes the divergence counters for personality, principles and
/// long-term goals capable of reading anything. Until these three columns
/// existed, the only value the state ever held for those fields was a per-round
/// copy of the card, so every comparison was a copy against its own source.
pub const SCHEMA_VERSION: i64 = 19;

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
/// ⭐ State persistence (Slice 2D). The kernel's in-memory state is the source
/// of truth during a session, but it is lost on restart. This table records the
/// authoritative `health` and `position` per `(session, character)` so that
/// `kernel_bound_to` can restore cold-start facts from the database.
///
/// `health` is the enum name (Normal/Injured/Unconscious/Dead/Sleeping/Absent),
/// stored as TEXT so migrations can rename freely. `position` is the structured
/// `realm:zone:scene:detail` string from `CharacterPosition::to_string`.
///
/// ⚠ Detail may contain `:`; the column stores the structured string as-is.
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
/// ⭐ `marked_memories` is the Chat LLM's "this is worth remembering" channel:
/// the chat LLM marks a span during play, the write LLM sees the marks in its
/// next extraction pass and weighs them (final judgement stays with the write
/// LLM — a mark is a hint, never an order). `consumed` flips when a pass has
/// seen the mark, so marks are delivered exactly once.
///
/// ⭐ `state_history` is the append-only log behind `character_states`: every
/// applied state change (keyword trigger, chat proposal, manual `/set`) appends
/// a row with its reason. The state LLM reads it back via `get_state_history`
/// so "heal" decisions can see what the character has been through, and users
/// can audit why a state moved.
///
/// ⚠ Append-only on purpose — no UPDATE path. History that can be rewritten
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

/// v9 — 地图状态表（L1-L3）+ 待审批地图变更队列。
///
/// `map_states` 存地图的层级结构：realm(1) / zone(2) / scene(3)。
/// `pending_map_changes` 存 State LLM 提出的 L1-L2 变更（需用户审批）。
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

/// v10 — 有方向的角色关系（debt-2 阶段五）。
///
/// 关系的归属方（owner）是主键的一部分，这不是巧合：A 对 B 的看法和 B 对 A
/// 的看法是两个事实，把它们存成一行按 (owner, target) 索引的记录，是唯一能
/// 让两个方向互不覆盖的形状。`character_states` 里的 health/position 是
/// 客观世界事实，而这里的 `summary` 是角色自己用的话——它只由该角色自己的
/// Chat LLM 写入，State LLM 和 Director 都没有写这张表的代码路径。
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

/// v11 — 长期评估的偏离计数器（debt-2 阶段六）。
///
/// 一行是 (session, character, field) 的**当前连续次数**，不是历史总量：
/// 角色回到基线时 `count` 归零，而不是减一，所以「连续了多久」这个问题才能
/// 被这张表回答。`ON CONFLICT DO UPDATE` 而不是累加，是因为写入的是现值，
/// 同一个 key 写两次必须还是一行一值。
///
/// 这张表只回答「什么时候该看一眼」。它不判断角色是不是真的变了，更不写角色卡
/// ——那是之后 State LLM 长期评估的事。把判断塞进计数器，会让这个机制既不可
/// 测试也不可信任。
///
/// ⚠ `count = 0` 的行会保留：从未被观察过和已观察但已归零是两件事，删掉行会
/// 把它们混成一件。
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

/// v12 — 角色卡版本链（debt-2 阶段八）。
///
/// 一行是某个角色某一张卡的一个版本。`version` 从 0 开始，`parent` 指向它替换掉
/// 的那个版本（0 号没有 parent）。**没有分支、没有合并**：一条链就是一条线，新的
/// 版本的 parent 永远是当前 head，所以「现在哪个版本生效」是一个可以从数据本身
/// 回答的问题（version 最大者），而不是旁边一个可能和内容矛盾的标记。
///
/// `card_json` 存整张卡而不只是 diff 字段：回退要恢复的是内容，而内容就是这张卡。
/// 存 diff 的话，回退就得先把从 v0 到 v_target 的所有 diff 依次重放一遍——那既是
/// 一次重写，也会在任何一个 diff 丢失时静默地产生一张拼不回来的卡。
///
/// `recorded_at` 是 epoch 毫秒，和 `state_history.changed_at`、`divergence_counters.
/// updated_at` 同一套约定。
///
/// ⚠ `PRIMARY KEY (character, version)` 不是装饰：它让「两个版本抢同一个号」在存储
/// 层就不可能，而不是靠每个调用方记得自己查一下 head。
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

/// v13 — 冷启动生命周期运行时（debt-2 阶段一）。
///
/// 生命周期状态此前只存在于 `SessionKernel` 的内存 binding 里，`character_states`
/// 没有对应列，于是轮末无处可写、重启即丢：一个 `AfterTurns(3)` 已经走满三轮的
/// 角色，重新启动后会变回零轮，冷启动正文又发一遍。
///
/// 这里只存**状态**，不存正文。冷启动文本留在 `card.cold_start`，渲染时按需读取；
/// 这两列只回答两个问题：还生不生效，走到第几轮。把正文复制进来会造出第二份可以
/// 和角色卡不一致的真相。
///
/// ⚠ `DEFAULT 0` / `DEFAULT 1` 是诚实的默认值，不是占位：升级前写下的行确实
/// 「没有记录过生命周期」，而「已记录为仍然生效」是唯一不凭空捏造退役的选择——
/// 从 `turns` 表回填会是在猜某个角色到底说过几轮，按角色卡回填 `active` 则会让
/// 这张表变成运行时的第二个来源。
const SCHEMA_V13: &str = "\
ALTER TABLE character_states ADD COLUMN cold_start_turns  INTEGER NOT NULL DEFAULT 0;
ALTER TABLE character_states ADD COLUMN cold_start_active INTEGER NOT NULL DEFAULT 1;
";

/// v14 — 角色自己的情绪状态（debt-2 阶段二）。
///
/// `default_emotional_state` 早就写在角色卡的 `adaptive_interface` 里，但运行时
/// 没有任何东西能记录「当前值」，于是偏离计数器只能永远把 emotional_state 判为
/// Undefined。这一列是那个缺失的写入侧的落点：角色的 Chat LLM 通过
/// `set_own_emotional_state` 写下自己的话，轮末落库，重启读回。
///
/// ⚠ 空串是「没有情绪」，不是「空白情绪」：写入前就 trim 掉空值，所以这一列
/// 要么是角色真说过的原话，要么是 `''`。这和 `CharacterState::emotional_state`
/// 用 `Option<String>` 是同一个理由——「还没说过」和「说了但说不出」是两件事。
const SCHEMA_V14: &str = "\
ALTER TABLE character_states ADD COLUMN emotional_state TEXT NOT NULL DEFAULT '';
";

/// v15 — 角色自己「现在的自己」（三个可演化字段）。
///
/// `core_personality` / `core_principles` / `long_term_goals` 一直有卡上的基线，
/// 却没有任何非卡的写入者：每轮把卡的值抄进状态，再拿这个状态和卡比，偏离计数
/// 在数学上不可能为假。这三列是那个缺失的写入侧的落点——角色自己的 Chat LLM 通过
/// `set_own_personality` / `set_own_principles` / `set_own_long_term_goals` 写下
/// 自己的话，轮末落库，重启读回；角色卡发生 revision 时由统一的写卡入口同步。
///
/// 三列各自独立，因为它们各自独立演化：写性格不该顺手清掉目标。
///
/// ⚠ 空串是「没有值」，不是「空的值」：写入前就 trim 并丢掉空白元素，所以这一列
/// 要么是角色真写过的元素，要么是 `''`。三列同时为 `''` 表示这个角色还没有被
/// 绑定基线过——这和「基线是空的」是两件事，也是 `initialize_evolved` 只写一次
/// 的理由。
const SCHEMA_V15: &str = "\
ALTER TABLE character_states ADD COLUMN evolved_personality  TEXT NOT NULL DEFAULT '';
ALTER TABLE character_states ADD COLUMN evolved_principles   TEXT NOT NULL DEFAULT '';
ALTER TABLE character_states ADD COLUMN evolved_long_term_goals TEXT NOT NULL DEFAULT '';
";

/// v16: the lorebook — the world's own rules, and their version chain.
///
/// ⭐ **No character column, and that is the whole point.** The lorebook is one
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
/// v19 — 角色定位成为第四个可演化字段。
///
/// ⭐ 这一列修的是 Goose review 报出的第二个缺陷，而且**只修一半**。
/// `role_anchors` 原来和 `core_identity` 一起每轮从卡重投影，于是
/// 拿状态和卡比永远是同一个值，偏离计数器在数学上不可能触发。
///
/// 修复方式是**让角色定位有非卡的写入者**：第 1 轮由 `initialize_evolved`
/// 从卡播种一次，之后由 State LLM 自己写，不再被卡覆盖。这样它才能真的
/// 变化，变化也能被观察到。
///
/// ⚠ `core_identity` 故意不加列，也故意留在每轮重投影的名单里：那是作者写的
/// 设定（职业、来历），故事不该改写它。它的偏离检查已改为 `Undefined`，
/// 理由见 `divergence.rs` 的 `is_observed`。
const SCHEMA_V19: &str = "\
ALTER TABLE character_states ADD COLUMN evolved_role_anchors TEXT NOT NULL DEFAULT '';
";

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
/// ⭐ **Keyed by session, and consumed on read.** The lorebook itself is not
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
/// ⭐ Keyed `(session, character)` so one character can be put back on the
/// world without the whole cast re-reading it. `character` holds the reserved
/// value `'*'` for the session-wide case the world page uses.
///
/// ⭐ `payload` distinguishes the two kinds of replay, and they must not
/// collapse: NULL means "inject the lorebook as it stands", while a value means
/// "inject exactly this, for this turn only". A column that stored an empty
/// string for the second case would make "no payload" and "an empty injection"
/// indistinguishable — and the second is not a thing worth distinguishing from
/// the first.
/// v17: role-world — a character's own understanding of the world's rules.
///
/// ⭐ Keyed `(session, character)`, the same key as `character_states`, and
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
/// ⭐ Every object is guarded on its own. A guard on the stage as a whole would
/// be simpler and wrong: a database can be missing the column while already
/// having the table, which is what a restored export plus a partial rollback
/// looks like.
///
/// ⭐ `pragma_table_info` rather than catching the error. A migration that
/// swallows `duplicate column name` also swallows a *different* `duplicate
/// column name` — one that means the table is not the table this stage
/// expects — and turns a loud failure into a schema that is quietly wrong.
/// v19 — one more evolvable column, guarded the way v18 is.
///
/// ⭐ Same reasoning as [`apply_v18`], and the reason it is a function rather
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

fn apply_v18(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    if !table_exists(tx, "lore_replay_flags")? {
        tx.execute_batch(
            "CREATE TABLE lore_replay_flags (
                 session    TEXT NOT NULL,
                 character  TEXT NOT NULL,
                 armed_at   INTEGER NOT NULL,
                 payload    TEXT,
                 PRIMARY KEY (session, character)
             ) STRICT",
        )
        .map_err(|e| StoreError::Migration(e.to_string()))?;
    }

    // ⭐ A turn that was replaced, by /retry or /edit, points at its
    // replacement. The old row stays: a transcript that can be rewritten is
    // not evidence, and a memory's source_excerpt quotes these bodies — so the
    // text the user first typed is still readable, it simply is not what the
    // conversation is made of.
    //
    // `NOT NULL DEFAULT ''` keeps the read side free of NULL checks, which is
    // why `NewTurn` has no such field: a turn nobody replaced is not a case.
    // ⭐ Guarded on the table as well as the column: a v7 database has no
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

    // ⭐ The last user line that nobody answered.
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

/// ⭐ Whether v18's objects are all present, read without taking a write lock.
///
/// ⭐ The connection, not a `Transaction`: this is the check that decides
/// whether to *skip* the write transaction, so it must be answerable while
/// another connection holds the write lock. Asking through a transaction would
/// mean starting one, which is the thing being avoided.
///
/// ⭐ `turns` is checked for the column rather than the table. A v7 database
/// has no `turns` at all and does not need the column, so its absence is not a
/// missing object — and `pragma_table_info` on a table that does not exist
/// returns no rows, which reads the same as "the column is missing". The two
/// cases are told apart by whether the table is there at all.
/// Whether the objects v19 promises are already in place.
///
/// ⭐ The table is checked as well as the column, and for the reason v18's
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

fn v18_objects_present(conn: &Connection) -> Result<bool, StoreError> {
    // ⭐ v19's objects are checked here too, and the name is now a misnomer.
    // The fast path means "everything the current version promises is
    // already here"; a check that only knew about v18 would let a
    // database stamped 19 open without the column v19 added, and the
    // failure would surface as a query against a missing column much
    // later rather than here.
    if !v19_objects_present(conn)? {
        return Ok(false);
    }
    // ⭐ v19's objects are checked here too, and the name is now a misnomer.
    // The fast path says "everything the current version promises is already
    // here"; a check that only knew about v18 would let a database stamped 19
    // open without the column v19 added, and the failure would surface as a
    // query against a missing column much later rather than here.

    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' \
             AND name IN ('lore_replay_flags', 'unanswered_user_turns')",
            [],
            |row| row.get(0),
        )
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;
    if n < 2 {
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
    Ok(col > 0)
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
    // ⭐ There is no `v == SCHEMA_VERSION => Ok(())` short-circuit here, and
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
    // ⭐ The stages are individually guarded and cumulative, so running them on
    // an up-to-date database costs three `pragma` lookups and changes nothing.
    // That is the trade: an open that is marginally slower, or a file that does
    // not open at all.
    match current {
        // ⭐ Read-only fast path, and it is a correctness requirement rather than
        // a speed one.
        //
        // The version being current says nothing about the objects, so this arm
        // cannot simply be "already v18, done" — but it can check that v18's
        // objects are all present, which is a read that takes no write lock.
        //
        // ⭐ Without it, every `open` on an up-to-date database begins a write
        // transaction. Writers contend on it, and a caller that already holds
        // the write lock — `BEGIN IMMEDIATE` from another connection, which is
        // exactly how the SQLite pool serializes writers — deadlocks against
        // its own reader. That surfaced as `database is locked` on open rather
        // than on the write that was blocked in the first place, which points
        // at the wrong line entirely.
        v if v == SCHEMA_VERSION && v18_objects_present(conn)? => Ok(()),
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
                    // ⭐ Not `if inner < 18`. Every earlier stage is skipped when
                    // the database is newer than they are, and that is correct —
                    // they would re-create what is already there. This one is
                    // different: it is guarded per object rather than per
                    // version, so running it on a current database is a handful
                    // of lookups that finds nothing to do.
                    //
                    // ⭐ Skipping it at version 18 is what made the file not open.
                    apply_v18(&tx)?;
                    apply_v19(&tx)?;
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
