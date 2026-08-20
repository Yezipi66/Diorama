# PLAN — B6c2-beta Persistence Slice 2C：向量 payload 落盘

- 分支 `b6c2-beta-persistence-slice2-planning`，Slice 2B 已验收通过（`sqlite_mapping.rs` 27/27）。
- 本文是**提案**，等 Owner 裁决后再实装。带 ❓ 的条目是明确请求裁决项。

---

## 0. 为什么是这一刀

Slice 2C 不是我自己划的范围，是代码里三处注释**主动留下的同一个缺口**：

| 位置 | 原文 |
|---|---|
| `sqlite/schema.rs:93` | Ownership, provenance, active state, timestamps, **payload paths, and vector bytes remain outside this table** |
| `retrieval/src/mapping/mod.rs:15` | in `SemanticMapping` or the **external** [`payload`] |
| `sqlite/mapping.rs:46` | non-scope: **External payload files, vector bytes**, … |
| Slice 2B REPORT §10 | non-scope 点名 `Slice 2C` |

现状盘点（已核对代码，非推测）：

- `haremcore_retrieval::mapping::payload` 的**编解码已冻结**：domain tag、layout v1、大端、尾部 SHA-256 校验、golden `dim4` + `dim384` 测试全过。
- 但它是 **bytes only, no I/O**（模块首行自己这么写的）。
- ⚠️ **全仓库没有任何 store trait 引用它**（`grep payload` 除 `payload.rs` 自身外，只剩注释和无关的 core 语义）。

所以 2B 存的是 mapping 的**身份**（`vector_key` / `content_sha256` / `dimension`），**向量本身根本没落盘**。2C = 给冻结的 codec 补 I/O 层，并保证它与 `semantic_mappings` 行一致。

---

## 1. 中心难题

**SQLite 事务和文件系统写进不了同一个事务。** 崩溃后只可能是两种不一致：

| 状态 | 含义 | 危害 |
|---|---|---|
| 文件在、DB 行不在 | **孤儿 payload** | ✅ 无害。占点磁盘，可 GC，且内容寻址下重跑会写出同样的字节 |
| DB 行在、文件不在 | **悬挂引用** | ❌ 有害。读路径拿到一个承诺存在但取不到的向量 |

⭐ 两者不对称 ⇒ **写入必须 file-first / commit-second，删除必须 commit-first / unlink-second**。两个方向都朝"只可能留孤儿"倾斜。

### 1.1 WAL + `synchronous = NORMAL` 让这个论证更强（而不是更弱）

`init_connection` 现在是：

```
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
```

WAL 下 `synchronous = NORMAL` **不保证每次 commit 都 fsync**（断电可能丢最近若干个已提交事务，这是该档位的已知取舍，不是 bug）。

推论：即使我先 fsync 了 payload 文件、再 commit 行，**commit 仍可能丢**。落到上表就是"文件在、DB 行不在" = **孤儿**，仍然无害。

反过来若先 commit 再写文件，就会同时踩两个不确定性，且失败态是**悬挂引用**。

⇒ file-first 不只是"顺序上更保险"，而是**在本项目现有 pragma 档位下唯一自洽的顺序**。这条建议原样写进 REPORT。

---

## 2. 需要 Owner 裁决的决策

### D-A ❓ 外部文件 vs SQLite BLOB 列

倾向**外部文件**，依据是上面三处注释已经把"external"写死了。补充量化依据（按冻结布局逐字段算）：

```
domain_tag      25
layout_version   2
contract_id      4 + 64      (u32 大端长度前缀 + hex)
revision_id      4 + L
content_sha256  32
dimension        4
element_type     2
element_count    4
vector_bytes     4 x dim
checksum        32
```

⇒ 总长 `173 + L + 4*dim`（`L` = `revision_id` 字节数）。

⭐ 这不是纸上推导：我用 Python 独立重实现了整个 codec，对上了 Rust 的两个 golden——
`dim4` → 197 B / sha256 `9afcfdc7…`，`dim384` → 1717 B / sha256 `4ff29edf…`，**逐字节命中**
（探针 §1–§3，13/13 PASS）。两个 golden 各自反解出同一个 `L=8`（`revision_id = "rev-0001"`），公式自洽。

以 golden 的 `dim=384`、`L=8` 为准：**1717 B**，非向量开销 **181 B = 10.5%**。

- 走 BLOB：1717 B 的行内容在默认 4 KiB page 下**加上元数据即溢出到 overflow page**，且**每次 mapping 写都把 1.7 KB 灌进 WAL**，WAL 增长与 checkpoint 压力显著放大。
- 走外部文件：`semantic_mappings` 行保持在几百字节，WAL 只记元数据。

### D-B ❓ 路径布局

提案：

```
<db_path 所在目录>/<db 文件名>.payloads/<key[0..2]>/<key>.emb
```

- 用 `vector_key`（已是 64 位小写 hex，由 `revision + contract` 派生）做**内容寻址**文件名 ⇒ 天然幂等、天然去重、无需额外索引。
- 两级分片避免单目录堆百万文件。
- ⭐ **关键依据**：schema 里 `vector_key TEXT NOT NULL UNIQUE` ⇒ payload 文件与 DB 行是 **1:1**，**不需要引用计数**就能安全删文件。这一点让 2C 比一般的 blob store 简单一个量级。

### D-C ❓ `open()` 签名怎么改

⚠️ 实测阻碍：`SqliteCharacterMemoryRepository` 目前是

```rust
pub struct SqliteCharacterMemoryRepository {
    pub(crate) pool: r2d2::Pool<SqliteConnectionManager>,
    pub(crate) prefix: String,
}
```

