# -*- coding: utf-8 -*-
"""纯语义排序台架 —— 不加 scope 过滤、不加词法 RRF。

对每道题,对**全库所有 scope 的所有记忆**算 cosine 并排序,
再算 hit@1 / hit@3。只统计「该答」的题(expect_empty=false 且 gold 非空)。

⛔⛔ 2026-08-26 更正 —— 这里以前写着「主口径与 Rust 侧一致:不加 scope 过滤」,
**后半句是错的,Rust 侧是过滤的**:
  - `haremcore_retrieval/src/semantic/orchestrate.rs:106` 只读
    `active_memory_heads_for(&query.scope)`,别的 scope 根本不进候选池;
  - `semantic/gate.rs:91` 还会在 Read #2 复查
    `head.scope != scope => ScopeMismatch`,当成完整性故障。
⇒ 本台架不过滤是**刻意让题目更难**(decoy scope 一起参与竞争),
   它衡量的是**语义干扰强度**,⛔ 不能拿它的结果去谈「scope 隔离有没有守住」。
   隔离是 Rust 单元测试的事,不是这里的事。
"""
import json


def load_suite(path):
    with open(path, encoding="utf-8") as f:
        s = json.load(f)
    mems = []          # [(mid, text)]
    scope_of = {}
    for sname, sc in s["scopes"].items():
        for m in sc["memories"]:
            mems.append((m["id"], m["text"]))
            scope_of[m["id"]] = sc.get("id", sname)
    probes = []
    for st in s["sets"]:
        for p in st.get("probes", []):
            probes.append(p)
    return mems, probes, scope_of


def answerable(probes):
    return [p for p in probes
            if not p.get("expect_empty") and p.get("gold")]


def rank_all(backend, mems, probes):
    """返回 {pid: [(mid, sim), ...] 降序}"""
    mem_ids = [m[0] for m in mems]
    doc_vecs = backend.embed([m[1] for m in mems], is_query=False)
    q_ids = [p["id"] for p in probes]
    q_vecs = backend.embed([p["query"] for p in probes], is_query=True)
    sims = q_vecs.dot(doc_vecs.T)          # 都已 L2 归一 => 点积即 cosine
    out = {}
    for i, pid in enumerate(q_ids):
        row = sims[i]
        order = sorted(range(len(mem_ids)), key=lambda j: -float(row[j]))
        out[pid] = [(mem_ids[j], float(row[j])) for j in order]
    return out


def hit_at_k(ranked, probes, ks=(1, 3, 5)):
    ans = answerable(probes)
    res = {}
    for k in ks:
        n = 0
        for p in ans:
            top = [m for m, _ in ranked[p["id"]][:k]]
            if any(g in top for g in p["gold"]):
                n += 1
        res[k] = 100.0 * n / len(ans) if ans else 0.0
    res["n"] = len(ans)
    return res


def per_probe_rank(ranked, probes):
    """每道该答题里,最好的那条 gold 排第几(1-based)。"""
    out = {}
    for p in answerable(probes):
        order = [m for m, _ in ranked[p["id"]]]
        best = None
        for g in p["gold"]:
            if g in order:
                r = order.index(g) + 1
                best = r if best is None else min(best, r)
        out[p["id"]] = best
    return out
