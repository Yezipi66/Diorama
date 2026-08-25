#!/usr/bin/env bash
# 建一个独立 venv 装嵌入模型依赖。跑一次就够。
# torch 走 CPU-only 源(约 200MB,别拉 CUDA 那个 2GB 的包)。
set -eu

SELF="$(cd "$(dirname "$0")" && pwd)"
ROOT="$SELF"
while [ "$ROOT" != "/" ] && [ ! -f "$ROOT/Cargo.toml" ]; do ROOT="$(dirname "$ROOT")"; done
[ -f "$ROOT/Cargo.toml" ] || { echo "FATAL: 请把本包放进仓库里再跑" >&2; exit 1; }

VENV="$ROOT/.venv-emb"
echo "venv: $VENV"

if [ ! -x "$VENV/bin/python" ]; then
  python3 -m venv "$VENV" || true
fi

# ⛔ Debian 的坑:缺 python3-venv 时 `python3 -m venv` 会造出一个
#    **有 bin/python 但没有 pip** 的半成品,而且不一定返回非零。
#    所以不能只看目录在不在,要看 pip 到底能不能跑。
if ! "$VENV/bin/python" -m pip --version >/dev/null 2>&1; then
  echo "⚠ venv 里没有 pip,试着补 ensurepip ..."
  "$VENV/bin/python" -m ensurepip --upgrade >/dev/null 2>&1 || true
fi

if ! "$VENV/bin/python" -m pip --version >/dev/null 2>&1; then
  echo ""
  echo "⛔ 这个 venv 装不了包(缺 pip/ensurepip)。修法二选一:"
  echo "     sudo apt install python3-venv python3-pip   # 然后 rm -rf $VENV 重跑本脚本"
  echo "   或者干脆不用 venv —— 你系统里可能本来就有这些包。先验一下:"
  echo "     python3 -c 'import numpy, onnxruntime, tokenizers, torch, transformers; print(\"ALL OK\")'"
  echo "   有的话直接跑 run_bench.sh 即可,它会自己挑一个能 import 的解释器。"
  echo ""
  echo "现状:"
  python3 - <<'PY'
import importlib
for m in ("numpy", "onnxruntime", "tokenizers", "torch", "transformers"):
    try:
        mod = importlib.import_module(m)
        print("  system python3: %-14s %s" % (m, getattr(mod, "__version__", "?")))
    except Exception:
        print("  system python3: %-14s MISSING" % m)
PY
  exit 1
fi

PIP="$VENV/bin/python -m pip"
$PIP install --upgrade pip -q

echo ""
echo "=== 轻量依赖(e5 / bge 只需要这些) ==="
$PIP install -q numpy onnxruntime tokenizers

echo ""
echo "=== torch CPU-only + transformers(只有 qwen3 需要,约 200MB) ==="
echo "不想装 qwen3 就 Ctrl-C,e5/bge 已经可用。"
$PIP install -q --index-url https://download.pytorch.org/whl/cpu torch
$PIP install -q transformers safetensors

echo ""
"$VENV/bin/python" - <<'PY'
import importlib
for m in ("numpy", "onnxruntime", "tokenizers", "torch", "transformers"):
    try:
        mod = importlib.import_module(m)
        print("  %-14s %s" % (m, getattr(mod, "__version__", "?")))
    except Exception as e:
        print("  %-14s MISSING (%s)" % (m, e))
PY
echo ""
echo "VENV-OK  $VENV"
echo "下一步: bash model-bench/scripts/run_bench.sh"
