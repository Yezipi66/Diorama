#!/bin/bash
# 验 collect_env.py:两头验 —— 齐全的仓库要全绿,残缺的仓库要如实报「未采集」且不许瞎填
set -u
cd "$(dirname "$0")"
PY=python3
FAIL=0
ok(){ echo "  OK   $1"; }
bad(){ echo "  FAIL $1"; FAIL=$((FAIL+1)); }

ROOT=/tmp/envdoc_fixture
rm -rf "$ROOT"; mkdir -p "$ROOT/full/models/fake_bge" "$ROOT/full/target/retrieval_lab"
mkdir -p "$ROOT/bare"

# ---- 造一个「齐全」的假仓库 ----
printf 'ONNXFAKEWEIGHTS' > "$ROOT/full/models/fake_bge/model.onnx"
cat > "$ROOT/full/models/fake_bge/config.json" <<'J'
{"hidden_size": 512, "architectures": ["BertModel"], "model_type": "bert"}
J
$PY - "$ROOT/full/target/retrieval_lab/suite_w0_base.json" <<'P'
import json,sys
suite={"scopes":{"s1":{"memories":[{"id":f"M{i:02d}","text":"t"} for i in range(7)]},
                 "s2":{"memories":[{"id":f"N{i:02d}","text":"t"} for i in range(5)]}},
       "probes":[{"set":"A","id":f"A{i:02d}","expect_empty":False} for i in range(4)]+
                [{"set":"N","id":f"N{i:02d}","expect_empty":True} for i in range(3)]}
json.dump(suite,open(sys.argv[1],"w"))
P
cat > "$ROOT/full/run_bench.log" <<'L'
==============================================================
 CPU 延迟(已丢弃冷启动)
==============================================================
  backend                    加载ms 全库38条ms 单条doc-ms 查询p50-ms
  bge-small-zh-v1.5               158          163          4.3          2.6
  e5-small                       1581          253          6.7          5.0
  qwen3-embedding-0.6B           7628         9222        242.7        436.8

记录: /somewhere
L

echo "== case1 齐全仓库 =="
OUT1="$ROOT/full/out.md"
$PY scripts/collect_env.py --repo "$ROOT/full" --latency-from "$ROOT/full/run_bench.log" --out "$OUT1" > "$ROOT/log1.txt" 2>&1
if [ $? -ne 0 ]; then bad "退出码非零"; cat "$ROOT/log1.txt"; else ok "跑通"; fi

grep -q '解析到 1 轮 / 3 个 backend' "$ROOT/log1.txt" && ok "延迟表解析到 1 轮 3 个 backend" || bad "延迟表未解析"
grep -q '436.8' "$OUT1" && ok "延迟数字进了 MD" || bad "延迟数字没进 MD"

# sha256 必须是真算的
REAL=$($PY -c "import hashlib;print(hashlib.sha256(open('$ROOT/full/models/fake_bge/model.onnx','rb').read()).hexdigest())")
grep -q "$REAL" "$OUT1" && ok "权重 sha256 真算(与独立计算一致)" || bad "sha256 不符"

grep -q '| hidden_size' "$OUT1" && ok "有 hidden_size 列" || bad "缺列"
grep -qE '\| 512 \|' "$OUT1" && ok "dim 从 config.json 读出 = 512" || bad "dim 没读出"

# 语料统计必须从数据算 —— 4 该答 / 3 该沉默 / 12 条记忆 / 2 scope
grep -q '| 探针总数 | 7 |' "$OUT1" && ok "探针总数=7 从数据算" || bad "探针数错"
grep -q '其中「该答」 | 4 |' "$OUT1" && ok "该答=4 从数据算" || bad "该答数错"
grep -q 'expect_empty） | 3 |' "$OUT1" && ok "该沉默=3 从数据算" || bad "该沉默数错"
grep -q '| 记忆条目数 | 12 |' "$OUT1" && ok "记忆=12(从 scopes.*.memories 取,不是顶层)" || bad "记忆数错"
grep -q '| scope 数 | 2 |' "$OUT1" && ok "scope=2" || bad "scope 数错"

