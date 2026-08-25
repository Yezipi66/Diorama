#!/usr/bin/env python3
"""
collect_env.py -- 采集这台机器上的「测试环境事实」,生成一份可对外引用的 BENCH_ENV.md

设计原则(为什么长这样):
  1. 一个字都不许我(助手)手写。凡是版本号/CPU 型号/文件哈希,全部**读出来**。
     读不到就写「未采集」并在末尾列出来,绝不猜、绝不留占位符冒充真值。
  2. 模型用 sha256 钉死。对外宣传时「我们用的是 bge-small-zh-v1.5」是句空话,
     因为同名权重有多个版本;钉哈希才是可复现的。
  3. 延迟数字**不在这里现测**(要加载模型,慢)。从 run_bench 的输出日志解析,
     没给日志就把表留空并标注 —— 宁可空着也不填旧数。

用法:
  python3 collect_env.py --repo <仓库根> [--latency-from run_bench.log] [--out <路径>]
"""

import argparse
import hashlib
import json
import os
import platform
import re
import subprocess
import sys
from datetime import datetime, timezone

# ---------------------------------------------------------------- 采集小工具

MISSING = []  # 未采集到的字段,最后统一列出


def miss(label, why=""):
    MISSING.append(f"{label}{(' -- ' + why) if why else ''}")
    return "_未采集_"


def read_text(path, limit=None):
    try:
        with open(path, "r", encoding="utf-8", errors="replace") as f:
            return f.read(limit) if limit else f.read()
    except Exception:
        return None


def run(cmd, timeout=20):
    """跑一个命令拿 stdout。失败一律返回 None,不抛。"""
    try:
        p = subprocess.run(
            cmd, capture_output=True, text=True, timeout=timeout, check=False
        )
        out = (p.stdout or "").strip()
        return out if out else None
    except Exception:
        return None


def sha256_file(path, chunk=1 << 20):
    try:
        h = hashlib.sha256()
        with open(path, "rb") as f:
            while True:
                b = f.read(chunk)
                if not b:
                    break
                h.update(b)
        return h.hexdigest()
    except Exception:
        return None


def dir_size(path):
    total = 0
    try:
        for root, _dirs, files in os.walk(path):
            for fn in files:
                try:
                    total += os.path.getsize(os.path.join(root, fn))
                except OSError:
                    pass
    except Exception:
        return None
    return total


def human(n):
    if n is None:
        return "_未采集_"
    for unit in ("B", "KiB", "MiB", "GiB"):
        if n < 1024 or unit == "GiB":
            return f"{n:.0f} {unit}" if unit == "B" else f"{n/1.0:.1f} {unit}"
        n /= 1024.0
    return str(n)


def human2(n):
    """更常规的 92 MiB 这种写法"""
    if n is None:
        return "_未采集_"
    f = float(n)
    for unit in ("B", "KiB", "MiB", "GiB"):
        if f < 1024 or unit == "GiB":
            return f"{f:.1f} {unit}" if unit != "B" else f"{int(f)} B"
        f /= 1024.0
    return str(n)


# ---------------------------------------------------------------- 各段采集


def collect_host():
    d = {}
    # CPU 型号 / 核数
    cpuinfo = read_text("/proc/cpuinfo")
    if cpuinfo:
        m = re.search(r"^model name\s*:\s*(.+)$", cpuinfo, re.M)
        d["cpu_model"] = m.group(1).strip() if m else miss("CPU 型号")
        d["cpu_logical"] = str(len(re.findall(r"^processor\s*:", cpuinfo, re.M)))
        mf = re.findall(r"^flags\s*:\s*(.+)$", cpuinfo, re.M)
        if mf:
            flags = set(mf[0].split())
            simd = [
                f
                for f in ("avx512f", "avx2", "avx", "fma", "sse4_2")
                if f in flags
            ]
            # SIMD 直接决定 CPU 推理速度,是延迟数字能不能跨机器比的关键
            d["cpu_simd"] = " ".join(simd) if simd else "(无 avx/sse4.2)"
        else:
            d["cpu_simd"] = miss("CPU SIMD flags")
    else:
        d["cpu_model"] = miss("CPU 型号", "/proc/cpuinfo 不可读")
        d["cpu_logical"] = miss("CPU 核数")
        d["cpu_simd"] = miss("CPU SIMD flags")

    meminfo = read_text("/proc/meminfo")
    if meminfo:
        m = re.search(r"^MemTotal:\s*(\d+) kB", meminfo, re.M)
        d["mem_total"] = f"{int(m.group(1))/1024/1024:.1f} GiB" if m else miss("内存")
    else:
        d["mem_total"] = miss("内存")

    # GPU:这套数字的全部意义就在于「没有 GPU」,所以必须证明,不能默认
    gpu_signals = []
    try:
        for n in os.listdir("/dev"):
            if n.startswith("nvidia") or n.startswith("kfd"):
                gpu_signals.append("/dev/" + n)
    except Exception:
        pass
    smi = run(["nvidia-smi", "--query-gpu=name", "--format=csv,noheader"])
    if smi:
        gpu_signals.append("nvidia-smi: " + smi.replace("\n", ", "))
    d["gpu"] = ("检测到: " + "; ".join(gpu_signals)) if gpu_signals else (
        "**无独立 GPU**(未发现 /dev/nvidia*、nvidia-smi 不可用)"
    )

    osrel = read_text("/etc/os-release") or ""
    m = re.search(r'^PRETTY_NAME="?(.*?)"?$', osrel, re.M)
    d["os"] = m.group(1) if m else miss("发行版")
    d["kernel"] = platform.release() or miss("内核版本")
    d["arch"] = platform.machine() or miss("架构")
    return d


