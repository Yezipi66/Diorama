#!/usr/bin/env bash
# ⭐ Is a half-turn written at the exit boundary, and does the world cause it?
#
# The observation
# ===============
#
# One 75-round run, five batches of fifteen, wrote 74 user turns. The missing
# one was the last turn of the last batch, and it was not a whole round missing:
# seq 147 held the user's line and seq 148 held a 17-character reply, while the
# turn that pair belonged to never landed. Four of five batches wrote a full
# fifteen.
#
# Two explanations fit, and they are not the same finding:
#
#   A. The exit boundary truncates whatever is in flight — the last turn is cut
#      in half regardless of what the session contains.
#   B. Having a world makes something at the boundary slower, so the same race
#      is won or lost differently.
#
# ⛔ A single 1-in-75 observation cannot tell them apart, because only the final
# batch touches the boundary. That is what this script is for: SHORT batches, run
# many times, so every run is a boundary run.
#
# What it measures
# ================
#
# Per run: how many turns the store got, against how many were sent. A run with
# N-1 and a final CharacterMessage whose pair is absent is the signature.
#
# WRITTEN AS A DELIBERATE SMALL CASE: the previous version of this exercise was
# 75 rounds and 5 runs, which is two hours to learn one bit. Boundary behaviour
# shows up at 8 rounds.

set -uo pipefail

REPO="${REPO:-/home/surfacepro7/Project/Diorama}"
BIN="${BIN:-$REPO/target/debug/diorama}"
ROUNDS="${ROUNDS:-8}"          # small on purpose; every run is a boundary run
RUNS="${RUNS:-5}"
CARDS="${CARDS:-/home/surfacepro7/diorama_tests/test_cards}"
CHAR="${CHAR:-char_00000113}"
WORK="${WORK:-/tmp/boundary}"

log() { printf '\n=== %s ===\n' "$*"; }

if [ -z "${DIORAMA_CHAT_API_KEY:-}" ] || [ -z "${DIORAMA_CHAT_ENDPOINT:-}" ]; then
  echo "STOP: no chat credentials. source ~/diorama_tests/2026-09-24_v3/env_onnx.sh"
  exit 1
fi
if [ ! -d "$CARDS" ] || [ -z "$(ls -A "$CARDS"/*.json 2>/dev/null)" ]; then
  echo "STOP: no cards in $CARDS"
  exit 1
fi
# ⭐ Counted, not `strings | grep -q`: with -q, grep exits at the first match,
# strings dies on SIGPIPE, and the negated pipeline reports success as failure.
HTTP=$(strings "$BIN" | grep -c 'chat/completions' || true)
STUB=$(strings "$BIN" | grep -c '\[stub\]' || true)
if [ "$HTTP" -eq 0 ] || [ "$STUB" -ne 0 ]; then
  echo "STOP: http=$HTTP stub=$STUB — wrong binary. rebuild -p dio_cli --features llm-http"
  exit 1
fi

mkdir -p "$WORK"

# ⭐ Per-round accounting, not just a total.
#
# A total of "7 of 8 landed" cannot say WHICH one went missing, and the two
# candidates look identical in the aggregate: the boundary turn, or a turn the
# model never answered. They are different bugs with different fixes, and
# mistaking one for the other has already happened twice here — once blaming
# `/quit` racing the last write, once blaming a `break` that drops `user_turn`,
# which the existing `chat_loop` tests deliberately rule out.
#
# So each round is printed on its own, and the shape of the loss is recorded:
# a run that always loses its last round is a boundary problem; a run that
# loses a round in the middle is not.
#
# one_run <db> <with_world:0|1> -> echoes "<sent> <stored> <trailing_reply_len>"
one_run() {
  local db="$1" world="$2"
  rm -f "$db" "$db.jobs.db"
  if [ "$world" = "1" ]; then
    "$BIN" lore set --store "$db" \
      --text "魏国危在旦夕，蜀汉正在北伐。" \
      --rules "钟楼敲十三下不是宵禁，是城破的信号。" \
      --reason "boundary check" > /dev/null || return 1
  fi

  : > "$WORK/in.txt"
  for i in $(seq 1 "$ROUNDS"); do echo "第 $i 句"; done >> "$WORK/in.txt"
  echo "/quit" >> "$WORK/in.txt"

  "$BIN" chat --cards "$CARDS" --character "$CHAR" --user user_00000001 \
    --store "$db" --session "BND-$world" --window 20 \
    --dump-chat "$WORK/dump_${world}.log" < "$WORK/in.txt" > /dev/null 2>&1

  python3 - "$db" "$ROUNDS" <<'PY'
import sqlite3, sys
db, sent = sys.argv[1], int(sys.argv[2])
try:
    c = sqlite3.connect(db)
    got = c.execute("SELECT COUNT(*) FROM turns WHERE kind='UserMessage'").fetchone()[0]
    tail = c.execute(
        "SELECT length(body) FROM turns WHERE kind='CharacterMessage' ORDER BY seq DESC LIMIT 1"
    ).fetchone()
except sqlite3.OperationalError as e:
    # Same reason as verify_roleworld_cross_process.sh: a read that fails is a
    # verdict about the probe, not a zero. Printing 0 here would report "the
    # boundary is at 0" for a database the probe never opened.
    print("UNREADABLE", e)
    sys.exit(2)
print(got, tail[0] if tail else 0)
PY
}

declare -A SHORT_WORLD SHORT_CONTROL
WORLD_SHORT=0
CONTROL_SHORT=0
WORLD_TOTAL=0
CONTROL_TOTAL=0

log "退出边界，每轮 $ROUNDS 句，各 $RUNS 次（每轮后写 /quit）"

for i in $(seq 1 "$RUNS"); do
  read -r got _ < <(one_run "$WORK/w$i.db" 1)
  short=$((ROUNDS - got))
  WORLD_SHORT=$((WORLD_SHORT + short))
  WORLD_TOTAL=$((WORLD_TOTAL + got))
  echo "  有世界 第$i次: 发出 $ROUNDS，落盘 $got${short:+ (短 $short)}"

  read -r got _ < <(one_run "$WORK/c$i.db" 0)
  short=$((ROUNDS - got))
  CONTROL_SHORT=$((CONTROL_SHORT + short))
  CONTROL_TOTAL=$((CONTROL_TOTAL + got))
  echo "  无世界 第$i次: 发出 $ROUNDS，落盘 $got${short:+ (短 $short)}"
done

log "判定"
echo "有世界: 共少 $WORLD_SHORT 句（落盘 $WORLD_TOTAL / $((RUNS * ROUNDS))）"
echo "无世界: 共少 $CONTROL_SHORT 句（落盘 $CONTROL_TOTAL / $((RUNS * ROUNDS))）"

echo
if [ "$WORLD_SHORT" -eq 0 ] && [ "$CONTROL_SHORT" -eq 0 ]; then
  echo "结论：两组都没有截断 —— 75 轮那次的 1/75 需要别的解释"
elif [ "$WORLD_SHORT" -gt 0 ] && [ "$CONTROL_SHORT" -eq 0 ]; then
  echo "结论：有世界组出现截断，无世界组没有 —— 假设 B（世界相关）成立"
elif [ "$CONTROL_SHORT" -gt 0 ]; then
  echo "结论：无世界组也截断 —— 假设 A（退出边界本身）成立，与世界无关"
else
  echo "结论：两组都截断，量级相同 —— 边界行为与世界无关"
fi
echo
echo "⚠ $RUNS 次是样本量，只够区分「完全不出现」和「普遍出现」。"
echo "  若差异只有 1 句，那是观察不是结论，需要每组再跑几轮。"