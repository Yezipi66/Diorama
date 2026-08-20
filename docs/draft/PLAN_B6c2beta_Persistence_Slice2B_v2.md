# B6c2-beta Persistence — Slice 2B 修订计划 v2（按 Owner 裁决重写，停在复审点）

- 分支 `b6c2-beta-persistence-slice2-planning`，HEAD `54eec34`（Slice 2A schema v2 migration），master `5fb089f`。
- 状态：**PLAN ONLY，等待复审。未生成实装 overlay。**
- v1 中被驳回的三项（retrieval 侧 `persistence` feature + adapter newtype、missing revision 折叠成 `Backend`、UNIQUE 撞车归 `Backend`）已全部作废，本文不再保留。
- 另有 v1 的 **blocking correction**：无条件 `ON CONFLICT DO UPDATE` 已删除，改为不可变既有行策略。

## 0. No-modification statement

**本轮未修改仓库任何源文件。** 未新增/删除/重命名任何 `crates/**` 或 `docs/**` 文件，未改 `Cargo.toml` / `Cargo.lock`，未 commit / push / merge / tag / archive，未更新项目状态，未开始任何外部 payload 文件工作。交付物只有本沙箱 `/app/created/` 下的两份文件（计划 + 探针脚本），二者都在仓库之外。

---

## 1. 依赖接线（D-A，按批准方向）

生产依赖方向：**`store -> retrieval -> core`**。

### 1.1 `Cargo.toml`（workspace 根）
`[workspace.dependencies]` 增加一行，与既有 `haremcore_core` 同风格：
```toml
haremcore_retrieval = { path = "crates/haremcore_retrieval" }
```

### 1.2 `crates/haremcore_store/Cargo.toml`
`[dependencies]` 增加：
```toml
haremcore_retrieval = { workspace = true }
```
**不启用任何 feature**。retrieval 的 `default = []`，因此 store 只吃到 `sha2` + `unicode-normalization` + `unicode-general-category` 三个轻依赖，`ort` / `tokenizers` 一个都不进来。

### 1.3 `crates/haremcore_retrieval/Cargo.toml`
**不改**。既有的 `[dev-dependencies] haremcore_store = { path = "../haremcore_store" }` 原样保留（`tests/{alpha_integration,head_source_parity,integration}.rs` 三个测试在用），它构成 Owner 已验证的 dev 反向边。

### 1.4 明确不做
不加 retrieval `persistence` feature、不加 retrieval→store 正式依赖、不建 adapter newtype、不建新 crate、不搬 trait、不复制 mapping DTO、不公开 SQLite 连接池。

### 1.5 需要在复审时留意的两条后果（非阻塞，但要写进记录）
- **R-1 特性统一**：任何 consumer 一旦开 `haremcore_retrieval/semantic-onnx`，Cargo 特性统一会让 `haremcore_store` 的编译也带上 `ort`/`tokenizers`。store 自身不启用它，但**同一 workspace 内的一次 `cargo test --features semantic-onnx` 会把持久化 crate 也拖进 ONNX 构建路径**。建议接受，但需在 store crate 文档头注明。
- **R-2 dev 环的构建顺序**：`cargo test -p haremcore_retrieval` 现在会先构建 store（正式依赖 retrieval lib）。Cargo 允许 dev 环，Owner 已验证；此处只记录 CI 时长会略增。

---

## 2. 受影响文件清单（精确）

| 文件 | 动作 | 内容 |
|---|---|---|
| `Cargo.toml` | 改 | `[workspace.dependencies]` 加 `haremcore_retrieval` |
| `crates/haremcore_store/Cargo.toml` | 改 | `[dependencies]` 加 `haremcore_retrieval = { workspace = true }` |
| `crates/haremcore_store/src/sqlite/mapping.rs` | **新增** | `impl SemanticMappingStore for SqliteCharacterMemoryRepository` + 行编解码 + 分类逻辑 |
| `crates/haremcore_store/src/sqlite/mod.rs` | 改 | `mod mapping;`（无新公开导出，trait 由 retrieval 提供） |
| `crates/haremcore_store/src/lib.rs` | 改 | crate 文档头补一节：B6c2-beta 映射持久化 + R-1 特性统一说明 |
| `crates/haremcore_retrieval/src/mapping/mod.rs` | 改 | `MappingStoreError` 变体扩展（见 §3）+ trait 方法文档订正（去掉 "Slice 1 不实现" 的过期措辞，改为指向 store 实现） |
| `crates/haremcore_store/tests/sqlite_mapping.rs` | **新增** | 行为测试矩阵（见 §8） |
| `crates/haremcore_retrieval/tests/mapping_store_contract.rs` | **新增** | 经 trait 的契约测试（dev-dep 走既有反向边） |

