# -*- coding: utf-8 -*-
"""判读 —— **判据在跑之前就定死在这个文件里**，读数出来之后一个字都不许改。

⭐⭐ 本台架最容易骗人的地方（先说清，免得看表的人被骗）：

  1. **n=10（每类）⇒ 一题 10.0 点。** e5 的 top-1 决策裕度实测只有 **0.0072**
     （cos 挤在 0.87±0.01）⇒ 随便动一下 body 文本，第 1 名就会随机重排。
     ⇒ ⛔ **hit@1 单独不构成判决**。本文件要求 hit@1 与 **MRR 同向**才认，
        方向打架一律判 `INCONCLUSIVE`，⛔ 不许挑对自己有利的那个数讲。

  2. **两个口径必须都印。** `rank.py` 是全库排序不过滤 scope；而生产侧
     `orchestrate.rs:106` 只读 `active_memory_heads_for(&query.scope)`。
     ⇒ `scoped`（只在 gold 的 home scope 内排）才是**生产口径＝主数字**；
        `open`（全库）是干扰强度参考。⭐ 本台架的问题正好长在 scope **内部**，
        所以主数字必须是 scoped —— 用 open 当主数字会把「跨 scope 抢第一」
        这种生产里根本不会发生的事算进收益。

  3. **`s3_wrong` 是这套判据的地基。** 类目锚那次实测「挂错类目比不挂还差」
     (40.0 < 43.3)。如果挂错主体也涨分，涨的就不是「主体对上了」，
     而是「多了一截文本」⇒ 那种收益上线后会被挂错主体的记忆同样吃到 ⇒ ⛔ 不算数。
"""

ARMS = ["s0_base", "s1_id", "s2_name", "s3_wrong"]

ARM_LABEL = {
    "s0_base": "生产现状（只有类目锚）",
    "s1_id": "加不透明 ID `char_00000002`",
    "s2_name": "加显示名 `苏晚`",
    "s3_wrong": "⭐ 证伪臂：挂**错**主体",
}

CLS_LABEL = {
    "A": "A 类 · 主体消歧（gold 的主体 ≠ scope 主人）—— 收益面",
    "B": "B 类 · 普通召回（gold 主体 ＝ scope 主人）—— 代价面",
}

# ---- 跑前定死的阈值。⛔ 看到读数之后改这三个数字＝作弊。
ONE_ITEM = 10.0          # n=10 ⇒ 一题 10.0 点，小于一格的差别不是差别
MRR_EPS = 0.05           # MRR 的一格（与 hit@1 一格大致同量级）
RANK_EPS = 0.5           # 平均名次的一格


def mrr(ranked, probes):
    tot = n = 0.0
    for p in probes:
        order = [m for m, _ in ranked.get(p["id"], [])]
        best = None
        for g in p.get("gold") or []:
            if g in order:
                r = order.index(g) + 1
                best = r if best is None else min(best, r)
        n += 1
        if best:
            tot += 1.0 / best
    return tot / n if n else 0.0


def metrics(ranked, probes):
    """一组题的四个数一起算。⛔ 谁也不许单独出场。"""
    n = len(probes)
    if not n:
        return {"n": 0, "h1": 0.0, "h3": 0.0, "mrr": 0.0, "avg": 0.0}
    h1 = h3 = 0
    ranks = []
    for p in probes:
        order = [m for m, _ in ranked.get(p["id"], [])]
        best = None
        for g in p["gold"]:
            if g in order:
                r = order.index(g) + 1
                best = r if best is None else min(best, r)
        if best is None:
            best = len(order) + 1
        ranks.append(best)
        if best <= 1:
            h1 += 1
        if best <= 3:
            h3 += 1
    return {"n": n,
            "h1": 100.0 * h1 / n,
            "h3": 100.0 * h3 / n,
            "mrr": mrr(ranked, probes),
            "avg": sum(ranks) / float(len(ranks))}


