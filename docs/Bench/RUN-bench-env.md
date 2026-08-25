# bench-env —— 测试环境对照表采集器

## 这是什么

一个脚本 `collect_env.py`，在**你的机器上**跑一遍，生成 `docs/Bench/BENCH_ENV.md`：
一份可以对外引用、可以放进 README 的「测试环境与复现信息」。

## 为什么做成采集器，而不是我直接写一份 MD 给你

因为我从来没见过你那台机器。

rustc 版本、onnxruntime 动态库版本、CPU 型号、AVX 指令集、模型权重的 sha256 ——
这些我一个都不知道。我要是直接写一份 MD，里面每一行都是我编的，
**而这份文件的全部价值恰恰在于「它没有一行是编的」**。

所以：一切字段读自机器；读不到的写 `_未采集_`，并在文末第 12 节列出清单。
**宁可空着，也不填估计值或上一轮的旧数。**

## 跑法

```bash
cp collect_env.py scripts/bench/model-bench/scripts/

# 想要延迟表就带上日志(推荐)
bash scripts/bench/model-bench/scripts/run_bench.sh 2>&1 | tee /tmp/run_bench.log

python3 scripts/bench/model-bench/scripts/collect_env.py --repo . --latency-from /tmp/run_bench.log
```

输出默认在 `docs/Bench/BENCH_ENV.md`（`--out` 可改）。
跑完终端会打印一行现成的 README 链接，复制即可。

参数：

| 参数 | 说明 |
| --- | --- |
| `--repo` | 仓库根，默认 `.` |
| `--models` | 模型目录，默认 `<repo>/models` |
| `--latency-from` | `run_bench.sh` 的输出日志；不给则延迟表留空并登记为未采集 |
| `--python` | 指定解释器；默认按「能不能 import」自动挑（`$HAREMCORE_PY` → `.venv-emb/bin/python` → 当前） |
| `--out` | 输出路径 |

⚠️ 会对每个模型的主权重做 sha256，qwen3 那 1.2G 要几十秒，属正常。

## ⭐ r2 改了什么：延迟必须多轮，单次采样不是测量值

r1 交付后，你重跑了一遍 bench，结果同一台机器同一天：

| | 第一轮 | 第二轮 | |
|---|---|---|---|
| qwen3 单条文档编码 | 242.7 ms | **1993.4 ms** | **×8.2** |
| qwen3 全库 38 条 | 9222 ms | **75748 ms** | **×8.2** |
| bge-noinstr 全库 | 163 ms | 154 ms | ×0.94 |

**r1 把 1993.4 这个数字直接印进了一份准备对外发布的文件。**
别人重跑拿到 242 ms，我们没法解释 —— 因为对方没错，
是我们把**一次采样当成了测量值**。

r2 的修法：

- `--latency-from` 改成**可接多份日志**，每格出「中位数 + [最小–最大]」；
- 跨轮波动 **≥ 2 倍**的项自动加粗标 `×N`，并在表下**逐条点名**
  「这些数字不可作为性能结论引用」；
- 只给一轮时，明写 **`n = 1`，单次采样不等于测量值**，
  并把「延迟跨轮稳定性」登记进第 12 节未采集清单；
- 第 11 节「已知局限」**引用本次实测出的最差项**（从数据算，不写死）。

⭐ 通则：**一个数字回答不了「它稳不稳」。**
对外发布的性能数字必须带 n 和极差，否则它不是测量结果，只是一次观测。

多轮跑法：

```bash
for i in 1 2 3; do
  bash scripts/bench/model-bench/scripts/run_bench.sh 2>&1 | tee /tmp/run_bench.$i.log
done
python3 scripts/bench/model-bench/scripts/collect_env.py --repo . \
    --latency-from /tmp/run_bench.1.log /tmp/run_bench.2.log /tmp/run_bench.3.log
```

⚠️ qwen3 一轮就要一分多钟。**只想测 bge/e5 的稳定性**的话，
把 qwen3 从 `backends.py` 的 `ALL` 里临时去掉，三轮几秒钟就跑完。

## 它采集哪些

1. 为什么这份文件重要（方法学声明）
2. 硬件 —— CPU 型号 / 逻辑核数 / **SIMD 指令集** / 内存 / **GPU 有无（实测，不默认）**
3. OS 与工具链 —— 发行版、内核、rustc、cargo、**libonnxruntime 动态库路径**
4. 被测代码版本 —— git commit + **工作区脏不脏**（脏就直说「不可复现」）
5. Python 依赖 —— torch / transformers / tokenizers / onnxruntime / numpy / safetensors…
   在**真正跑 bench 的那个解释器里**取，不是当前解释器
6. **模型权重 sha256** + 体积 + `hidden_size`（从 `config.json` 读）+ 架构
7. 评测语料 —— 套件 sha256、探针数、该答/该沉默、scope 数、记忆条数（全部从 JSON 算）
8. CPU 延迟实测表
9. 方法学保证 —— 自检闸 / 校准闸 / 突变验红三道闸
10. 复现步骤
11. **已知局限（主动声明）**
12. 未采集字段清单

## 两个刻意的设计

**① `GPU` 一栏是实测的，不是默认「无」。**
扫 `/dev/nvidia*`、跑 `nvidia-smi`，两者都没有才写「无独立 GPU」。
因为「这台机器没有 GPU」是这套延迟数字的**全部立论基础** ——
立论基础不能靠假设，得有证据。

**② 第 11 节「已知局限」是主动写进去的。**
语料只有数十条 ⇒ **1 道题 ≈ 3.3 个百分点**，所以文件里明写
「3 点上下的差距应视为噪声」。
对外发布时这一段是加分不是减分：**先说清自己的数字在哪里不可靠，
剩下的部分才有人信。**

## 沙箱验了什么（verify4.sh，31 条全绿）

- **case5 多轮聚合**（用你真实跑出的两轮数字做夹具）：
  ⭐ 断言 **8.2 倍波动被算出来并点名**、极差区间进 MD、
  ⭐ **bge 稳定却被误标为不稳定** 这件事必须不发生
- **case6 n=1**：必须自曝「单次采样不等于测量值」，且登记进未采集清单
- **case7 反向**：喂两份完全相同的日志 ⇒ 必须判定稳定，
  ⭐**不许出现任何虚假波动标记**（这是「fallback 分支也要有牙」的又一次兑现）

- **case1 齐全仓库**：延迟表解析 3 行、sha256 与独立计算逐字一致、
  `hidden_size` 从 `config.json` 读出、语料统计（7 探针 / 4 该答 / 3 该沉默 /
  12 条记忆 / 2 scope）**全部从数据算**
  - ⭐ 特别验了记忆数走 `scopes.<k>.memories[]` 而非顶层 —— 这个坑踩过
- **case2 残缺仓库**：必须出现 `_未采集_`、必须有清单段，
  且 ⭐**断言残缺报告里不含上一轮的延迟数字、不含模型哈希**（防串数据）、
  ⭐**断言没有 TODO/XXX/待填 占位符**
- **case3 突变验红**：把延迟日志删掉一行 ⇒ 输出必须如实变成 2 行，
  **不许补、不许猜**
- case4：12 个段落齐全

## 关于「留着 e5 做对比」

已按你说的办：脚本扫的是**整个 `models/` 目录**，不做筛选。
e5 / bge / bge+instr / qwen3 四个的哈希、体积、维度会全部进表。
`BENCH_ENV.md` 是**环境**文件，不做取舍判断 ——
「选谁」是结论文档的事，这里只负责把对照组钉死。
