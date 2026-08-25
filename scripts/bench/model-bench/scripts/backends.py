#!/usr/bin/env python3
"""三个嵌入 backend。每一个都必须能通过 selfcheck.py,否则它的数字不许看。

继承自旧 scripts/eval_three_models.py 的加载器,但改了这些:
  e5    : 删掉恒真死代码;ONNX 出现意外输入时硬报错(原来静默喂零)
  bge   : instruction 做成开关(v1.5 官方说短检索可不加,必须两种都量)
  qwen3 : 删死代码;改用官方 Instruct/Query 格式;强制 right padding 并断言;
          断言最后一个非 pad token 是 EOS
"""
from __future__ import annotations
import numpy as np
import pathlib
import time

MAX_LEN = 512


def _l2(x: np.ndarray) -> np.ndarray:
    return x / np.linalg.norm(x, axis=1, keepdims=True).clip(min=1e-9)


class _OnnxBase:
    """ONNX + tokenizers 的公共部分。子类给 prefix / pooling。"""

    def __init__(self, model_dir: str, threads: int = 4):
        from tokenizers import Tokenizer
        import onnxruntime as ort

        d = pathlib.Path(model_dir)
        for f in ("tokenizer.json", "model.onnx"):
            if not (d / f).is_file():
                raise RuntimeError("%s 里没有 %s" % (d, f))
        self.tokenizer = Tokenizer.from_file(str(d / "tokenizer.json"))
        so = ort.SessionOptions()
        so.intra_op_num_threads = threads
        so.inter_op_num_threads = 1
        self.session = ort.InferenceSession(str(d / "model.onnx"), so,
                                            providers=["CPUExecutionProvider"])
        self.input_names = {i.name for i in self.session.get_inputs()}
        known = {"input_ids", "attention_mask", "token_type_ids"}
        unknown = self.input_names - known
        if unknown:
            # 旧脚本这里是静默喂零。喂零不会报错,只会让分数悄悄变错。
            raise RuntimeError("未知 ONNX 输入 %s -- 拒绝猜测" % sorted(unknown))

    def _forward(self, texts):
        tok = self.tokenizer.encode_batch(texts, add_special_tokens=True)
        ids = [t.ids[:MAX_LEN] for t in tok]
        n, L = len(ids), max((len(a) for a in ids), default=1)
        pad_ids = np.zeros((n, L), dtype=np.int64)
        pad_mask = np.zeros((n, L), dtype=np.int64)
        for i, a in enumerate(ids):
            pad_ids[i, : len(a)] = a
            pad_mask[i, : len(a)] = 1
        feed = {}
        if "input_ids" in self.input_names:
            feed["input_ids"] = pad_ids
        if "attention_mask" in self.input_names:
            feed["attention_mask"] = pad_mask
        if "token_type_ids" in self.input_names:
            feed["token_type_ids"] = np.zeros_like(pad_ids)
        out = self.session.run(None, feed)[0].astype(np.float32)
        return out, pad_mask


class E5Small(_OnnxBase):
    """校准锚。必须与 Rust 侧 embedding/real/onnx.rs 逐位等价。"""

    name = "e5-small"
    dim = 384
    asymmetric = True          # query: / passage: 前缀不同

    def _pre(self, t, q):
        return ("query: " if q else "passage: ") + t

    def encode(self, texts, is_query):
        out, mask = self._forward([self._pre(t, is_query) for t in texts])
        m = mask[:, :, None].astype(np.float32)          # mean pooling, 带 mask
        pooled = (out * m).sum(axis=1) / np.maximum(m.sum(axis=1), 1e-9)
        return _l2(pooled)


class BGESmallZh(_OnnxBase):
    """bge 用 CLS pooling(不是 mean)。instruction 是开关,不是常量。"""

    name = "bge-small-zh-v1.5"
    dim = 512
    INSTRUCTION = "为这个句子生成表示以用于检索："

    def __init__(self, model_dir, threads=4, use_instruction=True):
        super().__init__(model_dir, threads)
        self.use_instruction = use_instruction
        # ⭐ 不加 instruction 时 query 和 passage 走的是同一个函数 ==> 对称。
        #   自检必须据此换判据,否则「编码相同」会被误判成红。
        self.asymmetric = use_instruction
        if use_instruction:
            self.name = self.name + "+instr"

    def encode(self, texts, is_query):
        if is_query and self.use_instruction:
            texts = [self.INSTRUCTION + t for t in texts]
        out, _ = self._forward(texts)
        return _l2(out[:, 0, :])                          # [CLS]


