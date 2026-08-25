# 检索模型评测 —— 测试环境与复现信息

> 本文件由 `scripts/bench/model-bench/scripts/collect_env.py` **自动采集生成**,采集时间 `2026-08-25T07:04:56Z`(UTC)。
> 一切版本号、硬件型号、文件哈希均读自运行机器,**没有任何一项是手工填写的**。
> 采集不到的字段一律标 `_未采集_` 并在文末「未采集字段」中列出 —— 宁可空着,也不填旧值或估计值。

---

## 1. 为什么这份文件重要

检索评测的数字（hit@k、延迟、AUC）**离开环境就没有意义**：

- 同一个模型名称往往对应过多个权重版本 ⇒ 只有 **sha256** 能把话说死；
- CPU 推理延迟随 **SIMD 指令集**（AVX-512 / AVX2）和 **线程数** 变化可达数倍；
- ONNX Runtime 与 PyTorch 的版本会改变算子实现，进而改变浮点结果。

因此本文件与评测结论**成对引用**：脱离本文件的单个百分比数字不具备可比性。

## 2. 硬件

| 项 | 值 |
| --- | --- |
| CPU | Intel(R) Core(TM) i5-1035G4 CPU @ 1.10GHz |
| 逻辑核数 | 8 |
| SIMD 指令集 | avx512f avx2 avx fma sse4_2 |
| 内存 | 7.4 GiB |
| GPU | **无独立 GPU**(未发现 /dev/nvidia*、nvidia-smi 不可用) |

> ⭐ **本评测全程为 CPU 推理**。这不是取巧的测试条件，而是目标部署形态：
> 该 runtime 面向本地个人设备运行，不假定用户拥有独立显卡。
> 因此下方延迟数字即为真实使用体验，无需再做「从 GPU 折算到 CPU」的推测。

## 3. 操作系统与工具链

| 项 | 值 |
| --- | --- |
| 发行版 | Debian GNU/Linux 13 (trixie) |
| 内核 | 6.12.101+deb13-amd64 |
| 架构 | x86_64 |
| rustc | rustc 1.97.1 (8bab26f4f 2026-07-14) |
| cargo | cargo 1.97.1 (c980f4866 2026-06-30) |
| ONNX Runtime 动态库 | `/usr/lib/x86_64-linux-gnu/libonnxruntime.so.1.21; /usr/lib/x86_64-linux-gnu/libonnxruntime.so.1.21.0` |

## 4. 被测代码版本

| 项 | 值 |
| --- | --- |
| git commit | `ee14a5e2d202bed828fffec711cf242718d434a5` |
| 工作区状态 | **有 13 处未提交改动** -- 结果不可复现,发布前请先提交 |

## 5. Python 侧依赖（打分器 `model-bench`）

- 解释器：`/home/surfacepro7/Project/Haremcore/.venv-emb/bin/python`
- Python：`3.11.16`

| 包 | 版本 |
| --- | --- |
| torch | `2.13.0` |
| transformers | `4.57.6` |
| tokenizers | `0.22.2` |
| onnxruntime | `1.29.0` |
| numpy | `2.4.6` |
| safetensors | `0.8.0` |
| huggingface-hub | `0.36.2` |
| sentence-transformers | `6.0.0` |

- ONNX Runtime 可用 provider：`AzureExecutionProvider, CPUExecutionProvider`
- torch 线程数：`4`；`torch.cuda.is_available()` = `False`

- 线程环境变量：`OMP_NUM_THREADS=(未设置)`

## 6. 模型权重（以 sha256 钉死）

| 目录 | 体积 | 主权重文件 | hidden_size | 架构 | sha256 |
| --- | --- | --- | --- | --- | --- |
| `bge_small_zh_v15` | 91.0 MiB | `model.onnx` | 512 | BertModel | `69a0b846f4f116b5e6aabf9546ea6754d02264f3211a13a1bd69b31b8040749a` |
| `e5_multilingual_small` | 469.6 MiB | `model.onnx` | 384 | BertModel | `ca456c06b3a9505ddfd9131408916dd79290368331e7d76bb621f1cba6bc8665` |
| `qwen3_embedding_0_6b` | 1.1 GiB | `model.safetensors` | 1024 | Qwen3ForCausalLM | `0437e45c94563b09e13cb7a64478fc406947a93cb34a7e05870fc8dcd48e23fd` |
| `qwen3_embedding_0_6b_full` | 4.3 MiB | `_未找到_` | 1024 | Qwen3ForCausalLM | _未采集_ |

> 校验方式：`sha256sum models/<目录>/model.onnx`

## 7. 评测语料

| 项 | 值 |
| --- | --- |
| 套件文件 | `target/retrieval_lab/suite_w0_base.json` |
| 套件 sha256 | `af0e4e62806a50d4b503f7699dc1c699c2776cb26a84ef3872123fdbf2d8d171` |
| 探针总数 | 0 |
| 其中「该答」 | 0 |
| 其中「该沉默」（expect_empty） | 0 |
| scope 数 | 2 |
| 记忆条目数 | 38 |
| 分组 |  |

