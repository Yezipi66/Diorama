#!/usr/bin/env python3
"""
leakguard2.py -- 双判据防泄漏：SELF(致命) + ANY(告警)

背景：v3_doc2query 的 35->6 是假胜利 —— 我把 A01/A12 的原话抄进了 M01。
leakguard.py(v1) 因此立了一条极严的规矩：**改写新引入的词,不许出现在
任何一道题面上**。它救过命,判据保留不动。

但 v1 在锚词敏感度实验上过宽了,且这个过宽是可陈述的：

    ⛔ 真作弊：M25 挂锚"家人",而 A10「我有家人吗」的 gold 就是 M25
              => 它在**自己那道题**上抄了题面,名次提升是假的。

    ✅ 不算作弊：M25 挂的词撞上**别人**的题面
              => M25 会在不该出现的题上冒头,这是**噪声,是害不是利**。
              禁掉它不是防作弊,是在替被测方案排除干扰。

所以本脚本给出两个数,永远一起报,谁也不许盖住谁：

    SELF-LEAK  added(m) ∩ ngram(以 m 为 gold 的那些题的题面)   -> 致命,RC=1
    ANY-LEAK   added(m) ∩ ngram(任意题面)                       -> 告警,RC=3

⭐⭐ 为什么必须两个都印：放松判据是有滑坡风险的动作。
   把 ANY 留在报告里、并让它以非零 RC 退出,滑坡就始终可见 ——
   而不是"改判据直到变绿"然后没人记得判据被改过。
   ⛔ 严格数字(ANY)在最终报表里始终是主数字,SELF 是补充列。

判据细节与 v1 一致：added(m) = ngram(改写后) - ngram(原文),CJK 2..4 滑窗 +
ASCII 单词。**减去原文**是关键：M07 原文就有"过敏",C03 问"我对什么过敏",
那是语料自带的合法重合,不是泄漏。

用法:
    leakguard2.py <base_suite.json> <variant.json>
退出码:
    0 = 两个判据都干净
    1 = 检出 SELF 泄漏(真作弊,文件不可用)
    2 = 用法/结构错误
    3 = 仅 ANY 泄漏(可用,但必须在报告里标出)
"""
import json
import sys
import re

NGRAM_MIN = 2
NGRAM_MAX = 4

STOP = {
    "用户", "自己", "什么", "怎么", "可以", "这个", "那个", "一个", "没有",
    "不是", "还是", "有没", "是不", "我的", "你的", "他的",
    "时候", "现在", "以前", "以后", "的时", "过的",
}

CJK = re.compile(r"[\u4e00-\u9fff]+")
ASCII_W = re.compile(r"[A-Za-z][A-Za-z0-9_]{2,}")


def ngrams(text):
    """CJK 滑窗 n-gram + ASCII 单词。不依赖分词器,跨实现稳定。"""
    out = set()
    for run in CJK.findall(text or ""):
        for n in range(NGRAM_MIN, NGRAM_MAX + 1):
            for i in range(len(run) - n + 1):
                g = run[i:i + n]
                if g not in STOP:
                    out.add(g)
    for w in ASCII_W.findall(text or ""):
        out.add(w.lower())
    return out


def load(path):
    with open(path, encoding="utf-8") as f:
        s = json.load(f)
    mem, queries, gold = {}, {}, {}
    for _, sc in s["scopes"].items():
        for d in sc["memories"]:
            mem[d["id"]] = d["text"]
    for st in s["sets"]:
        for p in st["probes"]:
            queries[p["id"]] = p["query"]
            gold[p["id"]] = list(p.get("gold") or [])
    return mem, queries, gold


def dedupe_grams(hit):
    """只留最长的那些 n-gram,去掉被包含的短片段(纯展示用)。"""
    keep = []
    for g in sorted(hit, key=len, reverse=True):
        if not any(g in k for k in keep):
            keep.append(g)
    return keep


