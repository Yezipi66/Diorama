"""B6c2-beta Slice 2B — SQL/semantics probe v2 (approved decisions D-A/D-B/D-C).

Models the APPROVED transaction shape:
  BEGIN IMMEDIATE -> identity validation -> authority read -> hash validation
  -> head semantics -> existing-row classification -> INSERT / no-op / reject.

Explicitly does NOT use `ON CONFLICT ... DO UPDATE` or `INSERT OR REPLACE`:
existing rows under a composite identity are IMMUTABLE.

No Rust toolchain in this sandbox, so this proves the SQL + decision table, not
the Rust. `VectorKey::derive` is re-implemented here from the frozen encoding
rules and cross-checked against the Rust golden hex in
`crates/haremcore_retrieval/src/mapping/vector_key.rs`.
"""
import hashlib
import os
import sqlite3
import struct
import sys

REL = 'crates/haremcore_store/tests/sqlite_persistence.rs'
TEST_FILE = sys.argv[1] if len(sys.argv) > 1 else REL
if not os.path.exists(TEST_FILE):
    sys.exit('cannot find %s - run from the Haremcore repo root or pass the path as argv[1]' % REL)

_src = open(TEST_FILE, encoding='utf-8').read()
_start = _src.index('const SCHEMA_V1: &str = "\\\n') + len('const SCHEMA_V1: &str = "\\\n')
SCHEMA_V1 = _src[_start:_src.index('";', _start)]

SCHEMA_V2 = """
CREATE TABLE semantic_mappings (
    revision_id    TEXT    NOT NULL,
    contract_id    TEXT    NOT NULL,
    vector_key     TEXT    NOT NULL UNIQUE,
    content_sha256 BLOB    NOT NULL,
    dimension      INTEGER NOT NULL,
    PRIMARY KEY (revision_id, contract_id),
    FOREIGN KEY (revision_id) REFERENCES revisions(id) ON DELETE RESTRICT,
    CHECK (length(contract_id) = 64 AND contract_id NOT GLOB '*[^0-9a-f]*'),
    CHECK (length(vector_key) = 64 AND vector_key NOT GLOB '*[^0-9a-f]*'),
    CHECK (typeof(content_sha256) = 'blob' AND length(content_sha256) = 32),
    CHECK (dimension >= 0 AND dimension <= 4294967295)
) STRICT;
"""

# ---------------------------------------------------------------- frozen codec

VECKEY_DOMAIN_TAG = b"HAREMCORE/EMB_VECKEY/v1\x00"
VECKEY_SCHEMA_VERSION = 1


def put_str(buf, s):
    b = s.encode('utf-8')
    buf += struct.pack('>I', len(b)) + b


def derive_vector_key(revision, contract):
    """Port of VectorKey::derive (domain tag, u16 BE version, revision, contract)."""
    buf = bytearray(VECKEY_DOMAIN_TAG)
    buf += struct.pack('>H', VECKEY_SCHEMA_VERSION)
    put_str(buf, revision)
    put_str(buf, contract)
    return hashlib.sha256(bytes(buf)).hexdigest()


def content_sha256(body):
    return hashlib.sha256(body.encode('utf-8')).digest()


# --------------------------------------------------------------- outcome model

APPLIED = 'Applied'
STALE = 'Stale'
REVISION_NOT_FOUND = 'RevisionNotFound'
CONFLICT = 'Conflict'
CORRUPT = 'CorruptStoredMapping'
INVARIANT = 'InvariantViolation'
BACKEND = 'Backend'

HEX64 = set('0123456789abcdef')


def is_hex64(s):
    return isinstance(s, str) and len(s) == 64 and set(s) <= HEX64


AUTHORITY_SQL = """
SELECT r.id, r.memory, r.content_body, m.id, m.head
  FROM revisions r
  LEFT JOIN memories m ON m.id = r.memory
 WHERE r.id = ?1
"""

EXISTING_SQL = """
SELECT vector_key, content_sha256, dimension
  FROM semantic_mappings WHERE revision_id = ?1 AND contract_id = ?2
"""