echo "== case2 残缺仓库:必须如实报未采集,绝不瞎填 =="
OUT2="$ROOT/bare/out.md"
$PY scripts/collect_env.py --repo "$ROOT/bare" --out "$OUT2" > "$ROOT/log2.txt" 2>&1
grep -q '未采集' "$OUT2" && ok "有 _未采集_ 标记" || bad "残缺仓库却没有未采集标记"
grep -q '## 12. 未采集字段' "$OUT2" && ok "有未采集清单段" || bad "缺清单段"
grep -q 'CPU 延迟表' "$OUT2" && ok "延迟表缺失被登记在清单里" || bad "延迟缺失未登记"
# ⭐ 关键:不许把上一轮的真数字漏进残缺报告
grep -q '436.8' "$OUT2" && bad "⛔ 残缺报告里出现了延迟数字(串数据!)" || ok "残缺报告不含任何延迟数字"
grep -q "$REAL" "$OUT2" && bad "⛔ 残缺报告里出现了模型哈希(串数据!)" || ok "残缺报告不含模型哈希"
grep -qi 'TODO\|XXX\|待填' "$OUT2" && bad "⛔ 留了占位符" || ok "无 TODO/占位符"

echo "== case3 突变验红:延迟日志被改坏,必须拒绝解析而不是给半张表 =="
sed 's/  bge-small-zh-v1.5               158          163          4.3          2.6//' \
   "$ROOT/full/run_bench.log" > "$ROOT/full/broken.log"
$PY scripts/collect_env.py --repo "$ROOT/full" --latency-from "$ROOT/full/broken.log" --out "$ROOT/full/out3.md" > "$ROOT/log3.txt" 2>&1
grep -q '解析到 1 轮 / 2 个 backend' "$ROOT/log3.txt" && ok "少一行如实变 2 个 backend(不补不猜)" || bad "行数没跟着变"
# 只看延迟表的行(以 | ` 开头),不看正文散文
grep -q '^| `bge-small-zh-v1.5`' "$ROOT/full/out3.md" && bad "⛔ 被删掉的 backend 仍出现在延迟表里" || ok "被删的 backend 确实从表中消失(没有从别处补)"
grep -q '^| `qwen3-embedding-0.6B`' "$ROOT/full/out3.md" && ok "其余 backend 仍在(不是整表丢失)" || bad "整表丢了"
# ⭐ 正文散文里不许出现具体模型名当例子(否则会与实际扫到的模型不符)
grep -q '同一个模型名称往往对应过多个权重版本' "$ROOT/full/out3.md" && ok "§1 用通用表述,不硬编码模型名" || bad "§1 硬编码了模型名"

echo "== case5 多轮聚合:必须算出波动倍数,不许只报一个数 =="
# 第二轮:qwen3 单条 doc 从 242.7 -> 1993.4(真实发生过,8.2 倍),bge 基本没动
cat > "$ROOT/full/run2.log" <<'L'
  backend                    加载ms 全库38条ms 单条doc-ms 查询p50-ms
  bge-small-zh-v1.5               173          154          4.0          2.5
  e5-small                       1613          173          4.5          4.4
  qwen3-embedding-0.6B           6110        75748       1993.4        286.2
L
cat > "$ROOT/full/run1.log" <<'L'
  backend                    加载ms 全库38条ms 单条doc-ms 查询p50-ms
  bge-small-zh-v1.5               158          163          4.3          2.6
  e5-small                       1581          253          6.7          5.0
  qwen3-embedding-0.6B           7628         9222        242.7        436.8
L
OUT5="$ROOT/full/out5.md"
$PY scripts/collect_env.py --repo "$ROOT/full" \
   --latency-from "$ROOT/full/run1.log" "$ROOT/full/run2.log" \
   --out "$OUT5" > "$ROOT/log5.txt" 2>&1
grep -q '解析到 2 轮' "$ROOT/log5.txt" && ok "识别为 2 轮" || bad "轮数不对"
grep -q 'n = 2' "$OUT5" && ok "MD 里标了 n = 2" || bad "MD 没标轮数"
# 8.2 倍必须被算出来并点名
grep -q '×8.2' "$OUT5" && ok "qwen3 单条doc 8.2 倍波动被算出(242.7 vs 1993.4)" || bad "没算出 8.2 倍"
grep -q 'qwen3-embedding-0.6B` 的「单条文档」' "$OUT5" && ok "不稳定项被点名" || bad "没点名"
grep -q '242.7–1993.4' "$OUT5" && ok "极差区间进了 MD" || bad "极差没进 MD"
# bge 稳定,不许被误标
$PY - "$OUT5" <<'P'
import sys,re
t=open(sys.argv[1]).read()
# 找 bge 那一行,不许含 ×
for ln in t.splitlines():
    if ln.startswith('| `bge-small-zh-v1.5`'):
        assert '**×' not in ln, "bge 稳定却被标为不稳定: "+ln
        print("  OK   bge 稳定项未被误标")
        break
else:
    raise SystemExit("  FAIL 找不到 bge 行")