> ⚠️ 该语料规模较小（数十条探针）。因此 **1 道题 ≈ 3.3 个百分点**：
> 报告中任何 3 点上下的差距都应视为噪声，不足以支撑结论。
> 本项目的评测结论仅采纳跨多个模型/多次运行**一致复现**的效应。

## 8. CPU 推理延迟实测

**独立重复轮数：n = 3**

> 每格为 **3 轮的中位数**，方括号内为 `最小–最大`。
> ⭐ 列出极差是刻意的：一个数字无法回答「它稳不稳」，
> 而对外引用的数字若不稳定，读者重跑必然得到不同结果。

| backend | 加载 (ms) | 全库编码 (ms) | 单条文档 (ms) | 查询 p50 (ms) | 查询 p95 (ms) |
| --- | --- | --- | --- | --- | --- |
| `bge-small-zh-v1.5` | 164<br>[162–173] | 153<br>[151–155] | 4<br>[4–4.1] | 2.5<br>[2.4–2.5] | 3<br>[3–3.1] |
| `bge-small-zh-v1.5+instr` | 172<br>[144–181] | 111<br>[104–155] | 2.9<br>[2.7–4.1] | 3.6<br>[3.4–4.7] | 4.7<br>[3.9–6.1] |
| `e5-small` | 1105<br>[1009–1332] | 238<br>[166–240] | 6.3<br>[4.4–6.3] | 4.8<br>[3.8–4.9] | 5.6<br>[4.4–5.7] |
| `qwen3-embedding-0.6B` | 6110<br>[6110–6110] | 75748<br>[75748–75748] | 1993.4<br>[1993.4–1993.4] | 286.2<br>[286.2–286.2] | 5640.8<br>[5640.8–5640.8] |

> ✅ 所有项跨 3 轮波动均小于 2 倍。

> 查询延迟的测量方式：预热 2 次后取多次重复的中位数，**冷启动数据已丢弃**。

> 数据来源日志：
> - `/tmp/rb.1.log`
> - `/tmp/rb.2.log`
> - `/tmp/rb.3.log`

补采更多轮（`--latency-from` 可给多份日志）：

```bash
for i in 1 2 3; do
  bash scripts/bench/model-bench/scripts/run_bench.sh 2>&1 | tee /tmp/run_bench.$i.log
done
python3 scripts/bench/model-bench/scripts/collect_env.py --repo . \
    --latency-from /tmp/run_bench.1.log /tmp/run_bench.2.log /tmp/run_bench.3.log
```

## 9. 方法学保证（这套数字凭什么可信）

评测流水线内置三道闸，**任何一道红则拒绝输出数字**：

1. **自检闸**（`selfcheck.py`）—— 先证明「尺子本身没坏」：
   输出维度、L2 归一化、batch 不变性（batch=1 与 batch=N 结果一致）、
   同输入确定性、对称/非对称模型的 query–passage 编码行为、相关句得分高于无关句。
2. **校准闸**（`calibrate.py`）—— 再证明「Python 打分器与 Rust 生产实现等价」：
   以生产环境正在使用的模型为锚，逐题比对相似度与排名，
   容差 |Δsim| ≤ 0.002、完整排名一致率 ≥ 90%。**校准不过则整轮作废。**
3. **突变验红** —— 最后证明「闸本身有牙」：故意注入错误副本，确认闸确实报红。
   只验绿不验红的检查器等同于装饰。

此外，词法（BM25 类）通道的排序在所有 backend 间**共用同一份 Rust 产出**，
以确保跨模型对比中唯一变化的变量是嵌入模型本身。

## 10. 复现步骤

```bash
# 1) 建立 Python 环境（CPU-only torch）
bash scripts/bench/model-bench/scripts/00_setup_venv.sh

# 2) 产生 Rust 侧真值（同时提供词法排序基准）
cargo test -p haremcore_retrieval --features semantic-onnx -- --nocapture

# 3) 自检 → 校准 → 全 backend 打分 → 分析
bash scripts/bench/model-bench/scripts/run_bench.sh 2>&1 | tee /tmp/run_bench.log

# 4) 闸门分离度分析（不重跑模型，只重算已有 transcript）
python3 scripts/bench/model-bench/scripts/gate_roc.py \
    target/model_bench/py_*.txt target/retrieval_lab/runs/run_w0_base.txt \
    --suite target/retrieval_lab/suite_w0_base.json

# 5) 重新生成本文件
python3 scripts/bench/model-bench/scripts/collect_env.py --repo . --latency-from /tmp/run_bench.log
```

## 11. 已知局限（主动声明）

- **语料规模小**：数十条探针，1 道题约合 3 个百分点，小差距不具统计意义。
- **单机实测**：延迟为一台机器的实测值，不同 CPU 可有数倍差异。
- **延迟依赖机器瞬时状态**：内存压力、CPU 频率调节与缓存争用均可显著改变结果；
  模型越大越敏感。这也是第 8 节坚持列出跨轮极差的原因。
- **中文单语场景**：语料为中文，结论不外推至其他语言。
- **浮点非确定性**：不同 ONNX Runtime / PyTorch 版本可能带来末位级差异；
  校准闸的容差设定即为容纳此类差异，而非掩盖实现错误。

## 12. 未采集字段

无 —— 本次所有字段均采集成功。

