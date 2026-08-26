# anchor-multi — 类目锚的结论,换个模型还成立吗?

## 它回答什么

anchor-syn 在 **multilingual-e5-small 一个模型上**得到:

| 臂 | hit@1 | vs 无锚 |
|---|---|---|
| w4_wrong 挂错类目 | 40.0% | **−3.3** |
| w0_base 无锚 | 43.3% | — |
| w2_synB / w3_drift | 53.3% | +10.0 |
| w2_synA | 56.7% | +13.4 |
| w1_anchor 原词 | 66.7% | **+23.3** |

结论落到写入闸门上就是「`Revision` 加 `categories`,取值限定在一张封闭词表里」。
**那是一个要持久化、要做数据迁移的决定。** 它现在只有一个模型的证据。

本台架把**同样这 6 份语料**换成 bge / qwen3 再跑,问两件事:

- **M1 地基**:`(w1_anchor − w0_base) ≥ 10.0 点` 且 `w4_wrong ≤ w0_base`
  → 「记成类目锚」这个**形状**是跨模型的吗?
- **M2 词表**:`w1_anchor − max(synA, synB)`,差 `≥ 3.34 点`(=1 道题)才算分出胜负
  → e5 上「选对词」那 +10 点,换个模型还在吗?

**M1 和 M2 的答案落到不同的代码上:**

| | M1 | M2 | 落地 |
|---|---|---|---|
| 过 | 过 PORTABLE | | 封闭词表 + `Revision.categories` 存字符串 |
| 过 | MODEL_SPECIFIC / INCONCLUSIVE | | ⭐ 只冻**类目集合**,`Revision` 存**类目 ID**;表面词降级成 per-ModelProfile 的映射表 —— 换模型只改映射,**不做数据迁移** |
| 不过 | — | | ⛔ 收益可能是 e5 专有的。**先别把 categories 焊进 Revision** |

中间那行是本实验最可能的实用产出:**存 ID 不存字符串**,把"选词"从 schema 决定
降级成检索侧可调参数。这跟已知的代码事实一致 —— 锚的**拼装格式**本来就在
检索侧 embed 之前(`semantic/mod.rs`),改了不动 body,只重嵌 ~14 秒。

## 怎么跑

```bash
cd ~/Project/Haremcore
bash scripts/bench/anchor-multi/run_multi.sh
```

前置:**先跑过 `anchor-syn/run_syn.sh`**。本台架不生成语料,直接复用
`target/retrieval_lab_syn/suite_w*.json` —— 那 6 份是过了防泄漏双判据的,
重新生成只会引入新的不确定性。

可调(都有默认值,一般不用管):

```bash
ANCHOR_MODELS=e5,bge          # 只跑其中几个
ANCHOR_MODELS_DIR=/somewhere  # 默认 $ROOT/models
ANCHOR_PY=/path/to/python     # 默认优先 $ROOT/.venv-emb/bin/python
```

## ⛔ 先看 M0 校准闸,它不过就别读下面

这是 Python 台架,Rust 那条真管线是另一份代码。e5 和 bge 的差,必须先排除
「差异来自我这套 Python,而不是来自模型」。

M0 拿 **Python-e5** 去对 anchor-syn 留下的 **Rust-e5 transcript** 逐题比:

- `max|Δsim| ≤ 0.010`(此前 model-bench 实测跨 ORT 版本 ≤0.002,留 5 倍余量)
- top1 不一致 `≤ 1` 道
- hit@1 差 `≤ 3.34` 点(=1 道题)

⚠ 已知的合法差异来源:**Rust 走系统 ONNX Runtime 1.21.0,Python 走
`.venv-emb` 里的 1.29.0**。(顺带:`docs/Bench/BENCH_ENV.md` 目前只记了
Python 那个 1.29.0,但所有 Rust 数字来自 1.21.0 —— 该两个都记并标明谁供谁。)

**M0 不过时,程序直接拒绝打印 M1/M2 并以非零退出。** 这不是保守,是因为
在台架本身没被证明可信之前,比较模型没有意义。

## ⛔⛔ §混杂 —— 这张表**不能**用来论证「safetensors 慢」

|  | 参数量 | 运行时 | 权重格式 |
|---|---|---|---|
| bge-small-zh-v1.5 | ~24M | ONNX Runtime | onnx |
| multilingual-e5-small | ~118M | ONNX Runtime | onnx |
| qwen3-embedding-0.6B | **~595M** | PyTorch eager | safetensors |

**尺寸、运行时、格式三者完全共变。** qwen 比 e5 大 5 倍、比 bge 大 25 倍。
它慢,**主要是尺寸的账**;ORT vs torch 在 CPU 上通常只值 1.5~2 倍。
拿这张表说"所以别用 safetensors",是把三个变量的合力记到其中一个头上。

- 这张表**能**支持的结论:**纯 CPU 用户多花的时间,换到了多少 hit@1。**
  如果 qwen 慢 20 倍而 hit@1 并不更高,格式之争根本不用打 —— 直接不推荐它,
  理由是成本/收益,不是格式。
- 真要立"格式"这个论点,需要**同一个模型的两种运行时**:下载
  multilingual-e5-small 的 torch 权重(~470MB)跑 A/B。这是一次单独的实验。

## ⛔ 耗时报三个数,不报一个

```
加载(s)   固定/批(ms)   单价(ms/条)
```

**不许把加载费摊进单价。** qwen 那 ~7.8s 是**一次会话摊一次**的加载开销,
不是每条文本的边际成本。同理每批还有一份固定开销(tensor 分配、图调度)。

