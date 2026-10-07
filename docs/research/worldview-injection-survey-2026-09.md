# 世界观按需注入机制调研（2024–2026）

调研日期：2026-09-29。范围：排除 SillyTavern/TavernAI/RisuAI 这类纯前端聚合器的 world book 实现；聚焦商业产品运行时、真正做过 lore retrieval 的开源运行时、以及通用 agent 长期知识管理。

---

## 0. 一句话结论

**这个领域普遍没有好答案，尤其是 D（信息边界）。** 检索触发（B）和预算控制（C）已经被反复解决且高度收敛；**世界观与角色记忆分离（E）几乎无人做**（都在一个表里）；**世界观被角色行为改变（F）只有少数游戏运行时做了，且用的都是「事实抽取 + 覆写」而非真正的世界观演化**。唯一把「谁知道什么」当作一等问题做进注入路径的公开实现，是一个开源 TTRPG 引擎（NarrativeEngine-P）和一篇 2026 年的侦探游戏论文（SKT）。

---

## 1. NarrativeEngine-P（开源，自托管 AI 主持人运行时）—— 最接近的公开样板

仓库 `Sagesheep/NarrativeEngine-P`，TypeScript，MIT。本地 SQLite + sqlite-vec，embedding 用 ONNX 本地跑 `mxbai-embed-large-v1`。**是真正的运行时**（有服务端、状态机、9 阶段 turn orchestrator），不是前端 prompt 拼装器。

### A. 存储形式
- 世界观 = Markdown 设定书，按 `##/###` header 切 chunk（`loreChunker.ts`，窗口 2000 / 步长 1400 / 上限 3000 token），每 chunk 带 `[CHUNK: TYPE -- NAME]` 前缀做类型分类。
- 类型枚举：`world_overview / faction / location / character / power_system / economy / event / rules / culture / misc`。
- 每 chunk 的字段（`LoreChunk`）：`id, header, content, category, triggerKeywords, secondaryKeywords, scanDepth, priority, tokens, alwaysInclude, ragMode('keyword'|'vector'|'always'), group, groupWeight, linkedEntities, summary`。
- **触发关键词是自动抽取的**（`extractTriggerKeywords`）：正则抓专有名词 + 抓 `Real Name:/Alias:/Affiliation:` 字段 + header 分词 + 货币正则→`money/cost/buy/gear`，去停用词后**截断到 15 个**。这是很实用的一条：作者不用手写 trigger。
- 另有独立的「事实登记册」（Divergence Register）存放**运行中发生变化的世界状态事实**，与静态 lore chunk 是两套东西。

### B. 触发条件（三条通路，可叠加）
1. **关键词通路**：chunk 的 triggerKeywords 正则命中 `scanDepth` 轮内的对话文本（默认 depth=2）。若有 secondaryKeywords，主词命中后还要二级词命中否则丢弃。
2. **向量通路**：语义候选 id 由 embedding 相似度预先给出；`ragMode='vector'` 的 chunk 跳过关键词，`ragMode='keyword'` 的 chunk 跳过语义。
3. **LLM 选择通路（`contextRecommender.ts`）**：把 **NPC 花名册（名字+别名+阵营+状态）+ lore 索引（id|category|header|summary，alwaysInclude 的已剔除）+ 背包索引 + 角色档案索引 + 最近 6 条对话（每条截 300 字）** 发给一个便宜的 utility 模型，要求返回 `{"npcs":[], "lore":[], "inventoryCategories":[], "profileFields":[]}`。prompt 里明写规则「Be SELECTIVE — only include truly relevant entries」。失败静默回落到子串扫描。
   - 注意：给 LLM 的是**索引/摘要**，不是全文——这是控制成本的关键。
4. **兜底 alwaysInclude**：header 含 `wl-meta/wl-econ/wl-power` 前缀，或含 `economy/currency/power level/global rules/mechanics` 的条目强制常驻（`shouldAlwaysInclude`）。

### C. 阈值与预算（具体数字都在源码里）
- 主入口默认 `tokenBudget = 1200` token（`retrieveRelevantLore`），LLM 工具调用通路 `searchLoreByQuery` 默认 `tokenBudget=1500, maxResults=3`。
- **真正的排序算法是 IDF + RRF 三段融合**（默认 `algorithm='idf-rrf'`，另有保留的 `'classic'`）：
  - Pass1 关键词 IDF 加权（稀有触发词权重更高）；vector 模式 chunk 若有词命中但无语义命中，IDF 分数 **×0.5** 降权。
  - Pass2 embedding 余弦排名。
  - Pass3 `fuseRRF(keywordRanked, embeddingRanked)`，k=60。
  - Pass4 按 RRF 分排序 → **group 竞争**（同一 group 只留 groupWeight 最高/分数最高的一条，防止同族条目刷屏）→ 按 tokenBudget 贪心填充，**放不下就 continue 跳过而不是截断**。
