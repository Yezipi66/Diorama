# model-bench —— 三模型对比

回主线。判据**完全复用 retrieval-lab**，语料**用同一份 `w0_base`** ——
换模型和换语料两个变量不许混在一起，否则数字没法归因。

**零 Rust 改动、零 `git status` 新增**（写 `target/model_bench/`）。

---

## 0. 为什么绕开 Rust

```
crates/haremcore_retrieval/src/embedding/real/onnx.rs
:40  E5_SMALL_MODEL_ENV                只有这一个 env
:47  E5_QUERY_PREFIX = "query: "       写死
:55  E5_SMALL_MODEL_REVISION           写死
:66  E5_SMALL_DIMENSION = 384          写死
```

bge 是 dim 512 + CLS pooling，qwen3 是 dim 1024 + EOS pooling + Instruct 格式。
**走 Rust 的 `suite_eval` 一个都过不去**，还会撞上你刚提交的 FPGUARD 指纹守卫。

⇒ 先用 Python 打分器拿结论，**知道该押哪个模型之后**，再谈「把这 4 个 const 提成模型名片」那次 Rust 改动。那时候才知道要支持哪些形状。

---

## 1. 旧 `scripts/eval_three_models.py` 的账

我先前说「三个加载器是好资产」，**只对了三分之一**。逐行读完：

| | 判定 |
|---|---|
| **e5** | ✅ mean pooling + mask、L2、`query: `/`passage: ` 都对。**校准锚本身没坏**，这最要紧 |
| **bge** | ⚠️ CLS pooling ✅、dim 512 ✅、前缀 ✅，但 v1.5 官方说短检索可以不加 instruction ⇒ **两种都得量** |
| **qwen3** | ⛔ 三个问题 |

qwen3 的三个：

1. `:210 self.instruction = "以冒号结尾的查询..."` —— **死代码**，定义了从没用过
2. query 前缀用 `"查询：" + q`，**不是训练时的格式**。官方是 `Instruct: {task}\nQuery: {q}`，文档侧不加。用错前缀会让 qwen3 系统性偏低 ⇒ 「qwen3 不行」的结论是假的
3. `:231 attention_mask.sum(dim=1) - 1` 当末位下标 —— 假设了 right padding

⭐ **关于第 3 条我要更正自己**：我当场说它「致命」，**说重了**。
`grep padding_side tokenizer_config.json` 返回空 ⇒ 没钉住 ⇒ transformers 默认 right ⇒ **那行恰好是对的**。
准确说法是：**对，但对得很脆** —— 依赖一个没被钉住的默认值，而 Qwen3-Embedding 官方示例走的是 `padding_side='left'` + `[:, -1]`。换个 transformers 版本就可能悄悄翻车。

本包里显式钉成 `padding_side="right"`，并在每次 forward 里**断言末位 token 就是 EOS**。

顺带确认的事实：
```
qwen3_embedding_0_6b/model.safetensors  1,191,586,416 B ≈ 0.6B 参数 @ bf16  ✅ 真权重
qwen3_embedding_0_6b_full/              4.4M，无任何权重文件  ⛔ 空壳，中断下载的残留
```

---

## 2. 两道机械闸

### 闸一 · 自检（`selfcheck.py`）—— 尺子本身有没有坏

六条，任何一条红，该 backend 的数字一个都不许看：

| 检查 | 挡的是什么 |
|---|---|
| 维度 == 声明值 | 加载错模型 |
| L2 归一化 | 忘了归一化（余弦全乱） |
| ⭐ **batch 不变性** | **padding 方向 / mask / pooling 的一切错误** |
| 确定性 | 有随机性 ⇒ 后面所有对比作废 |
| query ≠ passage 编码 | 前缀/指令根本没生效 |
| 相关 > 无关 | pooling 整个取错 |

⭐ **batch 不变性是这里最有用的一条**：同一句话，`batch=1` 单独编码 vs `batch=3` 混批编码（有 padding），两个向量必须一致到 `1e-4`。
**它不需要我事先知道 `padding_side` 是什么** —— 错了就是红。上面 qwen3 那个「脆」的地方，由它兜底。

### 闸二 · 校准（`calibrate.py`）—— 尺子和 Rust 是不是同一把

Python 打分器的分词、pooling、归一化、前缀**全是重写的**。写错了它不会报错，
只会安静地吐出一整套看着完全正常的数字。**上一轮 stub 那个坑就是这么来的。**

所以：**先用 e5 跑，必须复现 Rust `run_w0_base.txt`**。

