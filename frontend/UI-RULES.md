# UI 第二守则：去 AI 味十条

第一守则是样式与文案门禁（`styleguard` / `copyguard`：token 化、不带裸值、不说套话）。
这十条管的是**品味**——门禁拦不住的 AI 味。每条配我们的执行细则；能自动化进
门禁的标了 ⚙️。

> 来源：owner 2026-12-28 定稿。改动 UI 前先对照；写完再对照一遍。

## 十条与执行细则

### #1 别给每行加彩色左边框
彩色左框（`border-l-2 border-primary` 之类）是 AI 生成页面的第一特征。
- ⚙️ 门禁拦截：正文里 `border-l-2` 只允许配中性色（border-border）；内联样式
  `borderLeft: … var(--primary)` 与内嵌 CSS `border-left-color: var(--primary)`
  同样拦（`accent-left-bar-inline`）。
- 列表选中行用**底色**（`var(--accent)`）标，不加左侧彩条。参考：Linear 侧栏、
  Things 列表的选中态都是整行底色。
- 引用、引用块、被引用的玩家输入——用**底色或缩进**区分，不用彩条。
- 结构性竖线（场景树连线、分栏分隔）不算，别误伤。

### #2 删掉多余文案
每句说明都要回答一个**用户不看就做错**的问题；回答「这是什么」的字段名
已经说过了的话，说明就是多余的。
- 新增说明前先问：删掉它，用户会不会做错？不会就别写。
- 一个区块最多一句说明；字段提示（placeholder/hint）不算说明。

### #3 千万别弹窗套弹窗
意思是**别让界面一层套一层**：二级页里开三级，三级里再开四级、五级，栈一深就找不到回去的路。
一件业务尽量在一个界面里做完。（owner 2026-12-28 澄清）
- 判断标准：从主界面数起，完成一件事要穿过几层界面。超过两层（主界面之上的一个页面或弹窗，
  再加一层）就要改：并进同一个界面，用展开、分步或内联编辑代替再开一层。
- 不算嵌套：
  - 等待层：生成、导入这类必须等的动作，盖一层整屏等待（`WaitDialog`）是合理的；
    设置页里的短任务仍优先用内联进度（`WaitInline`），不挡住页面其他内容。
  - 确认层：删除、重置这类二次确认，是同一界面内的意图确认。

### #4 用大白话，别写鸡汤
- 界面文案说人话：「获取模型列表」而不是「一键开启智能模型发现之旅」。
- 空状态说事实：「还没有端点」，不说「你的 AI 之旅从这里开始」。
- ⚙️ copyguard 已拦套话；鸡汤腔进了黑名单（规则名「鸡汤腔」，`copyRules.ts`）：
  赋能、尽情、极致、让每一个/位、…之旅、无缝、畅享、焕新、触手可及、开箱即用、
  一站式、无限可能、革命性、助力、沉浸式、丝滑、魔法般、轻松地/轻松上手、释放
  潜能/创造力/想象力。「一键」早在口语规则里。「轻松」单独不禁（世界基调的一种
  风格），「开启」单独不禁（开关动词）。

### #5 审视一遍，再砍一半
写完的说明、按钮、选项，逐个看一遍，能砍一半就砍一半。
- 砍的对象：重复的解释、显而易见的状态、礼貌用语（请/感谢）。
- 砍完读一遍：剩下的每一条都独立成立，才算砍到位。

### #6 标签只留给异常状态
- 常态不需要标签：正常连接、正常生成的路，不给它挂「正常」「已连接」徽章。
- 标签留给：异常（429 限流、失败）、降级（词法召回）、待审批（有提案）。
- 当前所在位置、当前回合这类**定位**标注不算异常标签——它们回答「我在哪」。

### #7 别让页面加载时乱跳
- 加载占位的**高度要接近真实内容**：列表占位画条目形状，不画一行小字。
- 能算出高度的地方（固定行数的列表）给 min-height；算不出的用骨架条（§#10）。
- ⚙️ 界面源码里不许出现「正在读取 / 正在加载 / 加载中」可见文字（styleguard，读屏
  `aria-label` 除外；白名单为空）。动作进行中的文字用别的说法（「正在处理…」
  「生成中…」「正在获取模型列表」），它们回答的是「点了之后在等」。

### #8 让整行都能点击
- 列表行、卡片摘要行：整行是点击目标，不是行尾一个小按钮。
- 折叠卡片：点摘要任意位置展开；只有破坏性动作（删除）必须留在独立按钮上。
- 折叠态的展开按钮必须有 `aria-label`，行容器可点时按钮降级为视觉提示。
- 非按钮的行容器可点时用 `components/rowButton.ts` 的 `rowButton(onActivate)`：
  `role="button"`、`tabIndex=0`、Enter / 空格触发；焦点在行内小按钮上时行不抢键。
  参考：Telegram 对话列表、Linear issue 列表，整行一个目标。

### #9 多参考真实成熟产品
- 拿不准交互形态时，先看 Telegram / Linear / Things 这类成熟产品怎么做，
  再落手；不要发明新的交互词汇。
- 每个新交互形态在本文档补一行「参考：谁家的什么」。

### #10 骨架屏要和真实结构一致
- 骨架条（`bg-muted animate-pulse`）按真实内容的**块结构**摆：三行列表就画
  三条块，表单就画字段框，不画一个居中的转圈。
- 转圈（Loader2）只给**动作进行中**（按钮内、内联进度条），不给内容加载。
- 骨架用 `components/skeleton/Skeleton.tsx`：`SkeletonList`（n 行、每行一到两条，
  宽度错落）与 `SkeletonBar`（单条，自己摆表单 / 卡片 / 树的形状）。容器带
  `role="status"` + `aria-busy`。参考：Telegram 冷启动的对话列表占位（头像圆 +
  两条灰条），Linear 列表的灰条行。
