#!/usr/bin/env bash
# B6c2f seven gates. NO PIPES inside a gate: `| tee | tail` always succeeds and
# swallows cargo's real exit code (2026-08-23 lesson). Evidence is written by a
# separate, dedicated run at the end.
set -uo pipefail

ROOT="$(git rev-parse --show-toplevel 2>/dev/null || true)"
if [ -z "$ROOT" ] || [ ! -d "$ROOT/crates/haremcore_retrieval" ]; then
  d="$PWD"
  while [ "$d" != "/" ]; do
    if [ -d "$d/crates/haremcore_retrieval" ]; then ROOT="$d"; break; fi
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
gate GATE4b-clippy-onnx cargo clippy -p haremcore_retrieval --features semantic-onnx --all-targets -- -D warnings
gate GATE5-test         cargo test --workspace
gate GATE6-no-run       cargo test -p haremcore_retrieval --features semantic-onnx --no-run

echo
echo "SEVEN-GATES-OK"

# --- evidence: one dedicated run, no pipe in the gate path -------------------
OUT="docs/Hermes/Notes/evidence_b6c2f_gates_2026-08-24.txt"
mkdir -p "$(dirname "$OUT")"
cargo test --workspace >"$OUT" 2>&1
EV_RC=$?
echo "evidence written: $OUT (rc=$EV_RC)"

P=0; F=0
while read -r _ _ _ p _ f _; do
  P=$((P+p)); F=$((F+f))
done < <(grep -h '^test result' "$OUT")
echo "workspace default gate: $P passed / $F failed"

if [ "$EV_RC" -eq 0 ] && [ "$F" -eq 0 ] && [ "$P" -eq 382 ]; then
  echo "DEFAULT-GATE-OK (382 / 0)"
else
  echo "DEFAULT-GATE-CHECK: expected 382 passed / 0 failed, got $P / $F (rc=$EV_RC)"
  echo "  -> 382 is the criterion that proves the b6c2d guard file is really on disk."
  echo "  -> paste this line back if it differs."
fi
