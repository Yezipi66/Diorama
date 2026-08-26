#!/usr/bin/env python3
"""
make_synvariants.py -- 锚词敏感度实验：+23.4 点到底靠不靠"这几个字"

背景：w1_anchor(`[职业 收入] 原文`)实测 hit@1 43.3% -> 66.7%。
但那套锚词是我**手写**的。真跑起来是写入闸门里的 AI 现场生成 ——
同一个概念会写成"职业"/"工作"/"谋生"。**增益会不会因此塌掉,评测从没测过。**

生成 6 份语料(负例部分完全相同,只有锚词不同)：

    w0_base      无锚(基线,必须同轮跑,排除机器漂移)
    w1_anchor    orig 锚 —— 复现已知的 +23.4
    w2_synA      同义词表 A(职业->工作 收入->薪水)
    w2_synB      同义词表 B(职业->谋生 收入->报酬),比 A 更远
    w3_drift     ⭐每条记忆**独立**从 {orig,A,B} 里抽(固定种子)
                 —— 模拟 AI 每次现场生成、条条不一致
    w4_wrong     ⛔⛔**故意挂错类目**(M01 便利店夜班 -> `[音乐 乐器]`)

⭐⭐ w4_wrong 是这次的证伪臂,比实验本身更重要：
   如果挂错类目 hit@1 **不掉**,那 +23.4 就不是靠"锚的含义"起作用的
   (可能只是方括号让文本变突兀),整个结论必须重审。
   错锚一律取**语料里真实存在的别的类目**,不取胡话 ——
   胡话掉点只能说明"文本被污染",真类目掉点才证明"锚靠含义 work"。

⭐ 为什么不再做 w1_anchor_p(只给主角色加锚)：上一轮已结案,
   聚合完全相同 => 增益不来自削弱诱饵。不重复已定案的实验。

📌 读法(跑前定死,免得事后找解释)：
   - w2A/w2B 与 w1 差 <3 点  => 锚不挑词 => **开放生成即可,不需要封闭词表**
   - w2A/w2B 明显低于 w1     => 锚很挑词 => **必须封闭词表**,且词表要评测过
   - w3_drift 明显低于 w2    => 逐条不一致本身有害(⚠但排序是逐条算 cosine,
                                理论上不该发生;真发生了说明我对管道的理解有错)
   - w4_wrong 不掉点         => ⛔ 结论作废,回去重查

用法: make_synvariants.py <base_suite.json> <out_dir>
"""
import json
import sys
import os
import hashlib
import random
import subprocess

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from anchors import ANCHORS, IDX  # noqa: E402

DRIFT_SEED = 20260825


