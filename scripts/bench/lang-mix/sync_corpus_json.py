# -*- coding: utf-8 -*-
"""把 `corpus_en.json` 的数据部分从 `corpus_en.py` 重新生成，并提供一道漂移闸。

为什么要有这个文件
------------------
`corpus_en.json` 是**人读版**（rationale / three_questions / how_to_read 这些
散文只存在于这里），`corpus_en.py` 是**可执行版**（`make_langmix.py` 真正读的
是它）。两边都手写题面和 body 的结果已经发生过一次：

  E01Q / E03Q / E04Q / E05Q 四道题的 json 版本停在了**被 leakguard2 拦下的
  初版**，body 也漂了（json "earns 22 an hour" vs py "earning 22 an hour"）。

⛔ 这个坑和词表是同一个形状 —— `anchors_v1.py` 之所以**刻意不在 Python 里存
第二份词表**、而是去解析 `vocab.rs`，就是因为两份手写副本必然漂移。人读版漂了
比没有更糟：它读起来完全像真的，而它会骗人。

⇒ 所以数据部分不再手写：`memories` / `probes` 由本文件从 `corpus_en.py` +
  `anchors_v1.py` 生成，散文字段原样保留，每条的 `note` 按 id 沿用旧值。

用法
----
    python sync_corpus_json.py            # 只检查，漂了就非零退出
    python sync_corpus_json.py --write    # 重新生成

⭐ `make_langmix.py` 在建库前会调用 `verify()`，漂移时**硬失败**而不是警告 ——
   警告会被滚屏吞掉，而这正是一个「看起来全对」的错误。
"""
import json
import os
import sys

_HERE = os.path.dirname(os.path.abspath(__file__))
if _HERE not in sys.path:
    sys.path.insert(0, _HERE)

import anchors_v1 as V1                                   # noqa: E402
import corpus_en as EN                                    # noqa: E402

JSON_PATH = os.path.join(_HERE, "corpus_en.json")

GENERATED_NOTE = (
    "⛔ `memories` 与 `probes` 两个数组是**生成的**，不要手改 —— "
    "改 corpus_en.py（题面/body）或 anchors_v1.py（类目），"
    "然后跑 `python sync_corpus_json.py --write`。"
    "make_langmix.py 会在建库前校验，漂了直接失败。"
)


def _notes_by_id(arr):
    """沿用旧文件里的人写注释，按 id 对上。"""
    return {x.get("id"): x.get("note") for x in arr or [] if x.get("note")}


def derive(old=None):
    """从可执行版推出 json 的数据部分。返回 (memories, probes)。"""
    old = old or {}
    mem_notes = _notes_by_id(old.get("memories"))
    probe_notes = _notes_by_id(old.get("probes"))

    memories = []
    for mid in sorted(EN.BODIES):
        anchor = V1.ANCHORS_V1.get(mid, "")
        item = {
            "id": mid,
            "subject": EN.SUBJECT.get(mid),
            "body_placeholder": EN.BODIES[mid],
            "categories_zh": anchor.split() if anchor else [],
        }
        if mid in mem_notes:
            item["note"] = mem_notes[mid]
        memories.append(item)

    probes = []
    for p in EN.PROBES:
        item = {
            "id": p["id"],
            "group": p["group"],
            "query": p["query"],
            "gold": list(p.get("gold", [])),
            "forbidden": list(p.get("forbidden", [])),
            "expect_empty": bool(p.get("expect_empty", False)),
        }
        if p.get("cross_pair"):
            item["cross_pair"] = dict(p["cross_pair"])
        # py 侧的 note 是权威（题面为什么这么写的理由写在那边），
        # 只有 py 没写时才回落到 json 的旧注释。
        note = p.get("note") or probe_notes.get(p["id"])
        if note:
            item["note"] = note
        probes.append(item)

    return memories, probes


def _load():
    with open(JSON_PATH, encoding="utf-8") as f:
        return json.load(f)


def verify(path=None):
    """漂移时抛 AssertionError，附上逐条 diff。"""
    global JSON_PATH
    if path:
        JSON_PATH = path
    doc = _load()
    memories, probes = derive(doc)

    bad = []
    for label, want, got in (("memories", memories, doc.get("memories")),
                             ("probes", probes, doc.get("probes"))):
        got = got or []
        wi = {x["id"]: x for x in want}
        gi = {x.get("id"): x for x in got}
        for k in sorted(set(wi) | set(gi)):
            if k not in gi:
                bad.append("%s/%s: json 里缺这条" % (label, k))
            elif k not in wi:
                bad.append("%s/%s: json 里多出这条（py 侧已删）" % (label, k))
            elif wi[k] != gi[k]:
                for f in sorted(set(wi[k]) | set(gi[k])):
                    if wi[k].get(f) != gi[k].get(f):
                        bad.append("%s/%s.%s:\n    py   = %r\n    json = %r"
                                   % (label, k, f, wi[k].get(f), gi[k].get(f)))
    if bad:
        raise AssertionError(
            "corpus_en.json 与 corpus_en.py 已漂移（%d 处）：\n  %s\n"
            "⇒ 跑 `python sync_corpus_json.py --write` 重新生成。\n"
            "⛔ 不要反过来手改 json —— 可执行版才是权威。"
            % (len(bad), "\n  ".join(bad)))
    return len(memories), len(probes)


def write():
    doc = _load()
    memories, probes = derive(doc)
    doc["generated"] = GENERATED_NOTE
    doc["memories"] = memories
    doc["probes"] = probes
    with open(JSON_PATH, "w", encoding="utf-8") as f:
        json.dump(doc, f, ensure_ascii=False, indent=1)
        f.write("\n")
    return len(memories), len(probes)


def main(argv):
    if "--write" in argv:
        n, m = write()
        print("已重新生成 corpus_en.json: %d 条记忆, %d 道题" % (n, m))
        return 0
    try:
        n, m = verify()
    except AssertionError as e:
        print(e)
        return 1
    print("✅ corpus_en.json 与 corpus_en.py 一致: %d 条记忆, %d 道题" % (n, m))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