P
[ $? -eq 0 ] || bad "bge 误标检查失败"
# 第 11 节必须引用真实最差项,且是从数据算的
grep -q '延迟并非全部稳定' "$OUT5" && ok "第11节声明了不稳定" || bad "第11节没声明"
grep -q '中位数' "$OUT5" && ok "说明用的是中位数" || bad "没说明中位数"

echo "== case6 n=1 必须自曝「单次采样不是测量值」 =="
grep -q 'n = 1' "$OUT1" && ok "n=1 被标出" || bad "n=1 没标"
grep -q '单次采样不等于测量值' "$OUT1" && ok "自曝单次采样不可引用" || bad "没自曝"
grep -q '延迟跨轮稳定性' "$OUT1" && ok "稳定性缺失登记进未采集清单" || bad "未登记"
grep -q '⚠ n=1' "$ROOT/log1.txt" && ok "终端也警告 n=1" || bad "终端没警告"

echo "== case7 同一份日志喂两遍:既不许判「稳定」也不许判「波动」 =="
# ⭐ 这条原来断言的是「同数据两轮 -> 判定稳定」。**那条断言是错的,已被真实事故推翻**:
#   把同一份结果重复计入,不是复现,是根本没重跑。它现在必须走「可疑」这条路。
#   (「不许误报不稳定」这个原始意图,由 case11 用真跑三轮的数据继续守。)
OUT7="$ROOT/full/out7.md"
$PY scripts/collect_env.py --repo "$ROOT/full" \
   --latency-from "$ROOT/full/run2.log" "$ROOT/full/run2.log" \
   --out "$OUT7" > "$ROOT/log7.txt" 2>&1
grep -q '疑似未重跑' "$OUT7" && ok "同一份日志两遍 -> 判为可疑" || bad "⛔ 重复计入被当成了复现"
grep -q '所有项跨 2 轮波动均小于' "$OUT7" && bad "⛔ 仍在宣称「所有项都稳」" || ok "不再宣称全部稳定"
grep -q '**×' "$OUT7" && bad "⛔ 却又报出了波动标记(自相矛盾)" || ok "也没有虚假波动标记"

echo "== case8 新旧日志格式混用:p95 只有 1 个样本,不许冒充 n 轮 =="
# 新版 run_bench.sh 多一列 p95;老日志只有 5 列。混着喂进去。
cat > "$ROOT/full/run3_6col.log" <<'L'
  backend                    加载ms 全库38条ms 单条doc-ms 查询p50-ms 查询p95-ms
  bge-small-zh-v1.5               160          160          4.1          2.5          2.9
  qwen3-embedding-0.6B           6500        70000       1900.0        300.0       5640.8
L
OUT8="$ROOT/full/out8.md"
$PY scripts/collect_env.py --repo "$ROOT/full" \
   --latency-from "$ROOT/full/run1.log" "$ROOT/full/run3_6col.log" \
   --out "$OUT8" > "$ROOT/log8.txt" 2>&1
grep -q '解析到 2 轮' "$ROOT/log8.txt" && ok "老5列+新6列都能解析(没静默丢表)" || bad "混用格式解析失败"
grep -q '查询 p95' "$OUT8" && ok "p95 列出现在表里" || bad "p95 列缺失"
grep -q '_(n=1)_' "$OUT8" && ok "p95 被标为 n=1(只有一份日志有它)" || bad "⛔ p95 没标 n=1,冒充了 2 轮"
grep -q '未以其他指标顶替、未做插值' "$OUT8" && ok "明说没拿 p50 顶替 p95" || bad "缺声明"
grep -q '部分指标的跨轮稳定性' "$OUT8" && ok "登记进未采集清单" || bad "未登记"
# ⭐ 关键:p95 的值必须是真值 5640.8,绝不能被 p50(300.0)污染
$PY - "$OUT8" <<'P'
import sys
t=open(sys.argv[1]).read()
for ln in t.splitlines():
    if ln.startswith('| `qwen3-embedding-0.6B`'):
        cells=[c.strip() for c in ln.split('|')]
        assert '5640.8' in ln, "p95 真值丢了: "+ln
        # 最后一格是 p95,必须含 5640.8 且必须标 n=1
        last=cells[-2]
        assert '5640.8' in last and 'n=1' in last, "p95 格不对: "+last
        print("  OK   p95 值为真值 5640.8 且标了 n=1(未被 p50 污染)")
        break
else:
    raise SystemExit("  FAIL 找不到 qwen3 行")
P
[ $? -eq 0 ] || bad "p95 值检查失败"
# 有 2 个样本的指标仍要正常算波动
grep -q '**×' "$OUT8" && ok "有 2 样本的指标照常算波动" || bad "波动没算"

