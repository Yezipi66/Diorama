#!/usr/bin/env python3
"""Run a single character conversation via diorama CLI."""

import json
import os
import random
import subprocess
import sys
from pathlib import Path

PROJECT = "/home/surfacepro7/Project/Diorama"
CARDS_DIR = f"{PROJECT}/test_cards"
BIN = f"{PROJECT}/target/release/diorama"
USER_CARD_ID = "user_00000001"

OPENING = [
    "你好,我是路过这儿的旅人。这里有什么特别的吗？",
    "听说这附近有你不寻常的生意？我想找人说说话。",
    "天气不错,适合出门。你也是出来找乐子的吗？",
    "我走了很远的路,就想找个人聊聊天。",
]

FOLLOWUP = [
    "能告诉我更多关于你的事吗？",
    "你在这儿住了多久了？",
    "最近有什么有趣的事情发生吗？",
    "你觉得这里的人怎么样？",
    "有什么我可以帮忙的吗？",
]


def default_env():
    """Build environment from local config, never hardcode secrets."""
    return {
        "DIORAMA_CHAT_ENDPOINT": os.environ.get("DIORAMA_CHAT_ENDPOINT", "https://token.sensenova.cn/v1"),
        "DIORAMA_CHAT_MODEL": os.environ.get("DIORAMA_CHAT_MODEL", "deepseek-v4-pro"),
        "DIORAMA_WRITE_ENDPOINT": os.environ.get("DIORAMA_WRITE_ENDPOINT", "https://token.sensenova.cn/v1"),
        "DIORAMA_WRITE_MODEL": os.environ.get("DIORAMA_WRITE_MODEL", "sensenova-6.8-flash-lite"),
        "DIORAMA_KEY_CHAT": os.environ.get("DIORAMA_KEY_CHAT", ""),
        "DIORAMA_KEY_WRITE": os.environ.get("DIORAMA_KEY_WRITE", ""),
        "DIORAMA_CHAT_TIMEOUT_SECS": "90",
        "DIORAMA_CHAT_THINKING": "off",
    }


def get_character_name(char_id):
    for f in Path(CARDS_DIR).glob("*.json"):
        try:
            with open(f, encoding="utf-8") as fh:
                card = json.load(fh)
                if card.get("character_id") == char_id:
                    return card.get("core", {}).get("name", char_id)
        except (json.JSONDecodeError, IOError):
            continue
    return char_id


def run_conversation(char_id, num_turns, log_dir, seed=None):
    if seed is not None:
        random.seed(seed)

    env = default_env()
    env["DIORAMA_STORE"] = f"{log_dir}/memory.db"

    card_path = Path(CARDS_DIR) / f"{char_id}.json"
    if not card_path.exists():
        return None, 0, [], 0, [f"card not found: {char_id}"]

    user_card_path = Path(CARDS_DIR) / f"{USER_CARD_ID}.json"
    if not user_card_path.exists():
        return None, 0, [], 0, [f"user card not found: {USER_CARD_ID}"]

    messages = [random.choice(OPENING)]
    for _ in range(num_turns - 1):
        messages.append(random.choice(FOLLOWUP))
    messages.append("/quit")
    script = "\n".join(messages) + "\n"

    cmd = [
        BIN, "chat",
        "--cards", str(Path(CARDS_DIR).parent),
        "--character", char_id,
        "--user", USER_CARD_ID,
        "--store", env["DIORAMA_STORE"],
        "--window", "20",
        "--dump-chat", f"{log_dir}/dump_chat.txt",
        "--dump", f"{log_dir}/dump_extract.txt",
    ]

    try:
        result = subprocess.run(
            cmd,
            input=script,
            capture_output=True,
            text=True,
            env={**os.environ, **env},
            timeout=300,
        )
    except subprocess.TimeoutExpired:
        return None, 0, [], 0, ["timeout"]

    output = result.stdout

    replies = []
    for line in output.split("\n"):
        line = line.strip()
        if line.startswith(">") or line.startswith("*") or line.startswith("—"):
            continue
        if line:
            replies.append(line)

    success = len(replies) > 0
    errs = []
    if not success:
        errs.append("no replies parsed")
    if result.returncode != 0:
        errs.append(f"exit code {result.returncode}")

    return output, len(replies), replies, 0, errs


def main():
    import argparse
    parser = argparse.ArgumentParser()
    parser.add_argument("--char", required=True)
    parser.add_argument("--turns", type=int, default=10)
    parser.add_argument("--log-dir", required=True)
    parser.add_argument("--seed", type=int, default=None)
    args = parser.parse_args()

    Path(args.log_dir).mkdir(parents=True, exist_ok=True)

    output, num_replies, replies, _, errs = run_conversation(
        args.char, args.turns, args.log_dir, args.seed
    )

    if output is None:
        print(f"FAILED: {errs}")
        sys.exit(1)

    print(f"OK: {num_replies} replies")
    for e in errs:
        print(f"  WARN: {e}")


if __name__ == "__main__":
    main()
