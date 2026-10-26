#!/usr/bin/env bash
# 逐个 target 跑 dio_app 的 e2e。
# 不用 --all-targets：并发链接多个测试二进制会把磁盘占满，链错会被误判成代码错。
set -u
cd "$(dirname "$0")/.."

targets=$(cargo test -p dio_app --tests -j 2 --no-run --message-format=json 2>/dev/null \
  | python3 -c '
import json,sys
names=set()
for line in sys.stdin:
    try: m=json.loads(line)
    except Exception: continue
    if m.get("reason")=="compiler-artifact":
        t=m.get("target",{})
        if "test" in t.get("kind",[]):
            names.add(t["name"])
for n in sorted(names): print(n)
')

pass=0; fail=0; failed=""
for t in $targets; do
  if cargo test -p dio_app --test "$t" -j 2 >/tmp/e2e_$$.log 2>&1; then
    pass=$((pass+1)); echo "PASS $t"
  else
    fail=$((fail+1)); failed="$failed $t"; echo "FAIL $t"
    tail -20 /tmp/e2e_$$.log
  fi
done
echo "=== e2e: $pass passed, $fail failed ==="
echo "failed:$failed"
rm -f /tmp/e2e_$$.log