- **预算还有富余时的「关联实体二次拉取」**：把已入选 chunk 的 `linkedEntities` 收集成名字集合，再按 priority 降序拉取 header 命中这些名字的 chunk——等价于 AI Dungeon 文档里的「卡片互指」技巧，但自动化了。
- 类别相关性加权：`power_system` 命中 combat/attack/damage/cast +15；`faction` 命中 politics/war/guild/order +15；`economy` 命中 buy/sell/cost/gold/money +15（IDF 模式下折算为 +1.5）。
- 全局还有 `blockTokenCap`（每个可选子系统独立 token 上限）+ SYS/HIS/FREE 实时用量表。

### D. 信息边界 —— **这是全篇最重要的发现**
`src/services/campaign-state/knowledgeScope.ts`，文件头注释直接写着「Knowledge Compendium (**NPC omniscience cage**)」。

- 每条事实带 `knownBy: string[]`，token 语法：`"player"` | `"npc:<id>"` | `"faction:<name>"`。
- 语义约定：
  - `undefined` = 公开/广播 → 所有人和 NPC 都注入
  - `[]` = 秘密 → 没有任何 NPC 知道
  - `["player"]` = 只有玩家知道，NPC 一律不知道（`isKnownToPlayer` / `isKnownToAnyOnStage` 分开判断）
  - `faction:<name>` 会展开成该阵营所有 NPC
- 注入时渲染**两个视图**：`[ESTABLISHED FACTS — ON-STAGE]` 和 `[ESTABLISHED FACTS — OFF-STAGE]`（后者是「如果此刻镜头切到场外 NPC，它会知道什么」）。
- 缓存安全性处理得很细：`publicOnly` 路径只渲染 `knownBy===undefined` 的条目，作用域条目逐轮注入——因为「knownBy 是否已定义」是静态属性、与在场角色无关，所以 prompt 缓存字节稳定。
- 事实抽取发生在**章节封存时**（`combinedSeal.ts`）：LLM 一次性做三件事（章节摘要 / 抽取事实 / 抽取场景事件），prompt 明确要求「knownBy: 列出**当时在场目击或参与**该事件的 NPC 账本 ID；rules_lore 和 locations 不要写 knownBy（那是广播知识）；不确定就省略」。还带 **witness audit**：把每场景的物理在场 NPC 名单喂给 LLM 让它纠错。
- 局限：knownBy 是**每个世界一个**作用域，不是 per-character 视角（没有「A 眼中的 B 是什么样」这种主观化）。且 `isKnownToAnyOnStage` 是布尔式（有人知道就给全部），不做按视角裁剪字段。

### E. 记忆 vs 世界观
**分开但共用检索栈**。静态 lore chunk（作者/世界书提供）走 `loreRetriever`；运行中产生的事实走 Divergence Register（LLM 抽取），两者有各自的 token 预算与渲染函数，档案检索（Chapter scan → Scene 检索）又是第三条独立通路。**没有混用**——这点比大多数 RP 项目干净。

### F. 演化
- 事实有 `stateKey` 机制，形如 `item:<slug>:holder` / `npc:<id>:location` / `npc:<id>:status` / `npc:<id>:allegiance` / `place:<slug>:controller` / `debt:<slug>:status`，**只允许单值槽位**。
- 新事实带 `supersedesFactId` + 相同 stateKey 时，旧事实被标 `status='superseded'` + `supersededBy` 指针（不是删除）。
- 硬约束：只能覆写 prompt 里显式列出的「CURRENT STATE FACTS」（取最近 40 条 active 且合法 stateKey 的），「Never supersede a fact not listed above」「If uncertain, omit both fields and emit an additive fact」。
- 章节封存后还有 `pruneChapterEntries`：让 LLM 判断哪些事实已冗余/矛盾/不再 consequential，返回保留索引数组，失败重试 2 次，失败则全保留。
- **世界观（lore chunk）本身不被角色行为改变**，只有「世界状态事实」会变。设定书是不可变的，状态是可变的——这个切分很值得借鉴。

---

## 2. Serene Pub（开源，Rust 后端 + 多用户 RP 客户端）

`doolijb/serene-pub`。文档质量 unusually high，docs 目录逐条写了引擎内部行为。

### A. 存储
Lorebook 分五类 tab：**World Lore（世界/阵营/地点）/ Character Lore（按角色绑定的事实、秘密、背包）/ History（带日期的时间线，条目下挂 Scenes）/ Graph（LLM 从摘要场景里抽的实体关系图）/ Bindings（`{{char:N}}` 绑定）**。Character Lore 通过 `{{char:N}}` 绑到具体角色上，不是全局的。

### B. 触发
两个可切换引擎（context-configs.md 叫 "Context Infill Engine"）：
- **Keyword 引擎**（embedding 关时）：逗号分隔 keywords 对**最近 10 条消息**做子串匹配（可切大小写敏感/正则），叠加四个廉价信号——条目自身名字是否被字面提及、在场角色是否与之共现、整个 chat 的 TF-IDF 词频、最后命中距今多久；再叠 Priority 平坦加分。
- **RAG 引擎**（embedding 开时）：**两趟查询**（"current" = 最近 1–2 条，"recent" = 再往前几条）；每趟把窗口内每条消息**单独** embedding、各自检索、**RRF** 融合、**MMR** 重排；小 recency boost；**自适应相似度阈值**。current 趟优先，recent 趟只补 current 没捞到的。
- **无可见性/无世界书的角色**：visibility 三档 **Full Info / Name Only / Hidden**（按 chat 配置，不在角色卡上），**该角色自己发言的回合永远全量注入**。这是 prompt 体积优化，不是剧情保密。