`crates/haremcore_store/src/sqlite/schema.rs` **不改**（2A 的 schema 已足够，本 slice 不动 `SCHEMA_VERSION`）。

---

## 3. 类型化错误变更（D-C + 批准的最小错误模型）

`crates/haremcore_retrieval/src/mapping/mod.rs`，`MappingStoreError` 已带 `#[non_exhaustive]`，加变体不是 breaking：

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MappingStoreError {
    RevisionNotFound { revision: RevisionId },
    Conflict { revision: RevisionId, contract_id: ContractId },
    CorruptStoredMapping { reason: String },
    InvariantViolation { reason: String },
    Backend(String),
}
```
- `RevisionId`（`Debug+Clone+PartialEq+Eq+Hash+Ord`）与 `ContractId`（同）均满足现有 derive，**无需放宽任何 bound**。
- `Stale` 保持在 `MappingWriteOutcome`，不进错误枚举。
- `Display` 每个变体给稳定文案，配一条 golden 断言（沿用现有 `store_error_display_is_stable` 的做法）。
- 不扩大错误层级、不加其它变体。

---

## 4. 行编解码与校验（row codec）

新增 `mapping.rs` 内部私有 helper，**不复制 DTO**，读出后仍返回 Slice 1 的 `SemanticMapping`：

- `is_canonical_hex64(&str)`：长度 64 且全为 `0-9a-f`（与 schema CHECK 同口径，且不依赖 SQLite 报错文本）。
- `read_mapping_row(row) -> Result<StoredRow, MappingStoreError>`：
  - `content_sha256` 必须是 32 字节 BLOB，否则 `CorruptStoredMapping`；
  - `dimension` 必须落在 `u32`，否则 `CorruptStoredMapping`；
  - `vector_key` / `contract_id` 非规范 hex → `CorruptStoredMapping`。
- **`validate_stored_key`**：`stored.vector_key == VectorKey::derive(revision, contract).to_hex()`，否则 `CorruptStoredMapping`。

### ⚠️ 需要裁决的发现 O-2 — `get_mapping` 的读侧校验是强制的
`SemanticMapping::new()` **内部自行 derive key**，无法承载一个与身份不符的 key。因此读路径若不校验，一行被外部篡改过 `vector_key` 的记录会被**静默"修正"**成 derive 值返回给调用方，损坏被吞掉。
→ 计划：`get_mapping` 在构造 `SemanticMapping` **之前**执行 `validate_stored_key` + `read_mapping_row`，任一不过返回 `CorruptStoredMapping`。请确认此读侧校验纳入 Slice 2B 范围（我认为必须，否则 `CorruptStoredMapping` 在读路径上不可达）。

---

## 5. 权威查询行为（authority query）

单条语句，与映射写入同一事务：
```sql
SELECT r.id, r.memory, r.content_body, m.id, m.head
  FROM revisions r
  LEFT JOIN memories m ON m.id = r.memory
 WHERE r.id = ?1
```
- 无行 → `RevisionNotFound { revision }`；
- 有行但 `m.id IS NULL` → `InvariantViolation`（revision 指向缺失 memory；用 `LEFT JOIN` 正是为了把这一步和"revision 不存在"分开，`INNER JOIN` 会把两者再次混淆）；
- `content_body` 就地用于重算 SHA-256，**不出事务**。

---

## 6. 事务伪代码（`TransactionBehavior::Immediate`，与 repo.rs 惯例一致）

```text
BEGIN IMMEDIATE
 1. 校验传入规范身份：contract_id / vector_key 为 64 位小写 hex；
    content_sha256 为 32 字节；dimension ∈ [0, u32::MAX]      -> InvariantViolation
 2. key == VectorKey::derive(revision, contract)              -> InvariantViolation
 3. 权威查询（§5），取 revision / memory / content_body / head
 4. 无 revision -> RevisionNotFound；memory 缺失 -> InvariantViolation
 5. 重算 SHA-256(content_body)
 6. 传入 content_sha256 != 重算值                             -> InvariantViolation
 7. head 语义：
      Some(expected):
        expected != mapping.revision()                        -> InvariantViolation
        memories.head != expected                             -> Stale（零写入）
      None: 仅豁免 head 相等，其余 1-6、8-10 全部照做
 8. 读既有复合行 (revision_id, contract_id)
 9. 既有行分类（不可变，§7）
