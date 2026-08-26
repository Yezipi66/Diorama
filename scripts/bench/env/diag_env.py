# -*- coding: utf-8 -*-
"""diag_env.py -- 查清三件事,别再靠猜:
   1. torch 是不是 CUDA 构建、这台机器有没有 GPU、那套 wheel 占多少磁盘
   2. 这台机器的 CPU / 内存 / swap 现状
   3. ⛔ qwen 的耗时为什么自相矛盾(拟合 164ms/条 vs 逐臂算出来 1650ms/条)
      —— 重测,每批都报 RSS 和 swap 进出量,直接验"换页"这个假设

用法:
    .venv-emb/bin/python scripts/bench/anchor-multi/diag_env.py
    .venv-emb/bin/python scripts/bench/anchor-multi/diag_env.py --skip-model   # 只看环境
"""
import argparse
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))


def find_root(start=None):
    d = os.path.abspath(start or HERE)
    while True:
        if os.path.isfile(os.path.join(d, "Cargo.toml")) and \
           os.path.isdir(os.path.join(d, "crates")):
            return d
        nd = os.path.dirname(d)
        if nd == d:
            return None
        d = nd


def _dir_size(p):
    tot = 0
    for dp, _, fs in os.walk(p):
        for f in fs:
            try:
                tot += os.path.getsize(os.path.join(dp, f))
            except OSError:
                pass
    return tot


def _meminfo():
    out = {}
    try:
        for line in open("/proc/meminfo"):
            k, _, v = line.partition(":")
            out[k] = int(v.split()[0]) * 1024
    except OSError:
        pass
    return out


def _vmstat():
    out = {}
    try:
        for line in open("/proc/vmstat"):
            k, _, v = line.partition(" ")
            out[k] = int(v)
    except OSError:
        pass
    return out


def _rss():
    try:
        for line in open("/proc/self/status"):
            if line.startswith("VmRSS:"):
                return int(line.split()[1]) * 1024
    except OSError:
        pass
    return 0


def gb(n):
    return "%.2f GB" % (n / 1024.0 ** 3)


def section(t):
    print("\n" + "=" * 78)
    print(t)
    print("=" * 78)


def part1_torch():
    section("1  torch 构建 —— 这台机器用得上 CUDA 吗?")
    try:
        import torch
    except Exception as e:
        print("  ⚠ 导入 torch 失败: %s" % e)
        return None
    print("  版本            : %s" % torch.__version__)
    build = getattr(torch.version, "cuda", None)
    print("  CUDA 构建       : %s" % (build or "无(纯 CPU wheel)"))
    avail = torch.cuda.is_available()
    print("  CUDA 可用       : %s" % avail)
    print("  线程数          : %d (torch 默认)" % torch.get_num_threads())

    tdir = os.path.dirname(torch.__file__)
    site = os.path.dirname(tdir)
    tsz = _dir_size(tdir)
    print("  torch 包体积    : %s  (%s)" % (gb(tsz), tdir))
    extra = 0
    for d in sorted(os.listdir(site)):
        if d.startswith("nvidia") or d.startswith("cu"):
            p = os.path.join(site, d)
            if os.path.isdir(p):
                s = _dir_size(p)
                extra += s
                print("    + %-28s %s" % (d, gb(s)))
    if extra:
        print("  CUDA 附带库合计 : %s" % gb(extra))

    print()
    if build and not avail:
        print("  ⛔ CUDA 构建,但这台机器上 CUDA 不可用 => %s 是纯死重。" % gb(tsz + extra))
        print("     换 CPU wheel:")
        print("       .venv-emb/bin/pip install --index-url "
              "https://download.pytorch.org/whl/cpu --force-reinstall torch")
        print()
        print("  ⛔ 但**别指望它让推理变快** —— CPU 算子(oneDNN/MKL)两个 wheel 里是同一套。")
        print("     省的是磁盘和 import 时间。若换完单价确实没变,那本身就是")
        print("     『慢是尺寸的账、不是格式/构建的账』的一条直接证据(零成本 A/B,顺手拿)。")
    elif build and avail:
        print("  ✅ CUDA 构建且可用 —— 没浪费。")
    else:
        print("  ✅ 已经是 CPU wheel。")
    return torch