### C. 预算（数字明确）
- Keyword 模式**按类型硬计数上限**：world lore ≤20 条、character lore ≤15 条、history ≤10 条、消息 ≤50 条；先到者生效，同时受 token 预算约束。
- RAG 模式改用 per-content-type token 预算（文档称有具体值但没在公开文档里给出数字）。
- **最近 10 条消息无条件保证注入**；Pinned 条目绕过关键词与语义双重竞争。
- 已知 bug 被诚实写出：两趟的 per-type 预算是**各自独立**执行而非全局，所以实际条数可能接近 2 倍；pinned/constant 条目**不受 token 预算裁剪**，如果全标 pinned 就会撑爆。
- Embedding 切换模型 → 全部向量标记 stale 排除出检索并重排队；文本编辑也算 stale。

### D. 信息边界
- **没有剧情级信息边界**。visibility 只控制「非发言角色是否被模型看到」，与「谁知道秘密」无关。
- 唯一沾边的是：RAG 检索**只搜当前 chat 自己的消息 + 当前 chat 绑定的 lorebook**，明确不搜「该角色在别处绑定的另一个 lorebook」——这是**会话作用域隔离**，防止跨剧透设定，算半个边界设计，但不是角色知识边界。
- 唯一带 secret 语义的字段是 `speakerRelationships` 里的 **legendary 绑定**（唯一携带 binding Summary 的一层）。

### E
Summarization（chat → 永久 lorebook 条目）与 Embeddings/RAG 是两套独立开关，但摘要产物也会被 embedding 检索——**半混用**。

### F
Summarization 会把对话压缩成永久 lorebook 条目，narrative graph 从摘要里抽节点/关系/别名/父子链。导出会带 graph 往返。**世界观条目本身不被角色行为改写；graph 会随剧情生长。**

---

## 3. AI Dungeon / Latitude（商业，闭源，但有官方文档 + 发布说明）

### A. 存储
- **Story Cards**（原 World Info）：纯文本条目 + Triggers 词表，JSON 导出（`{keys, value, type, title, description, useForCharacterCreation}`，只有 keys/value 必填）。**Type 字段 AI 看不见，Name 和 Notes AI 也看不见**，只有 Entry 会被送到模型，且固定加前缀 `"World Lore:"`。
- **Plot Essentials**（原 Memory）：每轮必发的静态文本。
- **Memory Bank**（从 Voyage 移植）：AI 生成的记忆摘要 + embedding 向量。
- Voyage 的 **World Engine**：结构化状态，跟叙事 LLM 分离。

### B. 触发
Story Card 触发条件极简：**Trigger 词出现在 input 或 output 里**。触发是**非即时**的——模型在回复中途提到某词，那张卡要下一轮才生效。AI 明确不知道 Story Card 存在，也不会去找。
官方给的「卡片网络」技巧：让一张卡的 Entry 提到另一张卡的实体名（「Amanda 的密友是 Jeremy，他们常去 Fossil Garden」），提到 Amanda 就把 Jeremy 和 Fossil Garden 拉进上下文，再连锁触发。

### C. 预算（官方公布 + 第三方推算）
- 每个 Adventure 硬上限 5000 张卡（实际约束不是这个）。
- **Story Cards 是 Dynamic 元素：约占 Required 元素（AI Instructions / Plot Essentials / Story Summary / Author's Note / 上一动作）之外的 25%**，而 Required 可能吃掉 70% 窗口。
- 第三方（arcanumrpgs）按官方规则推算的表：2k context → 约 150 token / 回看 4 个动作；4k → 300 / 4；8k → 600 / 6；16k → 1200 / 12；32k → 2400 / 24。**回看窗口本身是预算的函数**：最少 4 个动作，剩余超过 500 token 才按每 100 token 一个动作放宽。→ 同样的卡片在 2k 模型上可能因为关键词出现在 5 轮前而根本不触发，32k 模型上能看 6 倍远。
- Memory Bank：每 6 个动作生成一条摘要（12 动作后开始，最新 6 轮不摘要）；Auto Summarization 每 15 动作更新一次总览；Memory Bank 满后**淘汰使用次数最少的记忆**（高频使用的可以永远不被淘汰）；按可用 context 空间尽量多塞 top 记忆。

### D. 信息边界 —— **没有**
Story Cards 是共享的，对所有角色同等注入。**AI Dungeon 完全没有「角色只知道它该知道的」设计。**（Voyage 的 World Engine 管的是物品/位置/关系的持久状态，不是知识可见性。）

