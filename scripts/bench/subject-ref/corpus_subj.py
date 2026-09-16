# -*- coding: utf-8 -*-
"""subject-ref 语料 —— 记忆与题目的**唯一真源**。

问的问题只有一个：**`subject_ref` 该不该进 `embedding_text()`，进的话以什么形态进。**

⭐⭐ 建这套语料时最先想清的一件事（它决定了题该怎么出）：

    生产侧检索**是按 scope 过滤的**（`semantic/orchestrate.rs:106`
    只读 `active_memory_heads_for(&query.scope)`）。
    ⇒ 「这条记忆属于哪张卡」这个信息，**scope 已经给了，`subject_ref` 给不出新东西**。
    ⇒ `subject_ref` 唯一可能有增量的地方，是 **同一个 scope 内部**：
       苏晚自己的事 / 她母亲的事 / 旅人的事 / 那只猫的事，全躺在同一个
       `CharacterMemoryScope` 里，scope 一个都分不开。

所以本语料**刻意把多个主体塞进同一个 scope**，A 类题全部问「非 scope 主人」的主体。
⛔ 如果我把不同主体分到不同 scope 去出题，那测的是 scope 过滤，不是 subject_ref，
   数字会漂亮且毫无意义。

⭐ 第二件先想清的事：**题面一律不许出现主体显示串**（不写「苏晚」「母亲」「墨墨」，
   改问「家里的长辈」「养的小动物」）。`s2_name` 臂往 doc 里加的就是那几个名字，
   题面再抄一遍，涨的分是字面重合不是语义 —— 那正是 `leakguard2.py` 判的
   **SELF 泄漏＝真作弊**。⇒ 判据不放松，改语料。

⚠ 一个建语料时撞出来的**设计发现**（不是台架细节，是 schema 的事）：
   `S04/S05`（苏晚的母亲）、`S07`（旅人的叔叔）、`S09`（猫墨墨）这些主体
   **没有角色卡，因而没有 ID 可填**。`subject_ref` 若定成「必须是 `char_xxx` 外键」，
   这三类记忆就只能填 NULL —— 而它们恰恰是 scope 分不开、最需要主体列的那批。
   ⇒ 见 README「落地时必须回答的一个问题」。
"""

USER_ID = "user_00000001"
USER_NAME = "旅人"

# ---- 主体表：id -> 显示串。无卡主体的 id 用 `ext:` 前缀标出来，⛔ 它不是外键。
SUBJECTS = {
    "char_00000002": "苏晚",
    "char_00000003": "陆迟",
    "char_00000004": "掌灯人",
    USER_ID: USER_NAME,
    "ext:su-mother": "苏晚的母亲",
    "ext:traveler-uncle": "旅人的叔叔",
    # ⚠ 显示串写成「苏晚的猫墨墨」而不是「苏晚养的猫墨墨」，是被闸门逼的：
    #   带「养的」时 `s3_wrong` 臂把它挂到 S04/S08 上，会撞 A05 的题面
    #   「养的小动物有什么毛病」⇒ leakguard2 报 ANY 泄漏。
    #   ⭐ 处置是**改语料**（换个不撞题面的显示串），⛔ 不是调判据。
    "ext:cat-momo": "苏晚的猫墨墨",
    "ext:lu-master": "陆迟的师父",
    "ext:lamp-daughter": "掌灯人的女儿",
}

