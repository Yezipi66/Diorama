# 写入门假设探针 (writegate-probe)

一次实验,回答一个问题:**检索失败是不是「写入时缺了桥接词」造成的?**

答案决定后面几周做不做写入门规整。**成本:改 0 行 Rust,4 次真模型跑,约 2 分钟。**

---

## 0. 为什么是这个实验

36 题真模型基线里,有两道题**怎么取都取不到**:

| 题 | query | gold | 排名 |
|---|---|---|---|
| A01 | 你还记得我平时**干什么活儿**吗? | M01 | **35 / 38** |
| A12 | 我在**钱上面紧不紧张** | M01 + M03 | 25 / 38 |

M01 原文:`用户在一家 24 小时便利店上夜班,时薪 22 块。`

两道题**病因相同**:query 和 doc 之间缺少共同的抽象层。

- 「干什么活儿」↔「便利店上夜班」—— 中间缺 **「工作 / 职业」**,两边都没有这个词
- 「钱上面紧不紧张」↔「时薪 22 块」—— 中间缺 **「收入 / 经济状况」**,同样两边都没有

e5 是 sentence-similarity 模型,判的是「两句话像不像」,不是「这句能不能回答那个问题」。
没有任何共同的抽象层 ⇒ 排 35/38 是**合理的**,不是模型笨。

⭐ **检索有两端。query 端管不着(用户就那么说话),doc 端 100% 由写入时决定。**
所以杠杆只可能在写入侧 —— 而 `retrieval` 侧现在对文本是**纯直通**,
`payload.rs` 把向量绑死在 `content_sha256`(revision body 的哈希)上,写什么嵌什么。

本探针**只改 M01 一条**,给它补上桥接词,看 A01 能从 35/38 爬到第几。

---

## 1. 为什么这次没有编译风险

`suite_eval.rs:53` 起,语料路径本来就是运行期配置:

```rust
const SUITE_ENV: &str = "HAREMCORE_EVAL_SUITE_JSON";
```

⇒ 换语料 = 换环境变量。**本包不含任何 `.rs` 文件,不改仓库任何一个字节。**
(此前所有交付都带「沙箱无 Rust 工具链、未经编译验证」的免责声明;本包不需要。)

---

## 2. 四个变体

只有 M01 的 `text` 不同,其余 37 条记忆 + 全部 36 道 probe **逐字节相同**。

| 变体 | M01 文本 |
|---|---|
| `v0_control` | `用户在一家 24 小时便利店上夜班,时薪 22 块。` ← 原样对照 |
| `v1_bracket` | `[工作 收入] 用户在一家 24 小时便利店上夜班,时薪 22 块。` |
| `v2_natural` | `用户的工作是在一家 24 小时便利店上夜班,时薪 22 块,收入不高。` |
| `v3_doc2query` | `用户在一家 24 小时便利店上夜班,时薪 22 块。(平时干什么活儿、做什么工作、收入怎么样、钱紧不紧张)` |

⭐ 四组一起跑,是为了知道**哪种写法有效**,而不只是「有没有效」——
这三种形状分别对应三种写入门设计(结构化标签 / 自然语言改写 / doc2query),
边际成本只是多跑 3 次 × 约 20 秒。

⚠️ `v0_control` 必须一起跑。同机同轮的对照,才排除得掉「今天这台机器读数就是不一样」。

---

## 3. 装 + 跑

包不进仓库,放哪都行,脚本自己往上找 `Cargo.toml` 定位仓库根。

```bash
unzip writegate-probe.zip
cd writegate-probe

# ⛔ 先找出你机器上的真实路径,不要照抄任何示例值
grep -rn E5_SMALL_MODEL_DIR --include=*.sh --include=*.txt --include=*.md . | head
ls /usr/lib/x86_64-linux-gnu/libonnxruntime.so*

export HAREMCORE_E5_SMALL_MODEL_DIR=<上面查出来的真目录>
export HAREMCORE_ONNXRUNTIME_DYLIB=<上面查出来的真 .so>

bash scripts/run_probe.sh
```

### ⛔ 这个坑我踩过一次,现在有两道闸拦着

**env 没设**不可怕(明显)。**env 设了但路径不存在**才要命:
`suite_real_model_run_or_skip` 会**静默 SKIP**,只剩 stub 段跑完,
而 stub 是**确定性哈希假向量**——它照样输出完整表格,数字看着完全正常。

