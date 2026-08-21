#!/usr/bin/env python3
"""Offline embedding comparison harness for HaremCore B6c2 runtime spike.

Loads three local embedding models and scores a fixed set of Chinese
query↔document pairs that stress the abstract↔concrete recall gap the
project flagged (e5 all-MiniLM career->store = 0.022 legacy finding).

Fully offline: all inputs are local paths or in-script constants. No network.
Envs:
    HF_ENDPOINT=https://hf-mirror.com  (only needed on first import; models
                                       are loaded from local dirs here)
Run:
    .venv-emb/bin/python scripts/eval_three_models.py
"""

from __future__ import annotations

import json
import os
import time
from pathlib import Path
from typing import Any

import numpy as np

ROOT = Path(__file__).resolve().parents[1]
MODELS = ROOT / "models"
DYLIB = "/usr/lib/x86_64-linux-gnu/libonnxruntime.so.1.21.0"

# ---------------------------------------------------------------------------
# Abstract<->concrete Chinese test pairs (the recall gap we care about)
# query (abstract/general) -> expected relevant doc (concrete)
# ---------------------------------------------------------------------------
PAIRS = [
    # (label, query, relevant_doc, irrelevant_doc)
    ("career_store", "我的职业生涯", "我叔叔开了一家五金店", "今天天气不错"),
    ("profession_shop", "我的职业经历", "爷爷的杂货铺开了二十年", "明天下雨"),
    ("hobby_craft", "兴趣爱好", "我在工作室烧制陶器", "股票又涨了"),
    ("memory_family", "童年记忆", "奶奶在院子里种满向日葵", "服务器重启了"),
    ("travel_city", "那次旅行", "我们在成都的玉林路吃了串串", "会议改到周五"),
    ("skill_code", "编程技能", "他用 Rust 重写了整个检索模块", "午饭吃什么"),
]


# ---------------------------------------------------------------------------
# Cosine similarity helpers
# ---------------------------------------------------------------------------
def cosine_sim(a: np.ndarray, b: np.ndarray) -> float:
    a = a.ravel()
    b = b.ravel()
    if a.shape[0] != b.shape[0]:
        raise ValueError(f"dim mismatch {a.shape} vs {b.shape}")
    na, nb = float(np.linalg.norm(a)), float(np.linalg.norm(b))
    if na == 0.0 or nb == 0.0:
        return 0.0
    return float(np.dot(a, b) / (na * nb))


# ---------------------------------------------------------------------------
# Model A: intfloat/multilingual-e5-small (ONNX, mean pool, L2, "query: "/"passage: ")
# ---------------------------------------------------------------------------
class E5Small:
    name = "multilingual-e5-small"
    dim = 384

    def __init__(self) -> None:
        try:
            import onnxruntime as ort  # noqa: F401  (side-effect import via env)
        except Exception as e:
            raise RuntimeError(f"onnxruntime import failed: {e}")
        try:
            from tokenizers import Tokenizer
            import onnxruntime as ort
        except Exception as e:
            raise RuntimeError(f"e5 deps load failed: {e}")

        d = MODELS / "e5_multilingual_small"
        self.tokenizer = Tokenizer.from_file(str(d / "tokenizer.json"))
        sess_opts = ort.SessionOptions()
        # Prefer CPU EP available in the system lib.
        try:
            sess_opts.add_session_config_entry("session.intra_op.num_threads", "4")
        except Exception:
            pass
        self.session = ort.InferenceSession(str(d / "model.onnx"), sess_opts)

    def _prefix(self, text: str, is_query: bool) -> str:
        return f"query: {text}" if is_query else f"passage: {text}"

    def _encode(self, texts: list[str], is_query: bool) -> np.ndarray:
        pref = [self._prefix(t, is_query) for t in texts]
        tok = self.tokenizer.encode_batch(pref, add_special_tokens=True)
        ids = [t.ids for t in tok]
        mask = [t.attention_mask for t in tok]
        max_len = max((len(m) for m in mask), default=0)
        pad_ids = np.full((len(texts), max_len), 0, dtype=np.int64)
        pad_mask = np.zeros((len(texts), max_len), dtype=np.int64)
        for i, (a, m) in enumerate(zip(ids, mask)):
            pad_ids[i, : len(a)] = a
            pad_mask[i, : len(m)] = m
        inp = {n: arr for n, arr in [
            ("input_ids", pad_ids),
            ("attention_mask", pad_mask),
            ("token_type_ids", np.zeros_like(pad_ids)),
        ] if n in self.session.get_inputs()[0].name or True}
        # bind by actual input names
        inputs = {}
        for inp_t in self.session.get_inputs():
            nm = inp_t.name
            if nm == "input_ids":
                inputs[nm] = pad_ids
            elif nm == "attention_mask":
                inputs[nm] = pad_mask
            elif nm == "token_type_ids":
                inputs[nm] = np.zeros_like(pad_ids)
            else:
                inputs[nm] = np.zeros_like(pad_ids)
        out = self.session.run(None, inputs)[0]  # [B, L, D] last hidden state
        out = out.astype(np.float32)
        mask_f = pad_mask[:, :, None].astype(np.float32)
        pooled = np.sum(out * mask_f, axis=1) / np.maximum(mask_f.sum(axis=1), 1e-9)
        norm = np.linalg.norm(pooled, axis=1, keepdims=True).clip(min=1e-9)
        return pooled / norm

    def embed_query(self, q: str) -> np.ndarray:
        return self._encode([q], True)[0]

    def embed_docs(self, docs: list[str]) -> np.ndarray:
        return self._encode(docs, False)


