# -*- coding: utf-8 -*-
"""耗时测量:拟合  总耗时 ≈ 固定开销 + 单价 × 文本数

⛔ 为什么不能直接「总耗时 ÷ 文本数」:
   那样会把每批的固定开销(session 启动、tensor 分配、图调度)摊进单价里,
   小批量测出来的单价会被系统性高估。我在 aurivox 上犯过这个错 ——
   拿 64 字/3 段的样本外推,6400 字高估了 2.4 倍,根因就是没扣 2.49 秒固定开销。

⛔ 必须先预热:第一次前向含算子 JIT / 内存池初始化,不代表稳态。

模型**加载**耗时(qwen 那 7.8s)是**第三个数**,单独报 —— 它一次会话摊一次,
跟每条文本的边际成本是两回事,读的人关心哪个取决于场景:
   · 常驻服务  => 只看单价
   · 每次冷启动 => 加载费是主角
"""
import time

import numpy as np

BATCHES = [1, 1, 2, 4, 8, 16]   # 头一个 1 是预热,会被丢弃


def measure(backend, sample_texts, is_query=False, warmup=True):
    """返回 dict:fixed_s / per_text_s / raw 观测点。"""
    if not sample_texts:
        raise ValueError("没有样本文本")

    def _run(n):
        texts = [sample_texts[i % len(sample_texts)] for i in range(n)]
        # 加后缀打散,避免命中 CachedBackend 让耗时失真
        texts = ["%s \u200b%d" % (t, i) for i, t in enumerate(texts)]
        t0 = time.perf_counter()
        backend.embed(texts, is_query)
        return time.perf_counter() - t0

    obs = []
    for i, n in enumerate(BATCHES):
        dt = _run(n)
        if warmup and i == 0:
            continue        # 预热,丢弃
        obs.append((n, dt))

    xs = np.array([o[0] for o in obs], dtype=np.float64)
    ys = np.array([o[1] for o in obs], dtype=np.float64)
    if len(obs) >= 2:
        slope, intercept = np.polyfit(xs, ys, 1)
    else:
        slope, intercept = ys[0] / xs[0], 0.0
    return {
        "fixed_s": float(max(intercept, 0.0)),
        "per_text_s": float(max(slope, 0.0)),
        "raw": [(int(a), round(float(b), 4)) for a, b in obs],
    }


def fmt_table(rows):
    """rows: list of (profile, load_s, timing dict, hit1)"""
    out = []
    out.append("=" * 92)
    out.append("表  成本 / 收益 —— 耗时拆成三个数,别把加载费摊进单价")
    out.append("=" * 92)
    out.append("  %-24s %8s %10s %12s %12s %9s" %
               ("模型", "参数量", "加载(s)", "固定/批(ms)", "单价(ms/条)", "hit@1"))
    out.append("  " + "-" * 88)
    for p, load_s, t, hit1 in rows:
        out.append("  %-24s %7sM %10.2f %12.1f %12.1f %8s" % (
            p.name,
            p.params_m if p.params_m is not None else "?",
            load_s,
            t["fixed_s"] * 1000.0,
            t["per_text_s"] * 1000.0,
            ("%.1f%%" % hit1) if hit1 is not None else "-",
        ))
    out.append("")
    out.append("  ⚠ 三个模型的**尺寸、运行时、格式完全共变**,所以这张表")
    out.append("    **不能**用来论证「safetensors 慢」——  qwen 比 e5 大 5 倍、比 bge 大 25 倍,")
    out.append("    慢主要是尺寸的账。要立那个论点,需要同一模型的两种运行时(见 README §混杂)。")
    out.append("  ✅ 这张表**能**支持的结论:纯 CPU 用户花这么多时间,换到了多少 hit@1。")
    return "\n".join(out)
