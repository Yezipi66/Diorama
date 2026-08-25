# gate_roc.py —— 补表3 的账

**不跑模型**，只重算你已经生成的 transcript。10 秒出结果。

```bash
cd ~/Project/Haremcore
cp gate_roc.py scripts/bench/model-bench/scripts/          # lab.py 你已经有了,不用覆盖

.venv-emb/bin/python scripts/bench/model-bench/scripts/gate_roc.py \
  target/model_bench/py_*.txt \
  target/retrieval_lab/runs/run_w0_base.txt \
  --suite target/retrieval_lab/suite_w0_base.json
```

## 为什么要有它

我在 README 的判读规则里预登记了一条：

> 有模型让 `empty_max < gold_max` ⇒ ⭐⭐ 头等大事，闸门还有救

bge / bge-noinstr / qwen3 **三个全都满足了**。按这条规则我该给你报捷。

**但它们的零误开火点全部只命中 1/30。**

那条规则只看了 max 的相对位置，**没看这个位置有没有实用价值**。
「有一道 gold 恰好比所有负例高」和「闸门能用」完全是两回事 ——
前者是一根头发丝的技术性成立，后者才是产品。

**这条规则是我写的，写得太粗，我按它下结论就会给你一个假捷报。** 所以换判据。

## 换成什么

**表A · AUC** = P(随机一道该答题的 top1_sim > 随机一道该沉默题的)
**无量纲，所以能跨模型比**。e5 的 0.8959 和 bge 的 0.7190 不是同一把尺，
绝对值不能比；AUC 可以。0.5 = 抛硬币，0.8 = 明显有信号，1.0 = 完美可分。

⭐ 单看 `adjacent` 那一列。referential / legacy 是送分题，会把总 AUC 抬高。

**表B · 固定误开火预算下的召回**：产品问的从来不是「有没有完美阈值」，
而是「我最多容忍误开火 b 道，能记起多少」。

**表C · 形状诊断**：adjacent 负例的中位数落在 gold 区间的哪个位置（0=底，1=顶）。
接近 0 = 负例整体被压到底部，只剩长尾几个越界 ⇒ **可以靠判官/规则单独处理**。
接近 0.5 = 负例和 gold 混在一起 ⇒ **形状本身就是坏的，换阈值没用**。

## 沙箱验了什么

- AUC 数学 4/4（完全可分 1.0 / 完全反向 0.0 / 全并列 0.5 / 手算 3/6）
- budget 数学 2/2（b=0 和 b=1 各一个手算例）
- 真 transcript 跑通（36 题旧套件）
- ⛔ **修了我自己写死结论的毛病**：上一版把「该答 30 道 / 该沉默 26 道」
  和「b=0 那列全是个位数」印死在代码里。换一份 transcript 当场变成假话
  （旧 36 题套件上 b=0 是 24/30）。现在计数和结论**全部从数据算**。