```
最大 |Δsim|   <= 0.002        (两边都只印 4 位，加浮点累加顺序差异)
完整排名一致  >= 90%           (平场上 ±0.0001 就能换名次，不强求 100%)
题目集合      必须完全相同
```

**对不上就在这里停住** —— `run_bench.sh` 不会往下跑 bge/qwen3。
不然我会把自己的实现 bug 包装成「模型差异」端给你看。

---

## 3. 跑

```bash
cd ~/Project/Haremcore && unzip model-bench.zip

# 一次性:建 venv(torch 走 CPU-only 源，约 200MB)
bash scripts/bench/model-bench/scripts/00_setup_venv.sh

# 前置:必须先有 retrieval-lab 的产物(同一份语料 + Rust 真值)
bash scripts/bench/model-bench/scripts/run_bench.sh
```

前置检查会硬报错如果缺：
```
target/retrieval_lab/suite_w0_base.json     语料
target/retrieval_lab/runs/run_w0_base.txt   Rust 真值 + 词法序
```
你上一轮已经跑出来了，应该都在。

⭐ **词法序是从 Rust transcript 原样搬过来的** —— 词法通道与嵌入模型无关，
搬过来「+词法 RRF」那几行在三个模型之间才可比。

四个 backend：`e5` / `bge`（带 instruction）/ `bge-noinstr` / `qwen3`。

---

## 4. CPU 延迟是一等公民

这台机器没有 GPU —— **这正好，因为这就是真实部署形态**。HaremCore 是本地 RP runtime，用户机器绝大多数没有 GPU。

延迟表**已丢弃冷启动**（前两次推理丢掉再取 3 次最小值）。CPU 上首次推理含图优化和线程池启动，不预热的数字全是假的。

```
backend   加载ms   全库38条ms   单条doc-ms   查询p50-ms
```

⚠️ **先把可能的结局说在前面**：qwen3-0.6b 在 CPU 上如果每次查询要 1–2 秒，
**它准确率赢了也没用**。这轮很可能的结论是「留在 e5/bge，把力气花在判据上」。
我不会为了让主线好看而回避这个结果。

---

## 5. 判读规则（跑之前定死）

| 结果 | 结论 |
|---|---|
| 某模型 hit@1 明显高于 e5 **且**查询 p50 < 100ms | ✅ 换模型，值得那次 Rust 改动 |
| 准确率赢但 p50 > 500ms | ⚠️ 对 RP 实时对话太慢。除非改成异步预取，否则不换 |
| 三个模型 hit@1 都在 ±5 点内 | ⛔ **模型不是瓶颈**。停止换模型，力气全放判据（scope / 重排 / 判官） |
| **有模型让 `empty_max < gold_max`** | ⭐⭐ 头等大事。说明闸门还有救，阈值路没死 |
| 所有模型都 `empty_max > gold_max` | ⛔ **阈值路定论性地死了**。直接上交叉编码器/判官，不再犹豫 |
| `bge-noinstr` 明显好于 `bge` | 📌 instruction 是负担，记进模型名片 |

⭐ 第 4/5 行是这轮**真正要买的信息**。排序谁赢是次要的 —— 排序已经能靠 scope+锚拿到 73.3%，
而闸门在 e5 上是**无解**的（`empty_max 0.9047 > gold_max 0.9004`）。
**如果换个模型就能把 adjacent 负例压下去，那是比 +10 点排序值钱得多的发现。**

---

## 6. 沙箱验了什么

- ✅ 五个脚本 `bash -n` / `ast.parse` 全过
- ✅ `score.py` 的输出格式逐行喂进 `lab.py` 的四个正则，**全部匹配**（含 `gold=[]` 空负例）
- ✅ **`lab.py` 那条缝的验红 5/5**（见下）
- ✅ retrieval-lab 真数据回归：四张表逐字未变

### `lab.py` 开了一条缝，所以补了走原路的测试

Rust 的 `suite_eval` 一次跑两段（stub 在前、real 在后），所以「只有 1 段」= 「real 段没生成」——**上一轮就是这么被骗的，这条闸不能松**。
但纯 Python 打分器天生只有 1 段。它必须显式自报 `producer=python-scorer` 才豁免段数检查。

```
Rust 1 段 label=stub            -> 拒        PASS
Rust 2 段 末段 stub             -> 拒        PASS
Rust 1 段 label=real            -> 拒        PASS  ← 原路一点没松
python-scorer 1 段              -> 放行      PASS
python-scorer 但 label 含 stub  -> 拒        PASS  ← 缝有牙，不放 stub 过去
```

