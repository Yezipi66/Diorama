# -*- coding: utf-8 -*-
"""v1 封闭词表下的 38 条记忆锚 + 4 条英文记忆锚。

⛔⛔ 这个文件存在的理由是一个**必须先说清的事实**：

    `anchor-syn/anchors.py` 里那套锚（`职业 收入` / `健康 视力` / `饮食禁忌` …）
    是 **v0 的 43 词表**。而**真正发货进 `haremcore_llm/src/vocab.rs` 的是
    v1 的 19 词表**，两者不兼容 —— `vocab.rs` 的测试甚至专门断言
    `assert!(!is_known("饮食禁忌"), "a v0 word must not survive as-is")`。

⇒ 换句话说：**+23.4 点、66.7% 这些历史数字，全部是用 v0 词表测出来的，
   发货的 v1 词表一次都没上过台架。**

这不是一个可以顺手绕过的细节：如果英文记忆用 v1 词、38 条中文记忆用 v0 词，
那 E-anchor 那一组测到的就不是「中文锚能不能救英文 body」，而是
「v1 词和 v0 词混在一个库里会怎样」—— 一个我们根本不想问的问题。

所以本文件把 38 条**全部重挂 v1**，并由 `check()` 机械核对每一个词都在
`vocab.rs` 的表里（**直接解析那个 .rs 文件**，不在这里抄第二份词表 ——
抄一份就等着两边漂移）。

⚠ 重挂的代价是真实的，我不掩饰：v1 比 v0 粗，有些在 v0 下能分开的记忆，
   在 v1 下会拿到**一模一样的锚**。`make_langmix.py` 会把这些碰撞全部打印出来，
   不要跳过那段输出 —— 它是 v1 收敛的账单。
"""
import os
import re

# id -> v1 类目串（0~3 词，与 A/B 拍板一致）
ANCHORS_V1 = {
    # ---- primary: CH-SUWAN ----
    "M01": "身份 财物",
    "M02": "体质 日常",
    "M03": "目标 财物",
    "M04": "眷属",
    "M05": "恐惧 经历",
    "M06": "眷属 日常",
    "M07": "体质 禁忌",
    "M08": "喜好",
    "M09": "体质 禁忌",
    "M10": "技艺 经历",
    "M11": "喜好 日常",
    # ⚠ M12/M13 是「旧决定 vs 新决定」，v0 靠 `旧决定`/`新决定` 两个词分开。
    #    v1 里**没有时间维度的词** —— 这是 19 词表的一个真实盲区。
    #    这里靠语义落点分开（考研=学识，先工作=身份），不靠时间词。
    "M12": "学识 目标",
    "M13": "目标 身份",
    "M14": "相处 雷区",
    "M15": "雷区 亲缘",
    "M16": "恐惧",
    "M17": "体质 日常",
    "M18": "技艺",
    "M19": "技艺 喜好",
    "M20": "情绪 经历",
    "M21": "相处 雷区",
    "M22": "相处",
    "M23": "纪念",
    "M24": "居所",
    "M25": "亲缘",
    "M26": "财物",
    "M27": "禁忌 恐惧",
    "M28": "喜好",
    "M29": "关系 纪念",
    "M30": "相处",
    # ---- decoy: CH-LUCHI ----
    # 诱饵必须**同等对待**（w1_anchor_p 那一课：只给主角色加锚，会把
    # 「诱饵被削弱」伪装成「锚起作用」）
    "D01": "身份",
    "D02": "眷属",
    "D03": "体质 禁忌",
    "D04": "技艺 日常",
    "D05": "目标 学识",
    "D06": "恐惧",
    "D07": "纪念",
    "D08": "喜好",
    # ---- 英文面（本组新增）----
    # ⭐ E01/E02 与 M01/M07 是语义等价孪生 ⇒ **锚也必须逐字相同**。
    #    这不是偷懒：若孪生拿到不同的锚，E-cross 测到的就变成「锚不同带来的差」，
    #    跨语言那个变量会被污染掉。
    "E01": "身份 财物",
    "E02": "体质 禁忌",
    "E03": "身份 日常",
    "E04": "禁忌",
}


def load_vocab_from_rust(root):
    """直接从 `haremcore_llm/src/vocab.rs` 解析 v1 词表。

    ⭐ 故意不在 Python 里存第二份词表 —— 两份词表必然漂移，而漂移的那天
       这个检查会安静地放行错误的词。
    """
    p = os.path.join(root, "crates", "haremcore_llm", "src", "vocab.rs")
    with open(p, encoding="utf-8") as f:
        src = f.read()
    # 表项形如：    ("身份", "职业、头衔、所属势力、社会位置"),
    words = re.findall(r'^\s*\("([^"]+)",\s*"', src, re.M)
    if not words:
        raise RuntimeError("没能从 %s 解析出词表，格式变了？" % p)
    return words, p


def check(root, ids=None):
    """核对：每个词都在 v1 表里、每条 0~3 词、不重复。

    返回 (vocab_path, 词表长度, [碰撞组])；有任何越界词就抛。
    """
    vocab, path = load_vocab_from_rust(root)
    vs = set(vocab)
    bad = []
    for mid, s in ANCHORS_V1.items():
        if ids is not None and mid not in ids:
            continue
        ws = s.split()
        if len(ws) > 3:
            bad.append((mid, s, "超过 3 个词"))
        if len(set(ws)) != len(ws):
            bad.append((mid, s, "同一条里有重复词"))
        for w in ws:
            if w not in vs:
                bad.append((mid, s, "词 %r 不在 v1 表里" % w))
    if bad:
        lines = ["⛔ 锚不合法（v1 词表来自 %s）：" % path]
        lines += ["   %s  %-12s  %s" % b for b in bad]
        raise SystemExit("\n".join(lines))

    # 碰撞统计：哪些记忆拿到了一模一样的锚
    by = {}
    for mid, s in sorted(ANCHORS_V1.items()):
        if ids is not None and mid not in ids:
            continue
        by.setdefault(s, []).append(mid)
    dup = sorted([(s, m) for s, m in by.items() if len(m) > 1])
    return path, len(vocab), dup
