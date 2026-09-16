//! Active Head read-port parity (B6c1 §4): the in-memory reference and the
//! SQLite store must expose behavior-equivalent authoritative reads —
//! scope-bound, Active-only, deterministic `(seq asc, memory asc)` order, and
//! the complete set (no ceiling).

use dio_core::memory::{
    ActiveMemoryHead, ActiveMemoryHeadSource, CharacterMemoryRepository, CharacterMemoryScope,
    ForceWrite, ForceWriteIdempotencyKey, InMemoryCharacterMemoryRepository, MemoryContent,
    WriteAuthority,
};
use dio_core::session::{CharacterId, SessionId};
use dio_store::SqliteCharacterMemoryRepository;

fn scope(session: &str, character: &str) -> CharacterMemoryScope {
    CharacterMemoryScope::new(SessionId::new(session), CharacterId::new(character))
}

fn seed(
    repo: &mut dyn CharacterMemoryRepository,
    target: CharacterMemoryScope,
    key: &str,
    body: &str,
) {
    let fw = ForceWrite::new(
        target,
        MemoryContent::new(body, 1),
        WriteAuthority::ExplicitIntentConfirmed,
        Vec::new(),
    );
    repo.force_write(fw, ForceWriteIdempotencyKey::new(key))
        .expect("force write");
}

/// Bodies in returned order — the observable projection of the read order.
fn bodies(heads: &[ActiveMemoryHead]) -> Vec<String> {
    heads.iter().map(|h| h.content.body.clone()).collect()
}

fn seq_sorted_ascending(heads: &[ActiveMemoryHead]) -> bool {
    heads.windows(2).all(|w| w[0].seq <= w[1].seq)
}

/// Run one seeding scenario against a fresh in-memory and a fresh SQLite repo,
/// then read heads for `read_scope` from both and compare.
fn both_reads(
    seed_fn: impl Fn(&mut dyn CharacterMemoryRepository),
    read_scope: &CharacterMemoryScope,
) -> (Vec<ActiveMemoryHead>, Vec<ActiveMemoryHead>) {
    let mut mem = InMemoryCharacterMemoryRepository::new();
    seed_fn(&mut mem);
    let mem_heads = mem.active_memory_heads_for(read_scope).expect("mem read");

    let dir = tempfile::tempdir().unwrap();
    let mut sql = SqliteCharacterMemoryRepository::open(dir.path().join("s.db")).unwrap();
    seed_fn(&mut sql);
    let sql_heads = sql.active_memory_heads_for(read_scope).expect("sql read");

    (mem_heads, sql_heads)
}

#[test]
fn empty_scope_reads_no_heads_on_both() {
    let (m, s) = both_reads(|_repo| {}, &scope("s1", "char_00000101"));
    assert!(m.is_empty());
    assert!(s.is_empty());
}

#[test]
fn active_heads_parity_scope_bound_and_ordered() {
    let target = scope("s1", "char_00000101");
    let other = scope("s1", "char_00000102");
    let (m, s) = both_reads(
        move |repo| {
            seed(repo, target.clone(), "k1", "他喜欢喝茶");
            seed(repo, target.clone(), "k2", "她在森林里迷路了");
            seed(repo, target.clone(), "k3", "苹果是红色的");
            // Different character in same session: must be excluded.
            seed(repo, other.clone(), "k4", "无关记忆");
        },
        &scope("s1", "char_00000101"),
    );

    // Complete set, scope-bound (3, not 4), and identical between backends.
    assert_eq!(m.len(), 3);
    assert_eq!(bodies(&m), bodies(&s));
    assert!(seq_sorted_ascending(&m));
    assert!(seq_sorted_ascending(&s));
    // Every read head belongs to the requested scope.
    assert!(m.iter().all(|h| h.scope == scope("s1", "char_00000101")));
    assert!(s.iter().all(|h| h.scope == scope("s1", "char_00000101")));
}

#[test]
fn cross_session_isolation_parity() {
    let a = scope("s1", "char_00000101");
    let b = scope("s2", "char_00000101");
    let (m, s) = both_reads(
        move |repo| {
            seed(repo, a.clone(), "k1", "会话一的记忆");
            seed(repo, b.clone(), "k2", "会话二的记忆");
        },
        &scope("s2", "char_00000101"),
    );
    assert_eq!(bodies(&m), vec!["会话二的记忆".to_string()]);
    assert_eq!(bodies(&m), bodies(&s));
}