# ---------------------------------------------------------------------------
# Model B: bge-small-zh-v1.5 (ONNX, [CLS] pool, L2, "为……提供表示")
# ---------------------------------------------------------------------------
class BGESmallZh:
    name = "bge-small-zh-v1.5"
    dim = 512

    def __init__(self) -> None:
        from tokenizers import Tokenizer
        import onnxruntime as ort

        d = MODELS / "bge_small_zh_v15"
        self.tokenizer = Tokenizer.from_file(str(d / "tokenizer.json"))
        sess_opts = ort.SessionOptions()
        try:
            sess_opts.add_session_config_entry("session.intra_op.num_threads", "4")
        except Exception:
            pass
        self.session = ort.InferenceSession(str(d / "model.onnx"), sess_opts)
        self.cls_pooling = True  # bge: [CLS] token

    def _encode(self, texts: list[str], is_query: bool) -> np.ndarray:
        # bge-zh convention
        prefix = "为这个句子生成表示以用于检索： "
        prefixed = [f"{prefix}{t}" if is_query else t for t in texts]
        tok = self.tokenizer.encode_batch(prefixed, add_special_tokens=True)
        ids = [t.ids for t in tok]
        max_len = min(max((len(a) for a in ids), default=0), 512)
        pad_ids = np.full((len(texts), max_len), 0, dtype=np.int64)
        pad_mask = np.zeros((len(texts), max_len), dtype=np.int64)
        for i, a in enumerate(ids):
            a = a[:max_len]
            pad_ids[i, : len(a)] = a
            pad_mask[i, : len(a)] = 1
        inputs = {}
        for inp_t in self.session.get_inputs():
            nm = inp_t.name
            if nm == "input_ids":
                inputs[nm] = pad_ids
            elif nm == "attention_mask":
                inputs[nm] = pad_mask
            elif nm == "token_type_ids":
                inputs[nm] = np.zeros_like(pad_ids)
        out = self.session.run(None, inputs)[0].astype(np.float32)
        if self.cls_pooling:
            pooled = out[:, 0, :]
        else:
            mask_f = pad_mask[:, :, None].astype(np.float32)
            pooled = np.sum(out * mask_f, axis=1) / np.maximum(mask_f.sum(axis=1), 1e-9)
        norm = np.linalg.norm(pooled, axis=1, keepdims=True).clip(min=1e-9)
        return pooled / norm

    def embed_query(self, q: str) -> np.ndarray:
        return self._encode([q], True)[0]

    def embed_docs(self, docs: list[str]) -> np.ndarray:
        return self._encode(docs, False)