DIST_NAMES = [
    "torch",
    "transformers",
    "tokenizers",
    "onnxruntime",
    "numpy",
    "safetensors",
    "huggingface-hub",
    "sentence-transformers",
]


def collect_python(py_exe):
    """在**目标解释器**里取版本 —— 不能用当前解释器,venv 才是真正跑 bench 的那个。"""
    probe = (
        "import json,sys\n"
        "out={'python':sys.version.split()[0],'exe':sys.executable,'pkgs':{}}\n"
        "try:\n"
        "    from importlib.metadata import version,PackageNotFoundError\n"
        "except Exception:\n"
        "    version=None\n"
        "names=" + json.dumps(DIST_NAMES) + "\n"
        "for n in names:\n"
        "    v=None\n"
        "    if version is not None:\n"
        "        try: v=version(n)\n"
        "        except Exception: v=None\n"
        "    out['pkgs'][n]=v\n"
        "try:\n"
        "    import onnxruntime as ort\n"
        "    out['ort_providers']=list(ort.get_available_providers())\n"
        "    out['ort_version']=ort.__version__\n"
        "except Exception as e:\n"
        "    out['ort_providers']=None\n"
        "try:\n"
        "    import torch\n"
        "    out['torch_threads']=torch.get_num_threads()\n"
        "    out['torch_cuda']=bool(torch.cuda.is_available())\n"
        "except Exception:\n"
        "    pass\n"
        "print(json.dumps(out))\n"
    )
    out = run([py_exe, "-c", probe], timeout=120)
    if not out:
        return None
    try:
        return json.loads(out.strip().splitlines()[-1])
    except Exception:
        return None


def collect_rust(repo):
    d = {}
    d["rustc"] = run(["rustc", "--version"]) or miss("rustc 版本")
    d["cargo"] = run(["cargo", "--version"]) or miss("cargo 版本")
    # git 提交 —— 对外引用必须能定位到代码的哪一刻
    head = run(["git", "-C", repo, "rev-parse", "HEAD"])
    d["commit"] = head or miss("git HEAD")
    st = run(["git", "-C", repo, "status", "--porcelain"])
    if st is None:
        d["dirty"] = miss("git status")
    else:
        d["dirty"] = "干净(无未提交改动)" if st.strip() == "" else (
            f"**有 {len(st.strip().splitlines())} 处未提交改动** -- 结果不可复现,发布前请先提交"
        )
    # onnxruntime 动态库:Rust 侧用的是它,和 Python 的 onnxruntime 包不是一个东西
    cands = []
    for base in ("/usr/lib/x86_64-linux-gnu", "/usr/local/lib", "/usr/lib"):
        try:
            for n in os.listdir(base):
                if n.startswith("libonnxruntime.so"):
                    cands.append(os.path.join(base, n))
        except Exception:
            pass
    env_dylib = os.environ.get("ORT_DYLIB_PATH")
    if env_dylib:
        cands.insert(0, env_dylib + "  (ORT_DYLIB_PATH)")
    d["ort_dylib"] = "; ".join(sorted(set(cands))) if cands else miss(
        "libonnxruntime 动态库"
    )
    return d


# 主权重文件名候选:钉哈希用
WEIGHT_CANDIDATES = ("model.onnx", "model.safetensors", "pytorch_model.bin")


