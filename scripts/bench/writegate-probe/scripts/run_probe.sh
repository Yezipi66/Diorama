#!/usr/bin/env bash
# Write-gate hypothesis probe -- 4 real-model runs, one memory changed.
#
# Touches NO tracked file. Variants and transcripts live under
# target/writegate_probe/, which Rust's default .gitignore already excludes.
# Re-runnable: the output directory is recreated each time.
set -euo pipefail

# --- locate repo root from this script's location ---------------------------
SELF="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$SELF"
while [ "$ROOT" != "/" ] && [ ! -f "$ROOT/Cargo.toml" ]; do
  ROOT="$(dirname "$ROOT")"
done
if [ ! -f "$ROOT/Cargo.toml" ]; then
  echo "FATAL: no Cargo.toml above $SELF -- run this from inside the repo." >&2
  exit 1
fi
cd "$ROOT"
echo "repo root  : $ROOT"

SUITE_SRC="$ROOT/docs/Hermes/Notes/retrieval_baseline_suite.json"
if [ ! -f "$SUITE_SRC" ]; then
  echo "FATAL: suite JSON not found at $SUITE_SRC" >&2
  exit 1
fi

# --- required model environment ---------------------------------------------
MISSING=0
if [ -z "${HAREMCORE_E5_SMALL_MODEL_DIR:-}" ]; then
  echo "FATAL: HAREMCORE_E5_SMALL_MODEL_DIR is not set" >&2
  MISSING=1
fi
if [ -z "${HAREMCORE_ONNXRUNTIME_DYLIB:-}" ]; then
  echo "FATAL: HAREMCORE_ONNXRUNTIME_DYLIB is not set" >&2
  MISSING=1
fi
# Set-but-wrong is the dangerous case: the real-model test SKIPs silently and
# the stub backend produces plausible-looking garbage. Check the paths RESOLVE.
if [ -n "${HAREMCORE_E5_SMALL_MODEL_DIR:-}" ] && [ ! -d "$HAREMCORE_E5_SMALL_MODEL_DIR" ]; then
  echo "FATAL: HAREMCORE_E5_SMALL_MODEL_DIR is not a directory:" >&2
  echo "         $HAREMCORE_E5_SMALL_MODEL_DIR" >&2
  case "$HAREMCORE_E5_SMALL_MODEL_DIR" in
    /path/to/*) echo "       ^ that is the placeholder from the README, not a real path." >&2 ;;
  esac
  MISSING=1
fi
if [ -n "${HAREMCORE_ONNXRUNTIME_DYLIB:-}" ] && [ ! -r "$HAREMCORE_ONNXRUNTIME_DYLIB" ]; then
  echo "FATAL: HAREMCORE_ONNXRUNTIME_DYLIB is not a readable file:" >&2
  echo "         $HAREMCORE_ONNXRUNTIME_DYLIB" >&2
  MISSING=1
fi
if [ "$MISSING" -ne 0 ]; then
  echo "" >&2
  echo "Both must point at paths that EXIST. Find yours:" >&2
  echo '  grep -rn E5_SMALL_MODEL_DIR --include=*.sh --include=*.txt --include=*.md . | head' >&2
  echo '  ls /usr/lib/x86_64-linux-gnu/libonnxruntime.so*' >&2
  echo "" >&2
  echo "Without a REAL model the suite SKIPs and only the stub (hash) backend" >&2
  echo "runs. Its numbers look normal and mean nothing. Refusing to proceed." >&2
  exit 1
fi
echo "model dir  : $HAREMCORE_E5_SMALL_MODEL_DIR"
echo "ort dylib  : $HAREMCORE_ONNXRUNTIME_DYLIB"

# --- scratch area (gitignored) ----------------------------------------------
OUT="$ROOT/target/writegate_probe"
rm -rf "$OUT"
mkdir -p "$OUT"
echo "scratch    : $OUT"
echo ""

# --- generate the 4 variants ------------------------------------------------
echo "=== generating variants ==="
python3 "$SELF/make_variants.py" "$SUITE_SRC" "$OUT"
echo ""

# --- confirm the tracked suite is untouched ---------------------------------
if command -v git >/dev/null 2>&1; then
  if ! git diff --quiet -- "$SUITE_SRC"; then
    echo "FATAL: the tracked suite JSON was modified -- aborting." >&2
    exit 1
  fi
  echo "guard ok   : tracked suite JSON unmodified"
fi
echo ""

# --- warm the build once so the first run is not timed differently ----------
echo "=== warming build (this is the slow part) ==="
cargo test -p haremcore_retrieval --features semantic-onnx --test suite_eval --no-run
echo ""

# --- one run per variant ----------------------------------------------------
for V in v0_control v1_bracket v2_natural v3_doc2query; do
  echo "=== run: $V ==="
  HAREMCORE_EVAL_SUITE_JSON="$OUT/suite_$V.json" \
    cargo test -p haremcore_retrieval --features semantic-onnx \
    --test suite_eval -- --nocapture \
    > "$OUT/run_$V.txt" 2>&1 || true

  if grep -q "SKIP suite real-model eval" "$OUT/run_$V.txt"; then
    echo "  !! real-model test SKIPPED -- see $OUT/run_$V.txt" >&2
  fi
  BEGINS="$(grep -c 'SUITE-BEGIN' "$OUT/run_$V.txt" || true)"
  echo "  SUITE-BEGIN count = $BEGINS (expect 2: stub + real)"
  grep 'SUITE-END' "$OUT/run_$V.txt" || echo "  (no SUITE-END)"
done
echo ""

# --- analyze ----------------------------------------------------------------
echo "=== analysis ==="
python3 "$SELF/analyze.py" "$OUT"
echo ""
echo "transcripts kept in: $OUT"
echo "WRITEGATE-PROBE-DONE"