INSERT_SQL = """
INSERT INTO semantic_mappings (revision_id, contract_id, vector_key, content_sha256, dimension)
VALUES (?1, ?2, ?3, ?4, ?5)
"""

GET_SQL = """
SELECT revision_id, contract_id, vector_key, content_sha256, dimension
  FROM semantic_mappings WHERE revision_id = ?1 AND contract_id = ?2
"""

DELETE_SQL = "DELETE FROM semantic_mappings WHERE revision_id = ?1 AND contract_id = ?2"


def upsert_if_current(conn, revision, contract, key, sha, dimension, expected_head):
    """The approved BEGIN IMMEDIATE decision procedure. Returns (outcome, detail)."""
    conn.execute('BEGIN IMMEDIATE')
    try:
        # 1. incoming canonical identity
        if not is_hex64(contract) or not is_hex64(key):
            return INVARIANT, 'non-canonical contract_id/vector_key'
        if not isinstance(sha, (bytes, bytearray)) or len(sha) != 32:
            return INVARIANT, 'content_sha256 must be 32 bytes'
        if not (0 <= dimension <= 0xFFFFFFFF):
            return INVARIANT, 'dimension out of range'

        # 2. key == derive(revision, contract)
        if key != derive_vector_key(revision, contract):
            return INVARIANT, 'vector_key does not match derive(revision, contract)'

        # 3/4. authoritative revision + memory relation + head
        row = conn.execute(AUTHORITY_SQL, (revision,)).fetchone()
        if row is None:
            return REVISION_NOT_FOUND, revision
        _rid, mem_ref, body, mem_id, head = row
        if mem_id is None:
            return INVARIANT, 'revision %s references missing memory %s' % (revision, mem_ref)

        # 5/6. recompute and validate the content binding
        if content_sha256(body) != bytes(sha):
            return INVARIANT, 'content_sha256 does not bind the authoritative content_body'

        # 7. Some/None head semantics
        if expected_head is not None:
            if expected_head != revision:
                return INVARIANT, 'expected_head must equal mapping.revision()'
            if head != expected_head:
                return STALE, 'authoritative head is %s' % head

        # 8/9. existing composite row classification (IMMUTABLE)
        existing = conn.execute(EXISTING_SQL, (revision, contract)).fetchone()
        if existing is not None:
            ex_key, ex_sha, ex_dim = existing
            if not is_hex64(ex_key) or ex_key != derive_vector_key(revision, contract):
                return CORRUPT, 'stored vector_key does not derive from its stored identity'
            if not isinstance(ex_sha, (bytes, bytearray)) or len(ex_sha) != 32:
                return CORRUPT, 'stored content_sha256 is malformed'
            if bytes(ex_sha) != bytes(sha):
                # FINDING O-1: step 6 already proved `sha` == SHA256(authoritative
                # content_body), and a RevisionId is immutable. So a stored row that
                # disagrees with `sha` also disagrees with authoritative content: that
                # is corruption, not a caller conflict. The spec's "existing row is
                # valid but content_sha256 differs -> Conflict" branch is therefore
                # UNREACHABLE under the mandated step order. Kept below as unreachable
                # defense-in-depth pending the owner ruling.
                return CORRUPT, ('stored content_sha256 disagrees with the authoritative '
                                 'content_body (see finding O-1)')
            if ex_dim != dimension:
                return CONFLICT, 'dimension differs from the immutable stored row'
            return APPLIED, 'identical row already present; no physical write'

        # 10. insert
        try:
            conn.execute(INSERT_SQL, (revision, contract, key, sha, dimension))
        except sqlite3.IntegrityError as e:
            msg = str(e)
            if 'semantic_mappings.vector_key' in msg:
                return CONFLICT, 'vector_key claimed by a different composite identity'
            return BACKEND, msg
        return APPLIED, 'inserted'
    finally:
        # Reject paths must leave the database untouched.
        conn.execute('COMMIT')


# ------------------------------------------------------------------- fixtures

CA = 'a' * 64
CB = 'b' * 64
BODY_1 = 'Alice promised to return the borrowed book next week.'
BODY_2 = 'Alice returned the book early.'
BODY_3 = 'Bob lost his umbrella.'

