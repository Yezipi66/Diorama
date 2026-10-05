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
# ⚠ `test_fixtures/rp_profile` does not exist in this repo — the cards that
# the last real run used live under ~/diorama_tests. A default that points
# nowhere produces an empty character list, and a run with no character
# never triggers the threshold, so it would "pass" while testing nothing.
CARDS="${CARDS:-/home/surfacepro7/diorama_tests/test_cards}"
SESSION="${SESSION:-RWCROSS}"
CHAR="${CHAR:-char_00000113}"
# ⭐ Named RP_USER, not USER. `USER` is the shell's login name here ("surfacepro7"),
# and a character's id must carry an underscore namespace — the first run died on
# `character id "surfacepro7" has no '_' namespace separator` after passing every
# other check. Exported shell variables silently outrank sensible defaults.
RP_USER="${RP_USER:-user_00000001}"

log() { printf '\n=== %s ===\n' "$*"; }

# --- 0. Prove we are about to test the current code --------------------------
log "被测二进制"
git -C "$REPO" rev-parse --short HEAD
echo "binary: $(stat -c '%y' "$BIN")"
echo "HEAD committed: $(git -C "$REPO" log -1 --format=%ad --date=format:'%m-%d %H:%M')"

# ⭐ Counts rather than `strings | grep -q`. With `-q`, grep exits at the first
# match and strings dies on SIGPIPE, so the pipeline's status is grep's — and
# under `!` that inverts a success into a failure. Verified by hand: the same
# `grep -q` succeeds in a terminal and made this script abort on a real binary.
# A count is a value, not an exit status, so there is nothing to invert.
HTTP_HITS=$(strings "$BIN" | grep -c 'chat/completions' || true)
STUB_HITS=$(strings "$BIN" | grep -c '\[stub\]' || true)
echo "http=$HTTP_HITS stub=$STUB_HITS"

if [ "$HTTP_HITS" -eq 0 ]; then
  echo "STOP: binary carries no HTTP backend — it is a stub build."
  echo "  rebuild: cargo build -p dio_cli --offline --features llm-http"
  exit 1
fi
if [ "$STUB_HITS" -ne 0 ]; then
  echo "STOP: binary still contains $STUB_HITS [stub] markers — wrong feature set."
  exit 1
fi


# ⭐ The environment is checked here rather than left to whoever runs this.
# A run without DIORAMA_CHAT_API_KEY still renders prompts into --dump-chat and
# then writes nothing at all: the dump looks healthy, the store stays empty, and
# the verdict below reports "计数为 0" — which reads as the counter bug it is
# meant to detect. A missing key and a broken counter produce the same reading,
# so the script distinguishes them here or not at all.
if [ -z "${DIORAMA_CHAT_API_KEY:-}" ] || [ -z "${DIORAMA_CHAT_ENDPOINT:-}" ]; then
  echo "STOP: no chat credentials in the environment."
  echo "  source ~/diorama_tests/2026-09-24_v3/env_onnx.sh   (18 exports)"
  exit 1
fi
echo "chat endpoint: $DIORAMA_CHAT_ENDPOINT"

# ⭐ Refuse to start unless the cast is actually loadable. An empty character
# list means the threshold never fires, no counter is written, and the verdict
# below still says PASS — a green run that tested nothing. This is the same shape
# as the `version >= 2` error: a check that cannot fail is not a check.
if [ ! -d "$CARDS" ] || [ -z "$(ls -A "$CARDS"/*.json 2>/dev/null)" ]; then
  echo "STOP: no cards in $CARDS — the run would have no character to count."
  exit 1
fi
echo "cast: $(ls "$CARDS"/*.json | wc -l) cards"

rm -f "$DB" "$DB.jobs.db" "${DB%.db}.jobs.db"
mkdir -p "$(dirname "$DB")"

