#!/usr/bin/env bash
# Full verification chain for Diorama, ordered cheapest-and-most-diagnostic first.
#
# Layer 1  freeze_crosscheck.py  -- an INDEPENDENT re-derivation of every frozen
#                                   digest. Answers "is the encoding right?"
# Layer 2  docs/draft probes     -- the older independent ports (codec + SQL).
# Layer 3  cargo test --workspace-- answers "does the code agree with its pins?"
# Layer 4  scripts/seven_gates.sh-- the project's own release gate.
#
# Layer 3 alone is NOT enough: a test suite only ever proves the implementation
# agrees with constants that came out of that same implementation. Layer 1 is
# what makes a green run mean something.
#
# Usage:  bash verify_all.sh            (from the repo root)
#         bash verify_all.sh --quick    (skip layer 4)

set -uo pipefail

cd "$(git rev-parse --show-toplevel)" || exit 1

QUICK=0
[ "${1:-}" = "--quick" ] && QUICK=1

# Remember what git thinks now, so the report below can tell a real edit from
# something a gate left behind.
DIRTY_BEFORE="$(git status --porcelain | sort)"

RESULTS=()
run() {
  local name="$1"; shift
  echo
  echo "=============================================================="
  echo "  $name"
  echo "=============================================================="
  if "$@"; then
    RESULTS+=("PASS  $name")
    return 0
  else
    RESULTS+=("FAIL  $name  (rc=$?)")
    return 1
  fi
}

# ---- layer 1 -------------------------------------------------------------
if [ -f scripts/freeze_crosscheck.py ]; then
  CROSS=scripts/freeze_crosscheck.py
elif [ -f freeze_crosscheck.py ]; then
  CROSS=freeze_crosscheck.py
else
  CROSS=""
fi

if [ -n "$CROSS" ]; then
  run "layer 1: cross-implementation freeze check" python3 "$CROSS" .
  CROSS_RC=$?
else
  echo "!! freeze_crosscheck.py not found -- layer 1 skipped"
  RESULTS+=("SKIP  layer 1: freeze_crosscheck.py not found")
  CROSS_RC=0
fi

# A layer-1 failure means the encoding itself is in question. Everything below
# would still go green against wrong constants, so stop and say why.
if [ "$CROSS_RC" -ne 0 ]; then
  echo
  echo "STOPPING: the independent port disagrees with the pinned constants."
  echo "cargo test would still pass here -- it only checks the code against its"
  echo "own pins. Resolve which side is wrong before re-pinning anything."
  printf '%s\n' "${RESULTS[@]}"
  exit 1
fi

# ---- layer 2 -------------------------------------------------------------
for probe in docs/draft/slice2c_probe_codec.py docs/draft/slice2b_sql_probe_v2.py; do
  [ -f "$probe" ] && run "layer 2: $(basename "$probe")" python3 "$probe"
done

# ---- layer 3 -------------------------------------------------------------
run "layer 3: cargo test --workspace" cargo test --workspace

# ---- layer 4 -------------------------------------------------------------
if [ "$QUICK" -eq 0 ] && [ -f scripts/seven_gates.sh ]; then
  run "layer 4: seven_gates.sh" bash scripts/seven_gates.sh
fi

# ---- report --------------------------------------------------------------
echo
echo "=============================================================="
printf '%s\n' "${RESULTS[@]}"
echo "=============================================================="

DIRTY_AFTER="$(git status --porcelain | sort)"
if [ "$DIRTY_BEFORE" != "$DIRTY_AFTER" ]; then
  echo
  echo "!! the working tree changed during verification:"
  diff <(printf '%s\n' "$DIRTY_BEFORE") <(printf '%s\n' "$DIRTY_AFTER") | sed 's/^/   /'
fi

if printf '%s\n' "${RESULTS[@]}" | grep -q '^FAIL'; then
  echo
  echo "VERIFY-FAILED"
  exit 1
fi
echo
echo "VERIFY-OK"