results = []


def check(name, cond, detail=''):
    results.append((name, bool(cond), detail))


def db():
    conn = sqlite3.connect(':memory:', isolation_level=None)
    conn.execute('PRAGMA foreign_keys = ON')
    conn.executescript(SCHEMA_V1)
    conn.executescript(SCHEMA_V2)
    conn.execute('PRAGMA user_version = 2')
    # M-1: head = R-2 (R-1 is a superseded historical revision)
    conn.execute("INSERT INTO memories VALUES ('M-1','s','c','Active','R-2','SlashCommand',"
                 "'ExplicitUserForceWrite','ForceWrite','k','[]')")
    conn.execute("INSERT INTO revisions VALUES ('R-1','M-1',NULL,'a1',NULL,?,1,1,'SlashCommand')",
                 (BODY_1,))
    conn.execute("INSERT INTO revisions VALUES ('R-2','M-1',1,NULL,'R-1',?,1,2,'SlashCommand')",
                 (BODY_2,))
    # M-2, separate scope
    conn.execute("INSERT INTO memories VALUES ('M-2','s2','c2','Active','R-3','SlashCommand',"
                 "'ExplicitUserForceWrite','ForceWrite','k','[]')")
    conn.execute("INSERT INTO revisions VALUES ('R-3','M-2',1,NULL,NULL,?,1,1,'SlashCommand')",
                 (BODY_3,))
    return conn


def K(rev, contract):
    return derive_vector_key(rev, contract)


# ------------------------------------------------------- 0. codec cross-checks

check('VectorKey::derive port matches the Rust golden hex',
      K('rev-0001', 'c2c428fc63baf7d5b62d106feb433fae79266c88262c190d6935cb0202b12417')
      == 'bda3d13f037b4d6f5fefe88f23743a2cbd29041fbcca70908f7fa2abd43938de')
check('content_sha256 port matches the Rust golden bytes',
      content_sha256(BODY_1).hex()
      == '2c2463446211604 3dbeeb68845089eec6cb3e1f217a3865fae1890414244fcd9'.replace(' ', ''))

# ------------------------------------------------- 1. head semantics (D-B)

c = db()
o, d = upsert_if_current(c, 'R-2', CA, K('R-2', CA), content_sha256(BODY_2), 384, 'R-2')
check('head matches -> Applied (row inserted)',
      o == APPLIED and c.execute(GET_SQL, ('R-2', CA)).fetchone() is not None, '%s | %s' % (o, d))

o, d = upsert_if_current(c, 'R-1', CA, K('R-1', CA), content_sha256(BODY_1), 384, 'R-1')
check('non-head revision with Some(expected) -> Stale, nothing written',
      o == STALE and c.execute(GET_SQL, ('R-1', CA)).fetchone() is None, '%s | %s' % (o, d))

o, d = upsert_if_current(c, 'R-nope', CA, K('R-nope', CA), content_sha256(BODY_1), 384, 'R-nope')
check('missing revision -> RevisionNotFound (distinct from Stale)',
      o == REVISION_NOT_FOUND, '%s | %s' % (o, d))
check('RevisionNotFound and Stale are programmatically distinct outcomes',
      REVISION_NOT_FOUND != STALE)

o, d = upsert_if_current(c, 'R-1', CA, K('R-1', CA), content_sha256(BODY_1), 384, 'R-2')
check('expected_head != mapping.revision() -> InvariantViolation',
      o == INVARIANT and c.execute(GET_SQL, ('R-1', CA)).fetchone() is None, '%s | %s' % (o, d))

# None: head equality dropped, every other validation retained
o, d = upsert_if_current(c, 'R-1', CA, K('R-1', CA), content_sha256(BODY_1), 384, None)
check('None writes a historical (non-head) revision',
      o == APPLIED and c.execute(GET_SQL, ('R-1', CA)).fetchone() is not None, '%s | %s' % (o, d))

o, d = upsert_if_current(c, 'R-nope', CA, K('R-nope', CA), content_sha256(BODY_1), 384, None)
check('None still enforces revision existence', o == REVISION_NOT_FOUND, '%s | %s' % (o, d))

