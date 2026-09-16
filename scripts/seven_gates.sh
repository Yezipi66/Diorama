#!/usr/bin/env bash
# B6c2f seven gates. NO PIPES inside a gate: `| tee | tail` always succeeds and
# swallows cargo's real exit code (2026-08-23 lesson). Evidence is written by a
# separate, dedicated run at the end.
set -uo pipefail

ROOT="$(git rev-parse --show-toplevel 2>/dev/null || true)"
if [ -z "$ROOT" ] || [ ! -d "$ROOT/crates/dio_retrieval" ]; then
  d="$PWD"
  while [ "$d" != "/" ]; do
    if [ -d "$d/crates/dio_retrieval" ]; then ROOT="$d"; break; fi
    d="$(dirname "$d")"
  done
fi
[ -n "${ROOT:-}" ] || { echo "ABORT: cannot locate repo root"; exit 1; }
cd "$ROOT"

gate() {
  local name="$1"; shift
  echo "=== $name ==="
  "$@"
  local rc=$?
  if [ $rc -ne 0 ]; then
    echo "$name FAILED (rc=$rc)"
    echo
    echo "SEVEN-GATES-FAILED at $name"
    exit $rc
  fi
  echo "$name OK"
}

gate GATE1-fmt          cargo fmt --all -- --check
gate GATE2-check        cargo check --workspace
gate GATE3-build        cargo build --workspace
gate GATE4-clippy       cargo clippy --workspace --all-targets -- -D warnings
gate GATE4b-clippy-onnx cargo clippy -p dio_retrieval --features semantic-onnx --all-targets -- -D warnings
gate GATE5-test         cargo test --workspace
gate GATE6-no-run       cargo test -p dio_retrieval --features semantic-onnx --no-run

# ⚠ Until this was added, `llm-http` was compiled by NOTHING here. Both
# `backend/http.rs` and `backend/http_chat.rs` could stop compiling outright and
# every gate above would still pass, because the only build that reaches them is
# one nobody ran. `semantic-onnx` has had a gate since it was written; this
# feature never did.
#
# These RUN rather than merely build. The decode path is where provider quirks
# live -- an empty answer that is really a reasoning trace, a content field that
# is not a string -- and all of it is pure, so it needs no socket to exercise.
gate GATE6b-http-llm    cargo test -p dio_llm --features llm-http
gate GATE6c-http-app    cargo clippy -p dio_app --features llm-http --all-targets -- -D warnings

# ⚠ Same argument again, for the same reason, one feature later. `rich-input`
# is off by default -- nothing above compiles a line of `rich_input.rs` -- so
# without this gate the terminal reader could stop compiling and every reading
# above would stay green. That is exactly the hole `llm-http` sat in until
# GATE6b existed.
#
# This is a clippy gate rather than a test gate on purpose: what it guards is a
# file that takes over a tty, and there is no tty in a gate run. Everything
# about the loop that a test *can* reach is reached from the default build,
# through `LineSource`, which is the whole reason the trait is there.
gate GATE6d-rich-input  cargo clippy -p dio_cli --features rich-input --all-targets -- -D warnings

# --- GATE6e: the schema may only ever grow ----------------------------------
#
# ⚠ What this guards is not a compile error and not a failing test: it is a
# database on somebody's disk with a year of conversation in it. Every gate
# above runs against a database this script just created, so a migration that
# destroys existing rows passes all of them and is discovered only by the one
# person who cannot get their data back.
#
# Two mechanical claims, both cheap:
#
#   (a) No destructive DDL anywhere in schema.rs. `DROP TABLE`, `DROP COLUMN`
#       and `ALTER TABLE ... RENAME` are the three ways a migration eats data.
#       Adding a table or an index is not on the list, which is the point --
#       additive migrations are the only kind this store is allowed to have.
#
#   (b) `SCHEMA_VERSION` and the migration steps agree. The failure this
#       catches is bumping the constant without writing the `if inner < N`
#       arm (older databases silently claim to be current and are missing a
#       table), or writing the arm without bumping the constant (the migration
#       runs on every open, for ever). Both are silent; both are one line.
echo "=== GATE6e-schema-additive ==="
SCHEMA_RS="crates/dio_store/src/sqlite/schema.rs"
G6E_RC=0
if grep -nE '(DROP TABLE|DROP COLUMN|RENAME TO)' "$SCHEMA_RS"; then
  echo "GATE6e-schema-additive FAILED: destructive DDL in $SCHEMA_RS"
  G6E_RC=1
fi
SV=$(sed -n 's/.*SCHEMA_VERSION: i64 = \([0-9]*\).*/\1/p' "$SCHEMA_RS")
HIGHEST=$(sed -n 's/.*const SCHEMA_V\([0-9]*\).*/\1/p' "$SCHEMA_RS" | sort -n | tail -1)
if [ "$SV" != "$HIGHEST" ]; then
  echo "GATE6e-schema-additive FAILED: SCHEMA_VERSION=$SV but highest SCHEMA_V is $HIGHEST"
  G6E_RC=1