def decide(m):
    """m[cls][arm] -> metrics。返回 (verdict, 理由列表)。

    ⛔ 判据顺序有意义：证伪臂先判，它能一票否决后面所有的「涨了」。
    """
    A, B = m.get("A", {}), m.get("B", {})
    if not A or not B or "s0_base" not in A:
        return "NO_DATA", ["读数不全"]

    why = []

    def d(cls_m, arm, key):
        return cls_m[arm][key] - cls_m["s0_base"][key]

    a_name, a_id, a_wrong = d(A, "s2_name", "h1"), d(A, "s1_id", "h1"), d(A, "s3_wrong", "h1")
    a_name_mrr = d(A, "s2_name", "mrr")
    b_name = d(B, "s2_name", "h1")
    b_name_mrr = d(B, "s2_name", "mrr")

    why.append("A 类 hit@1：s1_id %+.1f / s2_name %+.1f / s3_wrong %+.1f（刻度 %.1f）"
               % (a_id, a_name, a_wrong, ONE_ITEM))
    why.append("A 类 MRR：s2_name %+.3f（刻度 %.2f）" % (a_name_mrr, MRR_EPS))
    why.append("B 类 hit@1：s2_name %+.1f，MRR %+.3f" % (b_name, b_name_mrr))

    # 0) 方向打架 —— 最优先，⛔ 不许挑数
    if abs(a_name) >= ONE_ITEM and abs(a_name_mrr) >= MRR_EPS and \
            (a_name > 0) != (a_name_mrr > 0):
        why.append("⛔ A 类的 hit@1 和 MRR **方向相反** ⇒ 这是 n=10 的噪声，不是信号。")
        return "INCONCLUSIVE", why

    # 1) 证伪臂一票否决
    if a_wrong >= ONE_ITEM and (a_name - a_wrong) < ONE_ITEM:
        why.append("⛔⛔ **挂错主体也涨了 %+.1f**，且挂对没比挂错多涨一格 ⇒ "
                   "涨的是「多了一截文本」，不是「主体对上了」。" % a_wrong)
        return "NOT_READING_SUBJECT", why

    # 2) 代价面先看
    if b_name <= -ONE_ITEM or b_name_mrr <= -MRR_EPS:
        why.append("⛔ B 类（占记忆库绝大多数：主体就是卡主人那些）**掉点了** ⇒ "
                   "为少数消歧题付的代价落在多数题上。")
        return "HURTS", why

    # 3) 收益面
    helps = a_name >= ONE_ITEM and a_name_mrr >= MRR_EPS
    if helps and (a_name - a_wrong) >= ONE_ITEM:
        if a_id >= ONE_ITEM and (a_name - a_id) < ONE_ITEM:
            why.append("⚠ **不透明 ID 涨得和显示名一样多** —— ID 没有语义，"
                       "它不该有效 ⇒ 更可能是「多一截结构标记」在起作用，"
                       "与 s3_wrong 同源的怀疑。")
            return "ID_ALSO_HELPS_SUSPECT", why
        return "HELPS_RENDER_REQUIRED", why

    if abs(a_name) < ONE_ITEM and abs(b_name) < ONE_ITEM:
        why.append("➖ 全部落在一格以内 ⇒ 在这个规模上看不出差别。")
        return "NO_EFFECT", why

    why.append("⚠ 有位移但不满足任何一条成立条件。")
    return "INCONCLUSIVE", why


# ⭐ 结论 → 动作。**跑之前就写好**，免得读数出来后现编一个对自己有利的动作。
ACTION = {
    "HELPS_RENDER_REQUIRED": (
        "✅ **`subject_ref` 进 `embedding_text()`，且必须渲染成显示名**（⛔ 不许塞裸 ID）。"
        "落地时三件事一件都不能少：① `MemoryContent::embedding_text()` 改拼装；"
        "② ⛔⛔ **必须同时升 `PREPROCESSING_SCHEMA_VERSION_V2`** —— 不升的话 "
        "`VectorKey=(revision_id, contract_id)` 逐字不变而嵌入文本变了，"
        "旧向量会被**静默复用**（`contract_v2.rs:110` 那条注释说的就是这个）；"
        "③ 全库重嵌的账要先算（这是本结论真正的成本）。"),
    "ID_ALSO_HELPS_SUSPECT": (
        "⚠ **先别上线**。ID 无语义却和名字涨得一样多 ⇒ 涨的多半是结构标记本身。"
        "下一步：加一条 `s4_marker` 臂（只加 `[主体 ]` 空标记，不带任何名字），"
        "它若也涨，本轮全部收益作废。"),
    "NOT_READING_SUBJECT": (
        "⛔ **不进嵌入**。挂错主体也涨 ⇒ 上线后挂错主体的记忆同样吃到这份收益，"
        "而那正是我们要避免的（类目锚已实测过：挂错比不挂更差 40.0 < 43.3）。"
        "`subject_ref` 仍然照拍板挂在 `MemoryContent` 上，只是**不进嵌入文本**，"
        "只当结构化列用（召回后跟着回来 + 将来 MCP 按主体查）。"),
    "HURTS": (
        "⛔ **不进嵌入**，且这条结论比 `NO_EFFECT` 更强：它证明主体串是噪声。"
        "`subject_ref` 只做结构化列。"),
    "NO_EFFECT": (
        "⛔ **不进嵌入**。零收益的改动要付的价是**全库重嵌 + 升 "
        "`PREPROCESSING_SCHEMA_VERSION_V2`** —— 白付。"
        "⇒ `subject_ref` 挂 `MemoryContent` 但**不进 `embedding_text()`**，"
        "`embedding_text()` 与 `PREPROCESSING_SCHEMA_VERSION_V2` 一个字都不用动，"
        "v4 那一刀因此**不动任何既有向量**。⭐ 这是最省的落地形态。"),
    "INCONCLUSIVE": (
        "⚠ **判不了**。⛔ 不许拿它当任何一边的依据。要么把题从 20 道扩到 60 道"
        "（一题 10 点的刻度撑不住这个问题），要么换成裕度更大的模型（bge 的 "
        "top-1 裕度是 e5 的 6 倍）再看。**默认动作＝维持现状：不进嵌入。**"),
    "NO_DATA": ("⛔ 没跑出数。"),
}


