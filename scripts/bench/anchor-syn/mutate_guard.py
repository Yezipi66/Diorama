# -*- coding: utf-8 -*-
"""对 leakguard2.py 做突变验红。

⛔ 教训(8-24)：守卫写成"摆设"的五种写法,靠 review 一个都看不出来,
   只有突变能抓。所以本文件先造两个 fixture,再逐个破坏守卫源码,
   要求每个突变都让至少一个 fixture 判错。

fixture：
  POS  M13 挂锚"打算" —— A06「我对未来是怎么打算的」gold 就是 M13
       => 真 self-gold 泄漏,守卫必须 RC=1
  NEG  M13 挂锚"心情" —— B10「我心情不好…」gold 是 M21/M22,不含 M13
       => 只撞**别人**的题,守卫必须 RC=3

  ⭐ 两个 fixture 只差一个词,且都确实撞了题面。第一版 NEG 用了个谁也不撞
     的词,RC=0,那样测不出"SELF 与 ANY 的分流"这条真分支。

⭐ 先跑基线。基线不是 (1, 3) 就地停机 —— 基线错了,后面全部突变结论作废。
"""
import json
import os
import re
import subprocess
import sys
import shutil
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))

REL = 'docs/Hermes/Notes/retrieval_baseline_suite.json'


def find_suite():
    """定位语料：显式实参 > 往上找 Cargo.toml。

    ⛔ 这里曾写死我沙箱里的绝对路径。我这边跑全绿,Owner 那边第一步就崩。
       同 8-24「上传快照 ≠ 仓库 HEAD」是一族：**我的环境不是别人的环境**。
       现在 pack.py 有硬闸,包里出现任何 /app/ 绝对路径就拒绝打包。
    """
    if len(sys.argv) > 1:
        return sys.argv[1]
    root = HERE
    while root != '/' and not os.path.isfile(os.path.join(root, 'Cargo.toml')):
        root = os.path.dirname(root)
    p = os.path.join(root, REL)
    if not os.path.isfile(p):
        print('FATAL: 找不到语料。把本脚本放进仓库里,或显式给路径:\n'
              '  python3 %s <retrieval_baseline_suite.json>'
              % os.path.basename(__file__), file=sys.stderr)
        sys.exit(2)
    return p


BASE = find_suite()


def build_fixture(path, anchor_for_m13, strip_gold=False):
    with open(BASE, encoding='utf-8') as f:
        s = json.load(f)
    for _, sc in s['scopes'].items():
        for d in sc['memories']:
            if d['id'] == 'M13':
                d['text'] = '[%s] %s' % (anchor_for_m13, d['text'])
    if strip_gold:
        # 一份"谁都没有 gold"的语料。SELF 判据在这种输入上恒绿,
        # 所以守卫必须拒绝给结论(RC=2),而不是报"干净"。
        for st in s['sets']:
            for p in st['probes']:
                p['gold'] = []
    with open(path, 'w', encoding='utf-8') as f:
        json.dump(s, f, ensure_ascii=False)


def run(guard, variant):
    r = subprocess.run([sys.executable, guard, BASE, variant],
                       capture_output=True, text=True)
    return r.returncode


def main():
    tmp = tempfile.mkdtemp(prefix='mutguard_')
    pos = os.path.join(tmp, 'pos.json')
    neg = os.path.join(tmp, 'neg.json')
    nog = os.path.join(tmp, 'nogold.json')
    build_fixture(pos, '升学 打算 现在')   # 撞 A06,而 A06 gold = M13
    build_fixture(neg, '升学 心情 现在')   # 撞 B10,而 B10 gold = M21/M22
    build_fixture(nog, '升学 打算 现在', strip_gold=True)   # gold 全空

    guard = os.path.join(HERE, 'leakguard2.py')
    src = open(guard, encoding='utf-8').read()

    print('=' * 72)
    print('基线')
    print('=' * 72)
    bp, bn, bg = run(guard, pos), run(guard, neg), run(guard, nog)
    print('  POS(自己题面泄漏) RC=%d  期望 1' % bp)
    print('  NEG(只撞别人)     RC=%d  期望 3' % bn)
    print('  NOGOLD(gold 全空) RC=%d  期望 2' % bg)
    if (bp, bn, bg) != (1, 3, 2):
        print('\n⛔ 基线不对 —— 后面所有突变结论都不成立,停机。')
        print('   先修 fixture 或守卫,别继续跑。')
        return 2
    print('  基线 OK')

    # (名字, 正则/字面 替换) —— 每一条都必须让 POS 或 NEG 判错
    muts = [
        ('[1] 取消 SELF/ANY 分流(全部当 ANY)',
         'if qid in own:', 'if False:'),
        ('[2] SELF 判据反向(把别人的题当自己的)',
         'if qid in own:', 'if qid not in own:'),
        ('[3] owner 反向表建错(挂到 qid 上而非 gold 上)',
         'owner.setdefault(g, []).append(qid)',
         'owner.setdefault(qid, []).append(g)'),
        ('[4] SELF 泄漏不再致命(降级为警告)',
         '        return 1\n\n    if any_leaks:',
         '        pass\n\n    if any_leaks:'),
        ('[5] added 不减原文(合法重合会被误判成泄漏)',
         'added = ngrams(new_mem[mid]) - ngrams(base_mem.get(mid, ""))',
         'added = ngrams(new_mem[mid])'),
        ('[6] ANY 泄漏静默放行(滑坡不可见)',
         '        return 3', '        return 0'),
        ('[7] 空 owner 表不再拦(SELF 判据变摆设)',
         'if not owner:', 'if False:'),
        ('[8] 跳过所有改写过的记忆(守卫什么都不查)',
         'if new_mem[mid] == base_mem.get(mid):',
         'if True:'),
    ]

    print()
    print('=' * 72)
    print('突变')
    print('=' * 72)
    red = 0
    for name, old, new in muts:
        # 锚点必须真的存在,否则"突变没生效"会被误读成"守卫很稳"
        if src.count(old) < 1:
            print('  %-42s ⛔ 锚点不存在,突变无效' % name)
            continue
        mutated = src.replace(old, new, 1)
        if mutated == src:
            print('  %-42s ⛔ 替换后无变化' % name)
            continue
        gm = os.path.join(tmp, 'g_mut.py')
        with open(gm, 'w', encoding='utf-8') as f:
            f.write(mutated)
        p, n, g = run(gm, pos), run(gm, neg), run(gm, nog)
        caught = (p != 1) or (n != 3) or (g != 2)
        print('  %-42s POS=%d NEG=%d NOGOLD=%d  %s'
              % (name, p, n, g, 'RED ✓' if caught else 'GREEN ⛔漏网'))
        if caught:
            red += 1

    print()
    print('突变 %d/%d 被抓' % (red, len(muts)))
    shutil.rmtree(tmp, ignore_errors=True)
    if red != len(muts):
        print('⛔ 有突变漏网 —— 守卫在那条路径上没有可观察后果,等于摆设。')
        return 1
    print('MUTATION-OK  两个判据都有牙齿')
    return 0


if __name__ == '__main__':
    sys.exit(main())
