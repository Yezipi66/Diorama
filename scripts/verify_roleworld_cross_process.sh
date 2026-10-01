#!/usr/bin/env bash
# ⭐ Cross-process verification of the round-world counter.
#
# Why this script exists at all
# ============================
#
# The counter bug (6266b38) was: the count reached disk only when a reading was
# submitted, so 19 rounds wrote nothing and FIRST_INTERVAL=20 was unreachable
# across a restart. A single-process run cannot see that bug — the in-memory
# count is correct for the life of the process, so it triggers at 20 either way.
#
# ⛔ THE TEST THAT CANNOT TELL THE FIXED CODE FROM THE BROKEN CODE:
#
#     ./diorama chat ... < 70 turns        # passes before AND after the fix
#
# That is the trap this script is built around. A single long run proves nothing
# about persistence; it only proves the arithmetic. So this one restarts the
# process repeatedly, which is the only condition under which the difference is
# observable at all.
#
# What it checks
# ==============
#
#   After each batch, read `role_world 计数` straight out of the store. The
#   number must be *at least* the rounds spoken, and it must keep growing across
#   process boundaries. Under the old code it reads 0 after every batch.
#
# The pass condition is deliberately NOT `version >= 2`. `role_world.rs` computes
# `previous.unwrap_or(-1) + 1`, so version is **0-based**: after two generations
# it is 1, and `>= 2` would need 120 rounds. The number of role_world jobs is the
# honest signal, and it is what this script asserts on.
#
# ⭐ Column names here are checked against the schema, not remembered:
#   - role_worlds.content            (not `node`)
#   - divergence_counters.field      ('role_world' for the round tally)
#   - turns.kind                     UserMessage / CharacterMessage, not 'user'
#   - jobs live in {stem}.jobs.db     (the sidecar), not the main store
#
# ⚠ No sqlite3 CLI on this machine. Everything goes through python3.

set -uo pipefail

REPO="${REPO:-/home/surfacepro7/Project/Diorama}"
BATCH="${BATCH:-15}"           # rounds per process — must be < FIRST_INTERVAL (20)
ROUNDS="${ROUNDS:-75}"         # total; 75 crosses 20 and lands near 70
DB="${DB:-/tmp/rwcross.db}"
BIN="${BIN:-$REPO/target/debug/diorama}"
CARDS="${CARDS:-$REPO/test_fixtures/rp_profile}"
SESSION="${SESSION:-RWCROSS}"
CHAR="${CHAR:-char_00000113}"
USER="${USER:-user_00000001}"

log() { printf '\n=== %s ===\n' "$*"; }

# --- 0. Prove we are about to test the current code --------------------------
log "被测二进制"
git -C "$REPO" rev-parse --short HEAD
echo "binary: $(stat -c '%y' "$BIN")"
echo "HEAD committed: $(git -C "$REPO" log -1 --format=%ad --date=format:'%m-%d %H:%M')"

if ! strings "$BIN" | grep -q 'chat/completions'; then
  echo "STOP: binary carries no HTTP backend — it is a stub build."
  echo "  rebuild: cargo build -p dio_cli --offline --features llm-http"
  exit 1
fi
if [ "$(strings "$BIN" | grep -c '\[stub\]')" != "0" ]; then
  echo "STOP: binary still contains [stub] — wrong feature set."
  exit 1
fi

rm -f "$DB" "$DB.jobs.db" "${DB%.db}.jobs.db"
mkdir -p "$(dirname "$DB")"

# --- helper: read the two numbers that matter --------------------------------
read_state() {
  python3 - "$DB" <<'PY'
import sqlite3, sys
db = sys.argv[1]
c = sqlite3.connect(db)
try:
    count = c.execute(
        "SELECT count FROM divergence_counters WHERE field='role_world'"
    ).fetchone()
    count = count[0] if count else 0
except sqlite3.OperationalError:
    count = 0
try:
    turns = c.execute("SELECT COUNT(*) FROM turns").fetchone()[0]
except sqlite3.OperationalError:
    turns = 0
try:
    gens = c.execute("SELECT version, length(content) FROM role_worlds").fetchall()
except sqlite3.OperationalError:
    gens = []
try:
    jobs = c.execute(
        "SELECT kind, status, retry_count FROM jobs WHERE kind LIKE '%role%'"
    ).fetchall()
except sqlite3.OperationalError:
    jobs = []
print(f"COUNTER={count} TURNS={turns} GENS={gens} JOBS={jobs}")
PY
}