前车之鉴:aurivox 上拿 64 字/3 段的样本直接除,外推 6400 字**高估了 2.4 倍**,
根因就是没扣那 2.49 秒固定开销。所以这里一律拟合
`总耗时 ≈ 固定 + 单价 × 条数`,并**丢弃第一次前向**(JIT/内存池初始化)。

读的人关心哪个数取决于场景:常驻服务只看单价;每次冷启动则加载费是主角。

## 池化闸(`pooling_gate.py`)

池化写错是这类实验里最典型的**「全绿但全错」**:不报错、不异常,
只是给出一张看着完全正常、数字全错的表 —— 然后我会拿它去论证 schema 该怎么定。

所以池化和维度**不许只靠 `profiles.py` 声明**,要拿模型目录里的
`1_Pooling/config.json` + `config.json` 验:

| | 池化 | 前缀 |
|---|---|---|
| e5 | mean | `query: ` / `passage: ` 两边都加 |
| bge | **CLS** | 中文前缀**只加 query**,doc 不加 |
| qwen3 | last(EOS) | 官方 instruct 格式,只加 query |

对不上当场抛 `PoolingMismatch`,不往下跑。
找不到 `1_Pooling/` 时状态是 **`declared`(未验证)而不是 `ok`** —— 不许把
"没验"混成"验过了"。

⚠ **qwen 的两个目录是互补的两半**:权重在 `qwen3_embedding_0_6b`,
`1_Pooling/` 在 `qwen3_embedding_0_6b_full`。`QWEN.pooling_dir` 处理了这件事。

⚠ **qwen 前缀是未定的一处**:这里用的是 Qwen3 官方 instruct 格式
(`Instruct: {task}\nQuery:{q}`),与 `scripts/eval_three_models.py` 里的
`查询: ` 不同。官方格式是它训练时的形状,用别的会**低估**这个模型,
进而误导成本/收益结论。想比较就改 `profiles.py` 里那一行 ——
**这正是 profile 化的意义**。

## `profiles.py` 同时是 Rust refactor 的草稿

Owner 要的"拔插式、不紧耦合"—— 好消息是**架构本来就是拔插式的**:

- `EmbeddingAdapter` 是三方法 trait
- `Pooling` 枚举**已经有 `Mean` 和 `Cls`**,bge 在类型层面早就能表达
- `BackendKind`(Stub/Onnx/Candle)的注释明说 **backend 名字绝不进入身份**
- ONNX 的机械部分本来就通用(注释:input names 是从真 session
  *discovered, never assumed*)

真正的耦合只在 `embedding/real/onnx.rs` 的**文件级常量**:
`E5_QUERY_PREFIX` / `E5_PASSAGE_PREFIX` / `E5_SMALL_DIMENSION=384` /
`E5_SMALL_MODEL_REVISION` / `HAREMCORE_E5_SMALL_MODEL_DIR` ——
文件叫通用名 `onnx.rs`,内容却是 e5 专属。

把这些提成一个 `ModelProfile{query_prefix, passage_prefix, dim, revision,
pooling, max_seq, model_dir_env}`,adapter 就变成 profile 驱动。
**中等 refactor,不是推倒重来。** `profiles.py` 就是这份结构的草稿。

⚠ qwen3 是 safetensors,**永远进不了 ONNX adapter** —— 要么导出 ONNX,
要么走已经预留的 `BackendKind::Candle`。但按 7.8s 的加载开销,
建议它只当**离线参照系,不进 Rust**。

## 文件

| 文件 | 作用 |
|---|---|
| `profiles.py` | 模型表面约定的唯一真相源;兼 Rust `ModelProfile` 草稿 |
| `pooling_gate.py` | 拿盘上的 `1_Pooling` 验 profile,对不上当场炸 |
| `backends.py` | ONNX / torch / stub 三个 backend + 向量缓存 |
| `rank.py` | 纯语义排序、hit@k(只统计"该答"的 30 道) |
| `calib.py` | M0 校准闸 |
| `timing.py` | 耗时拟合(固定 + 单价 × 条数) |
| `verdict_multi.py` | M1 / M2 判读,规则跑前定死 |
| `run_multi.py` | 主驱动 |
| `test_multi.py` | 桩测试,**不需要任何模型权重**就能跑 |
| `mutate_multi.py` | 突变验红 —— 证明上面那些测试真有牙齿(16 个突变) |
| `lab.py` | 从 anchor-syn 拷来,解析 Rust transcript |

`run_multi.sh` **先跑 `mutate_multi.py`**,验红不过就拒绝往下跑。
理由跟 anchor-syn 一样:**闸自己必须验过红,否则等于没有闸。**

无权重的机器上也能验整条链:

```bash
python3 test_multi.py       # 桩测试
python3 mutate_multi.py     # 16/16 必须全 RED
python3 run_multi.py --stub # 整条链跑通(⛔ 数字是哈希,不是语义,永远不许进结论)
```

## 已知的、会同向作用于每个模型的偏差

沿用 anchor-syn 的语料,所以它的两个混杂也一并带过来 —— 报表里会重印:

1. 同义臂(synA/synB/drift)带着 **ANY 泄漏 8/7/6 处,w1_anchor 是 0 处**。
   泄漏是噪声、系统性偏向 w1 ⇒ **M2 里 w1 的优势是上界**。
2. **7 条记忆被 SELF 守卫逼着改过词**,同义臂用的不是最自然的词。
   在 e5 上逐题核过,只解释 3/7 次翻转,不足以翻结论 —— 但跨模型比较时依然要记着。

⭐ 还有一条与锚无关的:**A01 在 e5 的全部六臂上都救不回来**(rank 24~37)。
如果它在别的模型上突然能救回来,那是关于**模型**的发现,不是关于锚的。
