#!/usr/bin/env bash
# run_syn.sh -- 锚词同义敏感度实验：6 份语料,各跑一次真模型,离线出表
#
# 回答的问题：类目锚的 +23.4 点,是**靠含义**拿到的,还是靠我恰好挑中的那几个字?
#   答案决定写入闸门的形状 —— 要不要维护一张封闭的类目词表。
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

OUT="$ROOT/target/retrieval_lab_syn"      # Rust 默认 gitignore,不污染 git status

# --- env:必须存在,且路径必须真的 resolve ---
# ⛔ 这段不是形式主义:没有真模型时 suite 会静默 SKIP,只剩 stub(哈希假向量),
#    而 stub 的数字看着完全正常 —— 会出一整套自洽但毫无意义的表。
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
  echo "路径必须真实存在。拒绝在 stub 上出结论。" >&2
  exit 1
fi

echo "repo root  : $ROOT"
echo "model dir  : $HAREMCORE_E5_SMALL_MODEL_DIR"
echo "scratch    : $OUT"
mkdir -p "$OUT/runs"

echo ""
echo "=== 1/4 守卫自检(突变验红) ==="
# ⛔ 先证明防泄漏守卫本身有牙齿,再拿它去给语料背书。
python3 "$SELF/mutate_guard.py" "$SUITE_SRC" || { echo "FATAL: 守卫突变验红没过 -- 不能拿它背书" >&2; exit 1; }

echo ""
echo "=== 2/4 生成 6 份语料(双判据把关) ==="
python3 "$SELF/make_synvariants.py" "$SUITE_SRC" "$OUT" || { echo "FATAL: 语料生成失败" >&2; exit 1; }

if command -v git >/dev/null && git -C "$ROOT" rev-parse --git-dir >/dev/null 2>&1; then
  if ! git -C "$ROOT" diff --quiet -- "$SUITE_SRC"; then
    echo "FATAL: 仓库里那份 suite JSON 被改动了 -- 中止" >&2; exit 1
  fi
  echo "guard ok   : 仓库内 suite JSON 未被改动"
fi

echo ""
echo "=== 3/4 预热编译 ==="
( cd "$ROOT" && cargo test -p haremcore_retrieval --features semantic-onnx --test suite_eval --no-run 2>&1 | tail -3 )

VARIANTS="w0_base w1_anchor w2_synA w2_synB w3_drift w4_wrong"
BAD=0
for v in $VARIANTS; do
  echo ""
  echo "=== run: $v ==="
  [ -f "$OUT/suite_$v.json" ] || { echo "  !! 缺 suite_$v.json"; BAD=1; continue; }
  ( cd "$ROOT" && HAREMCORE_EVAL_SUITE_JSON="$OUT/suite_$v.json" \
      cargo test -p haremcore_retrieval --features semantic-onnx --test suite_eval \
      -- --nocapture ) > "$OUT/runs/run_$v.txt" 2>&1
  n=$(grep -c "SUITE-BEGIN" "$OUT/runs/run_$v.txt" || true)
  echo "  SUITE-BEGIN count = $n (必须是 2:stub + real)"
  [ "$n" = 2 ] || BAD=1
  grep "SUITE-END" "$OUT/runs/run_$v.txt" || { echo "  !! 没有 SUITE-END"; BAD=1; }
done

if [ "$BAD" -ne 0 ]; then
  echo "" >&2
  echo "FATAL: 有变体没跑出完整两轮(stub + real) -- 表不可信,中止。" >&2
  echo "       看 $OUT/runs/run_*.txt 末尾。" >&2
  exit 1
fi

echo ""
echo "=== 4/4 离线分析 ==="
python3 "$SELF/lab.py" "$OUT"/runs/run_*.txt --suite "$OUT/suite_w0_base.json"
RC=$?

echo ""
echo "=== 判读(规则在跑之前就定死,由代码执行,不由人看表) ==="
python3 "$SELF/verdict.py" "$OUT/runs" --suite "$OUT/suite_w0_base.json"
VRC=$?
[ "$VRC" = 0 ] || RC=$VRC

cat <<'EOF'

──────────────────────────────────────────────────────────────────────
怎么读这张表(判读规则在跑之前就定死了,不许事后挑)
──────────────────────────────────────────────────────────────────────
  先看 w4_wrong ⛔ 它是证伪臂:锚故意挂错类目。
     w4 若**不**明显低于 w1  =>  说明模型根本没在读锚的含义,
                                 +23.4 另有来源  =>  整个结论作废,回去重查。
     只有 w4 掉下来了,下面几行才有意义。

  再看 w2_synA / w2_synB 相对 w1_anchor:
     差 < 3 点   =>  锚不挑词,**开放生成即可**,不必维护封闭类目词表。
     明显更低    =>  **必须封闭词表**,且词表本身要评测过才能用。

  w3_drift(逐条随机选词)低于 w2  =>  跨记忆用词不一致有害。
     ⚠ 但排序是逐条算 cosine(semantic/mod.rs:106),理论上不该发生。
       真发生了,先怀疑我对管道的理解有错,别急着下结论。

  ⚠ 防泄漏口径:w2A/w2B/w3 是靠**放松后**的判据(SELF)放行的,
     v1 严格判据会拒绝它们。放行的每一处都只撞**别人**的题面
     (让该记忆在不该出现的题上冒头 = 害不是利)。
     处数记在 leakguard.json,出报告时必须一并写上。
──────────────────────────────────────────────────────────────────────
EOF

echo "记录保存在: $OUT/runs"
echo "换策略重算不必重跑模型:"
echo "  python3 $SELF/lab.py $OUT/runs/run_*.txt --suite $OUT/suite_w0_base.json"
[ "$RC" = 0 ] && echo "SYN-LAB-DONE"
exit $RC