class Qwen3Embedding:
    """Qwen3-Embedding-0.6B:last-token(EOS) pooling + Instruct/Query 格式。

    ⛔ 旧脚本用 `"查询：" + q`,那不是训练时的格式。
    ⛔ 旧脚本的 sum(mask)-1 只在 right padding 下成立,而且没钉住 padding_side。
       这里显式钉成 right,并在 forward 里断言最后一个非 pad token 是 EOS。
    """

    name = "qwen3-embedding-0.6B"
    dim = 1024
    asymmetric = True          # query 带 Instruct 头,document 不带
    TASK = "Given a question from a role-play conversation, retrieve the stored memory that answers it"

    def __init__(self, model_dir, threads=4, batch=1):
        import torch
        from transformers import AutoModel, AutoTokenizer

        torch.set_num_threads(threads)
        self.torch = torch
        self.tokenizer = AutoTokenizer.from_pretrained(model_dir, padding_side="right")
        self.model = AutoModel.from_pretrained(
            model_dir, torch_dtype=torch.float32, device_map="cpu"
        ).eval()
        self.batch = batch
        self._establish_terminal()

    def _establish_terminal(self):
        """实测这个 tokenizer 到底把什么放在末尾,不信 config 的一面之词。

        ⛔ 我上一版写死了「末位必须 == tokenizer.eos_token_id」并手工拼接
           eos_token 字符串 —— 这正是我自己批评旧脚本的那个毛病:
           **依赖一个没被钉住的默认值**。这台机器上当场炸了:
             tokenizer.eos_token_id = 151645 (<|im_end|>,Qwen3 chat 继承来的)
             实际末位 token          = 151643 (<|endoftext|>,tokenizer 自动补的)
           我手工拼的 <|im_end|> 反而变成倒数第二个,凭空多了一个不该有的 token。

        改法:末位是什么由**实测**确定,只断言两件真正重要的事 ——
          ① 末位是个 special token(last-token pooling 必须落在哨兵位,
             不能落在随内容变化的普通 token 上)
          ② 它在每次编码里都一致
        """
        probe = "这是一句用来探明末位 token 的探针。"
        ids = self.tokenizer(probe)["input_ids"]
        special = set(self.tokenizer.all_special_ids or [])
        self.append_eos = False

        if ids and ids[-1] in special:
            self.term_id = ids[-1]                 # tokenizer 自己会补
        else:
            eos = self.tokenizer.eos_token_id
            if eos is None:
                raise RuntimeError(
                    "qwen3: tokenizer 既不自动补终止符,也没有 eos_token_id"
                    " -- last-token pooling 无从落脚")
            ids2 = self.tokenizer(probe + self.tokenizer.eos_token)["input_ids"]
            if not ids2 or ids2[-1] != eos:
                raise RuntimeError(
                    "qwen3: 手工补 eos 之后末位仍不是 %d(得到 %s)" % (eos, ids2[-3:]))
            self.append_eos = True
            self.term_id = eos

        self.term_str = self.tokenizer.convert_ids_to_tokens([self.term_id])[0]
        cfg_eos = self.tokenizer.eos_token_id
        print("  [qwen3] 末位 token = %d %s  (%s)"
              % (self.term_id, self.term_str,
                 "tokenizer 自动补" if not self.append_eos else "手工补"))
        if cfg_eos is not None and cfg_eos != self.term_id:
            # 不是错,但要留痕:这台机器的 config 和实际行为不一致。
            print("  [qwen3] ⚠ tokenizer.eos_token_id=%d %s 与实测末位不同 -- 采用实测值"
                  % (cfg_eos, self.tokenizer.convert_ids_to_tokens([cfg_eos])[0]))

    def _pre(self, t, q):
        # 官方格式:query 带指令,document 不带。
        s = ("Instruct: %s\nQuery: %s" % (self.TASK, t)) if q else t
        return s + self.tokenizer.eos_token if self.append_eos else s

    def encode(self, texts, is_query):
        torch = self.torch
        texts = [self._pre(t, is_query) for t in texts]
        vecs = []
        for i in range(0, len(texts), self.batch):
            chunk = texts[i: i + self.batch]
            enc = self.tokenizer(chunk, padding=True, truncation=True,
                                 max_length=MAX_LEN, return_tensors="pt")
            mask = enc["attention_mask"]
            last = mask.sum(dim=1) - 1                     # right padding
            ids = enc["input_ids"]
            got = ids[torch.arange(ids.shape[0]), last]
            # 闸还在,只是判据从「等于 config 说的 eos」换成「等于实测终止符」。
            # 截断把终止符切掉、padding 方向反了,这里照样红。
            if not bool((got == self.term_id).all()):
                raise RuntimeError(
                    "qwen3: 末位 token 不是终止符 %d %s (得到 %s) -- "
                    "padding 方向或 max_length 截断出错"
                    % (self.term_id, self.term_str, got.tolist()))
            with torch.no_grad():
                h = self.model(**enc).last_hidden_state.float()
            pooled = h[torch.arange(h.shape[0]), last]
            vecs.append(pooled.numpy().astype(np.float32))
        return _l2(np.concatenate(vecs, axis=0))


def build(kind: str, models_root: str, threads: int = 4):
    root = pathlib.Path(models_root)
    if kind == "e5":
        return E5Small(str(root / "e5_multilingual_small"), threads)
    if kind == "bge":
        return BGESmallZh(str(root / "bge_small_zh_v15"), threads, True)
    if kind == "bge-noinstr":
        return BGESmallZh(str(root / "bge_small_zh_v15"), threads, False)
    if kind == "qwen3":
        return Qwen3Embedding(str(root / "qwen3_embedding_0_6b"), threads)
    raise SystemExit("未知 backend: %s" % kind)


ALL = ["e5", "bge", "bge-noinstr", "qwen3"]


def timed(fn, *a, warmup=2, repeat=3):
    """CPU 上首次推理含图优化/线程池启动,必须丢弃冷启动再计时。"""
    for _ in range(warmup):
        fn(*a)
    ts = []
    for _ in range(repeat):
        t0 = time.perf_counter()
        fn(*a)
        ts.append((time.perf_counter() - t0) * 1000.0)
    return min(ts)