- ⚙️ `Loader2` 只能在白名单文件里出现（styleguard「转圈 Loader2 只给动作进行中」）：
  每个文件写明转的是哪个动作。

## 吸收记录

| 条 | 落地 | 位置 |
|---|---|---|
| #1 | 用户发言引用块去彩框 | NarrativeMessage（isUser 分支） |
| #3 | 设置页 WaitDialog → 内联 WaitInline | EndpointsSection / PortraitSection |
| #8 | 端点卡折叠态整卡可点 | EndpointsSection（collapsed 分支） |
| #10 | 「正在读取…」文字 → 结构骨架条（9 处） | NumberField / ImageReplay / SemanticModel / ReplyRewrite / Context / Session / Portrait / EndpointsSection / SettingsDialog(无人回应) / StartChatDialog |
| ⚙️ | styleguard 增加「彩色左框」检查 | styleguard.test.ts |
| #2 | 砍掉两条堆叠说明（每块一句） | EndpointsSection（模型分配、采样参数页脚） |
| #2/#5 | 第二批：删除确认弹窗（130 字→一句）、删除撤回与常用页四条开关说明、记忆召回技术段（→一句话） | deleteCopy.ts / SettingsDialog.tsx / SessionSection.tsx |
| #10/#7 | 第二批：剩余 28 处「正在读取 / 加载中」文字 → 结构骨架（共用 `SkeletonList` / `SkeletonBar`） | CardProposalPanel ×2 / ExpressionManagerModal / SessionInstanceDialog / CharExchange / CharacterManager（整页） / HeartbeatLanes / LeftPanel ×2 / LorebookManager ×4 / SceneManager ×2 / SessionListColumn / SessionPicker / SessionView / WorldCreationWizard ×2 / PortraitSection / PromptSection / MemoryPanel / StoryBook ×3 / WorldManager ×2 |
| #10 | 内容加载的 Loader2 → 骨架（3 处） | SessionPicker / SessionView / WorldCreationWizard（读取态；「创建世界」按钮内的转圈保留） |
| #1 | 选中行左侧彩条 → 只留底色（3 处） | CharacterManager 角色行 / 用户卡行、LorebookManager `.lb-tree-row` |
| #8 | 行容器整行可点 + 键盘可达 | CharacterManager 角色行 / 用户卡行、LeftPanel 名册行与栏标题、CardProposalPanel 已生成提案的摘要（点摘要展开） |
| #6 | 常态标签去徽章外框 | StoryBook 章节层级（卷/章/节改为普通说明字） |
| #2/#5 | 砍堆叠说明（7 处） | 设置·决策模型（删与端点页重复的两句）、提示词警告（删「保存不会被拦截」「当前对话仍用旧版」两处重复）、表情说明、外观「跟随系统由设备决定」「改动立即生效」（选项名与页脚已有）、角色状态「改动任一项后才能保存」（禁用的保存键已说明）、新建世界「留空时由系统分配」（placeholder 已说）与「点下一步逐步检查」 |
| ⚙️ | copyguard「鸡汤腔」规则 + 正反例测试；规则数下限 12 → 16 | copyRules.ts / copyguard.test.ts |
| ⚙️ | styleguard：内联彩色左框、加载文字、Loader2 白名单 | styleguard.test.ts |

### 第二批判为合理、不改的

- **WaitDialog ×2**（CharacterManager 生成角色卡、CardProposalPanel 提案车卡）：
  等待层，按 #3 不算嵌套（owner 2026-12-28 确认）。
- **Loader2 / 转圈**：PendingLines（候选句生成中）、WaitInline、WaitDialog、
  StartChatDialog「开始」、WorldCreationWizard「创建世界」、WorldPlanForm 生成方案、
  sonner 的 loading 图标、Composer 与 RetryPanel 的 LoaderCircle（回答中 / 生成候选）、
  HeartbeatLanes 重试中的小转圈——全是动作进行中。
- **「当前」徽章**（SessionPicker / SessionListColumn 当前世界、设定集版本「· 当前」）：
  定位标注，回答「我在哪」。
- **「原文已改动」**（StoryBook 琥珀色）：异常态（摘要 / 记忆过期）。
- **「草稿」**（CardProposalPanel）：待审批类状态。
- **HeartbeatLanes 的绿点**：状态面板本身的灯，不是挂在常态上的文字标签；要不要
  在常态下熄灯留给 owner 定（见待办）。
- **删除 / 回退类长说明**（SessionSection、SceneManager 删除节点、StoryBook 删章、
  LorebookManager 回退、NarrativeStream 删除消息）：防误操作，一句不砍。
- **ContextSection 三段长说明**：每句都在讲一个用户会填错的数值约束，不砍。

## 待办（需要真机确认后做）

- #7 逐页核对加载跳动（真机观察后再定 min-height）：骨架行数是按代码里的
  条目结构估的，真机看一遍「骨架 → 内容」换的那一下有没有整片下推，尤其
  CharacterManager 整页骨架（手机上左栏隐藏）、SessionView 发言记录、
  LorebookManager 历史栏。
- #8 手机上整行可点的误触：CharacterManager 角色行里的「加入本世界」、LeftPanel
  名册行尾的「本世界的角色卡」图标，真机确认点行与点小按钮不串。
- #6 HeartbeatLanes 常态绿点是否熄灯（只在处理中 / 重试 / 搁置时亮），需 owner 看过
  真机效果再定。
- #1 选中行去彩条后，CharacterManager / 设定集树在浅色主题下的选中底色对比度够不够，
  真机看。
- #9 每个新交互补「参考」行