def _tbl(rows):
    return "\n".join(rows)


def report(model_name, per_scope, leak_rows, n_a, n_b):
    """per_scope: {"scoped": m, "open": m}，m[cls][arm] -> metrics"""
    L = []
    A = L.append
    A("## %s" % model_name)
    A("")
    A("⛔ **刻度：A 类 n=%d、B 类 n=%d ⇒ 一题 %.1f 点。**小于一格的差别不是差别。"
      % (n_a, n_b, ONE_ITEM))
    A("⛔ e5 的 top-1 决策裕度实测 **0.0072**（cos 挤在 0.87±0.01）⇒ "
      "**hit@1 单独不作判据**，必须与 MRR 同向。")
    A("")

    for kou, title, note in (
        ("scoped", "生产口径（只在 gold 的 home scope 内排）⭐ 主数字",
         "与 `orchestrate.rs:106` 一致：别的 scope 的记忆根本进不了候选池。"
         "本台架的问题长在 scope **内部**，所以这才是该读的那张表。"),
        ("open", "全库口径（不过滤 scope）⚠ 参考",
         "`rank.py` 的默认跑法，比生产**更难**。只读「干扰强度」，"
         "⛔ 不能拿它谈收益，也不能拿它谈隔离。"),
    ):
        m = per_scope.get(kou)
        if not m:
            continue
        A("### %s" % title)
        A("")
        A(note)
        A("")
        for cls in ("A", "B"):
            if cls not in m:
                continue
            A("**%s**" % CLS_LABEL[cls])
            A("")
            A("| 臂 | 说明 | hit@1 | hit@3 | MRR | gold 平均名次 |")
            A("|---|---|---|---|---|---|")
            for arm in ARMS:
                if arm not in m[cls]:
                    continue
                x = m[cls][arm]
                A("| `%s` | %s | **%.1f%%** | %.1f%% | %.3f | %.2f |"
                  % (arm, ARM_LABEL[arm], x["h1"], x["h3"], x["mrr"], x["avg"]))
            A("")

    v, why = decide(per_scope.get("scoped", {}))
    A("### 判读：`%s`" % v)
    A("")
    for w in why:
        A("- " + w)
    A("")
    A("**动作**（跑之前就定好的）：%s" % ACTION.get(v, "?"))
    A("")
    if leak_rows:
        A("### 防泄漏闸门（⛔ 判据没被放松过，这里原样抄出来）")
        A("")
        for r in leak_rows:
            A("- " + r)
        A("")
    return _tbl(L)


def cross_model_note(verdicts):
    """多模型不一致时怎么读。⭐ 规矩：信裕度大的那个。"""
    if len(verdicts) < 2:
        return ""
    uniq = set(verdicts.values())
    L = ["## 跨模型", ""]
    for k, v in verdicts.items():
        L.append("- `%s` → `%s`" % (k, v))
    L.append("")
    if len(uniq) == 1:
        L.append("✅ 两个模型判读一致 ⇒ 结论不依赖于某一个模型的怪癖，可以照动作执行。")
    else:
        L.append("⚠ **两个模型判读不一致。**规矩是**信裕度大的那个**："
                 "bge 的 top-1 决策裕度实测 0.045，是 e5 的 6 倍，"
                 "e5 在 0.0072 的裕度下第 1 名本来就会随机重排。")
        L.append("⛔ 但 e5 是**发货的那个模型**（`onnx.rs` 接的是它）⇒ "
                 "**bge 说好、e5 说没用 ⇒ 线上就是没用**，按 e5 的动作执行；"
                 "反过来 bge 说坏、e5 说好，则按 bge 的动作执行（宁可不做）。")
    L.append("")
    return "\n".join(L)
