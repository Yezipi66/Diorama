#!/usr/bin/env python3
"""Analyze collected conversation data from Diorama user test.

Scans all test_data/*/ logs, extracts metrics, and generates a report.
"""

import json
import os
import re
import sys
from collections import Counter, defaultdict
from pathlib import Path

BASE = Path("/home/surfacepro7/Project/Diorama/test_data")


def parse_log(filepath):
    """Parse a conversation log file into structured data."""
    turns = []
    with open(filepath, encoding="utf-8") as f:
        lines = f.readlines()

    current = None
    for line in lines:
        line = line.rstrip('\n')
        if line.startswith("--- Turn "):
            if current:
                turns.append(current)
            m = re.match(r"--- Turn (\d+) ---", line)
            turn_num = int(m.group(1)) if m else 0
            current = {"turn": turn_num, "user": "", "character": ""}
        elif line.startswith("User: ") and current:
            current["user"] = line[6:]
        elif line.startswith("Character: ") and current:
            current["character"] = line[11:]

    if current:
        turns.append(current)

    return turns


def parse_meta(filepath):
    """Parse a .meta.json file."""
    with open(filepath, encoding="utf-8") as f:
        return json.load(f)


def is_zh(text):
    """Check if text is predominantly Chinese."""
    if not text:
        return False
    zh_chars = sum(1 for ch in text if 0x4E00 <= ord(ch) <= 0x9FFF)
    return zh_chars > len(text) * 0.3


def main():
    all_data = []
    meta_data = []

    # Scan all log directories
    for log_dir in sorted(BASE.glob("batch*")):
        # Read batch summary
        summary_file = log_dir / "batch_summary.json"
        if summary_file.exists():
            with open(summary_file) as f:
                summary = json.load(f)
            print(f"=== {log_dir.name}: {summary['ok']}/{summary['total']} ok ===")

        # Read individual meta files
        for meta_file in sorted(log_dir.glob("*.meta.json")):
            meta = parse_meta(meta_file)
            meta_data.append(meta)
            print(f"  {meta['char_id']} ({meta['char_name']}): {meta['turns_completed']}/{meta['turns_expected']} turns, {meta['replies_parsed']} replies, {meta['duration_seconds']}s")

    print(f"\n{'='*60}")
    print(f"TOTAL META ENTRIES: {len(meta_data)}")
    if not meta_data:
        print("No data collected yet.")
        return

    # Aggregate stats
    total_turns = sum(m['turns_completed'] for m in meta_data)
    total_replies = sum(m['replies_parsed'] for m in meta_data)
    total_duration = sum(m['duration_seconds'] for m in meta_data)
    avg_turns = total_turns / len(meta_data)
    avg_duration = total_duration / len(meta_data)

    print(f"Total turns: {total_turns}")
    print(f"Total replies parsed: {total_replies}")
    print(f"Total duration: {total_duration:.0f}s ({total_duration/60:.1f}min)")
    print(f"Avg turns/char: {avg_turns:.1f}")
    print(f"Avg duration/char: {avg_duration:.0f}s ({avg_duration/60:.1f}min)")

    # Reply quality analysis
    print(f"\n{'='*60}")
    print("REPLY QUALITY ANALYSIS")
    print(f"{'='*60}")

    all_replies = []
    zh_replies = 0
    en_replies = 0
    short_replies = 0
    long_replies = 0
    extraction_mentions = 0

    for log_dir in sorted(BASE.glob("batch*")):
        for log_file in sorted(log_dir.glob("*.log")):
            turns = parse_log(log_file)
            for t in turns:
                reply = t['character']
                if not reply or reply.startswith("[NO REPLY"):
                    continue
                all_replies.append(reply)
                reply_len = len(reply)
                if is_zh(reply):
                    zh_replies += 1
                else:
                    en_replies += 1
                if reply_len < 20:
                    short_replies += 1
                elif reply_len > 500:
                    long_replies += 1
                if '记' in reply or 'remember' in reply.lower() or 'recall' in reply.lower():
                    extraction_mentions += 1

    if all_replies:
        lengths = [len(r) for r in all_replies]
        import statistics
        print(f"Total valid replies: {len(all_replies)}")
        print(f"Avg reply length: {statistics.mean(lengths):.0f} chars")
        print(f"Min reply length: {min(lengths)} chars")
        print(f"Max reply length: {max(lengths)} chars")
        print(f"Std dev: {statistics.stdev(lengths):.0f}")
        print(f"\nLanguage: Chinese={zh_replies}, English={en_replies}")
        print(f"Short replies (<20 chars): {short_replies}")
        print(f"Long replies (>500 chars): {long_replies}")
        print(f"Replies mentioning memory/recall: {extraction_mentions}")

    # Cold start analysis
    print(f"\n{'='*60}")
    print("COLD START ANALYSIS")
    print(f"{'='*60}")

    cold_start_chars = 0
    for card_file in Path("/home/surfacepro7/Project/Diorama/test_cards").glob("card_*.json"):
        try:
            with open(card_file) as f:
                card = json.load(f)
            if card.get('cold_start', {}).get('enabled'):
                cold_start_chars += 1
        except Exception:
            pass

    # Check first replies for cold start indicators
    print(f"Characters with cold start enabled: {cold_start_chars}")

    # Check for cold start patterns in first replies
    cold_start_markers = 0
    for log_dir in sorted(BASE.glob("batch*")):
        for log_file in sorted(log_dir.glob("*.log")):
            turns = parse_log(log_file)
            if turns and turns[0]['character']:
                reply = turns[0]['character']
                # Cold start patterns: environment description, action, not just dialogue
                if any(p in reply for p in ['（', '（', 'light', 'door', 'inn', 'road', 'fire', 'table']):
                    cold_start_markers += 1

    print(f"First replies with cold-start indicators: {cold_start_markers}/{len(meta_data)}")

    # Memory extraction analysis
    print(f"\n{'='*60}")
    print("MEMORY EXTRACTION ANALYSIS")
    print(f"{'='*60}")

    for log_dir in sorted(BASE.glob("batch*")):
        for log_file in sorted(log_dir.glob("*_raw.txt")):
            with open(log_file, encoding="utf-8") as f:
                content = f.read()
            # Look for extraction markers
            if '记住' in content:
                print(f"  {log_file.name}: has extraction ('记住')")


if __name__ == "__main__":
    main()