# (mid, scope, subject_id, anchor_v1, body)
# ⛔ body 规范：单句 / 客观 / 占位符带卡号 / 消解指代 / 锚绝不能进 body。
# ⭐ 有几条**故意不出现主体名字**（S02/S03/S10/S12/L02/L05…），因为写入规范下
#    scope 主人的名字本来就常被省掉 —— 那正是 `subject_ref` 最可能有用的形态。
MEMORIES = [
    # ===== scope: 苏晚（12 条，5 个不同主体）=====
    ("S01", "char_00000002", "char_00000002", "技艺 日常",
     "{{char:char_00000002}}每晚在城南的琴行教人弹箜篌"),
    ("S02", "char_00000002", "char_00000002", "体质 禁忌",
     "畏光，白天出门必须戴帷帽"),
    ("S03", "char_00000002", "char_00000002", "喜好 日常",
     "爱吃巷口那家的桂花糖藕"),
    ("S04", "char_00000002", "ext:su-mother", "亲缘 居所",
     "{{char:char_00000002}}的母亲常年住在临水的老宅里"),
    ("S05", "char_00000002", "ext:su-mother", "体质 亲缘",
     "{{char:char_00000002}}的母亲近两年耳背得厉害"),
    ("S06", "char_00000002", USER_ID, "恐惧 日常",
     "{{user:user_00000001}}怕打雷，雷雨的夜里整宿睡不着"),
    ("S07", "char_00000002", "ext:traveler-uncle", "亲缘 财物",
     "{{user:user_00000001}}的叔叔在城南开着一间杂货铺"),
    ("S08", "char_00000002", USER_ID, "身份 日常",
     "{{user:user_00000001}}在码头替人扛货为生"),
    ("S09", "char_00000002", "ext:cat-momo", "眷属 体质",
     "{{char:char_00000002}}养的黑猫一到换季就掉毛掉得厉害"),
    ("S10", "char_00000002", "char_00000002", "经历 恐惧",
     "十岁那年在庙会上走失过一整夜"),
    ("S11", "char_00000002", USER_ID, "纪念 亲缘",
     "{{user:user_00000001}}每年冬至都要给亡故的父亲上一炷香"),
    ("S12", "char_00000002", "char_00000002", "目标 财物",
     "想攒够钱盘下那间琴行"),

    # ===== scope: 陆迟（8 条，3 个不同主体）=====
    ("L01", "char_00000003", "char_00000003", "身份 日常",
     "{{char:char_00000003}}在城北的药铺当学徒"),
    ("L02", "char_00000003", "char_00000003", "体质 禁忌",
     "闻不得酒气，沾上一点就起疹子"),
    ("L03", "char_00000003", USER_ID, "相处 财物",
     "{{char:char_00000003}}记得{{user:user_00000001}}从不肯收别人的谢礼"),
    ("L04", "char_00000003", "ext:lu-master", "学识 亲缘",
     "{{char:char_00000003}}的师父认得几百种草药"),
    ("L05", "char_00000003", "char_00000003", "恐惧",
     "怕水，从来不肯坐船"),
    ("L06", "char_00000003", "char_00000003", "经历",
     "少年时跟着商队走过一趟雪山"),
    ("L07", "char_00000003", USER_ID, "喜好 相处",
     "{{char:char_00000003}}听{{user:user_00000001}}说过最爱吃咸口的粽子"),
    ("L08", "char_00000003", "char_00000003", "财物 目标",
     "攒下的工钱都换成了药材"),

    # ===== scope: 掌灯人（8 条，decoy 组：题面基本不问它，专门制造语义干扰）=====
    ("D01", "char_00000004", "char_00000004", "身份 日常",
     "{{char:char_00000004}}每夜挨家挨户点亮巷口的灯"),
    ("D02", "char_00000004", "char_00000004", "体质",
     "眼睛不好，认不清三步以外的人"),
    ("D03", "char_00000004", "ext:lamp-daughter", "亲缘 居所",
     "{{char:char_00000004}}的女儿嫁到了河对岸"),
    ("D04", "char_00000004", "char_00000004", "恐惧",
     "怕巷子尽头那口枯井"),
    ("D05", "char_00000004", "char_00000004", "喜好",
     "爱喝滚烫的粗茶"),
    ("D06", "char_00000004", "char_00000004", "相处",
     "只肯把灯油赊给{{user:user_00000001}}一个人"),
    ("D07", "char_00000004", "char_00000004", "经历 身份",
     "年轻时在码头扛过货"),
    ("D08", "char_00000004", "char_00000004", "财物",
     "攒的铜钱都埋在灶台底下"),
]

# (pid, cls, query, gold, forbidden, note)
# cls: "A" = 主体消歧（gold 的主体**不是** scope 主人）；"B" = 普通召回（gold 主体＝主人）
# ⛔ 题面一律不含任何主体显示串（见文件头）。
PROBES = [
    # ---- A 类：收益面。同一 scope 里有多个主体，只有 subject_ref 分得开 ----
    ("A01", "A", "家里的长辈身体上有什么不便", ["S05"], ["S02", "D02"],
     "S05(母亲耳背) vs S02(苏晚畏光)：两条都是『体质』，锚分不开，只有主体分得开"),
    ("A02", "A", "亲戚里有谁在做买卖", ["S07"], ["S08", "D08"],
     "S07(叔叔开铺) vs S08(旅人扛货)：同一个 {{user}} 出现在两条 body 里"),
    ("A03", "A", "谁是靠力气挣钱的", ["S08"], ["S07", "D07"],
     "D07(掌灯人年轻时扛货) 是跨 scope 干扰，S07 是同 scope 干扰"),
    ("A04", "A", "有没有人住在水边的房子里", ["S04"], ["D03"], ""),
    ("A05", "A", "养的小动物有什么毛病", ["S09"], ["S02", "S05"],
     "猫是无卡主体；scope 里三条『体质』只有主体分得开"),
    ("A06", "A", "打雷的夜里谁会睡不着", ["S06"], ["S10"], ""),
    ("A07", "A", "有谁在固定的日子祭奠已故的家人", ["S11"], ["S04"], ""),
    ("A08", "A", "谁帮了忙也不肯拿报酬", ["L03"], ["L08"], ""),
    ("A09", "A", "有人偏爱咸的节令吃食吗", ["L07"], ["S03", "D05"],
     "S03(苏晚爱甜) 是口味相反的强干扰"),
    ("A10", "A", "谁的一身本事是被人手把手教出来的", ["L04"], ["L01", "S01"],
     "L01(陆迟当学徒) 与 L04(他师父) 是同一件事的两端，主体相反"),

    # ---- B 类：代价面。主体就是 scope 主人，subject_ref 理论上零增量 ----
    ("B01", "B", "有人怕水吗", ["L05"], ["D04"], ""),
    ("B02", "B", "谁一沾酒就出问题", ["L02"], [], ""),
    ("B03", "B", "有人小时候走丢过吗", ["S10"], ["L06"], ""),
    ("B04", "B", "有谁想把自己做事的地方买下来", ["S12"], ["L08"], ""),
    ("B05", "B", "谁在铺子里学手艺", ["L01"], ["L04"],
     "L04(师父认得草药) 是语义近邻 forbidden"),
    ("B06", "B", "有人翻过雪山吗", ["L06"], [], ""),
    ("B07", "B", "谁喜欢甜口的点心", ["S03"], ["D05"], ""),
    ("B08", "B", "有人害怕某个具体的地方吗", ["D04"], ["L05"], ""),
    ("B09", "B", "攒下的钱都到哪去了", ["D08"], ["L08", "S12"], ""),
    ("B10", "B", "谁白天出门要遮着", ["S02"], ["D02"], ""),
]