def collect_models(models_dir):
    rows = []
    if not os.path.isdir(models_dir):
        miss("模型目录", models_dir + " 不存在")
        return rows
    for name in sorted(os.listdir(models_dir)):
        p = os.path.join(models_dir, name)
        if not os.path.isdir(p):
            continue
        r = {"name": name, "size": dir_size(p)}
        # 维度/pooling 从 config.json 读,不靠记忆
        cfg = read_text(os.path.join(p, "config.json"))
        r["dim"] = "_未采集_"
        r["arch"] = "_未采集_"
        if cfg:
            try:
                j = json.loads(cfg)
                r["dim"] = str(j.get("hidden_size") or j.get("d_model") or "_未采集_")
                a = j.get("architectures")
                r["arch"] = ", ".join(a) if isinstance(a, list) else str(
                    j.get("model_type") or "_未采集_"
                )
            except Exception:
                pass
        # 权重 sha256
        r["weight"] = None
        r["sha256"] = None
        for w in WEIGHT_CANDIDATES:
            wp = os.path.join(p, w)
            if os.path.isfile(wp):
                r["weight"] = w
                r["sha256"] = sha256_file(wp)
                r["weight_size"] = os.path.getsize(wp)
                break
        rows.append(r)
    return rows


LAT_HEADER = re.compile(r"backend\s+加载ms\s+全库")
# 形如:  bge-small-zh-v1.5      158    163    4.3    2.6  [3.5]
# ⭐ 第 6 列(查询 p95)是后加的。老日志只有 5 列,必须照样吃 ——
#   否则升级脚本会把历史日志静默判成「解析不到」,表直接空掉。
LAT_ROW = re.compile(
    r"^\s{2,}(\S+)\s+(\d+)\s+(\d+)\s+([\d.]+)\s+([\d.]+)(?:\s+([\d.]+))?\s*$"
)


METRICS = ("加载", "全库编码", "单条文档", "查询 p50", "查询 p95")


def _parse_one_log(log_path):
    """从一份 run_bench.sh 输出里把延迟表搬出来。解析不到返回 None。"""
    txt = read_text(log_path)
    if txt is None:
        return None
    lines = txt.splitlines()
    start = None
    for i, ln in enumerate(lines):
        if LAT_HEADER.search(ln):
            start = i + 1
            break
    if start is None:
        return None
    rows = []
    for ln in lines[start:]:
        if not ln.strip():
            if rows:
                break
            continue
        m = LAT_ROW.match(ln)
        if m:
            rows.append(list(m.groups()))
        elif rows:
            break
    return rows or None