### E
Story Cards（世界观）和 Memory Bank（记忆）是两套，各有预算配额和不同的淘汰策略。Auto Summarization 会把已摘要的部分从近期上下文里移除以腾空间。**这是我见到的最干净的四路分离**：AI Instructions / Plot Essentials（常发）/ Story Cards（触发）/ Memory Bank（向量召回）/ Story Summary（滚动总览）。

### F
Story Summary 会「phase out less important information」，过长自动压缩。用户手改会被下次自动摘要覆盖（编辑内容会作为输入喂给摘要模型）。Voyage 世界由创作者用自然语言描述生成后发布。

---

## 4. Agnaistic（开源，但 lore 部分是浏览器端逻辑）

- **Memory Books**：关键词 + entry 文本 + priority + weight。**匹配在浏览器里做**（非服务端），guest 用户例外（总是拿全量历史）。
- **Memory Depth** = 最多回看多少条聊天消息去找关键词。支持通配符 `*`（任意字符零次以上）和 `?`（单字符）；`**` 匹配一切（受 memory 设置限制）。触发词是**正则**。
- **预算控制方式：按 priority 排序 → 逐条塞入直到 contextLimit 填满 → 再按 weight 排序**。weight 决定条目在 prompt 中的位置（越靠后越重要，recency/primacy 效应）。
- 官方承认推荐配置「At the moment I have no idea」——即这块没有调优结论。
- **信息边界：没有。世界观对所有 bot 共享。**
- 记忆与世界观分开（memory book vs persona/scenario/sample chat），但语义检索（Chat Embeds / User Embeds）走的是向量而非 lorebook。
- 定位：是 web 客户端 + 后端，lorebook 逻辑在客户端，本质仍是 prompt 拼装器。**标注：半运行时，不是引擎。**

---

## 5. Hidden Door（商业，闭源，官方 FAQ + 第三方设计评审）

官方 FAQ 措辞：
- 「我们的游戏引擎层保存世界里每个角色、物品、地点**及其状态**」
- 「叙事团队真人手写**结构化的、可伸缩的 plot beats**」
- 「LLM 用来做它们擅长的事，比如把几张 modifier 卡里的 trope 组合起来」
- 自称「fractal combinatorial trope engine」——**不是世界模型，是有限组件的组合器**。
- 世界以「一副牌」呈现；Modifier 卡可跨世界搬运（把《The Crow》的复仇 modifier 带进《Pride and Prejudice》的花园派对）。
- 作者只能「steer, remix, choose —— 不能 conjure」。

Ian Bicking 的技术评审（2025-08，很值得读）指出的核心缺陷：
- **ungrounded**：「那个宝箱此刻既没有陷阱也没有不设陷阱。唯一的现实就是你读到的文字。」选择的不是改变未来，而是同时改写当下。
- 他的建议正好是 Diorama 的方向：「LLM 没法模拟世界，但它应该尝试。故事呈现给玩家的同时，应该同时维护一份更客观的环境与剧情推进描述。**玩家在哪？有没有还没揭示的细节？** 背景故事、隐秘张力、物理布局……」
- 「简单做法是：一份初始描述 + 一份变更日志（自然语言），偶尔重写成一段完整描述。」
- 「强制 LLM 在生成下一段之前先回答基本事实：玩家角色在哪、空间位置如何、还有谁在场、彼此关系如何。」

**Hidden Door 没有任何公开的检索/预算/可见性机制描述。** 它的世界观是人工结构化 beats 组合，不做按需检索。

---

## 6. Latitude Voyage / World Engine

- 「模型讲故事，引擎记账」。World Engine 管 health / inventory / currency / locations / relationships / 长期后果，跨数千轮持久，并解决多人动作对同一世界状态的冲突。
- 「World Engine 花了约五年、至少六次原型迭代」。
- **没有任何关于「按需注入」或「谁知道什么」的公开机制描述。** 这是状态引擎，不是检索系统。
- 注：AI Dungeon's Memory System 官方文档明确说「adapted from Voyage」——即向量记忆 Bank 来自 Voyage 的移植。

---

## 7. LARP（学术，Miao AI，open-world RPG 语言代理）

对 Diorama 最相关的学术参照，因为它明确把**世界观拆成 semantic memory**，而多数论文不做这个区分。

- **A**：三类记忆。**Semantic memory = 「封装游戏规则和与世界观一致的记忆」**；**分两部分**：一部分放**外部数据库**（因为内容不常变），另一部分以符号语言存在长期记忆模块。Episodic memory 用向量库（带衰减参数，relevance 随时间下降）。Procedural memory = action space 里的 API。
- **B**：**Question-based Query（self-ask）**——先让 LLM 针对观察/人格/经历自问问题，再用这些问题做检索。复合检索三路：① LLM 生成**逻辑编程语言**查询走谓词逻辑（PPL 概率推理 + 逻辑编程语言做事实推理）；② self-ask 问题做向量相似度；③ 从 self-ask 问题抽关键词做字面匹配。循环直到得到最终答案（视作 semantic retrieval）。
- **C**：working memory 达到阈值触发 reflection，过滤无效记忆。遗忘模拟用 Wickelgren 幂律：σ = α·λ^N·(1+βt)^−ψ，λ=重要度（评分模型给）、N=检索次数、t=距上次检索时间、ψ=该角色的遗忘速率。**遗忘率是 per-character 参数**。
- **D**：论文没有 per-character 知识可见性设计。**L1-L4 位置感知是你自己加的，论文里没有对应物。**
- **E**：世界观（semantic，外部库）与角色记忆（episodic，向量库）**明确分开**，但都是同一套 working memory / prompt 出口。这是最接近「你要的分层」的一篇。
- **F**：personal API 库可增长（(Task, API) 存入）；失败时 reflection 单元重生成；不会改变既有世界观。

