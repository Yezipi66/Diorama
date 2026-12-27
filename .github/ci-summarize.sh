#!/usr/bin/env bash
# 用法：ci-summarize.sh <job> <status> <log>
# 从一份测试日志里只挑出「红」的行，写成 markdown，供 report job 汇总进 issue。
job="$1"; status="$2"; log="$3"
echo "### $job：$status"
echo
if [ "$status" = success ]; then echo "全绿。"; echo; exit 0; fi
if [ ! -s "$log" ]; then echo "没有日志（多半是装依赖那一步就失败了，看 Actions 页面）。"; echo; exit 0; fi
echo '```'
{
  # cargo：编译错误、失败的测试名、panic 位置和信息、每个测试二进制的结果行
  grep -E '^Diff in |^(error(\[E[0-9]+\])?:|warning: unused)|^ +--> |^test .* FAILED$|^---- .* stdout ----$|^failures:$|test result: FAILED|^error: (test failed|could not compile|[0-9]+ targets? failed)|Running ' "$log" \
    | grep -v 'warning: unused' 
  grep -E -A6 "panicked at" "$log"
  # 前端：tsc 与 vitest
  grep -E 'error TS[0-9]+|FAIL |✗|×|AssertionError|Expected|Received|npm ERR!' "$log"
} | awk '!seen[$0]++' | grep -v -E 'Running .*\)$' | head -n 400
echo '```'
echo
echo "<details><summary>日志末尾 40 行</summary>"
echo
echo '```'
tail -n 40 "$log"
echo '```'
echo
echo "</details>"
echo