# ---------------------------------------------------------------------------
# Model C: Qwen3-Embedding-0.6B (PyTorch, [EOS] pool, L2, "查询: "/no prefix)
# ---------------------------------------------------------------------------
class Qwen3Embedding:
    name = "qwen3-embedding-0.6B"
    dim = 1024

    def __init__(self) -> None:
        from transformers import AutoModel, AutoTokenizer

        d = str(MODELS / "qwen3_embedding_0_6b")
        self.tokenizer = AutoTokenizer.from_pretrained(d, trust_remote_code=True)
        self.model = AutoModel.from_pretrained(
            d,
            trust_remote_code=True,
            torch_dtype="auto",
            device_map="cpu",
        )
        self.model.eval()
        self.instruction = "以冒号结尾的查询，请忽略'查询：'前缀本身"

    def embed_query(self, q: str) -> np.ndarray:
        text = "查询：" + q
        return self._encode([text])[0]

    def embed_docs(self, docs: list[str]) -> np.ndarray:
        return self._encode(docs)

    def _encode(self, texts: list[str]) -> np.ndarray:
        from torch import no_grad

        enc = self.tokenizer(
            texts,
            padding=True,
            truncation=True,
            return_tensors="pt",
            max_length=512,
        )
        with no_grad():
            out = self.model(**enc)
        last_hidden = out.last_hidden_state
        # Qwen embedding pooling: use EOS token (last non-pad) representation.
        attention_mask = enc["attention_mask"]
        # positions of EOS / last token per row
        last_indices = attention_mask.sum(dim=1, keepdim=True) - 1
        last_hidden = last_hidden.float()
        idx = last_indices.unsqueeze(-1)  # [B,1,1] -> [B,1,D]
        pooled = last_hidden.gather(1, idx.expand_as(last_hidden))[:, 0, :]  # [B, D]
        pooled = pooled.numpy().astype(np.float32)
        norm = np.linalg.norm(pooled, axis=1, keepdims=True).clip(min=1e-9)
        return pooled / norm


# ---------------------------------------------------------------------------
# Runner
# ---------------------------------------------------------------------------
def make_backends():  # -> list[dict[str, Any]]
    backends: list[dict[str, Any]] = []
    try:
        backends.append({"obj": E5Small(), "name": E5Small.name, "dim": E5Small.dim})
        print(f"[ok] loaded {E5Small.name} (dim={E5Small.dim})")
    except Exception as e:
        print(f"[SKIP] {E5Small.name}: {e}")
    try:
        backends.append({"obj": BGESmallZh(), "name": BGESmallZh.name, "dim": BGESmallZh.dim})
        print(f"[ok] loaded {BGESmallZh.name} (dim={BGESmallZh.dim})")
    except Exception as e:
        print(f"[SKIP] {BGESmallZh.name}: {e}")
    try:
        backends.append({"obj": Qwen3Embedding(), "name": Qwen3Embedding.name, "dim": Qwen3Embedding.dim})
        print(f"[ok] loaded {Qwen3Embedding.name} (dim={Qwen3Embedding.dim})")
    except Exception as e:
        print(f"[SKIP] {Qwen3Embedding.name}: {e}")
    return backends


def run(backends: list[dict[str, Any]]) -> dict[str, Any]:
    rows = []
    for label, query, rel_doc, _irrel in PAIRS:
        row: dict[str, Any] = {"label": label, "query": query, "rel_doc": rel_doc}
        for b in backends:
            t0 = time.perf_counter()
            qv = b["obj"].embed_query(query)
            dv = b["obj"].embed_docs([rel_doc])[0]
            dt = time.perf_counter() - t0
            row[f"{b['name']}"] = {"sim": round(cosine_sim(qv, dv), 4), "ms": round(dt * 1000, 1)}
        rows.append(row)
    return {"dims": {b["name"]: b["dim"] for b in backends}, "rows": rows}


def print_table(result: dict[str, Any]) -> None:
    names = [n for n in result["dims"]]
    print("\n=== abstract<->concrete recall (query <-> relevant doc, cosine) ===")
    header = f"{'label':<16}" + "".join(f"{n:>22}" for n in names)
    print(header)
    print("-" * len(header))
    for r in result["rows"]:
        line = f"{r['label']:<16}"
        for n in names:
            d = r.get(n, {"sim": "-", "ms": "-"})
            line += f"  {d['sim']:.4f} ({d['ms']:>5}ms)"
        print(line)


def main() -> None:
    print(f"dylib: {DYLIB} exists={Path(DYLIB).exists()}")
    print(f"model root: {MODELS}")
    backends = make_backends()
    if not backends:
        raise SystemExit("no backends loaded")
    result = run(backends)
    print_table(result)
    out = ROOT / "docs" / "Hermes" / "Notes" / "e5_bge_qwen3_eval_2026-08-21.json"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(result, ensure_ascii=False, indent=2))
    print(f"\n[written] {out}")


if __name__ == "__main__":
    main()