---

## 8. RoleRAG（学术，NTU + Alibaba ANGEL，arXiv 2505.18541）

唯一把「角色认知边界」当作一等目标并**量化评测**的检索式 RP 论文。

- **动机**：LLM 编造角色不该知道的东西（问古代人物关于阿波罗 11 号）。两个成因：① **实体歧义**（Anakin Skywalker / Darth Vader / Lord Vader 不统一 → 检索漏）；② **缺乏认知边界意识**。
- **A**：**知识图谱**。从角色语料（Wikipedia / 百度百科 / 小说）切 600 token chunk（overlap 100），GPT-4o-mini 抽实体 `{name, type, description}` 和关系 `{source, target, description, strength}`，embedding（text-embedding-3-large, 3072 维）+ 向量库 + 图库。
- **实体归一化算法**：对每个实体取 top-k 语义相似实体 → 构图连边 → 数连通分量 → 每分量让 LLM 生成一个统一规范名。**这是解决别名分裂的具体做法。**
- **B**：HyDE 先推演假设上下文 → LLM 从查询+假设上下文中挑实体，每个实体返回 `{name, type, relevance to designated character + rationale, specificity(specific|general)}` → **三路检索**：
  1. **超出角色认知范围的实体 → 明确告诉 LLM「与此无关」并给出理由**，抑制幻觉（这是把边界做成一次显式的拒绝动作，不是过滤）
  2. specific 实体 → 向量 top-k + 抽 KG 里与该角色的关系描述
  3. general 实体（兴趣、爱好）→ 走目标角色的 **1-hop 邻域**，按 type 过滤
- **C**：**没有 token 预算概念**（学术设定，只测检索质量）。
- **D**：**有，且是核心贡献**。评测指标三个：Knowledge Exposure、Knowledge Hallucination、**Unknown Questions Rejection**（角色能否表达自己知识边界的自我意识，0/1 二值），GPT-4o 裁判 + 人工复核。数据集：自建 HP 七角色、RoleBench-zh（357 题含越界问题）、Character-LLM（859 题）。
- **E**：世界观与角色记忆不分离——这纯粹是「角色语料检索」，没有 episodic 层。
- **F**：无演化。

---

## 9. Structured Knowledge Tree（学术，arXiv 2609.23043，2026-09，University of Calgary）

「**epistemic pacing**」这个提法很贴 Diorama 的痛点：RAG/知识图谱类方案的目标是**尽快把完整真相捞出来**，而侦探/悬疑叙事的目标是**故意按逻辑顺序扣住信息**。「Treating an LLM as an actor in a mystery requires epistemic pacing... a constraint that truth-maximizing or sandbox-oriented models are not equipped to enforce.」

- **A**：层级 JSON，每个节点 = 一条作者手写的线索。元数据：`ID, Fact, Revealed(bool), Source(detective|suspect), Is_Truth, Prerequisites[], Contradicts_With[], Children[]`。
- **B**：**三 agent 流水线**。① **Analysis LLM（检索）**：交叉比对玩家输入与 SKT 当前状态，只评估「父节点已 revealed 但自身未 revealed」的节点，找**单个**最相关的 `revealed:false` 节点；不相关就返回 null。**作者明确说：他们试过 bi-encoder / cross-encoder，都不够用**——「玩家大量使用复杂语用和多轮代词指代，需要 LLM 才能可靠地把玩家意图映射到正确节点」。② Dialogue LLM 严格基于被批准的那一条生成。③ **Detection LLM** 验证是否真的把目标事实传达清楚；通过才 flip `revealed:true` 并解锁子节点，否则树不变。
- **C**：每轮**只允许一条**节点进入生成——最强的「宁少勿多」。
- **D**：**有，但是玩家视角的边界，不是角色视角。** `Revealed` 布尔 + `Prerequisites` 构成揭示顺序。单个嫌疑人，没有多角色知识差异。
- **E**：SKT 是唯一真相源，对话历史不参与。
- **F**：玩家行为（对话）改变 `Revealed` 状态并解锁子节点——**这是唯一真正做到「行为改变世界（认知层）而非改写文本」的案例**。
- 效果：严重幻觉减少 64.78%，完全防止过早揭示。代价：机械约束带来可用性损失（「forced conversational reveals」）。

---

## 10. 通用 agent 长期知识管理（本质相同的问题）

