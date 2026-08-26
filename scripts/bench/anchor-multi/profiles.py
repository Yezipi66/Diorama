# -*- coding: utf-8 -*-
"""模型 profile —— 表面约定的唯一真相源。

这份文件同时是 Rust 侧 `ModelProfile` refactor 的草稿:
`crates/haremcore_retrieval/src/embedding/real/onnx.rs` 现在把
E5_QUERY_PREFIX / E5_PASSAGE_PREFIX / E5_SMALL_DIMENSION /
E5_SMALL_MODEL_REVISION 写成文件级常量,文件却叫通用名 `onnx.rs`。
把这些常量提成一个 profile,adapter 就变成 profile 驱动 = 拔插式。

⛔ 池化(pooling)和维度(dim)这两项**绝不能只靠这里声明**。
   声明错了会安静地出垃圾:bge 若被 mean-pool,表看着完全正常,数字全错。
   `pooling_gate.py` 会拿模型目录里的 1_Pooling/config.json + config.json
   来验这两项,对不上当场炸。
"""


class ModelProfile(object):
    def __init__(self, key, name, dirname, runtime, pooling, dim,
                 query_prefix="", doc_prefix="", instruct_task=None,
                 max_seq=512, params_m=None, pooling_dir=None, note=""):
        self.key = key
        self.name = name
        self.dirname = dirname
        self.runtime = runtime          # 'onnx' | 'torch' | 'stub'
        self.pooling = pooling          # 'mean' | 'cls' | 'last'
        self.dim = dim
        self.query_prefix = query_prefix
        self.doc_prefix = doc_prefix
        self.instruct_task = instruct_task
        self.max_seq = max_seq
        self.params_m = params_m        # 百万参数,用来解释耗时差异的来源
        # qwen 的两个目录是互补的两半:权重在 A,1_Pooling 在 B。
        self.pooling_dir = pooling_dir or dirname
        self.note = note

    def render_query(self, text):
        if self.instruct_task:
            return "Instruct: %s\nQuery:%s" % (self.instruct_task, text)
        return self.query_prefix + text

    def render_doc(self, text):
        return self.doc_prefix + text


E5 = ModelProfile(
    key="e5",
    name="multilingual-e5-small",
    dirname="e5_multilingual_small",
    runtime="onnx",
    pooling="mean",
    dim=384,
    query_prefix="query: ",
    doc_prefix="passage: ",
    max_seq=512,
    params_m=118,
    note="Rust 侧当前唯一接进去的模型。onnx.rs 的常量就是照它写死的。",
)

BGE = ModelProfile(
    key="bge",
    name="bge-small-zh-v1.5",
    dirname="bge_small_zh_v15",
    runtime="onnx",
    pooling="cls",          # ⛔ 不是 mean。bge 用 [CLS]。
    dim=512,
    query_prefix="为这个句子生成表示以用于检索： ",
    doc_prefix="",          # ⛔ bge 的前缀只加在 query 上,doc 不加。
    max_seq=512,
    params_m=24,
    note="中文专用小模型。参数量只有 e5 的 1/5。",
)

QWEN = ModelProfile(
    key="qwen",
    name="qwen3-embedding-0.6B",
    dirname="qwen3_embedding_0_6b",
    runtime="torch",
    pooling="last",         # 最后一个非 pad token(EOS)
    dim=1024,
    instruct_task="Given a search query, retrieve relevant passages that answer the query",
    doc_prefix="",
    max_seq=512,
    params_m=595,
    pooling_dir="qwen3_embedding_0_6b_full",   # 1_Pooling 在这个兄弟目录里
    note=(
        "safetensors/torch,进不了 ONNX adapter。参数量是 e5 的 5 倍、bge 的 25 倍 —— "
        "耗时差异的主因是**尺寸**,不是格式。\n"
        "⚠ prefix 用的是 Qwen3 官方 instruct 格式,与 scripts/eval_three_models.py 里的 "
        "'查询: ' 不同。官方格式是它训练时的形状,用别的会低估这个模型。"
        "想比较就改这一行 —— 这正是 profile 化的意义。"
    ),
)

# 无模型也能把整条链跑通(排序/校准/判读),用来在没有权重的机器上验逻辑。
STUB = ModelProfile(
    key="stub", name="stub-deterministic", dirname="__stub__",
    runtime="stub", pooling="mean", dim=64, params_m=0,
    note="⛔ 确定性哈希,不是语义。数字看着正常但毫无意义,永远不许进结论。",
)

PROFILES = {p.key: p for p in (E5, BGE, QWEN, STUB)}

# 真模型臂(stub 不在内)
REAL_KEYS = ["e5", "bge", "qwen"]