10. INSERT / 恒等免写 / Conflict / CorruptStoredMapping
COMMIT
```
所有权威读与映射决策**全部**在此事务内；无任何 `&mut Connection` 或连接池对外暴露。

---

## 7. 不可变既有行策略（blocking correction 的落地）

| 既有行状态 | 结果 | 物理写 |
|---|---|---|
| 不存在 | `Applied` | `INSERT`（裸 INSERT，无 ON CONFLICT） |
| 有效且逐字节相同 | `Applied` | **无** |
| 有效但 `dimension` 不同 | `Conflict { revision, contract_id }` | 无，原行保留 |
| 有效但 `content_sha256` 不同 | 见发现 O-1 | 无，原行保留 |
| 字段畸形 / key 派生不符 | `CorruptStoredMapping` | 无 |
| `vector_key` 被另一复合身份占用 | `Conflict` | 无（`INSERT` 抛 UNIQUE，按列名分类，**不落 `Backend`**） |

`Applied` = 请求的持久化状态已成立，不要求发生物理重写。**不使用** `ON CONFLICT DO UPDATE`、**不使用** `INSERT OR REPLACE`。

### ⚠️ 需要裁决的发现 O-1 — "既有行有效但 content_sha256 不同 -> Conflict" 在规定步序下不可达
探针实测（见 §9 第 13、14 条）：
- 步骤 6 已经证明传入 `sha == SHA256(权威 content_body)`，而 `RevisionId` 不可变、`content_body` 随之不可变；
- 所以任何"既有行 hash ≠ 传入 hash"必然同时意味着"既有行 hash ≠ 权威内容 hash"——这是**存储损坏**，不是调用方冲突；
- 实际走到的分支：传入 hash 不同 → **步骤 6 先判 `InvariantViolation`**（永远到不了第 8 步）；行被外部篡改 → 落 `CorruptStoredMapping`。

**请裁决 O-1**：(a) 该分支按不可达处理、分类为 `CorruptStoredMapping`（我推荐，且探针已按此实现，同时把 `Conflict` 分支作为不可达的纵深防御保留）；或 (b) 维持规范原文分类为 `Conflict`，则需明示它是不可达的死分支、如何测试。**`dimension` 分支不受影响**：dimension 无权威来源可比对，`Conflict` 真实可达且已验证。

---

## 8. 测试矩阵（2B 实装时写，本轮不写）

`crates/haremcore_store/tests/sqlite_mapping.rs`：
1. head 匹配 → `Applied` 且行落库；
2. 非 head revision + `Some` → `Stale` 且零写入；
3. 缺失 revision → `RevisionNotFound`，与 2 的结果类型不同（**同一断言里对比两者**）；
4. `expected_head != mapping.revision()` → `InvariantViolation`；
5. revision 指向缺失 memory → `InvariantViolation`；
6. 传入 hash 不绑定权威 `content_body` → `InvariantViolation`；
7. `None`：写历史 revision 成功；且 revision 存在性 / memory 关系 / hash / 身份 / 冲突校验**逐条仍生效**（5 个子用例）；
8. 恒等重放 → `Applied` 且**无物理写**（用 `sqlite3_total_changes` 或前后行快照相等断言）；
9. dimension 不同 → `Conflict`，原行逐字节保留；
10. 篡改 `vector_key` 后读/写 → `CorruptStoredMapping`（读写两条路径各一）；
11. `vector_key` 被另一身份占用 → `Conflict`（断言**不是** `Backend`）；
12. delete 幂等 + contract 隔离；
13. 关库重开后映射仍在；`backup_to` 出的库里映射完整（D8 未回归）；
14. 并发：两连接各自 `Immediate`，一个 move head 一个写映射 → 结果只能是 `Applied` 或 `Stale`，**不可能按旧 head 写成功**；
15. 拒绝路径（4/5/6/9/10/11）事务提交后数据库状态与操作前逐字节一致。

`crates/haremcore_retrieval/tests/mapping_store_contract.rs`（经 trait，走既有 dev-dep）：
16. `SemanticMapping` round-trip，读回的 `key()` 与 `derive` 一致；
17. `get_mapping` 缺失 → `Ok(None)`；
18. 五个错误变体的 `Display` golden；
19. `dyn SemanticMappingStore` 对象安全性在 SQLite 实现上仍成立。

---

## 9. 修订后的探针证据（`slice2b_sql_probe_v2.py`，**31/31 PASS**，SQLite 3.44.0）

探针已按批准语义重写：**不再使用 `ON CONFLICT DO UPDATE`**，改为"事务内先读既有行 → 分类 → 裸 INSERT"。它是探索性证据，不是实现契约。

新增的关键强化：脚本内**按冻结编码规则重写了 `VectorKey::derive`**（域标签 + `u16` BE 版本号 + `u32` BE 长度前缀），并与 `vector_key.rs` 里的 Rust golden `bda3d13f…38de` 对拍通过——这样探针的身份校验用的是与 Rust 同一把 key，而不是编出来的常量。

| # | 断言 | 结果 |
|---|---|---|
| 1 | `derive` 移植与 Rust golden hex 一致 | PASS |
| 2 | `content_sha256` 移植与 Rust golden 字节一致 | PASS |
| 3 | head 匹配 → Applied（插入） | PASS |
| 4 | 非 head + `Some` → Stale，零写入 | PASS |
| 5 | 缺失 revision → RevisionNotFound | PASS |
| 6 | RevisionNotFound 与 Stale 是可区分的两个结果 | PASS |
| 7 | `expected_head != revision()` → InvariantViolation | PASS |
| 8 | `None` 可写历史（非 head）revision | PASS |
| 9 | `None` 仍强制 revision 存在性 | PASS |
| 10 | `None` 仍强制内容哈希绑定 | PASS |
| 11 | `None` 仍强制 `key == derive(...)` | PASS |
| 12 | 恒等重放 → Applied 且无物理写 | PASS |
| 13 | **O-1a**：传入 hash 不同在第 6 步被判 InvariantViolation，够不到 Conflict | PASS |
| 14 | **O-1b**：既有/传入 hash 分歧只能由外部篡改产生 → CorruptStoredMapping | PASS |
| 15 | 同身份 dimension 不同 → Conflict，原行保留 | PASS |
| 16 | 代码路径中不含 `ON CONFLICT DO UPDATE` / `INSERT OR REPLACE` | PASS |
| 17 | 所有拒绝之后复合身份仍只有 1 行 | PASS |
| 18 | 既有行 key 派生不符 → CorruptStoredMapping | PASS |
| 19 | `vector_key` 被另一身份占用 → Conflict（断言不是 Backend） | PASS |
| 20 | 传入 `key != derive(...)` → InvariantViolation | PASS |
| 21 | 大写 contract_id（非规范）→ InvariantViolation | PASS |
| 22 | 被拒身份零写入 | PASS |
| 23 | 同 revision 两 contract 并存且 dimension 各自独立 | PASS |
| 24-27 | get 命中 / get 缺失为 None / delete 只删目标 contract / delete 幂等 | PASS |
| 28 | 表中无 ownership/provenance/时间戳/向量字节列泄漏 | PASS |
| 29 | 带映射时删 revision 被 `ON DELETE RESTRICT` 拦住 | PASS |
| 30 | sha256 BLOB 逐字节往返 | PASS |
| 31 | 多语句写失败后事务整体回滚 | PASS |

**边界**：这证明的是 SQL 语义与判定表，**不证明 Rust 能编译**。沙箱无 cargo/rustc、无 C 编译器（rusqlite bundled 必需）、rustup 下载被网络策略挡下。`cargo fmt --check` / `clippy -D warnings` / `test`（默认 + `semantic-onnx`）必须在你的 Rust 环境跑。

运行方式：仓库根目录 `python3 slice2b_sql_probe_v2.py`（或把 `sqlite_persistence.rs` 路径作 argv[1]）。它从仓库测试文件**直接抽取 v1 schema 常量**，不留第二份副本。

---

## 10. 明确非范围（unchanged）

向量字节落盘 / payload 文件与路径 / GC；批量 backfill 与 rebuild 调度；后台同步与 change-log 联动；cursor / health / generation；检索策略、两读 gate、降级矩阵（B6c2-α 已有，不碰）；`SCHEMA_VERSION` 变更；ownership / provenance / active 字段的任何复制；`Scene_memory`；远程数据库。

---

## 11. 复审请回的两点

1. **O-1**：`content_sha256` 分歧分类为 `CorruptStoredMapping`（推荐，探针已按此）还是维持 `Conflict` 死分支？
2. **O-2**：`get_mapping` 读侧强制 `validate_stored_key` + 行校验，纳入 Slice 2B（推荐；否则 `CorruptStoredMapping` 在读路径不可达）？

另请确认 §1.5 的 R-1（特性统一会把 ONNX 拖进 store 的构建）是可接受的记录项。

**在这两点裁决前，不生成实装 overlay，不修改仓库源文件。**