### Zep / Graphiti（arXiv 2501.13956）
- **A**：**双时态知识图谱**。每条事实有 `valid_at`（事实在现实世界成立的时间区间）和 `invalid_at`（何时被新事实取代）——**双时态是这里最值钱的东西**，它让「A 曾经住在 B 城」这类已被推翻的旧事实可查但不误注入。
- **B**：三路搜索求高召回 —— **cosine 语义 + BM25 全文 + 广度优先 n-hop 遍历**（后者能以最近提及的实体为种子展开）。检索字段按对象类型分：edge 搜 fact 文本、entity node 搜实体名、community 搜聚合关键词。
- **C**：**重排器族**——RRF、MMR、graph-based episode-mentions reranker（按事实/实体在对话中被提及的频次加权）、**node distance reranker**（按到 centroid 节点的图距离重排，产出「局部化到图某区域」的上下文）、cross-encoder（最贵）。论文实验里取 **top-20 edges + entity nodes**。返回格式带日期区间：`FACT (Date range: from - to)`。
- **D/E**：单用户，无信息边界。事实与情节混在一张图里。
- **F**：**双时态 = 天然版本演化**。新事实通过 invalid_at 关闭旧事实而非删除。

### Generative Agents（Stanford）
retrieval = `α_recency × recency(指数衰减) + α_importance × importance(LLM 打的 1–10) + α_relevance × cosine`；reflection 在 importance 累计超阈值时触发，生成高层洞察存回同一条 memory stream（可被 reflection 检索）。**把世界观和情节记忆放同一条流**——对 Diorama 来说是反面教材。

### Voyager
技能库 = 自然语言描述 embedding → 代码；检索用「任务计划的 embedding + 环境反馈」查 top-k。**只查技能，不查世界**。

### SOTOPIA-Ω（arXiv 2502.15538）
Dynamic Strategy Injection：从协商理论蒸馏四步（Resource Assessment / Assessment of Difference / Initial Proposal / Update Proposal）作为**可注入的策略模块**，由 step rating 驱动动态选择。这是「LLM 自己选择注入什么」的干净范例，但是训练期（数据生成）不是推理期。

### Detecting-then-retrieving / L-RAG
按模型不确定性（entropy）触发检索。思路是「需要时才查」，可以移植成「世界注入的触发不只看相关性，也看模型不确定度」。

### Ishvana（商业写作工具，非 LLM 运行时，但信息边界建模最细）
Knowledge Matrix：行=角色，列=世界事实，格子三态 **known / partial / unknown** 外加 **secret** 标记；每格记录**何时、通过哪个场景、以什么方式学到的**；可按章节/场景切片，扫描违规点。**规则确定性检查，无幻觉。**
→ 这是我见到的最完整的「谁知道什么 / 什么时候知道的」模型，但它是给人写手稿用的静态工具，没有 prompt 注入路径。

---

## 11. 横向对比表

