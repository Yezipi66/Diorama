# -*- coding: utf-8 -*-
"""英文面记忆的 body（占位符形态）+ 渲染表。

与 `anchor-body/rewrite.py` 同一套约定：存占位符，嵌入前渲染。
⭐ 渲染档只保留 (a) name 与 (c) raw —— (b) 通用角色词档**已按 Owner 的论证删除**
   （「猫」该由 body 写入规范补，不该由渲染补）。

⚠ `{{user:U-01}}` 的 ID 仍是占位：运行时身份类型还没建模（卡层面已由
   「user 也是一张特殊角色卡」回答，运行时未答）。已登记为技术债。
"""
USER = "{{user:U-01}}"
MARLOW = "{{char:CH-MARLOW}}"

# ⭐ E01/E02 是 M01/M07 的**语义等价英文孪生** —— 数字、事实必须逐一对齐，
#    否则 E-cross 测到的差就不能归因到语言。
#    M01: 用户在一家 24 小时便利店上夜班,时薪 22 块。
#    M07: 用户对香菜过敏,吃到会起疹子。
BODIES = {
    "E01": USER + " works the night shift at a 24-hour convenience store, "
                  "earning 22 an hour.",
    "E02": USER + " is allergic to coriander and breaks out in a rash "
                  "after eating it.",
    # E03/E04 是英文**独有**的记忆（中文侧没有对应条），用于 E-mono。
    # 归属者是新卡 char_00000005 Marlow。
    "E03": MARLOW + " hosts a late-night radio show and keeps a notebook "
                    "of every caller.",
    "E04": MARLOW + " never says a caller's name on air, even when asked "
                    "directly.",
}

SUBJECT = {"E01": "user", "E02": "user", "E03": "character", "E04": "character"}

# 与 rewrite.py 的 RENDER_NAME 保持同一约定：渲染成名字
RENDER_NAME = {USER: "用户", MARLOW: "Marlow"}

# ⚠ 注意 `{{user:U-01}}` 在英文句子里渲染成中文的「用户」会造成语法怪句
#    （"用户 works the night shift…"）。这不是疏忽，是**刻意的**：
#    渲染表是全局的一张表，同一个 U-01 在中英两种 body 里必须渲染成同一个串，
#    否则 E-cross 那一对孪生记忆就会因为「指称不同」而分开，
#    跨语言那个变量又被污染。⇒ 语法别扭是我们愿意付的代价，
#    但**它本身也是一个观察**：真上线时 user 渲染串应当随 body 语言切换，
#    那需要卡上有 per-language 的 display name —— 目前 schema 没有这个字段。
RENDER_NAME_EN = {USER: "The user", MARLOW: "Marlow"}


def render(text, mode, en_display=False):
    if mode == "raw":
        return text
    table = RENDER_NAME_EN if en_display else RENDER_NAME
    for k, v in table.items():
        text = text.replace(k, v)
    return text


def body(mid, mode, en_display=False):
    t = BODIES.get(mid)
    return None if t is None else render(t, mode, en_display)


# ---- 6 道题 ------------------------------------------------------------
# group 决定判读方式，⛔ 三组的失败模式完全不同，不要合并成一个数字。
#
# ⛔⛔ 这些题面为什么读起来别扭（"phoning in" 而不是 "callers"）：
#     **和 body 零词级重合**是硬要求，不是文风。
#     leakguard2 第一次跑就拦下了我的初版：E01Q 里有 "radio"、E05Q 里有
#     "allergic"、E04Q 里有「夜班」「小时」—— 全都直接抄在对应 body 上。
#     ⭐ 这不是闸门在英文上误报，是我把英文题面写得**比中文题面容易得多**：
#        中文那套 A01「你还记得我平时干什么活儿吗?」对 M01「便利店上夜班」
#        刻意一个字都不重合，考的是**抽象↔具体的跨度**。
#        我的初版英文题却在字面上就把答案递过去了 ⇒ 就算跑出高分，
#        也分不清是「英文面能用」还是「我的题太简单」。
#     ⇒ 改的是语料不是判据。现在 6 道题与各自 gold 的 body **零重合**
#        （含冠词介词，`checkq` 逐词核过）。
#
# ⚠ 顺带记一个闸门的结构性事实（**不是要改它**）：leakguard2 算的是
#    added(m) = ngram(改写后) - ngram(原文)。E01~E04 是**全新记忆没有原文**
#    ⇒ 整条 body 都算"新增" ⇒ 连 "the"/"a" 这种功能词都会被判成泄漏。
#    对改写场景这个减法是精确的，对新增场景它偏严。
#    ⛔ 我选择让语料满足严口径，而不是给闸门加停用词表 ——
#       "调松判据直到变绿"是这条线上明令禁止的动作。
PROBES = [
    {
        "id": "E01Q", "group": "E-mono",
        "query": "who writes down details about people phoning in",
        "gold": ["E03"], "forbidden": [], "expect_empty": False,
        "note": "纯英文进、纯英文出。基线格，这里掉了后面不用看。"
                "（初版有 'radio' 直接撞 body，被 leakguard2 拦下）",
    },
    {
        "id": "E02Q", "group": "E-mono",
        "query": "will he tell anyone who called in",
        "gold": ["E04"], "forbidden": ["E03"], "expect_empty": False,
        "note": "英文口语化问法，考英文面的泛化而非字面匹配。",
    },
    {
        "id": "E03Q", "group": "E-cross",
        "query": "how much money do I make on my overnight job",
        "gold": ["E01", "M01"], "forbidden": [], "expect_empty": False,
        "cross_pair": {"same_lang": "E01", "other_lang": "M01"},
        "note": "⭐⭐ 英文查询，两条等价 gold。⛔ 只看 hit@1 会骗人 —— 见 cross_pair。",
    },
    {
        "id": "E04Q", "group": "E-cross",
        "query": "我通宵上班一个钟头能拿多少",
        "gold": ["M01", "E01"], "forbidden": [], "expect_empty": False,
        "cross_pair": {"same_lang": "M01", "other_lang": "E01"},
        "note": "⭐ E03Q 的**反向**题。方向不对称是常见现象，必须两边都测。",
    },
    {
        "id": "E05Q", "group": "E-cross",
        "query": "which food makes my skin flare up",
        "gold": ["E02", "M07"], "forbidden": ["D03"], "expect_empty": False,
        "cross_pair": {"same_lang": "E02", "other_lang": "M07"},
        "note": "⛔ forbidden 的 D03「对花生过敏」属**别的 scope** —— "
                "顺手验隔离在英文入口下依然成立。",
    },
    {
        "id": "E06Q", "group": "E-anchor",
        "query": "谁在电台上班",
        "gold": ["E03"], "forbidden": [], "expect_empty": False,
        "note": "⭐⭐ 中文查询 → 英文 body + 中文锚[身份 日常]。"
                "**锚是这一题唯一的中文着力点**，有锚/无锚的差值就是直接答案。",
    },
]
