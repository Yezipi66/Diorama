#!/usr/bin/env python3
"""删除开发阶段的 V2 旧会话（清单第 1 项）。

**为什么是一个脚本，而不是一段迁移代码**

所有者的口径是「开发阶段、未发布，不背任何兼容债」：V2 旧会话（`story_00000001`–`022`）
连同它们的数据直接删除，**不写迁移、不做兼容层**。这是一次性的开发机数据清理，
不是产品功能 —— 所以它不该进 `dio_store` 的迁移链（那条链是给已发布的库用的，
每加一个版本都要永久维护）。

**删什么**

`session` 列在 V2 取值里的每一张表，加上通过 `memories` 关联的 `revisions` /
`semantic_mappings`（它们没有 `session` 列）。删除顺序按外键来：外键是
`ON DELETE RESTRICT`，所以先删子表（`revisions` → `memories`）再删父表。

**不删什么**

`lore_revisions`（全局正典，不分会话）、`id_counters`（计数器不回退：删了数据也不该
让新的 turn/memory 复用旧编号，那会让"编号唯一"这条保证变成"编号在某个时间点唯一"）。

**用法**

    python3 scripts/purge-v2-sessions.py            # 只报告，不改（默认）
    python3 scripts/purge-v2-sessions.py --apply    # 真的删，删前自动备份
"""

import argparse
import os
import shutil
import sqlite3
import sys
import time

# V2 是 story_00000001–story_00000022（含）。
V2_LAST = 22
V2_SESSIONS = tuple(f"story_{i:08d}" for i in range(1, V2_LAST + 1))

# 删除顺序：子表在前。`memories` 的 id 与 `proposals` 的 id 是同一个编号空间
# （M-x / P-x 同号），但两者之间没有外键，各自都要删。
DELETE_ORDER = (
    "semantic_mappings",   # 走 revisions，见 delete_semantic_mappings
    "revisions",           # 走 memories
    "memories",
    "proposals",
    "changes",
    "extraction_watermarks",
    "divergence_counters",
    "character_states",
    "character_relationships",
    "marked_memories",
    "role_worlds",
    "retrieval_attributions",
    "state_history",
    "story_acts",
    "world_clock",
    "world_settlements",
    "turn_visibility",
    "unanswered_user_turns",
    "lore_replay_flags",
    "turns",
)


def session_placeholders(n):
    return ",".join("?" * n)


def count_rows(con, table, sessions):
    """该表里属于这些会话的行数；没有 session 列的表返回 None。"""
    cols = [r[1] for r in con.execute(f"pragma table_info({table})")]
    if "session" not in cols:
        return None
    sql = f"select count(*) from {table} where session in ({session_placeholders(len(sessions))})"
    return con.execute(sql, sessions).fetchone()[0]


def report(con, sessions):
    print(f"目标会话：{len(sessions)} 个（story_00000001–{V2_LAST:08d}）")
    total = 0
    for table in DELETE_ORDER:
        n = count_rows(con, table, sessions)
        if n is None:
            continue
        total += n
        print(f"  {table:26s} {n}")
    # 走关联的两张表单独报（它们没有 session 列）
    mem_ids = con.execute(
        f"select id from memories where session in ({session_placeholders(len(sessions))})",
        sessions,
    ).fetchall()
    if mem_ids:
        ids = tuple(m[0] for m in mem_ids)
        ph = ",".join("?" * len(ids))
        revs = con.execute(
            f"select count(*) from revisions where memory in ({ph})", ids
        ).fetchone()[0]
        rev_ids = [
            r[0]
            for r in con.execute(f"select id from revisions where memory in ({ph})", ids)
        ]
        sem = 0
        if rev_ids:
            ph2 = ",".join("?" * len(rev_ids))
            sem = con.execute(
                f"select count(*) from semantic_mappings where revision_id in ({ph2})",
                tuple(rev_ids),
            ).fetchone()[0]
        print(f"  {'revisions':26s} {revs}   (经 memories 关联)")
        print(f"  {'semantic_mappings':26s} {sem}   (经 revisions 关联)")
        total += revs + sem
    print(f"  {'合计':26s} {total}")
    return total


def purge(con, sessions):
    ph = session_placeholders(len(sessions))
    with con:  # 一个事务：要么全删，要么什么都不删
        mem_ids = tuple(
            m[0]
            for m in con.execute(
                f"select id from memories where session in ({ph})", sessions
            )
        )
        if mem_ids:
            mph = ",".join("?" * len(mem_ids))
            rev_ids = tuple(
                r[0]
                for r in con.execute(
                    f"select id from revisions where memory in ({mph})", mem_ids
                )
            )
            if rev_ids:
                rph = ",".join("?" * len(rev_ids))
                n = con.execute(
                    f"delete from semantic_mappings where revision_id in ({rph})", rev_ids
                ).rowcount
                print(f"  semantic_mappings  -{n}")
            n = con.execute(f"delete from revisions where memory in ({mph})", mem_ids).rowcount
            print(f"  revisions          -{n}")
        for table in DELETE_ORDER:
            if table == "semantic_mappings":
                continue  # 上面已经删过（它没有 session 列）
            if count_rows(con, table, sessions) is None:
                continue
            n = con.execute(
                f"delete from {table} where session in ({ph})", sessions
            ).rowcount
            if n:
                print(f"  {table:26s} -{n}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--store", default=os.path.expanduser("~/.diorama/memory.db"))
    ap.add_argument("--apply", action="store_true", help="真的删（默认只报告）")
    args = ap.parse_args()

    if not os.path.exists(args.store):
        print(f"没有这个库：{args.store}", file=sys.stderr)
        return 1

    con = sqlite3.connect(args.store, timeout=30)
    con.execute("pragma foreign_keys = on")

    print(f"库：{args.store}")
    before = report(con, V2_SESSIONS)
    if before == 0:
        print("已经清干净了（幂等：再跑一次不会做任何事）")
        con.close()
        return 0

    if not args.apply:
        print("\n（只报告。加 --apply 才真的删。）")
        con.close()
        return 0

    backup = f"{args.store}.bak-v2purge-{time.strftime('%Y%m%d-%H%M%S')}"
    src = sqlite3.connect(f"file:{args.store}?mode=ro", uri=True)
    dst = sqlite3.connect(backup)
    src.backup(dst)
    dst.close()
    src.close()
    print(f"\n备份：{backup}")

    purge(con, V2_SESSIONS)
    con.execute("vacuum")
    con.close()

    print("\n=== 复核 ===")
    con = sqlite3.connect(f"file:{args.store}?mode=ro", uri=True)
    after = report(con, V2_SESSIONS)
    print(f"  integrity_check: {con.execute('pragma integrity_check').fetchone()[0]}")
    fk = con.execute("pragma foreign_key_check").fetchall()
    print(f"  foreign_key_check: {fk if fk else '（无违规）'}")
    remaining = [
        r[0]
        for r in con.execute("select distinct session from turns order by session")
    ]
    print(f"  剩下的会话：{remaining}")
    con.close()
    return 0 if after == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