def sha(p):
    with open(p, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def anchor_for(mid, kind, rng):
    row = ANCHORS.get(mid)
    if row is None:
        return None
    if kind == "drift":
        return row[rng.choice([0, 1, 2])]
    return row[IDX[kind]]


def apply_anchor(suite, kind, rng):
    """给**所有** scope 的记忆加锚(诱饵同等对待)。返回 (条数, 样例)。"""
    n = 0
    sample = []
    for _, sc in suite["scopes"].items():
        for d in sc["memories"]:
            a = anchor_for(d["id"], kind, rng)
            if a:
                d["text"] = "[%s] %s" % (a, d["text"])
                n += 1
                if len(sample) < 3:
                    sample.append("%s -> %s" % (d["id"], d["text"][:34]))
    return n, sample


def inject_negatives(suite, negs):
    probes = []
    for p in negs["probes"]:
        probes.append({
            "id": p["id"], "query": p["query"], "gold": [], "forbidden": [],
            "order_constraints": [], "expect_empty": True,
            "note": "[%s] %s" % (p["category"], negs["_categories"][p["category"]][:40]),
        })
    suite["sets"].append({
        "id": "N", "title": "扩充负例 -- 该沉默的时候必须沉默",
        "rationale": negs["_why"], "probes": probes,
    })
    return len(probes)


def collect_queries(suite):
    q = []
    for st in suite["sets"]:
        for p in st["probes"]:
            q.append(p["query"])
    return q


def main():
    if len(sys.argv) != 3:
        print(__doc__)
        return 2
    base_path, out_dir = sys.argv[1], sys.argv[2]
    os.makedirs(out_dir, exist_ok=True)

    with open(base_path, encoding="utf-8") as f:
        base_txt = f.read()
    base = json.loads(base_txt)
    negs_path = os.path.join(HERE, "negatives.json")
    with open(negs_path, encoding="utf-8") as f:
        negs = json.load(f)

    print("source      : %s" % base_path)
    print("source sha  : %s" % sha(base_path))
    print("drift seed  : %d" % DRIFT_SEED)
    print()

    # ---- 覆盖闸：锚表与语料必须一一对上 ----
    ids = set()
    for _, sc in base["scopes"].items():
        for d in sc["memories"]:
            ids.add(d["id"])
    missing = ids - set(ANCHORS)
    extra = set(ANCHORS) - ids
    if missing:
        print("FATAL: 这些记忆没有锚: %s" % sorted(missing), file=sys.stderr)
        return 1
    if extra:
        print("FATAL: 锚表里有语料中不存在的 id: %s" % sorted(extra), file=sys.stderr)
        return 1
    print("锚表覆盖    : %d/%d ✓" % (len(ids), len(ids)))

    # ---- 结构闸：每行 4 列、四者互不相同 ----
    for mid, row in ANCHORS.items():
        if len(row) != 4:
            print("FATAL: %s 锚行不是 4 列" % mid, file=sys.stderr)
            return 1
        if len(set(row)) != 4:
            print("FATAL: %s 的 orig/A/B/wrong 有重复 —— 变体之间没有区分度"
                  % mid, file=sys.stderr)
            return 1

    # ---- 证伪臂闸：wrong 必须真的"错" ----
    #   wrong 取的必须是别人的真类目,且不得等于自己任何一个正确写法。
    correct_all = {}
    for mid, row in ANCHORS.items():
        correct_all[mid] = set(row[:3])
    othercorrect = set()
    for mid, row in ANCHORS.items():
        othercorrect |= set(row[:3])
    for mid, row in ANCHORS.items():
        w = row[3]
        if w in correct_all[mid]:
            print("FATAL: %s 的 wrong 锚 %r 是它自己的正确类目" % (mid, w),
                  file=sys.stderr)
            return 1
        if w not in othercorrect:
            print("FATAL: %s 的 wrong 锚 %r 不是语料里真实存在的类目 —— "
                  "胡话锚测不出'靠含义 work'" % (mid, w), file=sys.stderr)
            return 1
    print("证伪臂 wrong: %d 条,全部取自别人的真类目 ✓" % len(ANCHORS))
    print()

    variants = [
        ("w0_base",   None),
        ("w1_anchor", "orig"),
        ("w2_synA",   "synA"),
        ("w2_synB",   "synB"),
        ("w3_drift",  "drift"),
        ("w4_wrong",  "wrong"),
    ]

    outputs = []
    for name, kind in variants:
        s = json.loads(base_txt)
        rng = random.Random(DRIFT_SEED)
        na, sample = (0, []) if kind is None else apply_anchor(s, kind, rng)
        nn = inject_negatives(s, negs)
        s["suite"] = s.get("suite", "") + "+" + name
        path = os.path.join(out_dir, "suite_%s.json" % name)
        with open(path, "w", encoding="utf-8") as f:
            json.dump(s, f, ensure_ascii=False, indent=2)
        outputs.append((name, path, na))
        print("%-12s 加锚 %2d 条 / 负例 %d 道  sha=%s"
              % (name, na, nn, sha(path)[:12]))
        for x in sample:
            print("             %s" % x)

    # ---- 变体之间必须真的不同(防"六份一模一样"这种假绿) ----
    print()
    shas = {}
    for name, path, _ in outputs:
        h = sha(path)
        if h in shas:
            print("FATAL: %s 与 %s 逐字节相同 —— 变体没生成出来"
                  % (name, shas[h]), file=sys.stderr)
            return 1
        shas[h] = name
    print("六份语料互不相同 ✓")

    # ---- 双判据防泄漏 ----
    # v1(严格,任意题面) 与 v2(SELF=自己 gold 题 / ANY=别人的题) 都跑,都记。
    # ⛔ 只有 SELF 泄漏才致命。ANY 泄漏放行,但必须落进 leakguard.json,
    #    最终报表要把 v1 严格口径作为主数字并列出 ANY 处数 —— 判据被放松过
    #    这件事必须始终可见,而不是"改判据直到变绿"然后没人记得。
    print()
    print("=" * 74)
    print("防泄漏：v1 严格 + v2 双判据")
    print("=" * 74)
    g1 = os.path.join(HERE, "leakguard.py")
    g2 = os.path.join(HERE, "leakguard2.py")
    for g in (g1, g2):
        if not os.path.exists(g):
            print("FATAL: 缺 %s —— 没有守卫就没有结论" % g, file=sys.stderr)
            return 1

    verdicts = {}
    fatal = []
    for name, path, na in outputs:
        if na == 0:
            print("  %-12s 跳过(没改记忆文本)" % name)
            verdicts[name] = {"v1": None, "v2": None, "any_leaks": 0}
            continue
        r1 = subprocess.run([sys.executable, g1, base_path, path],
                            capture_output=True, text=True)
        r2 = subprocess.run([sys.executable, g2, base_path, path],
                            capture_output=True, text=True)
        nany = r2.stdout.count("⚠ ANY 泄漏")
        m = [ln for ln in r2.stdout.splitlines() if "ANY-LEAK" in ln]
        nany = 0
        if m:
            try:
                nany = int(m[0].split("ANY-LEAK")[1].split("处")[0].strip())
            except (ValueError, IndexError):
                nany = -1
        tag = {0: "干净", 1: "**SELF 泄漏**", 3: "ANY 泄漏(放行)"}.get(
            r2.returncode, "结构错误")
        print("  %-12s v1(严格)=%d  v2=%d %s"
              % (name, r1.returncode, r2.returncode, tag))
        verdicts[name] = {"v1": r1.returncode, "v2": r2.returncode,
                          "any_leaks": nany}
        if r2.returncode == 1:
            fatal.append(name)
            print(r2.stdout[-1200:])
        elif r2.returncode == 2:
            fatal.append(name)
            print(r2.stdout[-600:])
            print(r2.stderr[-400:])

    if fatal:
        print()
        print("FATAL: %s 检出 SELF 泄漏(或结构错误)—— 文件不可用。" % fatal)
        print("       SELF 泄漏 = 记忆在**以它自己为 gold 的题**上抄了题面,")
        print("       这就是 v3_doc2query 那次翻车的形状。改 anchors.py,别放行。")
        return 1

    vpath = os.path.join(out_dir, "leakguard.json")
    with open(vpath, "w", encoding="utf-8") as f:
        json.dump({
            "_why": "两个判据的裁决都记在案。v1 严格口径是最终报表的主数字；"
                    "v2 的 ANY 处数必须与结论一同呈现,因为判据被放松过。",
            "seed": DRIFT_SEED,
            "verdicts": verdicts,
        }, f, ensure_ascii=False, indent=2)

    loosened = [n for n, v in verdicts.items()
                if v["v2"] == 3 or (v["v1"] not in (None, 0))]
    print()
    if loosened:
        print("⚠ 以下变体靠放松后的判据放行,报表里必须标注：")
        for n in loosened:
            print("    %-12s ANY 泄漏 %d 处" % (n, verdicts[n]["any_leaks"]))
    print("裁决已记入 %s" % vpath)
    print()
    print("SYN-SUITE-OK  %d 份语料写入 %s" % (len(outputs), out_dir))
    return 0


if __name__ == "__main__":
    sys.exit(main())