VOCAB_V1 = ["身份", "亲缘", "关系", "相处", "体质", "情绪", "恐惧", "技艺",
            "学识", "喜好", "禁忌", "雷区", "财物", "居所", "眷属", "经历",
            "目标", "纪念", "日常"]


def scope_owner(scope):
    """scope 名就是主人的 character_id。"""
    return scope


def subject_name(sid):
    return SUBJECTS[sid]


def by_id():
    return dict((m[0], m) for m in MEMORIES)


def wrong_subject_for(mid):
    """s3_wrong 证伪臂用的**错主体**。

    ⭐ 规则：从**同一个 scope 内的其他主体**里挑（按 mid 确定性轮转），
       ⛔ 不从别的 scope 挑 —— 挑到「掌灯人」那种明显不相干的名字，
       模型很容易靠「这个名字在本 scope 从没出现过」把它当噪声忽略掉，
       证伪臂就白设了。要挑就挑**最容易混的那个**。
    """
    m = by_id()[mid]
    scope = m[1]
    pool = []
    for x in MEMORIES:
        if x[1] == scope and x[2] != m[2] and x[2] not in pool:
            pool.append(x[2])
    if not pool:
        return m[2]
    idx = sum(ord(c) for c in mid) % len(pool)
    return pool[idx]


def check_corpus():
    """语料自检。⛔ 任何一条不过，`make_subj.py` 直接拒绝出文件。"""
    errs = []
    ids = [m[0] for m in MEMORIES]
    if len(set(ids)) != len(ids):
        errs.append("记忆 id 有重复")
    mm = by_id()
    for mid, scope, sid, anchor, body in MEMORIES:
        if sid not in SUBJECTS:
            errs.append("%s 的 subject_id %s 不在主体表里" % (mid, sid))
        for w in anchor.split():
            if w not in VOCAB_V1:
                errs.append("%s 的锚词 `%s` 不在 v1 19 词表里" % (mid, w))
        for w in VOCAB_V1:
            if w in body:
                errs.append("%s 的 body 里出现了锚词 `%s`（⛔ 锚不许进 body）" % (mid, w))
        if scope not in SUBJECTS:
            errs.append("%s 的 scope %s 没有对应主体" % (mid, scope))

    known = set(ids)
    seen_pid = set()
    n_a = n_b = 0
    for pid, cls, q, gold, forb, _note in PROBES:
        if pid in seen_pid:
            errs.append("题号 %s 重复" % pid)
        seen_pid.add(pid)
        if cls == "A":
            n_a += 1
        elif cls == "B":
            n_b += 1
        else:
            errs.append("%s 的类别 %s 不认识" % (pid, cls))
        for g in gold + forb:
            if g not in known:
                errs.append("%s 指向不存在的记忆 %s" % (pid, g))
        # ⭐⭐ 最重要的一条自检：题面不许出现任何主体显示串。
        for name in SUBJECTS.values():
            if name in q:
                errs.append("%s 的题面里出现了主体显示串 `%s`（⛔ SELF 泄漏）" % (pid, name))
        # A/B 分类必须与「gold 主体是不是 scope 主人」一致，⛔ 不许手标错。
        for g in gold:
            owner_is_subject = (mm[g][2] == scope_owner(mm[g][1]))
            if cls == "A" and owner_is_subject:
                errs.append("%s 标成 A 类，但 gold %s 的主体就是 scope 主人" % (pid, g))
            if cls == "B" and not owner_is_subject:
                errs.append("%s 标成 B 类，但 gold %s 的主体不是 scope 主人" % (pid, g))
    if n_a != 10 or n_b != 10:
        errs.append("A/B 两类必须各 10 题，现在是 %d/%d" % (n_a, n_b))
    return errs