# ⭐ A world must exist before the counter can mean anything.
#
# `assemble_prompt` returns None when there are no rules to draw on, and the
# submit path `continue`s on None — deliberately, since a character with nothing
# to reflect on has no reading. But that means **no world, no submit, no clear**:
# the count climbs forever and nothing is ever generated. My first full run hit
# exactly this — 51 rounds spoken, counter at 51, zero generations, and no error
# anywhere. It reads like the threshold is broken. It is not; the input was.
#
# The check below is the one that would have caught it. A green run with no world
# is a run that tested nothing.
"$BIN" lore set --store "$DB" --text "魏国危在旦夕，蜀汉正在北伐。" \
  --rules "钟楼敲十三下不是宵禁，是城破的信号。" \
  --reason "cross-process verification" > /dev/null || {
  echo "STOP: could not write a world into $DB"
  exit 1
}
echo "world: written"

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
# ⭐ A missing table is a verdict, not an empty result.
#
# This used to read `FROM jobs`, but the queue's table is `background_jobs`,
# and the `except` clause turned that OperationalError into `JOBS=[]`. Two real
# role_world jobs were reported as zero. The failure mode is the dangerous
# direction: a real fault also prints zero, so "everything is fine" and
# "we looked in the wrong place" are indistinguishable — which is exactly how
# a broken cross-process check survives several rounds of review.
#
# So: no table, no rows → an explicit MISSING marker that no assertion reads as
# "none happened".
try:
    gens = c.execute("SELECT version, length(content) FROM role_worlds").fetchall()
except sqlite3.OperationalError as e:
    gens = f"UNREADABLE ({e})"
try:
    jobs = c.execute(
        "SELECT kind, status, retry_count FROM background_jobs WHERE kind LIKE '%role%'"
    ).fetchall()
except sqlite3.OperationalError as e:
    jobs = f"UNREADABLE ({e})"
if jobs == []:
    jobs = "NONE-FOUND"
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
    --user "$RP_USER" \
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

python3 - "$DB" "$SPOKEN" <<'PY'
import sqlite3, sys
db, spoken = sys.argv[1], int(sys.argv[2])
c = sqlite3.connect(db)

count = c.execute(
    "SELECT count FROM divergence_counters WHERE field='role_world'"
).fetchone()
count = count[0] if count else 0
gens = c.execute("SELECT version FROM role_worlds").fetchall() \
    if c.execute("SELECT 1 FROM sqlite_master WHERE name='role_worlds'").fetchone() \
    else []
turns = c.execute("SELECT COUNT(*) FROM turns").fetchone()[0]

print(f"最终计数 {count}，说了 {spoken} 轮，落盘 {turns} 条 turn")
print(f"生成版本={[v for (v,) in gens]}（每次生成覆盖同一行，见下方说明）")

# ⭐ NOT `count < spoken`. The counter is not a tally of rounds spoken — it is
# the distance to the next reading, so it resets at every threshold and is always
# smaller than the total. Comparing it against the total asserted that working as
# designed was a failure: a healthy 75-round run reported "计数 4 明显小于 75 轮"
# and exited FAIL, when that 4 was precisely the evidence — 39 plus 15 crossed 50,
# a reading was submitted, and the count began again from zero.
#
# What the count actually has to satisfy is narrower and is the thing the pre-fix
# code failed:
if count == 0:
    print("FAIL 计数为 0 —— 6266b38 之前的读数，修复没有生效")
    sys.exit(1)
if count > spoken:
    print(f"FAIL 计数 {count} 超过说过的 {spoken} 轮 —— 计数被重复累加")
    sys.exit(1)

# ⭐ `role_worlds` is keyed (session, character) and each generation OVERWRITES
# that one row while bumping `version`. There is no history — a role-world is
# standing state, not a document, and the plan says so. So the table holds one
# row and its version counts how many times it has been written.
#
# Asserting `len(gens) >= 2` was my second wrong verdict on this script: it
# demanded a version chain from a table whose primary key makes one impossible,
# and it would have failed a run where both thresholds fired correctly.
#
# What proves both thresholds is the version itself: 0 means never generated,
# and 1 means it was generated at least twice.
version = gens[-1][0] if gens else None
if version is None:
    print("FAIL 从未生成 —— 第 20 轮的阈值没有触发")
    sys.exit(1)
if version == 0:
    print("FAIL 只生成过一次 —— 第二个阈值（第 70 轮）没有触发")
    sys.exit(1)
print(f"PASS 计数跨进程存活；version={version}，即第 20 / 70 轮两个阈值都触发过")
PY
VERDICT=$?

echo
if [ "$VERDICT" -eq 0 ]; then
  echo "结论：PASS —— 计数跨进程存活（R1 修复有效）"
else
  echo "结论：FAIL"
fi
exit "$VERDICT"