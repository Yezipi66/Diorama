#!/usr/bin/env bash
# run_multi.sh -- 多模型台架:同一份 6 臂语料,换 e5 / bge / qwen3 各跑一遍
#
# 回答两个问题:
#   M1 「记成类目锚」这个形状,是跨模型的,还是 e5 的口味?
#   M2 e5 上「选对词」那 +10 点,换个模型还在吗?
# 顺带给出成本/收益:纯 CPU 上多花的时间,换到了多少 hit@1。
#
# 零 Rust 改动、零重新生成语料 —— 直接复用 anchor-syn 已经过防泄漏把关的
# target/retrieval_lab_syn/suite_w*.json。语料不变,只换编码器。
set -u

SELF="$(cd "$(dirname "$0")" && pwd)"
ROOT="$SELF"
while [ "$ROOT" != "/" ] && [ ! -f "$ROOT/Cargo.toml" ]; do ROOT="$(dirname "$ROOT")"; done
if [ ! -f "$ROOT/Cargo.toml" ]; then
  echo "FATAL: no Cargo.toml above $SELF -- 请把本包放进仓库里再跑。" >&2
  exit 1
fi

SUITE_DIR="${ANCHOR_SUITE_DIR:-$ROOT/target/retrieval_lab_syn}"
MODELS_DIR="${ANCHOR_MODELS_DIR:-$ROOT/models}"
MODELS="${ANCHOR_MODELS:-e5,bge,qwen}"

# --- 前置:必须先跑过 anchor-syn ---
MISS=0
for a in w0_base w1_anchor w2_synA w2_synB w3_drift w4_wrong; do
  [ -f "$SUITE_DIR/suite_$a.json" ] || { echo "FATAL: 缺语料 $SUITE_DIR/suite_$a.json" >&2; MISS=1; }
done
if [ "$MISS" -ne 0 ]; then
  echo "" >&2
  echo "本台架**不生成语料**,复用 anchor-syn 的产物(那 6 份是过了防泄漏双判据的)。" >&2
  echo "请先跑:  bash scripts/bench/anchor-syn/run_syn.sh" >&2
  exit 1
fi
[ -d "$MODELS_DIR" ] || { echo "FATAL: 模型根目录不存在: $MODELS_DIR" >&2; exit 1; }

# --- python:必须有 numpy;onnxruntime/torch 缺哪个就少跑哪个模型(会明说) ---
PY="${ANCHOR_PY:-}"
if [ -z "$PY" ]; then
  if [ -x "$ROOT/.venv-emb/bin/python" ]; then PY="$ROOT/.venv-emb/bin/python"
  else PY="$(command -v python3)"; fi
fi
[ -n "$PY" ] || { echo "FATAL: 找不到 python3" >&2; exit 1; }
"$PY" -c "import numpy" 2>/dev/null || { echo "FATAL: $PY 里没有 numpy" >&2; exit 1; }

echo "repo root  : $ROOT"
echo "python     : $PY"
echo "models     : $MODELS_DIR  ($MODELS)"
echo "suites     : $SUITE_DIR   (复用 anchor-syn 产物,不重新生成)"
echo ""
"$PY" - <<'PYEOF'
import importlib, sys
for m, why in (("onnxruntime", "e5 / bge 需要它"), ("torch", "qwen3(safetensors)需要它"),
               ("transformers", "qwen3 需要它"), ("tokenizers", "e5 / bge 需要它")):
    try:
        mod = importlib.import_module(m)
        v = getattr(mod, "__version__", "?")
        print("  ✅ %-14s %s" % (m, v))
    except Exception:
        print("  ⚠  %-14s 缺失 -> %s,该模型会被跳过(并会明说)" % (m, why))
PYEOF

echo ""
echo "=== 0/2 自检:守卫突变验红 ==="
# ⛔ 先证明这套判读/池化闸/校准闸本身有牙齿,再拿它去给多模型结论背书。
#    池化写错是这类实验里最典型的「全绿但全错」—— 表看着正常,数字全错。
"$PY" "$SELF/mutate_multi.py" || { echo "FATAL: 突变验红没过 -- 不能拿它背书" >&2; exit 1; }

echo ""
echo "=== 1/2 跑 ==="
"$PY" "$SELF/run_multi.py" \
  --suite-dir "$SUITE_DIR" \
  --model-root "$MODELS_DIR" \
  --models "$MODELS" \
  2>&1 | tee "$SUITE_DIR/multi_report.txt"
RC="${PIPESTATUS[0]}"

echo ""
echo "报告   : $SUITE_DIR/multi_report.txt"
echo "机读    : $SUITE_DIR/multi_results.json"
if [ "$RC" -ne 0 ]; then
  echo "MULTI-FAILED rc=$RC" >&2
  exit "$RC"
fi
echo "MULTI-OK"
