#!/usr/bin/env python3
"""
make_suite.py -- 生成三份语料变体,全部经 leakguard 把关

    w0_base       原语料 + 24 道新负例
    w1_anchor     全部 38 条加类目锚 + 24 道新负例
    w1_anchor_p   ⛔ 只给主角色加锚、诱饵不加 —— 故意做错的对照组

⭐ 为什么必须有 w1_anchor_p:
   如果只给苏晚的 30 条加锚、陆迟的 8 条不加,那么「主角色赢了」既可能是
   锚起了作用,也可能只是**诱饵被人为削弱了**。两者在数字上长得一模一样。
   w1_anchor 给 38 条全加锚(诱饵也加),w1_anchor_p 是故意留下的坑。
   如果 w1_anchor_p 明显好于 w1_anchor,说明增益里有一部分是假的。

⭐ 锚只写**类目词**(职业/收入/宠物/健康),绝不写题面措辞。
   leakguard.py 会机械核对这一点,写错了直接生成失败。

用法: make_suite.py <base_suite.json> <out_dir>
"""
import json
import sys
import os
import hashlib
import subprocess

# 类目锚。规则:上位词/领域词,不得出现在任何 probe 题面里。
ANCHOR = {
    "M01": "职业 收入", "M02": "健康 视力", "M03": "消费 计划",
    "M04": "宠物", "M05": "恐惧 童年", "M06": "宠物 家务",
    "M07": "健康 饮食禁忌", "M08": "饮食偏好", "M09": "饮食禁忌 健康",
    "M10": "音乐 经历", "M11": "音乐 日常", "M12": "学业 规划 旧决定",
    "M13": "学业 规划 新决定", "M14": "称谓 雷区", "M15": "社交 雷区",
    "M16": "角色 恐惧", "M17": "睡眠 雷雨", "M18": "角色 厨艺",
    "M19": "厨艺 拿手菜", "M20": "工作 情绪 事件", "M21": "安慰方式 雷区",
    "M22": "安慰方式 需求", "M23": "日期 纪念", "M24": "居住 交通",
    "M25": "亲属", "M26": "设备 消费", "M27": "影视 雷区",
    "M28": "气味 偏好", "M29": "角色 纪念", "M30": "沟通 特点",
    # 诱饵必须同等对待,否则增益里混进「诱饵被削弱」的假象
    "D01": "职业", "D02": "宠物", "D03": "健康 饮食禁忌",
    "D04": "音乐 经历", "D05": "学业 规划", "D06": "角色 恐惧",
    "D07": "日期 纪念", "D08": "影视 偏好",
}

HERE = os.path.dirname(os.path.abspath(__file__))


def sha(p):
    with open(p, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def apply_anchor(suite, primary_only):
    primary = suite["scopes"]["primary"]["id"]
    n = 0
    for _, sc in suite["scopes"].items():
        if primary_only and sc["id"] != primary:
            continue
        for d in sc["memories"]:
            a = ANCHOR.get(d["id"])
            if a:
                d["text"] = "[%s] %s" % (a, d["text"])
                n += 1
    return n


def inject_negatives(suite, negs, drop_cross_scope=False):
    probes = []
    for p in negs["probes"]:
        if drop_cross_scope and p["category"] == "cross-scope":
            continue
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


def main():
    if len(sys.argv) != 3:
        print(__doc__)
        return 2
    base_path, out_dir = sys.argv[1], sys.argv[2]
    os.makedirs(out_dir, exist_ok=True)

    with open(base_path, encoding="utf-8") as f:
        base_txt = f.read()
    base = json.loads(base_txt)
    with open(os.path.join(HERE, "negatives.json"), encoding="utf-8") as f:
        negs = json.load(f)

    print("source      : %s" % base_path)
    print("source bytes: %d" % len(base_txt.encode("utf-8")))
    print("source sha  : %s" % sha(base_path))

    ids = set()
    for _, sc in base["scopes"].items():
        for d in sc["memories"]:
            ids.add(d["id"])
    missing = ids - set(ANCHOR)
    if missing:
        print("\nFATAL: 这些记忆没有类目锚: %s" % sorted(missing), file=sys.stderr)
        return 1
    extra = set(ANCHOR) - ids
    if extra:
        print("\nFATAL: 锚表里有语料中不存在的 id: %s" % sorted(extra), file=sys.stderr)
        return 1
    print("锚表覆盖   : %d/%d 条记忆 ✓" % (len(ids), len(ids)))

    existing = set()
    for st in base["sets"]:
        for p in st["probes"]:
            existing.add(p["id"])
    dup = existing & {p["id"] for p in negs["probes"]}
    if dup:
        print("\nFATAL: 新负例 id 与已有 probe 冲突: %s" % sorted(dup), file=sys.stderr)
        return 1
    print("负例 id    : %d 道,无冲突 ✓" % len(negs["probes"]))
    print()

    outputs = []
    for name, primary_only, anchored in (("w0_base", False, False),
                                         ("w1_anchor", False, True),
                                         ("w1_anchor_p", True, True)):
        s = json.loads(base_txt)
        na = apply_anchor(s, primary_only) if anchored else 0
        nn = inject_negatives(s, negs)
        s["suite"] = s.get("suite", "") + "+" + name
        path = os.path.join(out_dir, "suite_%s.json" % name)
        with open(path, "w", encoding="utf-8") as f:
            json.dump(s, f, ensure_ascii=False, indent=2)
        outputs.append((name, path, na, nn))
        print("%-14s -> %s" % (name, os.path.basename(path)))
        print("                加锚 %d 条 / 新增负例 %d 道" % (na, nn))
        print("                sha256 = %s" % sha(path))

    # ---- leakguard 把关 ----
    print()
    print("=" * 78)
    print("交给 LEAKGUARD 把关")
    print("=" * 78)
    guard = os.path.join(HERE, "leakguard.py")
    failed = []
    for name, path, na, nn in outputs:
        if na == 0:
            print("  %-14s 跳过(没改记忆文本)" % name)
            continue
        r = subprocess.run([sys.executable, guard, base_path, path],
                           capture_output=True, text=True)
        ok = r.returncode == 0
        print("  %-14s RC=%d  %s" % (name, r.returncode, "OK" if ok else "**泄漏**"))
        if not ok:
            failed.append(name)
            print(r.stdout[-1500:])

    if failed:
        print()
        print("FATAL: %s 未通过防泄漏检查 -- 已生成的文件不可用" % failed)
        return 1

    print()
    print("SUITE-OK  %d 份语料写入 %s" % (len(outputs), out_dir))
    return 0


if __name__ == "__main__":
    sys.exit(main())