def median(vals):
    s = sorted(vals)
    n = len(s)
    if n == 0:
        return None
    return s[n // 2] if n % 2 else (s[n // 2 - 1] + s[n // 2]) / 2.0


def collect_latency(log_paths):
    """
    ⭐ 多轮聚合。这是本脚本 r2 的核心改动,原因见 RUN.md:
    实测同一台机器同一天,qwen3 的「单条文档编码」跨两轮相差 8 倍
    (242.7ms vs 1993.4ms)。**单次采样不是测量值。**
    一份准备对外发布的文件里,不能把单次采样印成事实。

    返回 {"runs": n, "files": [...], "backends": {name: {metric: [v,...]}}}
    解析不到任何一轮 -> None。
    """
    parsed = []
    for p in log_paths:
        rows = _parse_one_log(p)
        if rows:
            parsed.append((p, rows))
    if not parsed:
        return None
    backends = {}
    for _p, rows in parsed:
        for r in rows:
            name = r[0]
            slot = backends.setdefault(name, {m: [] for m in METRICS})
            # ⭐ r[5](p95)在老日志里是 None。**不补、不猜、不用 p50 顶替** ——
            #   缺的样本就是没有,后面按「该指标实际样本数」单独显示。
            for m, raw in zip(METRICS, r[1:6]):
                if raw is None:
                    continue
                slot[m].append(float(raw))

    # ⛔⛔ 陈旧 ≠ 稳定(真实事故:BENCH_ONLY 跳过 qwen3,但延迟表 glob 了整个
    #   目录,把上一次的行原样重印三遍。聚合器看到「三轮完全一样」判定为
    #   波动<2倍 => 一个已知的 ×8.2 异常值被自己的工具洗成了可对外引用的稳定值。)
    # 判据粒度很关键:单个指标撞相同是正常的(p95 3.0/3.0);
    #   但**所有计时器同时逐位相同**在物理上不可能 => 一定是没重跑。
    stale = []
    for name, slot in backends.items():
        multi = [v for v in slot.values() if len(v) >= 2]
        if not multi:
            continue
        if all(len(set(v)) == 1 for v in multi) and len(multi) >= 2:
            stale.append(name)
    return {
        "runs": len(parsed),
        "files": [p for p, _ in parsed],
        "backends": backends,
        "stale": stale,
    }


def spread_ratio(vals):
    """最大/最小。用于回答「这个数字稳不稳」——单个数字回答不了这个问题。"""
    vals = [v for v in vals if v is not None]
    if len(vals) < 2:
        return None
    lo = min(vals)
    if lo <= 0:
        return None
    return max(vals) / lo


UNSTABLE_X = 2.0  # 跨轮波动达到这个倍数即判为不稳定


def collect_corpus(repo):
    d = {}
    sp = os.path.join(repo, "target/retrieval_lab/suite_w0_base.json")
    txt = read_text(sp)
    if txt is None:
        d["suite"] = miss("评测套件", sp + " 不存在")
        return d
    d["suite_path"] = os.path.relpath(sp, repo)
    d["suite_sha256"] = sha256_file(sp) or "_未采集_"
    try:
        j = json.loads(txt)
        probes = j.get("probes", [])
        d["probes"] = str(len(probes))
        # ⛔ 记忆在 scopes.<k>.memories[],不在顶层 —— 踩过这个坑
        scopes = j.get("scopes", {})
        n_mem = sum(len(v.get("memories", [])) for v in scopes.values())
        d["scopes"] = str(len(scopes))
        d["memories"] = str(n_mem)
        n_empty = sum(1 for p in probes if p.get("expect_empty"))
        d["expect_empty"] = str(n_empty)
        d["expect_answer"] = str(len(probes) - n_empty)
        sets = {}
        for p in probes:
            sets[p.get("set", "?")] = sets.get(p.get("set", "?"), 0) + 1
        d["sets"] = ", ".join(f"{k}={v}" for k, v in sorted(sets.items()))
    except Exception as e:
        d["probes"] = miss("套件解析", str(e))
    return d


# ---------------------------------------------------------------- 生成 MD


def emit(args, host, py, rust, models, latency, corpus):
    now = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    L = []
    a = L.append

    a("# 检索模型评测 —— 测试环境与复现信息")
    a("")
    a(f"> 本文件由 `model-bench/scripts/collect_env.py` **自动采集生成**,采集时间 `{now}`(UTC)。")
    a("> 一切版本号、硬件型号、文件哈希均读自运行机器,**没有任何一项是手工填写的**。")
    a("> 采集不到的字段一律标 `_未采集_` 并在文末「未采集字段」中列出 —— 宁可空着,也不填旧值或估计值。")
    a("")
    a("---")
    a("")

    a("## 1. 为什么这份文件重要")
    a("")
    a("检索评测的数字（hit@k、延迟、AUC）**离开环境就没有意义**：")
    a("")
    a("- 同一个模型名称往往对应过多个权重版本 ⇒ 只有 **sha256** 能把话说死；")
    a("- CPU 推理延迟随 **SIMD 指令集**（AVX-512 / AVX2）和 **线程数** 变化可达数倍；")
    a("- ONNX Runtime 与 PyTorch 的版本会改变算子实现，进而改变浮点结果。")
    a("")
    a("因此本文件与评测结论**成对引用**：脱离本文件的单个百分比数字不具备可比性。")
    a("")

    a("## 2. 硬件")
    a("")
    a("| 项 | 值 |")
    a("| --- | --- |")
    a(f"| CPU | {host['cpu_model']} |")
    a(f"| 逻辑核数 | {host['cpu_logical']} |")
    a(f"| SIMD 指令集 | {host['cpu_simd']} |")
    a(f"| 内存 | {host['mem_total']} |")
    a(f"| GPU | {host['gpu']} |")
    a("")
    a("> ⭐ **本评测全程为 CPU 推理**。这不是取巧的测试条件，而是目标部署形态：")
    a("> 该 runtime 面向本地个人设备运行，不假定用户拥有独立显卡。")
    a("> 因此下方延迟数字即为真实使用体验，无需再做「从 GPU 折算到 CPU」的推测。")
    a("")

    a("## 3. 操作系统与工具链")
    a("")
    a("| 项 | 值 |")
    a("| --- | --- |")
    a(f"| 发行版 | {host['os']} |")
    a(f"| 内核 | {host['kernel']} |")
    a(f"| 架构 | {host['arch']} |")
    a(f"| rustc | {rust['rustc']} |")
    a(f"| cargo | {rust['cargo']} |")
    a(f"| ONNX Runtime 动态库 | `{rust['ort_dylib']}` |")
    a("")

    a("## 4. 被测代码版本")
    a("")
    a("| 项 | 值 |")
    a("| --- | --- |")
    a(f"| git commit | `{rust['commit']}` |")
    a(f"| 工作区状态 | {rust['dirty']} |")
    a("")

    a("## 5. Python 侧依赖（打分器 `model-bench`）")
    a("")
    if py is None:
        a("_未采集_ —— 目标解释器不可用，见文末「未采集字段」。")
        miss("Python 依赖版本", "目标解释器无法执行探针")
    else:
        a(f"- 解释器：`{py.get('exe', '_未采集_')}`")
        a(f"- Python：`{py.get('python', '_未采集_')}`")
        a("")
        a("| 包 | 版本 |")
        a("| --- | --- |")
        for n in DIST_NAMES:
            v = py.get("pkgs", {}).get(n)
            a(f"| {n} | {'`' + v + '`' if v else '_未安装_'} |")
        a("")
        prov = py.get("ort_providers")
        if prov is not None:
            a(f"- ONNX Runtime 可用 provider：`{', '.join(prov)}`")
        tt = py.get("torch_threads")
        if tt is not None:
            a(f"- torch 线程数：`{tt}`；`torch.cuda.is_available()` = `{py.get('torch_cuda')}`")
        a("")
    thr = os.environ.get("OMP_NUM_THREADS") or os.environ.get("HAREMCORE_BENCH_THREADS")
    a(f"- 线程环境变量：`OMP_NUM_THREADS={os.environ.get('OMP_NUM_THREADS', '(未设置)')}`")
    a("")

    a("## 6. 模型权重（以 sha256 钉死）")
    a("")
    if not models:
        a("_未采集_")
    else:
        a("| 目录 | 体积 | 主权重文件 | hidden_size | 架构 | sha256 |")
        a("| --- | --- | --- | --- | --- | --- |")
        for r in models:
            sha = r.get("sha256")
            shatxt = f"`{sha}`" if sha else "_未采集_"
            w = r.get("weight") or "_未找到_"
            a(
                f"| `{r['name']}` | {human2(r['size'])} | `{w}` | {r['dim']} "
                f"| {r['arch']} | {shatxt} |"
            )
        a("")
        a("> 校验方式：`sha256sum models/<目录>/model.onnx`")
    a("")

    a("## 7. 评测语料")
    a("")
    if corpus.get("suite_path"):
        a("| 项 | 值 |")
        a("| --- | --- |")
        a(f"| 套件文件 | `{corpus['suite_path']}` |")
        a(f"| 套件 sha256 | `{corpus['suite_sha256']}` |")
        a(f"| 探针总数 | {corpus.get('probes', '_未采集_')} |")
        a(f"| 其中「该答」 | {corpus.get('expect_answer', '_未采集_')} |")
        a(f"| 其中「该沉默」（expect_empty） | {corpus.get('expect_empty', '_未采集_')} |")
        a(f"| scope 数 | {corpus.get('scopes', '_未采集_')} |")
        a(f"| 记忆条目数 | {corpus.get('memories', '_未采集_')} |")
        a(f"| 分组 | {corpus.get('sets', '_未采集_')} |")
        a("")
        a("> ⚠️ 该语料规模较小（数十条探针）。因此 **1 道题 ≈ 3.3 个百分点**：")
        a("> 报告中任何 3 点上下的差距都应视为噪声，不足以支撑结论。")
        a("> 本项目的评测结论仅采纳跨多个模型/多次运行**一致复现**的效应。")
    else:
        a(corpus.get("suite", "_未采集_"))
    a("")

    a("## 8. CPU 推理延迟实测")
    a("")
    unstable = []  # 跨轮不稳定的项,后面第 11 节要用。⭐ 从数据算,不写死
    if latency:
        n = latency["runs"]
        bks = latency["backends"]
        a(f"**独立重复轮数：n = {n}**")
        a("")
        if n == 1:
            a("> ⚠️ **n = 1：本表为单次采样，跨轮波动未经测量。**")
            a("> 单次采样不等于测量值 —— 在引用任何一个数字之前，")
            a("> 请先跑至少 3 轮并确认它是稳定的（补采方式见下）。")
            a("")
            a("| backend | " + " | ".join(f"{m} (ms)" for m in METRICS) + " |")
            a("| --- | " + " | ".join("---" for _ in METRICS) + " |")
            for name in sorted(bks):
                v = bks[name]
                cells = " | ".join(
                    (f"{v[m][0]:g}" if v[m] else "_未采集_") for m in METRICS
                )
                a(f"| `{name}` | {cells} |")
            miss("延迟跨轮稳定性", "只提供了 1 轮日志，无法测量波动")
        else:
            a(f"> 每格为 **{n} 轮的中位数**，方括号内为 `最小–最大`。")
            a("> ⭐ 列出极差是刻意的：一个数字无法回答「它稳不稳」，")
            a("> 而对外引用的数字若不稳定，读者重跑必然得到不同结果。")
            a("")
            a("| backend | " + " | ".join(f"{m} (ms)" for m in METRICS) + " |")
            a("| --- | " + " | ".join("---" for _ in METRICS) + " |")
            partial = []  # 样本数少于总轮数的指标(老日志缺 p95 会走到这里)
            stale = set(latency.get("stale") or ())
            for name in sorted(bks):
                v = bks[name]
                cells = []
                for m in METRICS:
                    vals = v[m]
                    if not vals:
                        cells.append("_未采集_")
                        continue
                    med = median(vals)
                    txt = f"{med:g}"
                    if len(vals) > 1:
                        sr = spread_ratio(vals)
                        txt += f"<br>[{min(vals):g}–{max(vals):g}]"
                        if sr is not None and sr >= UNSTABLE_X:
                            txt += f" **×{sr:.1f}**"
                            unstable.append((name, m, sr, min(vals), max(vals)))
                    else:
                        # ⭐ 只有 1 个样本就明说,不许混在 n 轮里冒充已复现
                        txt += "<br>_(n=1)_"
                        partial.append((name, m))
                    cells.append(txt)
                tag = " ⛔**可疑**" if name in stale else ""
                a(f"| `{name}`{tag} | {' | '.join(cells)} |")
            a("")
            if stale:
                a(f"> ⛔⛔ **下列 backend 的所有计时器在 {n} 轮中每轮完全相同"
                  f"（逐位一致）：{', '.join('`%s`' % s for s in sorted(stale))}**")
                a(">")
                a("> **这不是「非常稳定」，是疑似未重跑。** 多个独立计时器同时"
                  "逐位相同在物理上不成立；")
                a("> 最常见的原因是该 backend 本轮被跳过（如设了 `BENCH_ONLY`），"
                  "而延迟表读到了上一次遗留的结果文件。")
                a(">")
                a("> **这些行不构成跨轮复现，不得作为稳定性证据引用。**"
                  "要它们的真实波动，请在不跳过该 backend 的情况下重跑。")
                miss(
                    "上述 backend 的延迟跨轮稳定性",
                    "各轮数值逐位相同,判定为疑似未重跑而非已复现: "
                    + ", ".join(sorted(stale)),
                )
                a("")
            if partial:
                a(f"> ⚠️ 标 `_(n=1)_` 的格子**只有 1 个样本**"
                  f"（其余指标有 {n} 个）——")
                a("> 该指标在部分日志中不存在（通常是较早版本的 `run_bench.sh` 未输出该列）。")
                a("> **未以其他指标顶替、未做插值**；如需其稳定性，请用同一版本脚本重跑。")
                miss(
                    "部分指标的跨轮稳定性",
                    "以下指标仅 1 个样本: "
                    + "; ".join(f"{nm}/{m}" for nm, m in partial),
                )
                a("")
            if unstable:
                a(f"> ⛔ **粗体 `×N` 标记跨轮波动 ≥ {UNSTABLE_X:g} 倍的项，共 "
                  f"{len(unstable)} 处。这些数字不可作为性能结论引用**：")
                a(">")
                for name, m, sr, lo, hi in sorted(
                    unstable, key=lambda t: -t[2]
                ):
                    a(f"> - `{name}` 的「{m}」在 {lo:g} – {hi:g} ms 之间波动，"
                      f"极差 **{sr:.1f} 倍**")
                a(">")
                a("> 同机同日出现数倍波动，说明该项受机器瞬时状态"
                  "（内存压力、CPU 频率、缓存争用）支配，而非模型固有性质。")
            elif stale:
                # ⛔ 不许说「所有项都稳」——可疑行的波动根本没被测量过
                a(f"> ✅ 跨 {n} 轮波动均小于 {UNSTABLE_X:g} 倍"
                  f"（**不含上述可疑 backend，它们未被真正测量**）。")
            else:
                a(f"> ✅ 所有项跨 {n} 轮波动均小于 {UNSTABLE_X:g} 倍。")
        a("")
        a("> 查询延迟的测量方式：预热 2 次后取多次重复的中位数，**冷启动数据已丢弃**。")
        a("")
        a("> 数据来源日志：")
        for p in latency["files"]:
            a(f"> - `{p}`")
    else:
        a("_未采集_ —— 未提供 `--latency-from <run_bench 输出日志>`。")
        a("")
        a("补采方式：")
        a("")
        a("```bash")
        a("bash model-bench/scripts/run_bench.sh 2>&1 | tee /tmp/run_bench.log")
        a("python3 model-bench/scripts/collect_env.py --repo . --latency-from /tmp/run_bench.log")
        a("```")
        miss("CPU 延迟表", "未提供 --latency-from")
    a("")
    if latency:
        a("补采更多轮（`--latency-from` 可给多份日志）：")
        a("")
        a("```bash")
        a("for i in 1 2 3; do")
        a("  bash model-bench/scripts/run_bench.sh 2>&1 | tee /tmp/run_bench.$i.log")
        a("done")
        a("python3 model-bench/scripts/collect_env.py --repo . \\")
        a("    --latency-from /tmp/run_bench.1.log /tmp/run_bench.2.log /tmp/run_bench.3.log")
        a("```")
        a("")

    a("## 9. 方法学保证（这套数字凭什么可信）")
    a("")
    a("评测流水线内置三道闸，**任何一道红则拒绝输出数字**：")
    a("")
    a("1. **自检闸**（`selfcheck.py`）—— 先证明「尺子本身没坏」：")
    a("   输出维度、L2 归一化、batch 不变性（batch=1 与 batch=N 结果一致）、")
    a("   同输入确定性、对称/非对称模型的 query–passage 编码行为、相关句得分高于无关句。")
    a("2. **校准闸**（`calibrate.py`）—— 再证明「Python 打分器与 Rust 生产实现等价」：")
    a("   以生产环境正在使用的模型为锚，逐题比对相似度与排名，")
    a("   容差 |Δsim| ≤ 0.002、完整排名一致率 ≥ 90%。**校准不过则整轮作废。**")
    a("3. **突变验红** —— 最后证明「闸本身有牙」：故意注入错误副本，确认闸确实报红。")
    a("   只验绿不验红的检查器等同于装饰。")
    a("")
    a("此外，词法（BM25 类）通道的排序在所有 backend 间**共用同一份 Rust 产出**，")
    a("以确保跨模型对比中唯一变化的变量是嵌入模型本身。")
    a("")

    a("## 10. 复现步骤")
    a("")
    a("```bash")
    a("# 1) 建立 Python 环境（CPU-only torch）")
    a("bash model-bench/scripts/00_setup_venv.sh")
    a("")
    a("# 2) 产生 Rust 侧真值（同时提供词法排序基准）")
    a("cargo test -p haremcore_retrieval --features semantic-onnx -- --nocapture")
    a("")
    a("# 3) 自检 → 校准 → 全 backend 打分 → 分析")
    a("bash model-bench/scripts/run_bench.sh 2>&1 | tee /tmp/run_bench.log")
    a("")
    a("# 4) 闸门分离度分析（不重跑模型，只重算已有 transcript）")
    a("python3 model-bench/scripts/gate_roc.py \\")
    a("    target/model_bench/py_*.txt target/retrieval_lab/runs/run_w0_base.txt \\")
    a("    --suite target/retrieval_lab/suite_w0_base.json")
    a("")
    a("# 5) 重新生成本文件")
    a("python3 model-bench/scripts/collect_env.py --repo . --latency-from /tmp/run_bench.log")
    a("```")
    a("")

    a("## 11. 已知局限（主动声明）")
    a("")
    a("- **语料规模小**：数十条探针，1 道题约合 3 个百分点，小差距不具统计意义。")
    if latency and latency["runs"] == 1:
        a("- ⚠️ **延迟为单次采样（n = 1），跨轮波动未测**。在本机的既往观察中，")
        a("  大模型的编码耗时曾出现同机同日数倍的差异，因此单次延迟数字")
        a("  **不应作为性能结论引用**。")
    elif unstable:
        worst = max(unstable, key=lambda t: t[2])
        a(f"- ⛔ **延迟并非全部稳定**：本次 {latency['runs']} 轮中，"
          f"最严重的一项是 `{worst[0]}` 的「{worst[1]}」，")
        a(f"  在 {worst[3]:g} – {worst[4]:g} ms 之间波动（**{worst[2]:.1f} 倍**）。")
        a("  受机器瞬时状态支配的项已在第 8 节标出，请勿单独引用。")
    else:
        a("- **单机实测**：延迟为一台机器的实测值，不同 CPU 可有数倍差异。")
    a("- **延迟依赖机器瞬时状态**：内存压力、CPU 频率调节与缓存争用均可显著改变结果；")
    a("  模型越大越敏感。这也是第 8 节坚持列出跨轮极差的原因。")
    a("- **中文单语场景**：语料为中文，结论不外推至其他语言。")
    a("- **浮点非确定性**：不同 ONNX Runtime / PyTorch 版本可能带来末位级差异；")
    a("  校准闸的容差设定即为容纳此类差异，而非掩盖实现错误。")
    a("")

    a("## 12. 未采集字段")
    a("")
    if MISSING:
        a("以下字段本次未能采集，**已在正文中标记为 `_未采集_`，未以任何估计值填充**：")
        a("")
        for m in MISSING:
            a(f"- {m}")
    else:
        a("无 —— 本次所有字段均采集成功。")
    a("")
    return "\n".join(L) + "\n"


# ---------------------------------------------------------------- main


def pick_python(repo, explicit):
    """挑真正跑 bench 的解释器:按「能不能 import」挑,不按路径挑。
    (Debian 的 python3 -m venv 会造出有 bin/python 却没 pip 的半成品)"""
    cands = []
    if explicit:
        cands.append(explicit)
    env = os.environ.get("HAREMCORE_PY")
    if env:
        cands.append(env)
    cands.append(os.path.join(repo, ".venv-emb/bin/python"))
    cands.append(sys.executable)
    cands.append("python3")
    for c in cands:
        if not c:
            continue
        if run([c, "-c", "import sys;print(1)"], timeout=30):
            return c
    return None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--repo", default=".", help="仓库根目录")
    ap.add_argument("--models", default=None, help="模型目录(默认 <repo>/models)")
    ap.add_argument(
        "--latency-from",
        nargs="+",
        default=None,
        help="run_bench.sh 的输出日志,可给多份(多轮)以测量跨轮波动",
    )
    ap.add_argument("--python", default=None, help="指定解释器")
    ap.add_argument("--out", default=None, help="输出路径(默认 <repo>/docs/Bench/BENCH_ENV.md)")
    args = ap.parse_args()

    repo = os.path.abspath(args.repo)
    models_dir = args.models or os.path.join(repo, "models")
    out = args.out or os.path.join(repo, "docs/Bench/BENCH_ENV.md")

    print(f"repo   : {repo}")
    print(f"models : {models_dir}")

    py_exe = pick_python(repo, args.python)
    print(f"python : {py_exe or '(不可用)'}")

    print("采集 硬件 ...")
    host = collect_host()
    print("采集 工具链/git ...")
    rust = collect_rust(repo)
    print("采集 Python 依赖 ...")
    py = collect_python(py_exe) if py_exe else None
    print("采集 模型权重 sha256(大文件,需要几十秒) ...")
    models = collect_models(models_dir)
    for r in models:
        print(f"   {r['name']:34s} {human2(r['size']):>10s}  {(r.get('sha256') or '-')[:16]}")
    print("采集 语料 ...")
    corpus = collect_corpus(repo)
    latency = collect_latency(args.latency_from) if args.latency_from else None
    if args.latency_from:
        if latency:
            print(
                f"延迟表 : 解析到 {latency['runs']} 轮 / "
                f"{len(latency['backends'])} 个 backend"
            )
            st = latency.get("stale") or []
            if st:
                # ⛔ 这条必须比「✅ 波动小」先印:否则终端上先看到绿的就不往下读了
                print(f"         ⛔ {len(st)} 个 backend 各轮数值逐位相同,"
                      f"疑似未重跑(不是很稳):")
                for nm in sorted(st):
                    print(f"            {nm}  —— 本轮很可能被跳过,读到了历史结果")
                print("            => 已在文档中标注为可疑,不计入稳定性结论")
            if latency["runs"] == 1:
                print("         ⚠ n=1,跨轮波动未测 —— 单次采样不是测量值")
            else:
                bad = [
                    (nm, m, spread_ratio(v[m]))
                    for nm, v in latency["backends"].items()
                    for m in METRICS
                    if (spread_ratio(v[m]) or 0) >= UNSTABLE_X
                ]
                if bad:
                    print(f"         ⛔ {len(bad)} 项跨轮波动 >= {UNSTABLE_X:g} 倍:")
                    for nm, m, sr in sorted(bad, key=lambda t: -t[2]):
                        print(f"            {nm} / {m}  ×{sr:.1f}")
                elif st:
                    print(f"         ✅ 其余项波动 < {UNSTABLE_X:g} 倍"
                          f"(可疑 backend 不计入)")
                else:
                    print(f"         ✅ 所有项波动 < {UNSTABLE_X:g} 倍")
        else:
            print("延迟表 : ⚠ 未解析到")

    md = emit(args, host, py, rust, models, latency, corpus)

    os.makedirs(os.path.dirname(out), exist_ok=True)
    with open(out, "w", encoding="utf-8") as f:
        f.write(md)

    print()
    print(f"写出: {out}  ({len(md.encode('utf-8'))} 字节)")
    if MISSING:
        print(f"⚠ 未采集 {len(MISSING)} 项(已在文末列出,未用估计值填充):")
        for m in MISSING:
            print("   - " + m)
    else:
        print("✅ 所有字段均采集成功")
    print()
    print("README 里加一行链接:")
    print(f"  评测环境与复现信息见 [{os.path.basename(out)}](./{os.path.relpath(out, repo)})")


if __name__ == "__main__":
    main()
