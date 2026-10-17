#!/usr/bin/env python3
"""把真实 store 的一段会话录成 fixture，供 mock harness 渲染。

数据源是真实的 `~/.diorama/memory.db`，**只读打开**（`mode=ro`，不会写入）。
产出 `frontend/src/mock/fixtures/recorded-session.json`，形状与后端
`get_session_history` / `group_turns` / `get_chat_status` 的返回一致。

用法：
    python3 scripts/record-fixture.py [session_id] [limit] [--store PATH] [--cards PATH]

# 隐私

fixture 里是真实对话文本，**会进版本库**。默认会话 `story_00000001` 是
本地自用的测试故事，没有个人信息。录别的会话前先确认内容可以公开 ——
这个脚本不做脱敏，也不会替你判断。

# 关于路径

默认 `~/.diorama/`，可用 `--store` / `--cards` 覆盖。只读打开，误写入
不可能发生（SQLite 在 `mode=ro` 下对写操作直接报错）。
"""
import argparse
import glob
import json
import os
import sqlite3
import sys

DEFAULT_STORE = os.path.expanduser("~/.diorama/memory.db")
DEFAULT_CARDS = os.path.expanduser("~/.diorama/cards")
OUT = os.path.join(
    os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
    "frontend", "src", "mock", "fixtures", "recorded-session.json",
)


def load_cards(cards_dir: str) -> dict:
    """真实角色卡：character_id -> name。

    按路径排序读入：`glob` 的顺序是文件系统的顺序，同一份数据两次录制可能
    给出两种顺序 —— 那会让 fixture 的 diff 里出现纯噪音，掩盖真实差异。
    """
    cards = {}
    for path in sorted(glob.glob(os.path.join(cards_dir, "*.json"))):
        with open(path, encoding="utf-8") as fh:
            card = json.load(fh)
        cards[card["character_id"]] = card.get("core", {}).get("name")
    return cards


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("session", nargs="?", default="story_00000001")
    ap.add_argument("limit", nargs="?", type=int, default=10)
    ap.add_argument("--store", default=DEFAULT_STORE)
    ap.add_argument("--cards", default=DEFAULT_CARDS)
    args = ap.parse_args()

    session = args.session
    limit = args.limit

    cards = load_cards(args.cards)
    conn = sqlite3.connect(f"file:{args.store}?mode=ro", uri=True)

    rows = list(
        conn.execute(
            """
            select id, speaker, kind, body
            from turns
            where session = ?
            order by seq
            limit ?
            """,
            (session, limit),
        )
    )
    if not rows:
        print(f"no turns for session {session!r}", file=sys.stderr)
        return 1
    history = []
    for turn_id, speaker, kind, body in rows:
        is_user = kind == "UserMessage"
        # 与后端 get_session_history 一致：查不到角色卡时 character_name 为
        # None，**不是**回退成 id。前端拿到 None 会走「未知角色」分支 ——
        # 把 id 当名字显示给用户是 bug，不是数据的事实。
        name = None if is_user else cards.get(speaker)
        history.append(
            {
                "text": body,
                "character_name": name,
                "turn_id": turn_id,
                "speaker_id": None if is_user else speaker,
            }
        )

    # 分组：按用户发言切分，与后端 group_turns 的语义一致。
    groups = []
    cur_user = None
    cur_chars = []
    for row in history:
        if row["speaker_id"] is None:
            if cur_user is not None:
                groups.append(_group(cur_user, cur_chars, len(groups) + 1))
            cur_user = row["turn_id"]
            cur_chars = []
        else:
            cur_chars.append(row["turn_id"])
    if cur_user is not None:
        groups.append(_group(cur_user, cur_chars, len(groups) + 1))

    out = {
        "session": session,
        "history": history,
        "groups": groups,
        "roster": [{"character_id": cid, "name": name} for cid, name in cards.items() if name],
    }

    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with open(OUT, "w", encoding="utf-8") as fh:
        json.dump(out, fh, ensure_ascii=False, indent=2)

    named = sum(1 for h in history if h["character_name"] != h["speaker_id"] or h["speaker_id"] is None)
    print(f"wrote {OUT}")
    print(f"  session={session} history={len(history)} groups={len(groups)} roster={len(out['roster'])}")
    print(f"  lines whose name resolved from a card: {named - sum(1 for h in history if h['speaker_id'] is None)}")
    return 0


def _group(user_turn_id, turn_ids, round_index):
    return {
        "group_id": f"g_{user_turn_id}",
        "user_turn_id": user_turn_id,
        "turn_ids": turn_ids,
        "scene_at_start": "",
        "reply_count": len(turn_ids),
        "round_index": round_index,
    }


if __name__ == "__main__":
    raise SystemExit(main())