两道闸:

1. `run_probe.sh` 检查两个路径**是否真的 resolve**(不是「变量非空」),
   并会特别点名 `/path/to/...` 这种占位符
2. `analyze.py` 见到 `SUITE-BEGIN` 少于 2 段、或 label 里带 `stub`,
   **拒绝打印任何一张表**并 FATAL 退出

判断真假的一眼特征:`backend` 列必须是 `e5-small-…`,不能是 `stub-…`;
真模型的 `gold_min` 在 **0.82~0.90**,stub 在 0.3 附近。

---

## 4. 它动了什么 / 没动什么

| | |
|---|---|
| 读 | `docs/Hermes/Notes/retrieval_baseline_suite.json`(**只读**) |
| 写 | `target/writegate_probe/`(Rust 默认 `.gitignore` 已排除) |
| 改仓库文件 | **零** |
| `git status` 新增条目 | **零** |

脚本还会在生成变体后跑一次 `git diff --quiet` 确认那份被跟踪的 JSON 没被动过,动了就中止。
重复执行安全:每次重建 `target/writegate_probe/`。

---

## 5. 输出怎么读

`analyze.py` 打四张表:

**① HEADLINE** — A01 / A12 里 M01 的排名,带相对 `v0_control` 的名次变化。

**② WHOLE-SUITE** — r@1 / r@3 / r@5 / r@8 / order_pass。
确认这一条改动没有把别的题弄坏。

**③ GUARDRAIL(关键)** — M01 有没有变成「磁铁」,挤进**不该有它**的题的 top-3。
> 靠污染十道题来救 A01,那是回归不是胜利。`v0_control` 实测该值为 **0**。

**④ GATE SIGNAL** — `gold_top1_min` vs `empty_top1_max`。
`v0_control` 实测 0.8550 vs 0.8684 = **overlap**;若某个变体把它推成 separable,那是意外之喜。

### 判读规则(跑之前就定死,别事后找理由)

| 结果 | 结论 |
|---|---|
| A01 进 top-8 且 GUARDRAIL 仍 ok | ✅ 假设成立,**类目锚就够**,按胜出变体的形状去设计写入门 |
| 四个变体 A01 都几乎不动 | ⛔ 假设推翻,差距不在词法桥接,**省下几周** |
| A01 上去了但 GUARDRAIL 变 WORSE | ⚠️ 锚点有效但会漏,**必须做成独立检索字段**,不能拼进正文 |
| 变体之间差异很大 | ⭐ **形状本身就是写入门的规格**,照胜出的那个写 |

---

## 6. 我验了什么(沙箱内,可复现)

- **校准**:拿 `evidence_suite36_e5_2026-08-22.txt` 当 `run_v0_control.txt` 喂给 `analyze.py`,
  输出与独立手算**逐项一致**:A01=35、A12=25、r@1=36.7%、r@3=73.3%、r@5=83.3%、
  r@8=93.3%、order=3/7、gold_min=0.8550、empty_max=0.8684、magnet=0
- **验红三条**,全部 RC=1:
  1. 记录里没有 real 段 → `no real-model SUITE-BEGIN found` + `FATAL: no parsable run`
  2. 语料抽掉 M01 → `FATAL: M01 not found in suite`
  3. A01 的 gold 改成别的 → `FATAL: probe A01 does not list M01 as gold`
- `make_variants.py` 自带两道内部守卫:**只允许恰好 1 条记忆文本不同**、
  **probe 侧必须逐字节相同**;任一被破坏立即 FATAL
- 源 JSON sha256(`100c7eb` 内)= `acd2ab76929926789283fcafea9c6a574250c075d1b65d145996ad420396967a`
  (脚本会打印你机器上的实际值,不相等不影响实验 —— v0 对照就是为此设的)

⚠️ **未验**:真模型那 4 次跑我这里跑不了(沙箱无模型、无 ONNX Runtime、无 Rust)。
`analyze.py` 的解析路径已用真实证据文件走通,但端到端只能在你机器上完成。

---

## 7. 跑完请回贴

`=== analysis ===` 之后的全部内容(四张表)。有它就能直接定写入门做不做、按哪个形状做。
