# -*- coding: utf-8 -*-
"""profile 驱动的 backend。机械部分与模型无关,模型专属的东西全在 profile 里。

这正是 Rust 侧该有的形状:onnx.rs 的 session/IO 绑定/padding 本来就是通用的
(注释明说 input names 是从真 session discovered、never assumed),
只有前缀/维度/池化/revision 是 e5 专属。
"""
import hashlib
import os
import time

import numpy as np


def _l2(x):
    n = np.linalg.norm(x, axis=1, keepdims=True)
    return x / np.clip(n, 1e-9, None)


def _pool(out, mask, mode):
    """out: (n, seq, hidden) float32; mask: (n, seq) int64"""
    if mode == "cls":
        return out[:, 0, :]
    if mode == "mean":
        m = mask[:, :, None].astype(np.float32)
        return np.sum(out * m, axis=1) / np.maximum(m.sum(axis=1), 1e-9)
    if mode == "last":
        # 最后一个非 pad token(右 padding)
        idx = np.maximum(mask.sum(axis=1) - 1, 0)
        return out[np.arange(out.shape[0]), idx, :]
    raise ValueError("未实现的池化: %s" % mode)


class StubBackend(object):
    """确定性哈希。⛔ 不是语义,只用来在无权重的机器上验整条链的逻辑。"""

    def __init__(self, profile, model_root=None):
        self.profile = profile
        t0 = time.perf_counter()
        self.load_seconds = time.perf_counter() - t0

    def embed(self, texts, is_query):
        p = self.profile
        rendered = [p.render_query(t) if is_query else p.render_doc(t) for t in texts]
        vecs = np.zeros((len(rendered), p.dim), dtype=np.float32)
        for i, t in enumerate(rendered):
            h = hashlib.sha256(t.encode("utf-8")).digest()
            raw = np.frombuffer((h * (p.dim // len(h) + 1))[: p.dim], dtype=np.uint8)
            vecs[i] = raw.astype(np.float32) - 127.5
        return _l2(vecs)


class OnnxBackend(object):
    def __init__(self, profile, model_root):
        from tokenizers import Tokenizer
        import onnxruntime as ort

        self.profile = profile
        d = os.path.join(model_root, profile.dirname)
        t0 = time.perf_counter()
        self.tokenizer = Tokenizer.from_file(os.path.join(d, "tokenizer.json"))
        opts = ort.SessionOptions()
        try:
            opts.add_session_config_entry("session.intra_op.num_threads", "4")
        except Exception:
            pass
        self.session = ort.InferenceSession(os.path.join(d, "model.onnx"), opts)
        self.load_seconds = time.perf_counter() - t0
        self.input_names = [i.name for i in self.session.get_inputs()]

    def embed(self, texts, is_query):
        p = self.profile
        rendered = [p.render_query(t) if is_query else p.render_doc(t) for t in texts]
        enc = self.tokenizer.encode_batch(rendered, add_special_tokens=True)
        ids = [e.ids[: p.max_seq] for e in enc]
        L = max((len(a) for a in ids), default=1)
        pad = np.zeros((len(ids), L), dtype=np.int64)
        mask = np.zeros((len(ids), L), dtype=np.int64)
        for i, a in enumerate(ids):
            pad[i, : len(a)] = a
            mask[i, : len(a)] = 1
        feed = {}
        for nm in self.input_names:
            if nm == "input_ids":
                feed[nm] = pad
            elif nm == "attention_mask":
                feed[nm] = mask
            elif nm == "token_type_ids":
                feed[nm] = np.zeros_like(pad)
        out = self.session.run(None, feed)[0].astype(np.float32)
        pooled = _pool(out, mask, p.pooling)
        if pooled.shape[1] != p.dim:
            raise RuntimeError(
                "输出维度 %d != profile 声明 %d —— profile 或模型对不上"
                % (pooled.shape[1], p.dim))
        return _l2(pooled)


class TorchBackend(object):
    """safetensors / PyTorch eager。给 qwen3 用。"""

    def __init__(self, profile, model_root):
        import torch
        from transformers import AutoModel, AutoTokenizer

        self.profile = profile
        self.torch = torch
        d = os.path.join(model_root, profile.dirname)
        t0 = time.perf_counter()
        self.tokenizer = AutoTokenizer.from_pretrained(d)
        self.model = AutoModel.from_pretrained(d, torch_dtype=torch.float32)
        self.model.eval()
        try:
            torch.set_num_threads(4)
        except Exception:
            pass
        self.load_seconds = time.perf_counter() - t0

    def embed(self, texts, is_query):
        p = self.profile
        torch = self.torch
        rendered = [p.render_query(t) if is_query else p.render_doc(t) for t in texts]
        enc = self.tokenizer(rendered, padding=True, truncation=True,
                             max_length=p.max_seq, return_tensors="pt")
        with torch.no_grad():
            out = self.model(**enc).last_hidden_state.to(torch.float32).numpy()
        mask = enc["attention_mask"].numpy().astype(np.int64)
        pooled = _pool(out, mask, p.pooling)
        if pooled.shape[1] != p.dim:
            raise RuntimeError(
                "输出维度 %d != profile 声明 %d" % (pooled.shape[1], p.dim))
        return _l2(pooled)


_IMPL = {"onnx": OnnxBackend, "torch": TorchBackend, "stub": StubBackend}


def build(profile, model_root):
    return _IMPL[profile.runtime](profile, model_root)


class CachedBackend(object):
    """(model, is_query, text) -> vec。查询向量在 6 个臂里完全相同,靠它抵掉 qwen 的慢。

    ⛔ 缓存只跨臂复用,不跨模型 —— key 里带 profile.key。
    """

    def __init__(self, inner):
        self.inner = inner
        self.profile = inner.profile
        self.load_seconds = inner.load_seconds
        self._c = {}
        self.hits = 0
        self.misses = 0

    def embed(self, texts, is_query):
        keys = [(is_query, t) for t in texts]
        todo = [i for i, k in enumerate(keys) if k not in self._c]
        if todo:
            vecs = self.inner.embed([texts[i] for i in todo], is_query)
            for j, i in enumerate(todo):
                self._c[keys[i]] = vecs[j]
        self.hits += len(keys) - len(todo)
        self.misses += len(todo)
        return np.stack([self._c[k] for k in keys])