| 来源 | 定位 | A 存储 | B 触发 | C 预算（具体值） | D 信息边界 | E 记忆/世界观 | F 演化 |
|---|---|---|---|---|---|---|---|
| **NarrativeEngine-P** | 开源 TTRPG 运行时 | Markdown→chunk，10 类别，自动抽 trigger（≤15 词），`ragMode` 三态 | 关键词正则 + 向量 + **LLM 选索引**（摘要非全文）；alwaysInclude 白名单 | lore **1200 tok**；query 通路 1500/3 条；IDF+RRF(k=60)+group 竞争+富余时 linkedEntities 二次拉 | **有（最强）**：`knownBy` = player/npc:/faction:，公开/秘密/仅玩家三态，on-stage/off-stage 双视图，witness 抽取与审计 | **分三套**（lore chunk / 事实登记册 / 场景档案），不混用 | **有**：stateKey 单值槽 + supersedes 指针 + LLM 剪枝；lore 本身不可变 |
| **Serene Pub** | 开源 RP 客户端 | Lorebook 5 tab：World/Character/History/Graph/Bindings | 关键词(TF-IDF+共现+recency) 或 RAG(两趟+RRF+MMR+自适应阈值)，可切换 | 关键词模式：world≤20 / char≤15 / hist≤10 / msg≤50 条 + token 上限；最近 10 轮必发 | 无剧情边界；visibility 三档只控非发言角色可见性；RAG 限本 chat 作用域 | 半混用（摘要产物也被 embedding） | Graph 随剧情生长；条目不可被改写 |
| **AI Dungeon** | 商业 | 纯文本卡 + Triggers + Plot Essentials + Memory Bank | Triggers 命中 input 或 output；**非即时**（下一轮才生效）；卡片互引连锁 | 卡占剩余空间 ~25%；回看窗口=f(预算)：最少 4 动作，>500 tok 后每 100 tok +1 动作；5000 张硬顶 | **无** | **四路分离**（最干净） | Story Summary 滚动淘汰 + 自动压缩；Voyage 引擎另管状态 |
| **Voyage/World Engine** | 商业 | 结构化状态（health/inventory/currency/location/relations） | — 未公开 | — 未公开 | 未公开 | 分开 | 未公开 |
| **Hidden Door** | 商业 | 真人手写结构化 plot beats + modifier 卡 | 组合式（trope 引擎），非检索 | 未公开 | 未公开 | 未公开 | 未公开；Bicking 批评「ungrounded，无 ground truth」 |
| **Agnaistic** | 开源客户端 | keyword+entry+priority+weight | 正则 + 通配符 `*`/`?`，浏览器端，回看 depth 条 | priority 排序→填满 contextLimit→按 weight 定位 | 无 | 分开 | 无 |
| **LARP** | 学术 | **semantic(世界观) 外部库 + 符号片段 / episodic 向量库 / procedural API** | self-ask 问题 → 谓词逻辑 + 向量 + 关键词 三路复合 | working memory 阈值触发 reflection；Wickelgren 幂律遗忘 σ=α·λ^N(1+βt)^−ψ，ψ per-character | 无 | **明确分离**（最接近） | 仅技能库增长 |
| **RoleRAG** | 学术 | 知识图谱 + 向量；600-token chunk；实体归一化算法 | HyDE → LLM 判 relevance+specificity → specific 走向量/关系，general 走 1-hop，越界显式拒绝 | 无 token 概念 | **有**（越界问题显式拒答 + Unknown Questions Rejection 指标） | 不分离 | 无 |
| **SKT (Detective)** | 学术 | 层级 JSON 节点：Revealed/Source/Is_Truth/Prerequisites/Contradicts | Analysis LLM 遍历「父已揭示自身未揭示」节点，选**单条** | 每轮仅 1 条 | 有（玩家揭示序，非角色视角） | SKT 唯一真相源 | **有**：对话 flip revealed 并解锁子节点 |
| **Zep/Graphiti** | 学术/工业 | **双时态** KG（valid_at / invalid_at） | cosine + BM25 + BFS 三路 → RRF/MMR/mention频次/图距离/cross-encoder | top-20 edges + entity nodes | 无 | 混 | **有**：invalid_at 关闭旧事实 |
| **Generative Agents** | 学术 | 单一 memory stream + reflection | recency+importance+relevance 加权 | α 三权重 | 无 | **混用**（反面教材） | reflection 写回同一条流 |
| **Ishvana** | 商业写作工具 | 角色×事实 矩阵，三态 + secret + 获知场景/方式 | 规则确定性检查（无模型） | — | **最完整的知识模型**（但无注入路径） | 分开 | 静态，不随 LLM 演化 |

---

## 12. 对 Diorama 的结论

前提：角色卡（L1 状态链）、状态、记忆、感知边界都已成型，只缺世界观层。

### 适合直接借鉴

1. **NarrativeEngine-P 的三层分立**：静态 lore chunk（作者/世界书）、运行中事实登记册、场景档案——三套独立存储 + 独立预算 + 独立渲染。Diorama 现在的外挂记忆是第三套的近亲，把世界观做成第一套不会冲突。

2. **世界观不可变、状态可变**。NarrativeEngine 明确只让「事实」被行为改变（stateKey + supersedes），设定书本身不动。这条切分比「世界观演化」这个含糊目标可实现得多，也避免了 AI 擅自改写设定。Diorama 的角色卡已有版本链，世界观可以直接沿用同一套 head/source 模式。

3. **`knownBy` token 语法**（`player` / `npc:<id>` / `faction:<name>`，`undefined`=公开、`[]`=秘密）是**最便宜的信息边界实现**：三态语义清晰、可单元测试、且**「是否已定义」是静态属性，与在场角色无关 → prompt 缓存字节稳定**。这一点 NarrativeEngine 的注释里专门解释了，很关键。

4. **LLM 只看索引不看全文**。NarrativeEngine 的 contextRecommender 喂给 utility 模型的是 `id|category|header|summary`，不是 chunk 正文。这让「让 LLM 自己选」的成本可控。RoleRAG 的 Analysis LLM、SKT 的三 agent 流水线是同一思路。

5. **IDF + RRF 混合召回**（NarrativeEngine / Zep / Serene Pub 三家独立收敛到同一答案）。Diorama 已有 `dio_retrieval` 的词法+语义混合，直接加 RRF 层即可。Serene Pub 的「vector 模式 chunk 关键词命中但语义未命中 → 分数 ×0.5」是防止纯关键词误触发的廉价手段。

6. **group 竞争 + linkedEntities 二次拉取**：一个 group 只留最优一条；预算还有富余时按已入选条目提到的实体名再拉一轮。等价于 AI Dungeon 的「卡片互引」但自动化了，能显著提升世界观自洽性而不占满预算。

7. **预算给硬编码默认值**：lore 1200 token、query 通路 max 3 条、Keyword 模式 world≤20/char≤15/hist≤10/msg≤50。这些是能跑的值，Serene 的「官方不知道推荐什么」说明这类数字没有理论，只有经验起点。

