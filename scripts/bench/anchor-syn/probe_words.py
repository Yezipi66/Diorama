# -*- coding: utf-8 -*-
"""逐条列出：每条记忆的 4 个锚词各自撞了哪些题面(分 SELF / ANY)。

先看清楚再改词,别手工试错。
"""
import json
import sys
import os
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from anchors import ANCHORS
from leakguard2 import ngrams, load
from mutate_guard import find_suite   # 同一套定位逻辑,别各写各的

base = find_suite()
mem, queries, gold = load(base)
negs = json.load(open(os.path.join(HERE, 'negatives.json'), encoding='utf-8'))
for p in negs['probes']:
    queries[p['id']] = p['query']
    gold[p['id']] = []

owner = {}
for qid, gs in gold.items():
    for g in gs:
        owner.setdefault(g, []).append(qid)

qg = {q: ngrams(t) for q, t in queries.items()}

names = ['orig', 'synA', 'synB', 'wrong']
print('只列出有 SELF 冲突的（这些必须改）')
print()
bad = 0
for mid, row in sorted(ANCHORS.items()):
    own = set(owner.get(mid, []))
    if not own:
        continue
    for i, w in enumerate(row):
        added = ngrams('[%s] %s' % (w, mem[mid])) - ngrams(mem[mid])
        for qid in sorted(own):
            hit = added & qg[qid]
            if hit:
                bad += 1
                print('  %-5s %-5s %-18s 撞 %-5s %-24s  词=%s'
                      % (mid, names[i], w, qid, queries[qid][:22],
                         '/'.join(sorted(hit, key=len, reverse=True)[:2])))
print()
print('SELF 冲突合计 %d 处' % bad)
