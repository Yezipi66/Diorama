#!/usr/bin/env python3
"""Quick analysis of collected conversation data."""

import json
import os
import re
import sqlite3
from collections import Counter
from pathlib import Path

BASE = Path("/home/surfacepro7/Project/Diorama")
DATA = BASE / "test_data"
CARDS = BASE / "test_cards"
DB = "/home/surfacepro7/.diorama/memory.db"


def analyze_conversations():
    """Analyze conversation logs for quality metrics."""
    results = []
    
    for meta_file in sorted(DATA.glob("*/**/*.meta.json")):
        with open(meta_file) as f:
            meta = json.load(f)
        
        log_file = Path(str(meta['log_path'])) if not meta['log_path'].startswith('/') else Path(meta['log_path'])
        if not log_file.exists():
            continue
        
        with open(log_file, encoding='utf-8') as f:
            content = f.read()
        
        # Parse turns
        turns = re.findall(r'--- Turn (\d+) ---\nUser: (.+?)\nCharacter: (.+?)(?=\n\n---|\n\n===)', content, re.DOTALL)
        
        success = 0
        error_429 = 0
        reply_lengths = []
        
        for turn_num, user_msg, char_reply in turns:
            if 'HTTP 429' in char_reply:
                error_429 += 1
            else:
                success += 1
                reply_lengths.append(len(char_reply))
        
        results.append({
            'char_id': meta['char_id'],
            'char_name': meta['char_name'],
            'turns': meta['turns_completed'],
            'success': success,
            'errors': error_429,
            'success_rate': success / meta['turns_completed'] if meta['turns_completed'] > 0 else 0,
            'avg_reply_len': sum(reply_lengths) / len(reply_lengths) if reply_lengths else 0,
            'duration': meta['duration_seconds'],
        })
    
    return results


def analyze_memory():
    """Analyze the memory database."""
    if not os.path.exists(DB):
        return {}
    
    conn = sqlite3.connect(DB)
    cur = conn.cursor()
    
    # Total memories
    cur.execute("SELECT count(*) FROM memories")
    total_memories = cur.fetchone()[0]
    
    # By character
    cur.execute("SELECT character, count(*) FROM memories GROUP BY character")
    by_char = {r[0]: r[1] for r in cur.fetchall()}
    
    # Proposals by status
    cur.execute("SELECT status_kind, count(*) FROM proposals GROUP BY status_kind")
    by_status = {r[0]: r[1] for r in cur.fetchall()}
    
    # Categories distribution
    cur.execute("SELECT content_categories, count(*) FROM proposals GROUP BY content_categories")
    by_cat = {r[0]: r[1] for r in cur.fetchall()}
    
    # Watermarks
    cur.execute("SELECT session, character, through FROM extraction_watermarks")
    watermarks = [(r[0], r[1], r[2]) for r in cur.fetchall()]
    
    # Sample memories
    cur.execute("SELECT character, head FROM memories ORDER BY id LIMIT 10")
    sample_memories = [(r[0], r[1]) for r in cur.fetchall()]
    
    conn.close()
    
    return {
        'total_memories': total_memories,
        'by_character': by_char,
        'by_status': by_status,
        'by_category': by_cat,
        'watermarks': watermarks,
        'sample_memories': sample_memories,
    }


def main():
    print("=" * 60)
    print("DIORAMA USER TEST - ANALYSIS REPORT")
    print("=" * 60)
    
    # Conversation analysis
    print("\n## CONVERSATION DATA")
    print("-" * 40)
    
    results = analyze_conversations()
    print(f"Conversations analyzed: {len(results)}")
    
    if results:
        total_turns = sum(r['turns'] for r in results)
        total_success = sum(r['success'] for r in results)
        total_errors = sum(r['errors'] for r in results)
        total_duration = sum(r['duration'] for r in results)
        
        print(f"Total turns: {total_turns}")
        print(f"Successful replies: {total_success} ({total_success/total_turns*100:.1f}%)")
        print(f"429 errors: {total_errors} ({total_errors/total_turns*100:.1f}%)")
        print(f"Total duration: {total_duration:.0f}s ({total_duration/60:.1f}min)")
        
        # Per-character breakdown
        print("\nPer-character breakdown:")
        for r in sorted(results, key=lambda x: x['char_name']):
            rate = f"{r['success_rate']*100:.0f}%"
            print(f"  {r['char_name']}: {r['turns']} turns, {r['success']} success ({rate}), {r['errors']} 429s, {r['duration']:.0f}s")
        
        # Reply length stats
        all_lens = []
        for r in results:
            if r['avg_reply_len'] > 0:
                all_lens.append(r['avg_reply_len'])
        if all_lens:
            import statistics
            print(f"\nReply length stats:")
            print(f"  Avg per char: {statistics.mean(all_lens):.0f} chars")
            print(f"  Min: {min(all_lens):.0f}, Max: {max(all_lens):.0f}")
    
    # Memory analysis
    print("\n## MEMORY DATABASE")
    print("-" * 40)
    
    mem = analyze_memory()
    if mem:
        print(f"Total memories: {mem['total_memories']}")
        print(f"\nBy character:")
        for char, count in sorted(mem['by_character'].items()):
            print(f"  {char}: {count} memories")
        
        print(f"\nProposal statuses:")
        for status, count in sorted(mem['by_status'].items()):
            print(f"  {status}: {count}")
        
        print(f"\nCategories:")
        for cat, count in sorted(mem['by_category'].items(), key=lambda x: -x[1]):
            print(f"  {cat}: {count}")
        
        print(f"\nExtraction watermarks:")
        for session, char, through in mem['watermarks']:
            print(f"  {session}/{char}: through turn {through}")
        
        print(f"\nSample memories:")
        for char, head in mem['sample_memories'][:5]:
            print(f"  [{char}] {head[:60]}...")
    
    # Character card diversity
    print("\n## CHARACTER CARD DIVERSITY")
    print("-" * 40)
    
    cards = []
    for card_file in sorted(CARDS.glob("card_*.json")):
        try:
            with open(card_file) as f:
                card = json.load(f)
            cards.append(card)
        except:
            pass
    
    print(f"Total cards: {len(cards)}")
    
    # Language
    zh = sum(1 for c in cards if any(ord(ch) > 0x4E00 for ch in c['core']['name']))
    en = len(cards) - zh
    print(f"Chinese: {zh}, English: {en}")
    
    # Species
    species = Counter(c['core']['species'] for c in cards)
    print(f"Species: {len(species)} unique")
    for sp, cnt in species.most_common(5):
        print(f"  {sp}: {cnt}")
    
    # Cold start
    cold_on = sum(1 for c in cards if c.get('cold_start', {}).get('enabled'))
    print(f"\nCold start enabled: {cold_on}/{len(cards)} ({cold_on/len(cards)*100:.0f}%)")
    
    # Expiry policies
    expiries = Counter()
    for c in cards:
        if c.get('cold_start', {}).get('enabled'):
            ep = c['cold_start'].get('expiry_policy', 'unknown')
            expiries[str(ep)] += 1
    print(f"Expiry policies: {len(expiries)} unique")
    for ep, cnt in expiries.most_common():
        print(f"  {ep}: {cnt}")


if __name__ == "__main__":
    main()
