#!/usr/bin/env python3
"""V3 test analysis: memory KPIs (quantity, duplication, updates, quality,
subject attribution, categories) + chat quality indicators."""
import json, sqlite3, sys, re
from collections import Counter
from pathlib import Path

ROOT = Path("/home/surfacepro7/Project/Diorama")
DB = ROOT / "test_data/v3/char_00000200/memory_v3.db"
CHAT_LOG = ROOT / "test_data/v3/char_00000200/chat.log"

def open_db():
    con = sqlite3.connect(str(DB))
    con.row_factory = sqlite3.Row
    return con

def main():
    print("=" * 70)
    print("V3 USER-PERSPECTIVE TEST — MEMORY & CHAT KPI")
    print("=" * 70)

    con = open_db()
    cur = con.cursor()

    # ── 1. Turn & session stats ──
    cur.execute("SELECT COUNT(*) c, COUNT(DISTINCT session) s FROM turns")
    r = cur.fetchone()
    print(f"\n[turns] total={r['c']} sessions={r['s']}")

    # ── 2. Memory counts ──
    cur.execute("SELECT COUNT(*) c FROM memories WHERE status='Active'")
    active = cur.fetchone()['c']
    cur.execute("SELECT COUNT(*) c FROM memories")
    all_mem = cur.fetchone()['c']
    cur.execute("SELECT COUNT(DISTINCT id) c FROM revisions")
    revs = cur.fetchone()['c']
    cur.execute("SELECT COUNT(*) c FROM revisions WHERE archive_label IS NOT NULL OR effective_label IS NULL")
    archived = cur.fetchone()['c']
    print(f"\n[memories] active={active} total_rows={all_mem} revisions={revs} archived_or_superseded={archived}")

    # ── 3. Bodies: uniqueness / duplication ──
    cur.execute("""
        SELECT m.head, COUNT(*) c 
        FROM memories m JOIN revisions r ON r.memory = m.id
        GROUP BY r.content_body HAVING c > 1
    """)
    dupes = cur.fetchall()
    print(f"\n[duplication] body-level exact dup groups: {len(dupes)}")

    # ── 4. Subject attribution ──
    cur.execute("SELECT subject_ref, COUNT(*) c FROM revisions GROUP BY subject_ref ORDER BY c DESC")
    subjects = cur.fetchall()
    print("\n[subject_ref]")
    for s in subjects:
        print(f"  {s['subject_ref'] or '(empty)'}: {s['c']}")

    # ── 5. Categories ──
    cur.execute("SELECT content_categories, COUNT(*) c FROM revisions GROUP BY content_categories ORDER BY c DESC")
    cats = cur.fetchall()
    print("\n[categories]")
    for c in cats[:15]:
        print(f"  {c['content_categories'] or '(none)'}: {c['c']}")

    # ── 6. source_type / write_mode ──
    cur.execute("SELECT source_type, COUNT(*) c FROM revisions GROUP BY source_type")
    print("\n[source_type]")
    for s in cur.fetchall():
        print(f"  {s['source_type']}: {s['c']}")
    cur.execute("SELECT write_mode, COUNT(*) c FROM revisions GROUP BY write_mode")
    print("[write_mode]")
    for s in cur.fetchall():
        print(f"  {s['write_mode']}: {s['c']}")

    # ── 7. Recent memory heads (sample) ──
    print("\n[memory bodies sample — active heads, newest revisions]")
    cur.execute("""
        SELECT r.content_body, r.subject_ref, r.content_categories 
        FROM revisions r JOIN memories m ON m.id = r.memory
        WHERE m.status='Active' AND r.effective_label IS NOT NULL
        ORDER BY r.seq DESC LIMIT 30
    """)
    for i, row in enumerate(cur.fetchall(), 1):
        body = row['content_body'][:110]
        print(f"  {i:2d}. [{row['subject_ref']}] ({row['content_categories']}) {body}")

    con.close()

    # ── 8. Chat log stats ──
    if CHAT_LOG.exists():
        text = CHAT_LOG.read_text(encoding='utf-8')
        user_msgs = re.findall(r'^\[USER\]: (.*)$', text, re.M)
        char_msgs = re.findall(r'^\[CHAR\]: (.*)$', text, re.M)
        extracts = re.findall(r'^\[EXTRACT\]: (.*)$', text, re.M)
        errs = re.findall(r'^\[ERROR\]: (.*)$', text, re.M)
        print(f"\n[chat.log] user_msgs={len(user_msgs)} char_msgs={len(char_msgs)} "
              f"extract_markers={len(extracts)} errors={len(errs)}")
        avg_user = sum(len(m) for m in user_msgs) / max(len(user_msgs), 1)
        avg_char = sum(len(m) for m in char_msgs) / max(len(char_msgs), 1)
        print(f"  avg user len={avg_user:.0f}c avg char len={avg_char:.0f}c")
        # error classifier
        err_counter = Counter()
        for e in errs:
            if '429' in e: err_counter['429'] += 1
            elif 'timeout' in e: err_counter['timeout'] += 1
            elif 'unreachable' in e or 'transport' in e: err_counter['transport'] += 1
            else: err_counter['other'] += 1
        print(f"  [errors] {dict(err_counter)}")
        for e in extracts[:10]:
            print(f"  EXTRACT: {e[:90]}")

    print("\n" + "=" * 70)
    print("See test_data/v3/char_00000200/ for raw data (chat.log/render.txt/extract.txt)")

if __name__ == '__main__':
    main()