### 顺手修了 `lab.py` 一个真 bug

transcript 里没有 `expect_empty` 题时，表3 会 `IndexError` 崩掉。
现在改成明确说明并跳过。同时新增一条判定：**该沉默最高分 > 该答最高分**时直接点名
「不存在任何 θ 能零误开火」，不再让人自己去比两行数字。

⚠️ `scripts/bench/retrieval-lab/scripts/lab.py` 也同步改了。**本包里的 `lab.py` 是新版**，
可以直接覆盖过去（`cp scripts/bench/model-bench/scripts/lab.py scripts/bench/retrieval-lab/scripts/lab.py`）。

### ⛔ 没验到的

**一次前向都没跑过** —— 沙箱里没有模型权重、没有 ONNX Runtime、没有 torch。

所以下面这些**只有你的机器能回答**：
- Python e5 到底能不能复现 Rust 的数（`calibrate.py` 会当场告诉你）
- qwen3 的 `AutoModel` 加载路径、EOS 断言、`last_hidden_state` 形状
- bge 的 ONNX 输入名（如果它有我没预料的输入，`backends.py` 会**硬报错**而不是喂零 —— 旧脚本喂零）

**校准闸没过就把输出贴给我**，不要往下跑。

---

## 7. r2 修了什么（2026-08-25）

第一次真跑，自检报了 2 条红。**闸是对的，红的是我。**

### ① `bge-noinstr` 「query 与 passage 编码相同」 —— **我的检查写错了**

`bge-noinstr` 的定义就是 query 不加前缀，而 bge 对 passage 本来就不加前缀
⇒ 两条路是**同一个函数** ⇒ 编码逐位相同是**正确行为**。

修法：backend 自报 `asymmetric`，判据跟着它走，**两个分支都有牙**：

| 声明 | 判据 | 挡什么 |
|---|---|---|
| 非对称（e5 / bge+instr / qwen3） | 必须**不同** | 前缀/指令根本没生效 |
| 对称（bge-noinstr） | 必须**完全相同** | 不该加的前缀偷偷漏进来 |

4/4 验红（每个分支的对与错各一条）。

### ② qwen3 「末位 token 不是 EOS(151643 vs 151645)」 —— **真问题，而且是我自己批评过的那个毛病**

```
tokenizer.eos_token_id = 151645  <|im_end|>      ← Qwen3 chat 继承来的 config
实际末位 token          = 151643  <|endoftext|>   ← tokenizer 自动补的
```

我上一版**手工拼接 `eos_token` 字符串**，还写死了「末位必须 == `tokenizer.eos_token_id`」。
结果：我拼的 `<|im_end|>` 变成**倒数第二个**，凭空多了一个训练时不存在的 token。

⭐ 这正是我批评旧脚本 `sum(mask)-1` 时说的那句话 ——「**依赖一个没被钉住的默认值**」。
我一边批评它，一边在隔壁犯同一个错。

修法：末位是什么由**实测**确定（加载时拿探针句 encode 一次），只断言两件真正要紧的事：
1. 末位是个 **special token**（last-token pooling 必须落在哨兵位，不能落在随内容变的普通 token 上）
2. 每次编码都一致（截断切掉终止符、padding 方向反了，照样红）

配 3 条验红：自动补 / 需手工补时回退 / 两者都没有 → `RuntimeError`。
并且会**把 config 与实测的不一致打印出来**，不静默吞掉。

### ③ Debian 的 venv 半成品

`python3 -m venv` 造出了有 `bin/python` 却**没有 pip** 的 venv（缺 `python3-venv`），
而依赖其实系统里都装着 —— 所以 bench 照样跑起来了。

修法：`run_bench.sh` 改成**按「能不能 import」挑解释器**，不按路径挑。
顺序 `$HAREMCORE_PY` → `.venv-emb/bin/python` → `python3`，第一个能 import
`numpy/onnxruntime/tokenizers` 的胜出，并单独报告 torch/transformers 在不在
（不在就跳过 qwen3，e5/bge 不受影响）。
`00_setup_venv.sh` 现在会检测 pip 缺失、试 `ensurepip`、失败就打印系统 python3 的实际现状和两条修法。

⭐ **你其实可以不管 venv，直接再跑一次 `run_bench.sh`。**

---

## 8. 跑完请回贴

`1/4 自检` 到最后 `CPU 延迟` 表之间的**全部输出**。校准那一段尤其不要省。
