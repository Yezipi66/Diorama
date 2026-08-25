#!/usr/bin/env bash
# 三模型对比。判据完全复用 retrieval-lab,不为换模型另造标准。
#
# 顺序是刻意的:自检 -> 校准 -> 才允许跑别的模型。
set -u

SELF="$(cd "$(dirname "$0")" && pwd)"
ROOT="$SELF"
while [ "$ROOT" != "/" ] && [ ! -f "$ROOT/Cargo.toml" ]; do ROOT="$(dirname "$ROOT")"; done
[ -f "$ROOT/Cargo.toml" ] || { echo "FATAL: 请把本包放进仓库里再跑" >&2; exit 1; }

# ⭐ 按「能不能 import」挑解释器,不按路径挑。
#   Debian 上 `python3 -m venv` 可能造出有 bin/python 却没有 pip 的半成品 venv,
#   而依赖其实早就装在系统里了。硬认 venv 路径会白白卡住。
PY=""
for c in "${HAREMCORE_PY:-}" "$ROOT/.venv-emb/bin/python" python3; do
  [ -n "$c" ] || continue
  command -v "$c" >/dev/null 2>&1 || [ -x "$c" ] || continue
  if "$c" -c "import numpy, onnxruntime, tokenizers" >/dev/null 2>&1; then
    PY="$c"; break
  fi
done
if [ -z "$PY" ]; then
  echo "FATAL: 找不到能 import numpy/onnxruntime/tokenizers 的 python。" >&2
  echo "  跑 bash $SELF/00_setup_venv.sh,或用 HAREMCORE_PY=/path/to/python 指定。" >&2
  exit 1
fi
echo "解释器 : $PY"
if "$PY" -c "import torch, transformers" >/dev/null 2>&1; then
  echo "         torch+transformers 在 ==> qwen3 可跑"
else
  echo "         ⚠ 无 torch/transformers ==> qwen3 会被跳过,e5/bge 不受影响"
fi

MODELS="${HAREMCORE_MODELS_DIR:-$ROOT/models}"
LAB="$ROOT/target/retrieval_lab"
OUT="$ROOT/target/model_bench"
SUITE="$LAB/suite_w0_base.json"
RUST="$LAB/runs/run_w0_base.txt"
THREADS="${BENCH_THREADS:-4}"

[ -d "$MODELS" ] || { echo "FATAL: 模型目录不存在: $MODELS" >&2; exit 1; }
if [ ! -f "$SUITE" ] || [ ! -f "$RUST" ]; then
  echo "FATAL: 缺 retrieval-lab 的产物:" >&2
  echo "  $SUITE" >&2
  echo "  $RUST" >&2
  echo "先跑一次 bash retrieval-lab/scripts/run_lab.sh —— 必须用同一份语料," >&2
  echo "否则「换模型」和「换语料」两个变量混在一起,数字没法归因。" >&2
  exit 1
fi

mkdir -p "$OUT"
echo "repo     : $ROOT"
echo "models   : $MODELS"
echo "语料     : $SUITE  (与 retrieval-lab 同一份)"
echo "Rust 真值: $RUST"
echo "线程     : $THREADS"

echo ""
echo "=============================================================="
echo " 1/4  自检 —— 尺子本身有没有坏"
echo "=============================================================="
# ⭐ 自检只查本轮真要用的 backend。
#   e5 永远查 —— 它是校准锚,锚坏了后面全废。
#   ⛔ 这是「少查」不是「放宽」:被跳过的 backend 同时也不会产出数字。
SC_KINDS="e5"
for b in ${BENCH_ONLY:-bge bge-noinstr qwen3}; do
  case " $SC_KINDS " in *" $b "*) ;; *) SC_KINDS="$SC_KINDS $b" ;; esac
done
# shellcheck disable=SC2086
( cd "$SELF" && "$PY" selfcheck.py "$MODELS" $SC_KINDS ) || {
  echo "" >&2; echo "自检没过,停在这里。带着红的 backend 往下跑只会产出可信度为零的表。" >&2
  exit 1; }

echo ""
echo "=============================================================="
echo " 2/4  校准 —— Python 的 e5 必须复现 Rust 的 e5"
echo "=============================================================="
( cd "$SELF" && "$PY" score.py --suite "$SUITE" --backend e5 --models "$MODELS" \
    --out "$OUT/py_e5.txt" --lex-from "$RUST" --threads "$THREADS" ) || exit 1
echo ""
( cd "$SELF" && "$PY" calibrate.py "$RUST" "$OUT/py_e5.txt" ) || {
  echo "" >&2
  echo "⛔ 校准没过。到此为止 —— 再跑 bge/qwen3 只会把我的实现 bug" >&2
  echo "   包装成「模型差异」端给你看。" >&2
  exit 1; }

