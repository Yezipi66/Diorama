#!/usr/bin/env python3
"""Batch conversation runner for Diorama user testing.

Runs a list of characters through N turns each, logging all conversations.
Includes delay between characters to avoid 429 rate limiting.

Usage:
    python3 run_batch.py <turns_per_char> <log_dir> <char_id_1> <char_id_2> ...
"""

import json
import os
import subprocess
import sys
import time
from pathlib import Path

SCRIPT_DIR = Path(__file__).parent
RUNNER = SCRIPT_DIR / "run_conversation.py"
INTER_CHAR_DELAY = 30  # seconds between characters to avoid rate limiting


def run_batch(turns, log_dir, char_ids):
    os.makedirs(log_dir, exist_ok=True)
    results = []

    for i, cid in enumerate(char_ids):
        print(f"[{i+1}/{len(char_ids)}] Running {cid}...", flush=True)
        try:
            result = subprocess.run(
                ["python3", str(RUNNER), cid, str(turns), log_dir, str(100 + i)],
                capture_output=True, text=True, timeout=turns * 180,
            )
            output = result.stdout.strip() if result.stdout else result.stderr.strip()[:200]
            print(output, flush=True)
            results.append({"char_id": cid, "status": "ok", "output": output})
        except subprocess.TimeoutExpired:
            print(f"  TIMEOUT for {cid}", flush=True)
            results.append({"char_id": cid, "status": "timeout"})
        except Exception as e:
            print(f"  ERROR: {e}", flush=True)
            results.append({"char_id": cid, "status": "error", "error": str(e)})

        # Delay between characters to avoid rate limiting
        if i < len(char_ids) - 1:
            time.sleep(INTER_CHAR_DELAY)

    # Summary
    ok = sum(1 for r in results if r["status"] == "ok")
    fail = len(results) - ok
    summary = {"total": len(char_ids), "ok": ok, "failed": fail, "details": results}
    summary_path = os.path.join(log_dir, "batch_summary.json")
    with open(summary_path, "w") as f:
        json.dump(summary, f, ensure_ascii=False, indent=2)
    print(f"\n=== BATCH DONE: {ok}/{len(char_ids)} ok, {fail} failed -> {summary_path}")


if __name__ == "__main__":
    if len(sys.argv) < 4:
        print(f"Usage: {sys.argv[0]} <turns> <log_dir> <char_ids...>")
        sys.exit(1)
    turns = int(sys.argv[1])
    log_dir = sys.argv[2]
    char_ids = sys.argv[3:]
    run_batch(turns, log_dir, char_ids)
