# -*- coding: utf-8 -*-
"""池化/维度闸 —— 拿盘上的权威声明验 profile,不信我的记性。

为什么单独做成一道闸:
  池化写错是这类实验里最典型的「全绿但全错」。bge 用 [CLS],e5 用 mean。
  若把 bge 也 mean-pool,不会报错、不会异常,只会得到一张看起来完全正常
  但数字全错的表 —— 然后我会拿它去论证词表可不可移植。

权威来源:
  <model_dir>/1_Pooling/config.json   (sentence-transformers 导出时写的)
  <model_dir>/config.json             (hidden_size)

⚠ 找不到 1_Pooling 时**不算验过**。返回 'declared'(未验证)而不是 'ok',
  由调用方决定要不要继续,并且必须打印出来 —— 不许把"没验"混成"验过了"。
"""
import json
import os

_ST_KEYS = {
    "pooling_mode_cls_token": "cls",
    "pooling_mode_mean_tokens": "mean",
    "pooling_mode_lasttoken": "last",
    "pooling_mode_max_tokens": "max",
    "pooling_mode_mean_sqrt_len_tokens": "mean_sqrt",
}


class PoolingMismatch(Exception):
    pass


def _read_json(path):
    if not os.path.isfile(path):
        return None
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def verify(profile, model_root):
    """返回 (status, detail)。status ∈ {'ok', 'declared'}；不一致直接抛。"""
    if profile.runtime == "stub":
        return "ok", "stub 不涉及真模型"

    mdir = os.path.join(model_root, profile.dirname)
    if not os.path.isdir(mdir):
        raise PoolingMismatch("模型目录不存在: %s" % mdir)

    notes = []

    # --- 维度:config.json 的 hidden_size 是权威 ---
    cfg = _read_json(os.path.join(mdir, "config.json"))
    if cfg and "hidden_size" in cfg:
        hs = int(cfg["hidden_size"])
        if hs != profile.dim:
            raise PoolingMismatch(
                "维度对不上: profile 声明 dim=%d,但 %s/config.json 的 hidden_size=%d。\n"
                "  => profile 写错了,或者指错了模型目录。" % (profile.dim, profile.dirname, hs))
        notes.append("dim=%d 已核" % hs)
    else:
        notes.append("⚠ config.json 没有 hidden_size,dim 未核")

    # --- 池化:1_Pooling/config.json 是权威 ---
    pdir = os.path.join(model_root, profile.pooling_dir, "1_Pooling", "config.json")
    pcfg = _read_json(pdir)
    if pcfg is None:
        notes.append("⚠ 没找到 %s/1_Pooling/config.json => 池化**未经验证**"
                     % profile.pooling_dir)
        return "declared", "; ".join(notes)

    on = [name for key, name in _ST_KEYS.items() if pcfg.get(key)]
    if not on:
        notes.append("⚠ 1_Pooling 里没有任何 pooling_mode 为 true => 池化未经验证")
        return "declared", "; ".join(notes)
    if len(on) > 1:
        raise PoolingMismatch(
            "%s 的 1_Pooling 同时开了多种池化 %s —— 本台架只实现单一池化,拒绝猜。"
            % (profile.dirname, on))
    if on[0] != profile.pooling:
        raise PoolingMismatch(
            "池化对不上: profile 声明 '%s',但 %s/1_Pooling/config.json 说是 '%s'。\n"
            "  ⛔ 这正是「全绿但全错」的形状 —— 不改对不许往下跑。"
            % (profile.pooling, profile.pooling_dir, on[0]))
    notes.append("pooling=%s 已核(来自 %s/1_Pooling)" % (on[0], profile.pooling_dir))

    wed = pcfg.get("word_embedding_dimension")
    if wed and int(wed) != profile.dim:
        raise PoolingMismatch(
            "1_Pooling 的 word_embedding_dimension=%d 与 profile dim=%d 不符"
            % (int(wed), profile.dim))

    return "ok", "; ".join(notes)


def verify_all(profiles, model_root, verbose=True):
    out = {}
    for p in profiles:
        status, detail = verify(p, model_root)
        out[p.key] = (status, detail)
        if verbose:
            mark = "✅" if status == "ok" else "⚠ "
            print("  %s %-24s %s" % (mark, p.name, detail))
    return out