def main():
    argv = sys.argv[1:]
    if len(argv) != 2:
        print(__doc__)
        return 2

    base_mem, queries, gold = load(argv[0])
    new_mem, q2, gold2 = load(argv[1])

    print("=" * 78)
    print("LEAKGUARD2  (SELF=致命 / ANY=告警)")
    print("=" * 78)
    print("base    : %s" % argv[0])
    print("variant : %s" % argv[1])

    # 变体可以新增 probe(例如补 expect_empty),但不许改动已有题面
    for qid, q in queries.items():
        if qid in q2 and q2[qid] != q:
            print("\nFATAL: probe %s 的题面被改了 -- 变体不许动题目" % qid,
                  file=sys.stderr)
            return 2
    allq = dict(queries)
    allq.update(q2)
    allgold = dict(gold)
    allgold.update(gold2)

    if set(base_mem) - set(new_mem):
        print("\nFATAL: 变体丢失了记忆 %s"
              % sorted(set(base_mem) - set(new_mem)), file=sys.stderr)
        return 2

    # 反向索引：记忆 -> 以它为 gold 的题
    owner = {}
    for qid, gs in allgold.items():
        for g in gs:
            owner.setdefault(g, []).append(qid)

    # ⭐ 结构闸：反向索引不能是空的,否则 SELF 判据恒绿 = 摆设
    if not owner:
        print("\nFATAL: 没有任何 probe 声明了 gold —— SELF 判据无从谈起,"
              "拒绝给出'干净'的结论", file=sys.stderr)
        return 2

    qgrams = {qid: ngrams(q) for qid, q in allq.items()}
    print("记忆 %d 条 / 题面 %d 道 (其中新增 %d 道) / n-gram %d..%d"
          % (len(new_mem), len(allq), len(allq) - len(queries),
             NGRAM_MIN, NGRAM_MAX))
    print("有 gold 归属的记忆: %d 条(SELF 判据只对这些条生效)" % len(owner))
    print()

    self_leaks, any_leaks = [], []
    changed = 0
    for mid in sorted(new_mem):
        if new_mem[mid] == base_mem.get(mid):
            continue
        changed += 1
        added = ngrams(new_mem[mid]) - ngrams(base_mem.get(mid, ""))
        own = set(owner.get(mid, []))
        for qid in sorted(qgrams):
            hit = added & qgrams[qid]
            if not hit:
                continue
            rec = (mid, qid, dedupe_grams(hit))
            if qid in own:
                self_leaks.append(rec)
            else:
                any_leaks.append(rec)

    print("改写过的记忆: %d 条" % changed)
    if changed == 0:
        print()
        print("FATAL: 两份语料的记忆文本完全相同 -- 没有东西可检,"
              "这不是一次有效的变体")
        return 2

    def table(rows, title):
        print()
        print("%s (%d 处):" % (title, len(rows)))
        print("  %-5s %-5s %-22s %s" % ("记忆", "题目", "抄到的词", "题面"))
        print("  " + "-" * 68)
        for mid, qid, grams in rows[:25]:
            print("  %-5s %-5s %-22s %s"
                  % (mid, qid, "/".join(grams[:3]), allq[qid][:22]))
        if len(rows) > 25:
            print("  ... 另有 %d 处" % (len(rows) - 25))

    if self_leaks:
        table(self_leaks, "!! SELF 泄漏 —— 抄了自己那道题的题面")
        print()
        print("=" * 78)
        print("FATAL: SELF 泄漏 —— 这是真作弊。")
        print("=" * 78)
        print("记忆在**以它自己为 gold 的题**上抄了题面措辞,")
        print("由此得到的名次提升是测试集泄漏,不是检索改善。")
        print("这正是 v3_doc2query 35->6 那次翻车的形状。文件不可用。")
        return 1

    if any_leaks:
        table(any_leaks, "⚠ ANY 泄漏 —— 撞上了**别人**的题面")
        print()
        print("-" * 78)
        print("⚠ ANY-LEAK %d 处：SELF 判据干净,但 v1 严格判据会拒绝这份语料。" % len(any_leaks))
        print("-" * 78)
        print("撞别人的题面 = 这条记忆会在不该出现的题上冒头 = **噪声,是害不是利**,")
        print("所以不构成作弊。但判据是被放松过的,这一行必须出现在最终报告里。")
        print("⛔ 出表时:v1 严格口径仍是主数字,本口径单列并标注。")
        return 3

    print()
    print("LEAKGUARD2-OK  %d 条改写,SELF 与 ANY 两个判据都干净" % changed)
    return 0


if __name__ == "__main__":
    sys.exit(main())