8. **Zep 的双时态**（valid_at / invalid_at）：如果世界观要演化，「某事实在 T1 成立、T2 被推翻」比覆盖写更安全——旧事实仍可被角色「记错」，这在 RP 里其实是特性不是 bug。

9. **RoleRAG 的越界显式拒答**：不是把越界内容过滤掉，而是**在 prompt 里明确告诉模型「X 与该角色无关，理由是…」**。配合 Unknown Questions Rejection 这个可量化指标，Diorama 可以直接建一个评测：给定角色 + 越界问题，检查回复是否得体地拒答。这是「感知边界一等公民」的可测形式。

10. **Ishvana 的 known/partial/unknown/secret 四态 + 获知场景/方式记录**。Diorama 的 L1-L4 位置感知是空间维度的，Ishvana 是认知维度的，两者正交，值得并列为「知道什么」和「在哪里」。

### 不适合 / 需要改造

1. **关键词触发（AI Dungeon / Agnaistic / NovelAI / 几乎所有 lorebook）**：这是 prompt 拼装器时代的遗产，触发逻辑本身是脆弱的字符串游戏（AI Dungeon 官方文档自己承认 `cat` 会命中 `catalog`、带尾空格的 `cat` 不会命中句末的 `cat.`），而且**触发词必须在「最近 N 轮」窗口内出现，窗口宽度是模型 context 的函数**——同一张卡在 2k 和 32k 模型上行为不同。Diorama 已有向量检索，关键词只应作为高精度补充（专名/别名），不应作为主通路。

2. **Generative Agents 式单一 memory stream**：把世界观和情节记忆放同一条流、按 recency+importance+relevance 统一排序。会让「这个世界的魔法体系」和「昨天她说了什么」在同一条衰减曲线上竞争。Diorama 的记忆和世界观必须分池。

3. **Voyager 式技能/程序性记忆**：只对可执行动作有意义，对 RP 世界观无直接价值。

4. **SKT 的「每轮只给一条」**：对侦探推理是正确的极致约束（揭示顺序本身就是玩法），但对 RP 场景太严——角色需要同时知道地点、天气、在场的人。**可以借的是它的三 agent 分工（检索 / 生成 / 验证）和 Detection LLM 那个「验证通过才提交状态」的模式**，后者正好对应 Diorama 的提案-提交链路。

5. **Hidden Door 的 trope 组合引擎**：不是检索架构，路线不同（有限人工组件组合 vs 按需召回）。但 Ian Bicking 的批评必须记住：**「没有 ground truth 的叙事，角色选择改的是当下而不是未来」**。这正是「世界观必须是结构化状态而非文本」的理由。

6. **SOTOPIA-Ω 的动态策略注入**：是训练期数据生成方法，不是推理期注入。可以借「step rating 驱动选择」的形状（需要一个廉价的「这一轮该注入什么」评分器），不能直接搬。

7. **商用产品的 opaque 部分**：Hidden Door、Voyage、Character.AI、Replika 的世界观注入机制**均无公开技术说明**。Character.AI 只有二手转述的「三层记忆」（working memory / 长期 / pinned），Replika 有一篇专利申请（US 19/647,395）提到「Affective State」字段但那是情绪状态不是世界观。不要基于这些做设计。

### 我判断这个领域普遍没有好答案的部分

- **D（信息边界）是最大空白。** 学术侧只有 RoleRAG（单角色认知边界，越界拒答）和 SKT（玩家揭示序），商业侧基本为零。NarrativeEngine-P 的 `knownBy` 是唯一工程上完整落地的，但它也只是**布尔作用域**——没有「部分知道」（Ishvana 的 partial 态）、没有「知道但记错」、没有「A 以为 B 知道」、没有主观化视角。Diorama 的感知边界已经把「谁能看到什么」做成一等公民，**世界观侧的信息边界在公开世界里没有可直接抄的实现**，这是 Diorama 可以做出差异化的点。
- **E（世界观与记忆分离）几乎无人认真做。** Generative Agents 混用；LARP 分离但只是学术原型；商业产品里 Story Cards 和 Memory Bank 分开是**存储层面**分开，检索层面仍共享同一个 context 预算池，没有优先级区分。「世界观注入预算」和「记忆注入预算」该不该分开、怎么分，**没有公开答案**。
- **F（世界观演化）普遍被回避。** 没有一个公开实现真正做「角色行为改变世界观设定本身」——改的都是状态/事实（谁在哪、谁死了、什么被摧毁），不是设定（魔法体系、社会结构、神话）。原因很实在：LLM 改写设定会不可逆地破坏作者意图，而没有版本/审核机制的产品不敢开这个口。Diorama 的角色卡已有版本链和可回退，**这恰好是它可以做「世界观演化 + 可回退」而别人不敢做的结构性优势**。
- **触发信号的多样性**：几乎所有实现只用「文本相关性」（关键词或向量）。没人把「角色状态」（L1-L4 位置/健康/情绪/关系）作为世界观的触发条件，也没人把「模型不确定性」作为触发信号（DiriGent、检测式检索是另一条线）。**用角色当前状态去 gate 世界观检索，是这块最明显的空白。**