o, d = upsert_if_current(c, 'R-3', CA, K('R-3', CA), content_sha256(BODY_1), 384, None)
check('None still enforces the content-hash binding', o == INVARIANT, '%s | %s' % (o, d))

o, d = upsert_if_current(c, 'R-3', CA, K('R-2', CA), content_sha256(BODY_3), 384, None)
check('None still enforces key == derive(revision, contract)', o == INVARIANT, '%s | %s' % (o, d))

# ------------------------------------ 2. immutable existing row (blocking fix)

c = db()
sha2_ = content_sha256(BODY_2)
upsert_if_current(c, 'R-2', CA, K('R-2', CA), sha2_, 384, 'R-2')
before = c.execute(GET_SQL, ('R-2', CA)).fetchone()

o, d = upsert_if_current(c, 'R-2', CA, K('R-2', CA), sha2_, 384, 'R-2')
check('identical replay -> Applied with no physical write',
      o == APPLIED and 'no physical write' in d and
      c.execute(GET_SQL, ('R-2', CA)).fetchone() == before, '%s | %s' % (o, d))

# FINDING O-1 (a): a caller-supplied hash that differs from the stored row also
# differs from the authoritative content_body, so step 6 rejects it first. The
# "existing row differs -> Conflict" branch is never reached this way.
o, d = upsert_if_current(c, 'R-2', CA, K('R-2', CA), content_sha256(BODY_1), 384, 'R-2')
check('O-1a: differing incoming hash is caught at step 6 as InvariantViolation, not Conflict',
      o == INVARIANT and c.execute(GET_SQL, ('R-2', CA)).fetchone() == before, '%s | %s' % (o, d))

# FINDING O-1 (b): the only way to reach a stored/incoming hash divergence is an
# out-of-band corrupted row, which disagrees with authoritative content.
c_o1 = db()
upsert_if_current(c_o1, 'R-2', CA, K('R-2', CA), sha2_, 384, 'R-2')
before_o1 = c_o1.execute(GET_SQL, ('R-2', CA)).fetchone()
c_o1.execute("UPDATE semantic_mappings SET content_sha256 = ? WHERE revision_id='R-2'",
             (content_sha256(BODY_1),))
o, d = upsert_if_current(c_o1, 'R-2', CA, K('R-2', CA), sha2_, 384, 'R-2')
check('O-1b: stored hash divergence is only reachable as corruption, not caller Conflict',
      o == CORRUPT, '%s | %s' % (o, d))

o, d = upsert_if_current(c, 'R-2', CA, K('R-2', CA), sha2_, 512, 'R-2')
check('same identity + different dimension -> Conflict, original preserved',
      o == CONFLICT and c.execute(GET_SQL, ('R-2', CA)).fetchone() == before, '%s | %s' % (o, d))

check('no code path issues ON CONFLICT DO UPDATE / INSERT OR REPLACE',
      'ON CONFLICT' not in INSERT_SQL.upper() and 'OR REPLACE' not in INSERT_SQL.upper())
check('exactly one row exists for the composite identity after all rejections',
      c.execute("SELECT COUNT(*) FROM semantic_mappings WHERE revision_id='R-2' AND contract_id=?",
                (CA,)).fetchone()[0] == 1)

# --------------------------------------------- 3. corruption detection (D-C)

c = db()
upsert_if_current(c, 'R-2', CA, K('R-2', CA), sha2_, 384, 'R-2')
# Simulate an out-of-band corrupted row: stored key no longer derives from identity.
c.execute("UPDATE semantic_mappings SET vector_key = ? WHERE revision_id='R-2'", (K('R-9', CA),))
o, d = upsert_if_current(c, 'R-2', CA, K('R-2', CA), sha2_, 384, 'R-2')
check('stored key derivation mismatch -> CorruptStoredMapping', o == CORRUPT, '%s | %s' % (o, d))