fi
N=2
while [ "$N" -le "$SV" ]; do
  if ! grep -q "inner < $N" "$SCHEMA_RS"; then
    echo "GATE6e-schema-additive FAILED: no 'inner < $N' migration step for v$N"
    echo "  -> a database at v$((N-1)) would open, report itself current, and be"
    echo "     missing whatever v$N added."
    G6E_RC=1
  fi
  N=$((N+1))
done
if [ "$G6E_RC" -ne 0 ]; then
  echo
  echo "SEVEN-GATES-FAILED at GATE6e-schema-additive"
  exit 1
fi
echo "GATE6e-schema-additive OK (v$SV, $((SV-1)) migration step(s), no destructive DDL)"
echo

# --- evidence: one dedicated run, no pipe in the gate path -------------------
#
# NOTE: this run, and the DEFAULT-GATE criterion below it, are part of the gate.
# `SEVEN-GATES-OK` is printed at the very bottom, after they have had their say.
# It used to be printed here, above them -- which meant the criterion was
# arguing with a conclusion that had already been announced, and could not
# change it. On 2026-08-28 it was observed printing
#   DEFAULT-GATE-CHECK: expected 551 passed / 0 failed, got 607 / 0 (rc=0)
# immediately after SEVEN-GATES-OK, and verify_all.sh reported VERIFY-OK.
# Under target/ because it is a build artifact, not a document: this run
# overwrites it wholesale every time. It used to be a TRACKED file in
# docs/Hermes/Notes/, which made a passing gate leave the tree dirty, and the
# date in its name had long since stopped describing what was inside it.
OUT="target/gates/evidence.txt"
mkdir -p "$(dirname "$OUT")"
cargo test --workspace >"$OUT" 2>&1
EV_RC=$?
echo "evidence written: $OUT (rc=$EV_RC)"

P=0; F=0
while read -r _ _ _ p _ f _; do
  P=$((P+p)); F=$((F+f))
done < <(grep -h '^test result' "$OUT")
echo "workspace default gate: $P passed / $F failed"

# --- DEFAULT-GATE: the default test run is not allowed to quietly shrink -----
#
# Two criteria, because the single old one could not tell them apart.
#
# (a) A FLOOR, not an equality. `-eq 551` had to be hand-synced after every
#     commit that added a test, so it drifted, and a drifted equality reports
#     "I do not know" in exactly the same words it would use for "tests have
#     gone missing". A floor is never tripped by adding tests and is always
#     tripped by losing them, so it only speaks when something is wrong.
#
# (b) The guard tests BY NAME. The count was only ever a proxy for "is
#     crates/dio_retrieval/tests/evaluation_real.rs still on disk", and a poor
#     one: that file moves the total by 3, while an ordinary commit moves it by
#     dozens. Ask the question directly instead.
#
#     ⚠ These three SKIP-and-pass in the default build (no `semantic-onnx`, no
#     model directory). Their presence is all this criterion checks and all it
#     claims. Proof that the real model actually ran is an `EVIDENCE` line, and
#     it does not live in this gate -- see the header of evaluation_real.rs.
TEST_FLOOR=886
GUARD_TESTS="
stub_eval_runs_proposed_baseline_structurally
real_model_eval_e5_small_or_skip
real_backend_fingerprint_matches_independent_recomputation
"

DG_RC=0

if [ "$EV_RC" -ne 0 ] || [ "$F" -ne 0 ]; then
  echo "DEFAULT-GATE-FAILED: evidence run rc=$EV_RC, $F test(s) failed"
  DG_RC=1
fi

if [ "$P" -lt "$TEST_FLOOR" ]; then
  echo "DEFAULT-GATE-FAILED: $P passed, floor is $TEST_FLOOR -- tests went MISSING."
  echo "  -> if you deleted tests on purpose, lower TEST_FLOOR in this script in"
  echo "     the SAME commit, and say in the message which tests and why."
  DG_RC=1
fi

for t in $GUARD_TESTS; do
  if ! grep -q "^test $t " "$OUT"; then
    echo "DEFAULT-GATE-FAILED: guard test '$t' did not run."
    echo "  -> crates/dio_retrieval/tests/evaluation_real.rs is gone, renamed, or"
    echo "     no longer compiled into the default build."
    DG_RC=1
  fi
done

if [ "$DG_RC" -ne 0 ]; then
  echo
  echo "SEVEN-GATES-FAILED at DEFAULT-GATE"
  exit 1
fi

echo "DEFAULT-GATE-OK ($P passed >= floor $TEST_FLOOR / $F failed / 3 of 3 guard tests present)"

echo
echo "SEVEN-GATES-OK"