echo ""
echo "=============================================================="
echo " 3/4  跑其余 backend"
echo "=============================================================="
# ⭐ BENCH_ONLY 可挑 backend 跑。用途:测「延迟跨轮稳不稳」需要重复多轮,
#    而已经出局的大模型每轮要一分多钟,没必要陪跑。
#    留空 = 全跑(默认行为不变)。e5 是校准锚,永远跑,不受此开关影响。
BENCH_REST="${BENCH_ONLY:-bge bge-noinstr qwen3}"
# ⭐ RAN = 本轮真正跑过前向的 backend。e5 永远在里面(校准阶段跑的)。
#   ⛔ 这个名单是延迟表的唯一凭据:target/model_bench 里的 py_*.txt 是**累积**的,
#      上一次跑剩的文件还在。不记名单就会把历史数字当本轮观测重印。
RAN="e5"
for b in $BENCH_REST; do
  [ "$b" = "e5" ] && continue   # e5 已在校准阶段跑过
  echo ""
  echo "--- $b ---"
  if ( cd "$SELF" && "$PY" score.py --suite "$SUITE" --backend "$b" --models "$MODELS" \
        --out "$OUT/py_$b.txt" --lex-from "$RUST" --threads "$THREADS" ); then
    RAN="$RAN $b"
  else
    echo "  ⚠ $b 失败,跳过(其余模型不受影响)"
    # ⛔ 失败的不进 RAN:它的 py_*.txt 可能是上一次的,不能当本轮数字
  fi
done

echo ""
echo "=============================================================="
echo " 4/4  分析 —— 判据与 retrieval-lab 完全相同"
echo "=============================================================="
FILES="$RUST"
for f in "$OUT"/py_*.txt; do [ -f "$f" ] && FILES="$FILES $f"; done
# shellcheck disable=SC2086
( cd "$SELF" && "$PY" lab.py $FILES --suite "$SUITE" )
RC=$?

echo ""
echo "=============================================================="
echo " CPU 延迟(已丢弃冷启动) —— 这台机器没有 GPU,数字就是真实部署形态"
echo "=============================================================="
# ⭐ 加了 p95 列:qwen3 的 5.8 秒尖峰只在 p95 上看得见,而交互式产品里
#   用户记得的是卡住的那一次,不是中位数。
printf "  %-24s %10s %12s %12s %12s %12s\n" \
  backend 加载ms 全库38条ms 单条doc-ms 查询p50-ms 查询p95-ms
STALE=""
for f in "$OUT"/py_*.txt; do
  [ -f "$f" ] || continue
  # py_<name>.txt -> <name>
  bn="${f##*/py_}"; bn="${bn%.txt}"
  # ⛔ 只印本轮真跑过的。目录是累积的,历史文件重印 = 假观测。
  case " $RAN " in
    *" $bn "*) ;;
    *) STALE="$STALE $bn"; continue ;;
  esac
  "$PY" - "$f" <<'PY'
import re, sys, pathlib
t = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8")
lab = re.search(r"SUITE-BEGIN label=(\S+)", t)
m = re.search(r"SUITE-TIME load_ms=(\S+) docs=\S+ docs_ms=(\S+) per_doc_ms=(\S+) "
              r"query_p50_ms=(\S+) query_p95_ms=(\S+)", t)
if lab and m:
    print("  %-24s %10s %12s %12s %12s %12s" % (lab.group(1), m.group(1), m.group(2),
                                                m.group(3), m.group(4), m.group(5)))
PY
done
echo ""
if [ -n "$STALE" ]; then
  echo "  ⛔ 本轮未测(已从上表剔除,不是失败):$STALE"
  echo "     它们的 py_*.txt 还在 $OUT,准确率照常参与分析(准确率是确定性的),"
  echo "     但**延迟不参与** —— 历史数字重印三遍会被聚合器当成「三轮都一样 = 很稳」,"
  echo "     那是假的稳定。要它们的延迟,请去掉 BENCH_ONLY 重跑。"
  echo ""
fi
echo "  ⚠ 以上为**本轮单次**观测。一个数字回答不了「它稳不稳」——"
echo "    要拿去对外引用,请跑多轮后用 collect_env.py 聚合出中位数与极差:"
echo "      for i in 1 2 3; do BENCH_ONLY='bge-noinstr' bash $0 2>&1 | tee /tmp/rb.\$i.log; done"
echo "      $PY $SELF/collect_env.py --repo $ROOT --latency-from /tmp/rb.1.log /tmp/rb.2.log /tmp/rb.3.log"

echo ""
echo "记录: $OUT"
echo "换策略重算不必重跑模型:"
echo "  $PY $SELF/lab.py $OUT/py_*.txt $RUST --suite $SUITE"
[ "$RC" = 0 ] && echo "MODEL-BENCH-DONE"
exit $RC
