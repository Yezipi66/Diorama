# HaremCore 测试环境维护

> 长期测试床分支：`test` (origin/test)
> 用途：CR 验证、overlay 测试、回归检查
> 规则：不污染 master，所有测试先走 test 分支

---

## 1. 环境布局

| 位置 | 用途 | 说明 |
|---|---|---|
| WSL `/home/surfacepro7/testbed/haremcore` | 长期测试环境 | 独立 clone，保留 target 缓存加速 |
| 分支 `test` | 专用测试分支 | 与 master 隔离，所有 overlay 先提 test |
| `scripts/testbed.sh` | 维护脚本 | clone/apply/run/status/clean 五命令 |

---

## 2. 工作流

```
executor 完成 overlay → 复制到本地 repo
    ↓
秘书: testbed.sh apply (将 overlay 同步到 testbed)
    ↓
秘书: testbed.sh run (cargo check/test/fmt/clippy)
    ↓
秘书: 输出 CR 结论 (APPROVE / NEEDS REVISION)
    ↓
用户拍板 merge → executor 合入 master
```

---

## 3. testbed.sh 命令速查

```bash
bash scripts/testbed.sh clone    # 从本地 repo 重建测试环境
bash scripts/testbed.sh apply    # 同步 src/ + tests/ 到测试环境
bash scripts/testbed.sh run      # 跑 cargo check/test/fmt/clippy
bash scripts/testbed.sh status   # git status
bash scripts/testbed.sh clean    # 清除 /tmp 临时目录
```

---

## 4. 分支规则

- **master**：受保护，仅合并已验证的 B 系列里程碑
- **test**：测试分支，所有 CR overlay 先合这里验证
- **legacy-python-freeze**：已冻结的 legacy 分支，不动

---

## 5. 当前状态

| 项目 | 状态 |
|---|---|
| 分支 | `test` @ `6a3901b` |
| 最近验证 | B4 overlay_v4 (75/75 tests pass) |
| origin | `git@github.com:Yezipi66/Haremcore.git` |

---

*— 测试环境初始化完成 · test 分支已推送 origin —*