echo "== case9 老日志单独跑:5 列必须完全不受 p95 新增的影响 =="
OUT9="$ROOT/full/out9.md"
$PY scripts/collect_env.py --repo "$ROOT/full" --latency-from "$ROOT/full/run1.log" \
   --out "$OUT9" > "$ROOT/log9.txt" 2>&1
grep -q '解析到 1 轮 / 3 个 backend' "$ROOT/log9.txt" && ok "纯老日志照常解析 3 个 backend" || bad "老日志退化了"
grep -q '242.7' "$OUT9" && ok "老日志数值正常进表" || bad "老日志数值丢失"
grep -q '| _未采集_ |' "$OUT9" && ok "p95 整列如实标未采集(不留空不瞎填)" || bad "p95 缺失没标"

echo "== case10 ⛔陈旧≠稳定:被跳过的 backend 不许以「三轮都一样」冒充稳定 =="
# 真实事故复刻:BENCH_ONLY 跳过 qwen3,但延迟表 glob 了整个目录,
# 把上一次的 qwen3 行原样重印三遍 => 聚合器判「波动<2倍」=> 已知异常值被洗白。
mk_stale () {  # $1=输出路径  $2=bge全库ms(每轮不同,证明其他行是真的)
cat > "$1" <<L
  backend                    加载ms 全库38条ms 单条doc-ms 查询p50-ms 查询p95-ms
  bge-small-zh-v1.5               164          $2          4.1          2.4          3.0
  qwen3-embedding-0.6B           6110        75748       1993.4        286.2       5640.8
L
}
mk_stale "$ROOT/full/s1.log" 151
mk_stale "$ROOT/full/s2.log" 153
mk_stale "$ROOT/full/s3.log" 155
OUTA="$ROOT/full/outA.md"
$PY scripts/collect_env.py --repo "$ROOT/full" \
   --latency-from "$ROOT/full/s1.log" "$ROOT/full/s2.log" "$ROOT/full/s3.log" \
   --out "$OUTA" > "$ROOT/logA.txt" 2>&1
$PY - "$OUTA" "$ROOT/logA.txt" <<'P'
import sys, re
md = open(sys.argv[1]).read()
log = open(sys.argv[2]).read()
q = [l for l in md.splitlines() if l.startswith('| `qwen3')]
assert q, "找不到 qwen3 行"
row = q[0]
flagged = ('可疑' in row) or ('每轮完全相同' in row) or ('n=1' in row)
assert flagged, "⛔ qwen3 三轮完全相同却未被标记可疑:\n  " + row
assert '每轮完全相同' in md, "⛔ 文档里没有解释这意味着什么"
b = [l for l in md.splitlines() if l.startswith('| `bge-small-zh-v1.5`')][0]
assert '可疑' not in b, "⛔ 真变动的 bge 被误标可疑: " + b
print("  OK   三轮字节相同 -> 判为可疑(疑似未重跑),不判为稳定")
print("  OK   同批里真变动的 bge 未被误标")
P
[ $? -eq 0 ] || bad "陈旧数据被当成稳定"
grep -q '疑似未重跑' "$ROOT/logA.txt" && ok "终端也告警了" || bad "终端未告警"

echo "== case11 反向:三轮都真跑且数字接近,不许误报「疑似未重跑」 =="
mk3 () { cat > "$1" <<L
  backend                    加载ms 全库38条ms 单条doc-ms 查询p50-ms 查询p95-ms
  bge-small-zh-v1.5               164          $2          4.1          $3          3.0
L
}
mk3 "$ROOT/full/t1.log" 151 2.5
mk3 "$ROOT/full/t2.log" 153 2.5
mk3 "$ROOT/full/t3.log" 155 2.4
OUTB="$ROOT/full/outB.md"
$PY scripts/collect_env.py --repo "$ROOT/full" \
   --latency-from "$ROOT/full/t1.log" "$ROOT/full/t2.log" "$ROOT/full/t3.log" \
   --out "$OUTB" > /dev/null 2>&1
grep -q '可疑' "$OUTB" && bad "⛔ 真实的稳定结果被误报为可疑" || ok "真跑三轮不误报"

echo "== case4 表头段落齐全 =="
for s in '## 1.' '## 2.' '## 3.' '## 4.' '## 5.' '## 6.' '## 7.' '## 8.' '## 9.' '## 10.' '## 11.' '## 12.'; do
  grep -q "$s" "$OUT1" || bad "缺段落 $s"
done
ok "12 个段落齐全"

echo
if [ $FAIL -eq 0 ]; then echo "VERIFY4-OK  全部通过"; else echo "VERIFY4-FAIL  $FAIL 条红"; fi
exit $FAIL
