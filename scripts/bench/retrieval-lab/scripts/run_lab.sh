#!/usr/bin/env bash
# run_lab.sh -- 生成三份语料、各跑一次真模型、离线出全部策略表
#
# 零 Rust 改动:语料路径本来就是运行期 env (suite_eval.rs:53 SUITE_ENV)。
set -u

SELF="$(cd "$(dirname "$0")" && pwd)"
ROOT="$SELF"
while [ "$ROOT" != "/" ] && [ ! -f "$ROOT/Cargo.toml" ]; do ROOT="$(dirname "$ROOT")"; done
if [ ! -f "$ROOT/Cargo.toml" ]; then
  echo "FATAL: no Cargo.toml above $SELF -- 请把本包放进仓库里再跑。" >&2
  exit 1
fi

SUITE_SRC="$ROOT/docs/Hermes/Notes/retrieval_baseline_suite.json"
[ -f "$SUITE_SRC" ] || { echo "FATAL: 找不到 $SUITE_SRC" >&2; exit 1; }

OUT="$ROOT/target/retrieval_lab"          # Rust 默认 gitignore,不污染 git status

# --- env:必须存在,且路径必须真的 resolve ---
MISS=0
[ -z "${HAREMCORE_E5_SMALL_MODEL_DIR:-}" ] && { echo "FATAL: HAREMCORE_E5_SMALL_MODEL_DIR 未设" >&2; MISS=1; }
[ -z "${HAREMCORE_ONNXRUNTIME_DYLIB:-}" ]  && { echo "FATAL: HAREMCORE_ONNXRUNTIME_DYLIB 未设" >&2; MISS=1; }
if [ -n "${HAREMCORE_E5_SMALL_MODEL_DIR:-}" ] && [ ! -d "$HAREMCORE_E5_SMALL_MODEL_DIR" ]; then
  echo "FATAL: 模型目录不存在: $HAREMCORE_E5_SMALL_MODEL_DIR" >&2
  case "$HAREMCORE_E5_SMALL_MODEL_DIR" in /path/to/*) echo "       ^ 这是 README 里的占位符" >&2;; esac
  MISS=1
fi
if [ -n "${HAREMCORE_ONNXRUNTIME_DYLIB:-}" ] && [ ! -r "$HAREMCORE_ONNXRUNTIME_DYLIB" ]; then
  echo "FATAL: dylib 不可读: $HAREMCORE_ONNXRUNTIME_DYLIB" >&2; MISS=1
fi
if [ "$MISS" -ne 0 ]; then
  echo "" >&2
  echo "路径必须真实存在。没有真模型时 suite 会静默 SKIP,只剩 stub(哈希假向量)," >&2
  echo "而 stub 的数字看着完全正常。拒绝继续。" >&2
  exit 1
fi

echo "repo root  : $ROOT"
echo "model dir  : $HAREMCORE_E5_SMALL_MODEL_DIR"
echo "scratch    : $OUT"
mkdir -p "$OUT/runs"

echo ""
echo "=== 1/3 生成语料(含防泄漏把关) ==="
python3 "$SELF/make_suite.py" "$SUITE_SRC" "$OUT" || { echo "FATAL: 语料生成失败" >&2; exit 1; }

if command -v git >/dev/null && git -C "$ROOT" rev-parse --git-dir >/dev/null 2>&1; then
  if ! git -C "$ROOT" diff --quiet -- "$SUITE_SRC"; then
    echo "FATAL: 仓库里那份 suite JSON 被改动了 -- 中止" >&2; exit 1
  fi
  echo "guard ok   : 仓库内 suite JSON 未被改动"
fi

echo ""
echo "=== 2/3 预热编译 ==="
( cd "$ROOT" && cargo test -p haremcore_retrieval --features semantic-onnx --test suite_eval --no-run 2>&1 | tail -3 )

for v in w0_base w1_anchor w1_anchor_p; do
  echo ""
  echo "=== run: $v ==="
  ( cd "$ROOT" && HAREMCORE_EVAL_SUITE_JSON="$OUT/suite_$v.json" \
      cargo test -p haremcore_retrieval --features semantic-onnx --test suite_eval \
      -- --nocapture ) > "$OUT/runs/run_$v.txt" 2>&1
  n=$(grep -c "SUITE-BEGIN" "$OUT/runs/run_$v.txt" || true)
  echo "  SUITE-BEGIN count = $n (必须是 2:stub + real)"
  grep "SUITE-END" "$OUT/runs/run_$v.txt" || echo "  !! 没有 SUITE-END"
done

echo ""
echo "=== 3/3 离线分析 ==="
python3 "$SELF/lab.py" "$OUT"/runs/run_*.txt --suite "$OUT/suite_w0_base.json"
RC=$?

echo ""
echo "记录保存在: $OUT/runs"
echo "想换策略重算不必重跑模型,直接改 lab.py 再跑:"
echo "  python3 $SELF/lab.py $OUT/runs/run_*.txt --suite $OUT/suite_w0_base.json"
[ "$RC" = 0 ] && echo "RETRIEVAL-LAB-DONE"
exit $RC
