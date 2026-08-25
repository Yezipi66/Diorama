#!/usr/bin/env python3
"""
leakguard.py -- 机械拦截「照着题目写答案」

上一轮 v3_doc2query 的 35->6 是假胜利:我把 A01/A12 的原话
(「平时干什么活儿」「钱紧不紧张」)直接写进了 M01。那不是 doc2query 的
效果,是测试集泄漏。当时靠我自觉,自觉失效了。这次靠脚本。

判据(精确、无需分词器):
    added(m)  = ngram(改写后文本) - ngram(原文本)      # 改写「新引入」的词
    leak(m)   = added(m) ∩ ngram(任意 probe query)
    leak 非空 -> 拒绝

关键在于减去原文本。M07 原文就有「过敏」,C03 问「我对什么过敏」——
那是语料本来就有的合法重合,不是泄漏。只有**改写新加进去的**、
又恰好出现在某道题面上的词,才算作弊。

用法:
    leakguard.py <base_suite.json> <variant.json>
退出码: 0 = 干净, 1 = 检出泄漏/结构不符, 2 = 用法错误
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
    mem, queries = {}, {}
    for _, sc in s["scopes"].items():
        for d in sc["memories"]:
            mem[d["id"]] = d["text"]
    for st in s["sets"]:
        for p in st["probes"]:
            queries[p["id"]] = p["query"]
    return mem, queries


def main():
    argv = sys.argv[1:]
    if len(argv) != 2:
        print(__doc__)
        return 2

    base_mem, queries = load(argv[0])
    new_mem, q2 = load(argv[1])

    print("=" * 78)
    print("LEAKGUARD")
    print("=" * 78)
    print("base    : %s" % argv[0])
    print("variant : %s" % argv[1])

    # 变体可以新增 probe(例如补 expect_empty),但不许改动已有题面
    for qid, q in queries.items():
        if qid in q2 and q2[qid] != q:
            print("\nFATAL: probe %s 的题面被改了 -- 变体不许动题目" % qid, file=sys.stderr)
            return 1
    allq = dict(queries)
    allq.update(q2)

    if set(base_mem) - set(new_mem):
        print("\nFATAL: 变体丢失了记忆 %s" % sorted(set(base_mem) - set(new_mem)), file=sys.stderr)
        return 1

    qgrams = {qid: ngrams(q) for qid, q in allq.items()}
    print("记忆 %d 条 / 题面 %d 道 (其中新增 %d 道) / n-gram %d..%d" % (
        len(new_mem), len(allq), len(allq) - len(queries), NGRAM_MIN, NGRAM_MAX))
    print()

    leaks = []
    changed = 0
    for mid in sorted(new_mem):
        if new_mem[mid] == base_mem.get(mid):
            continue
        changed += 1
        added = ngrams(new_mem[mid]) - ngrams(base_mem.get(mid, ""))
        for qid in sorted(qgrams):
            hit = added & qgrams[qid]
            if hit:
                longest = sorted(hit, key=len, reverse=True)
                keep = []
                for g in longest:
                    if not any(g in k for k in keep):
                        keep.append(g)
                leaks.append((mid, qid, keep))

    print("改写过的记忆: %d 条" % changed)
    if changed == 0:
        print()
        print("FATAL: 两份语料的记忆文本完全相同 -- 没有东西可检,这不是一次有效的变体")
        return 1

    if leaks:
        print()
        print("!! 检出泄漏 %d 处:" % len(leaks))
        print()
        print("  %-5s %-5s %-30s %s" % ("记忆", "题目", "抄到的词", "题面"))
        print("  " + "-" * 72)
        for mid, qid, grams in leaks:
            print("  %-5s %-5s %-30s %s" % (
                mid, qid, "/".join(grams[:3]), allq[qid][:22]))
        print()
        print("=" * 78)
        print("FATAL: 改写引入了 probe 题面里的词。")
        print("=" * 78)
        print("这样测出来的名次提升是**测试集泄漏**,不是检索改善。")
        print("改写只许写类目词(工作/收入/健康/宠物),")
        print("不许写题面措辞(干什么活儿/紧不紧张)。")
        return 1

    print()
    print("LEAKGUARD-OK  %d 条改写,未引入任何 probe 题面词" % changed)
    return 0


if __name__ == "__main__":
    sys.exit(main())