**它不保存 db 路径** —— `open(path)` 把 path 直接喂给 `SqliteConnectionManager::file(path)` 就丢掉了。所以必须新增字段（如 `payload_root: PathBuf`）。

好消息：`grep -rn ":memory:"` 在全仓库 **0 命中**，测试一律走 tempdir 文件库 ⇒ payload 根目录**总有自然位置**，不必设计内存态退路。

三个选项：
1. 从 db path 派生（`open` 不改签名，向后兼容最好）
2. 新增 `open_with_payload_root(db, root)`，`open` 用派生值
3. 显式必填（破坏所有现有调用点，不推荐）

倾向 **1 + 2 并存**。

### D-D ❓ 新 trait 还是扩展旧 trait

`SemanticMappingStore` 是 **Slice 1 冻结契约**，且刚通过 2B 复审。往里加方法要重开冻结。

倾向**新增独立 trait**（如 `VectorPayloadStore`），与 `SemanticMappingStore` 并列放在 `haremcore_retrieval::mapping`，由同一个 `SqliteCharacterMemoryRepository` 实装。这样 2B 的复审结论零受损。

### D-E ❓ 错误变体

读路径至少要能区分三件事：

| 情形 | 语义 | 可恢复性 |
|---|---|---|
| 行在、文件不在 | 悬挂引用 | ✅ 重新 embed 即可 |
| 文件解码失败 / checksum 不符 | 字节被破坏 | ❌ 需重建 |
| 解码成功但与 DB 行字段不符 | 两个介质互相矛盾 | ❌ 需重建 |

第 3 类应当复用 2B 已裁决的 `CorruptStoredMapping`（与 **O-1 裁决一致**：既有存储与权威 body 不符 = 损坏，不是冲突）。

❓ 第 1 类是否值得**独立变体**（如 `PayloadMissing`）？倾向要 —— 它可恢复，语义上不同于"被篡改"，把它塞进 `CorruptStoredMapping` 会逼调用方去解析字符串，而**解析错误文本已被 Slice 2B 明令禁止**。

---

## 3. 我建议的写路径（伪码，等裁决后细化）

```
upsert_payload(mapping, vector, expected_current_head):
  1. encode_payload(identity, dim, vector)        # 纯计算，可能 PayloadError
  2. 若目标文件已存在:
       读回 + decode + 逐字节比对
       相同 -> 不写文件（幂等）
       不同 -> CorruptStoredMapping    # 内容寻址下同 key 不同内容 = 损坏
  3. 写 <key>.tmp.<nonce> -> fsync(file) -> rename 到最终名 -> fsync(dir)
  4. 然后才进 SQLite 事务：2B 的 head 校验 + 写行 + COMMIT
```

- 第 3 步的 `rename` 是 POSIX 原子的 ⇒ **永不出现半截文件**；`fsync(dir)` 保证 rename 本身落盘。
- 第 2 步和 2B 的 O-1 精神一致：不静默修复，不 `INSERT OR REPLACE`。

删除路径严格反序：**先 COMMIT 删行，再 unlink 文件**；unlink 失败只留孤儿，不回滚。

---

## 4. 读路径的交叉校验

`get_payload` 必须把两个介质**互相对账**，任一字段不等即 `CorruptStoredMapping`：

```
DB 行 (2B 的 validate 已保证自洽)   ⟷   payload 头
  contract_id                          contract_id
  revision_id                          revision_id
  content_sha256                       content_sha256
  dimension                            dimension
```

⭐ 这正是冻结 codec 把身份**嵌进 payload 自身**的用意（`payload.rs` 开头写的 "an orphaned payload can be re-associated during rebuild by its embedded identity"）—— 2C 是第一个真正兑现这句话的切片。

---

## 5. 我能在沙箱里出的证据

Rust 侧仍需你本地跑（沙箱无 cargo）。但 2C 有**大量可在 Python 里实测**的部分，比 2B 更适合探针：

1. ✅ **已完成**：用 Python 独立重实现 encode，对 Rust 的 golden `dim4` / `dim384` **逐字节比对**，
   13/13 PASS（随本 PLAN 交付 `slice2c_probe_codec.py`）。同时验证了 checksum 覆盖范围（1 bit 翻转即失效）
   与"身份嵌在 payload 内部"这一前提——后者正是 §4 交叉校验和孤儿可重关联的基础。
2. 实测 `rename` 原子性、`fsync` 顺序。
3. ⭐ **模拟两种崩溃窗口**：造出"文件在行不在"和"行在文件不在"，验证读路径分类符合 §4 的表。
4. ⭐ **negative control**（沿用 2B 复审要求的手法）：一个"除了顺序反了以外全对"的实现，证明它在崩溃点上留下**悬挂引用**，从而证明 §1 的顺序论证非空转。

---

## 6. 明确不做（建议列入 non-scope）

retrieval policy / top-k / budget；ANN 索引；孤儿文件 GC 与全库一致性扫描（建议单列 **2D**）；批量重建；后台同步；schema v3；`Scene_memory`。

---

## 7. 请你转达 Owner 的问题清单

1. **D-A**：确认外部文件（而非 BLOB）？
2. **D-B**：确认用 `vector_key` 做内容寻址路径 + 两级分片？
3. **D-C**：`open()` 采用"派生 + 显式重载并存"？
4. **D-D**：新开 `VectorPayloadStore` trait（不动 Slice 1 冻结契约）？
5. **D-E**：`PayloadMissing` 是否独立成变体？
6. **孤儿 GC** 是否确认推到 2D？
