#!/usr/bin/env python3
"""把真实 store 的一段会话录成 fixture，供 mock harness 渲染。

数据源是真实的 `~/.diorama/memory.db`，只读打开。产出
`frontend/src/mock/fixtures/recorded-session.json`，形状与后端
`get_session_history` / `group_turns` / `get_chat_status` 的返回一致。

用法：
    python3 scripts/record-fixture.py [session_id] [limit]

不写死任何台词：角色名从真实角色卡查，查不到就回退成 id —— 会话里
引用的卡可能已经不在磁盘上（历史会话），那是数据的事实，不美化。
"""
import glob
import json
import os
import sqlite3
import sys

STORE = os.path.expanduser("~/.diorama/memory.db")
CARDS_DIR = os.path.expanduser("~/.diorama/cards")
OUT = os.path.join(
    os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
    "frontend", "src", "mock", "fixtures", "recorded-session.json",
)


def load_cards() -> dict:
    """真实角色卡：character_id -> name。"""
    cards = {}
    for path in glob.glob(os.path.join(CARDS_DIR, "*.json")):
        with open(path, encoding="utf-8") as fh:
            card = json.load(fh)
        cards[card["character_id"]] = card.get("core", {}).get("name")
    return cards


def main() -> int:
    session = sys.argv[1] if len(sys.argv) > 1 else "story_00000001"
    limit = int(sys.argv[2]) if len(sys.argv) > 2 else 10

    cards = load_cards()
    conn = sqlite3.connect(f"file:{STORE}?mode=ro", uri=True)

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
        history.append(
            {
                "text": body,
                "character_name": None if is_user else cards.get(speaker, speaker),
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