def part2_machine():
    section("2  机器 —— 内存够不够装下 qwen?")
    model = "?"
    ncpu = os.cpu_count()
    try:
        for line in open("/proc/cpuinfo"):
            if line.startswith("model name"):
                model = line.split(":", 1)[1].strip()
                break
    except OSError:
        pass
    print("  CPU             : %s" % model)
    print("  逻辑核          : %s" % ncpu)

    mi = _meminfo()
    if mi:
        print("  内存总量        : %s" % gb(mi.get("MemTotal", 0)))
        print("  可用            : %s" % gb(mi.get("MemAvailable", 0)))
        st, sf = mi.get("SwapTotal", 0), mi.get("SwapFree", 0)
        print("  swap            : 总 %s / 已用 %s" % (gb(st), gb(st - sf)))
        if st == 0:
            print("    ⚠ 没有 swap => 换页假设不成立,慢另有原因(降频?其它进程?)")
        elif st - sf > 0.5 * 1024 ** 3:
            print("    ⛔ swap 已用超过 0.5G —— 换页是很可能的元凶。")

    vs = _vmstat()
    if vs:
        print("  开机以来换页    : 换入 %d 页 / 换出 %d 页"
              % (vs.get("pswpin", 0), vs.get("pswpout", 0)))
    return mi, vs


def part3_qwen(torch_mod, model_root):
    section("3  ⛔ qwen 耗时自相矛盾 —— 重测,验「换页」假设")
    print("  报告里:拟合单价 164 ms/条,但 w2_synA 62.7s ÷ 38 条 ≈ 1650 ms/条。")
    print("  两个数差 10 倍,至少有一个是错的。下面每批都报 RSS 和 swap 增量。\n")

    sys.path.insert(0, HERE)
    import backends as B
    from profiles import QWEN

    mi0 = _meminfo()
    vs0 = _vmstat()
    print("  加载前 RSS      : %s" % gb(_rss()))
    try:
        bk = B.build(QWEN, model_root)
    except Exception as e:
        print("  ⚠ 加载失败: %s" % e)
        return
    print("  加载耗时        : %.2f s" % bk.load_seconds)
    print("  加载后 RSS      : %s" % gb(_rss()))

    texts = ["用户在一家 24 小时便利店上夜班,时薪 22 块。第 %d 条。" % i
             for i in range(38)]
    import time
    print()
    print("  %-6s %10s %12s %12s %12s" % ("轮", "条数", "耗时(s)", "单价(ms)", "RSS"))
    print("  " + "-" * 58)
    times = []
    for r in range(6):
        t0 = time.perf_counter()
        bk.embed(texts, False)
        dt = time.perf_counter() - t0
        if r > 0:                      # 第 0 轮是预热,不计
            times.append(dt)
        print("  %-6s %10d %12.2f %12.1f %12s%s" % (
            r, len(texts), dt, dt / len(texts) * 1000.0, gb(_rss()),
            "  <- 预热,丢弃" if r == 0 else ""))

    vs1 = _vmstat()
    mi1 = _meminfo()
    din = vs1.get("pswpin", 0) - vs0.get("pswpin", 0)
    dout = vs1.get("pswpout", 0) - vs0.get("pswpout", 0)
    print()
    print("  这段期间换页    : 换入 %d 页 / 换出 %d 页" % (din, dout))
    if mi0 and mi1:
        print("  可用内存变化    : %s -> %s"
              % (gb(mi0.get("MemAvailable", 0)), gb(mi1.get("MemAvailable", 0))))

    print()
    if times:
        lo, hi = min(times), max(times)
        print("  稳定后单价      : %.1f ~ %.1f ms/条" % (lo / 38 * 1000, hi / 38 * 1000))
        if lo > 0 and hi > 2.0 * lo:
            print("  ⛔ 同样的工作量,最慢比最快多 %.1f 倍 => 这台机器上 qwen 的耗时**不稳定**。"
                  % (hi / lo))
            if din + dout > 1000:
                print("     且期间有明显换页 => **内存不够**是元凶。")
                print("     => 报告里 qwen 那一行只能当『至少这么慢』,不是测量值。")
                print("     => 先换 CPU wheel 腾出几个 G 再重测。")
            else:
                print("     但没怎么换页 => 更像热降频或被别的进程抢核。")
                print("     => 重测前先让机器凉一会儿,并确认没有别的重活在跑。")
        else:
            print("  ✅ 稳定。那么报告里 62.7s / 84.8s 那两个臂的慢是**别的原因**,")
            print("     不是 qwen 本身的单价 —— 值得单独查(当时机器上还有什么在跑?)。")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip-model", action="store_true")
    ap.add_argument("--model-root")
    a = ap.parse_args()

    root = find_root()
    model_root = a.model_root or (os.path.join(root, "models") if root else None)

    t = part1_torch()
    part2_machine()
    if not a.skip_model:
        if t is None:
            print("\n(没有 torch,跳过第 3 节)")
        elif not model_root or not os.path.isdir(model_root):
            print("\n(找不到 models 目录,跳过第 3 节)")
        else:
            part3_qwen(t, model_root)
    print("\nDIAG-DONE")
    return 0


if __name__ == "__main__":
    sys.exit(main())