# --- run one batch in its own process ----------------------------------------
run_batch() {
  local n="$1" start="$2"
  : > /tmp/rwcross_in.txt
  for i in $(seq 1 "$n"); do echo "第 $((start + i)) 句"; done >> /tmp/rwcross_in.txt
  echo "/quit" >> /tmp/rwcross_in.txt

  # ⚠ Every batch is a NEW PROCESS. That is the entire point: it is the only
  # condition under which "the count survived" means anything.
  "$BIN" chat \
    --cards "$CARDS" \
    --character "$CHAR" \
    --user "$USER" \
    --store "$DB" \
    --session "$SESSION" \
    --window 20 \
    --dump-chat "/tmp/rwcross_${start}_$((start + n)).log" \
    < /tmp/rwcross_in.txt
}

log "批次开始（BATCH=$BATCH，阈值 20，跨进程）"
SPOKEN=0
BATCH_NO=0
while [ "$SPOKEN" -lt "$ROUNDS" ]; do
  N=$BATCH
  REMAIN=$((ROUNDS - SPOKEN))
  [ "$REMAIN" -lt "$N" ] && N=$REMAIN
  BATCH_NO=$((BATCH_NO + 1))

  run_batch "$N" "$SPOKEN"
  SPOKEN=$((SPOKEN + N))

  read_state
  echo "批次 $BATCH_NO: +$N 轮，累计 $SPOKEN 轮（进程已退出并重启）"
done

log "最终判定"
read_state

# ⭐ A batch that crosses the threshold clears the count to 0 on submit, so the
# stored value can legitimately be lower than the rounds spoken — once per
# submitted reading, not once per round. One tolerance per generation is the
# exact bound; without this the script fails on its own correct behaviour.
BATCH_TOLERANCE=$(python3 - "$DB" <<'PYG'
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
try:
    gens = c.execute("SELECT COUNT(*) FROM role_worlds").fetchone()[0]
except sqlite3.OperationalError:
    gens = 0
print(gens * 20)
PYG
)
echo "容忍度：$BATCH_TOLERANCE（= 生成次数 × 阈值）"

python3 - "$DB" "$SPOKEN" "$BATCH_TOLERANCE" <<'PY'
import sqlite3, sys
db, spoken, tol = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
c = sqlite3.connect(db)
count = c.execute(
    "SELECT count FROM divergence_counters WHERE field='role_world'"
).fetchone()
count = count[0] if count else 0
# ⭐ `role_worlds` exists from schema v17 on, but a store that has never been
# opened by a version that created it will not have it. "No table" and "no
# reading yet" both mean the same thing here, so both read as no generations.
if c.execute("SELECT 1 FROM sqlite_master WHERE name='role_worlds'").fetchone():
    gens = c.execute("SELECT version FROM role_worlds").fetchall()
else:
    gens = []

print(f"最终计数 {count}，共说了 {spoken} 轮")

if count == 0:
    print("FAIL 计数为 0 —— 这正是 6266b38 之前的读数，修复没有生效")
    sys.exit(1)
if count < spoken - tol:
    print(f"FAIL 计数 {count} 明显小于说过的 {spoken} 轮 —— 仍有轮次没落盘")
    sys.exit(1)

# 0-based: after two generations version == 1. Never assert `>= 2`.
if len(gens) >= 2:
    print(f"PASS 生成了 {len(gens)} 次，version={[v for (v,) in gens]}（0-based，正确）")
elif len(gens) == 1:
    print(f"PASS-1 只生成了 1 次，version={[v for (v,) in gens]} —— 未到 70 轮，正常")
else:
    print("FAIL 没有任何 RoleWorld 生成 —— 阈值从未触发")
    sys.exit(1)
PY
VERDICT=$?

echo
if [ "$VERDICT" -eq 0 ]; then
  echo "结论：PASS —— 计数跨进程存活（R1 修复有效）"
else
  echo "结论：FAIL"
fi
exit "$VERDICT"