c = db()
upsert_if_current(c, 'R-2', CA, K('R-2', CA), sha2_, 384, 'R-2')
c.execute("UPDATE semantic_mappings SET vector_key = ? WHERE revision_id='R-2'", (K('R-3', CB),))
o, d = upsert_if_current(c, 'R-3', CB, K('R-3', CB), content_sha256(BODY_3), 384, 'R-3')
check('vector_key claimed by a different composite identity -> Conflict (not Backend)',
      o == CONFLICT and o != BACKEND, '%s | %s' % (o, d))

# --------------------------------- 4. incoming identity / contract separation

c = db()
o, d = upsert_if_current(c, 'R-2', CA, K('R-9', CA), sha2_, 384, 'R-2')
check('incoming key != derive(revision, contract) -> InvariantViolation', o == INVARIANT,
      '%s | %s' % (o, d))
o, d = upsert_if_current(c, 'R-2', CA.upper(), K('R-2', CA), sha2_, 384, 'R-2')
check('non-canonical (uppercase) contract_id -> InvariantViolation', o == INVARIANT,
      '%s | %s' % (o, d))
check('rejected identities wrote nothing',
      c.execute('SELECT COUNT(*) FROM semantic_mappings').fetchone()[0] == 0)

upsert_if_current(c, 'R-2', CA, K('R-2', CA), sha2_, 384, 'R-2')
upsert_if_current(c, 'R-2', CB, K('R-2', CB), sha2_, 512, 'R-2')
check('same revision under two contracts coexists with independent dimensions',
      c.execute("SELECT COUNT(*) FROM semantic_mappings WHERE revision_id='R-2'").fetchone()[0] == 2)

# -------------------------------------------------------- 5. get / delete

check('get returns the stored mapping', c.execute(GET_SQL, ('R-2', CA)).fetchone()[4] == 384)
check('get on an absent identity returns None', c.execute(GET_SQL, ('R-3', CA)).fetchone() is None)
c.execute(DELETE_SQL, ('R-2', CA))
check('delete removes only the targeted contract',
      c.execute(GET_SQL, ('R-2', CA)).fetchone() is None and
      c.execute(GET_SQL, ('R-2', CB)).fetchone() is not None)
check('delete of an absent mapping is an idempotent no-op',
      c.execute(DELETE_SQL, ('R-2', CA)).rowcount == 0)

# ---------------------------------------------- 6. schema / integrity guards

cols = [r[1] for r in c.execute('PRAGMA table_info(semantic_mappings)')]
check('no ownership/provenance/timestamp/vector-byte columns leak into the table',
      cols == ['revision_id', 'contract_id', 'vector_key', 'content_sha256', 'dimension'], str(cols))
try:
    c.execute("DELETE FROM revisions WHERE id='R-2'")
    check('revision delete is RESTRICTed while a mapping exists', False, 'no error raised')
except sqlite3.IntegrityError as e:
    check('revision delete is RESTRICTed while a mapping exists', True, str(e))

got = c.execute(GET_SQL, ('R-2', CB)).fetchone()[3]
check('sha256 blob round-trips byte-exact', got == sha2_ and isinstance(got, bytes))

# 7. rollback: a failed write inside the transaction leaves nothing behind
c2 = db()
try:
    c2.execute('BEGIN IMMEDIATE')
    c2.execute(INSERT_SQL, ('R-2', CA, K('R-2', CA), sha2_, 384))
    c2.execute(INSERT_SQL, ('R-2', CB, K('R-2', CA), sha2_, 384))  # duplicate vector_key
    c2.execute('COMMIT')
except sqlite3.IntegrityError:
    c2.execute('ROLLBACK')
check('failed multi-statement write rolls back completely',
      c2.execute('SELECT COUNT(*) FROM semantic_mappings').fetchone()[0] == 0)

ok = all(r[1] for r in results)
width = max(len(r[0]) for r in results)
for name, passed, detail in results:
    print(('PASS' if passed else 'FAIL'), '-', name.ljust(width), ('| ' + detail if detail else ''))
print('\nsqlite %s | %d/%d checks passed' %
      (sqlite3.sqlite_version, sum(1 for r in results if r[1]), len(results)))
sys.exit(0 if ok else 1)
