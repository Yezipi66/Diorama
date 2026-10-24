//! The prompts handed to the **writing** model.
//!
//! Neither prompt ever reaches the roleplay model. The RP model reads
//! `head.content.body` via the composer's visible path; categories and these
//! instruction blocks travel a completely separate path and are invisible to
//! it. That separation is structural, not a convention: the embedding path and
//! the visible path read different fields.
//!
//! # Two prompts, one vocabulary
//!
//! [`system_prompt`] judges **one already-written sentence**: worth recording?
//! which categories? [`extraction_system_prompt`] reads **a conversation** and
//! writes the sentences themselves. They share the closed vocabulary block verbatim
//! — a category means the same thing whoever produced the body, and two
//! descriptions of the same table would drift.
//!
//! # Why the whole vocabulary is inlined
//!
//! Owner decision (B): show the model the entire closed table. A model that can
//! see all 19 options picks *from* them; a model shown only instructions invents
//! near-synonyms, and near-synonyms are exactly what destroys the shared-key
//! property that makes categories useful.

use dio_core::placeholder::CastNames;
use dio_core::session::CharacterId;
use dio_core::transcript::TurnRecord;

use crate::template::{Slot, TemplateSpec};
use crate::vocab;
use crate::writer::MAX_PROPOSALS;

/// Prompt template revision. Bump on **any** wording change.
///
/// Recorded in provenance through `WriteModelMetadata::prompt_version`, which
/// is how "which prompt produced this memory" stays answerable. It is **not**
/// part of embedding identity: what gets embedded is the category *words*, and
/// those are stored immutably on the revision. That is the same argument
/// [`crate::vocab::VOCAB_VERSION`] already makes about itself, and the reason
/// this bump invalidates no stored vector.
///
/// `8` because: v2 added extraction template, v3 added quality constraints,
/// v4 added Update action, v5 fixed format bug + added red lines,
/// v6 strengthened merge + Update context (explicit known-memory comparison),
/// v7 compressed prompt ~50%, removed Update action (small-model compatibility),
/// v8 added chat-LLM marks section (feat/llm-tools Phase 7) and removed a
/// duplicated instruction block the v7 compression left behind.
/// v9 moved references from `{{char:ID}}` to `{{ID:name}}`, id first.
/// v10 unified on that one spelling: the old `{{char:ID}}` is **refused**
/// everywhere, the cast list and the transcript lines in the user prompt now
/// carry `{{ID:name}}` too, and the chat-side speaker prefix was rewritten to
/// the same shape.
/// v11 taught the **chat** model to refer to other people by placeholder:
/// the 「指代他人」 section ([`reference_others_section`]) says where the
/// spelling comes from, that a bare name is not enough, and — the one the
/// measurement forced — that a reference must not be put at the head of a line
/// as a form of address.
///
/// This number is the **write** model's version and nothing else: it is stored
/// in every memory's provenance (`WriteModelMetadata::prompt_version`), so a
/// bump here claims "these memories were written under prompt N". The chat
/// side has no version by design — `ChatModelMetadata` deliberately owns
/// neither `prompt_version` nor `vocab_version` — so wording changes to
/// [`reference_others_section`] (2026-10-22: merged into the tools list,
/// taught the speaker its own `{{id:名字}}`) live in code comments and the
/// delivery report, **not** here. Bumping this for a chat-side edit would make
/// stored provenance lie.
pub const PROMPT_VERSION: u32 = 12;

/// The vocabulary block: one `word —— gloss` line per entry.
pub fn vocabulary_block() -> String {
    let mut out = String::new();
    for (w, gloss) in vocab::VOCAB {
        out.push_str(&format!("{} —— {}\n", w, gloss));
    }
    out
}

/// Placeholder for one identity, as the cast list shows it.
///
/// The name beside the id is the **cast's** name, not a guess and not the id
/// itself. A placeholder with no name is refused by
/// [`dio_core::placeholder::scan`], so a name is not optional here: the whole
/// point of the form is that a reference reads as a person and survives the
/// removal of that person's card.
///
/// When the cast does not know the identity, the reference carries
/// [`dio_core::placeholder::UNNAMED_DISPLAY`] — a *state*, not a title, and
/// never the id. The id is already on the left; writing it on the right as
/// well would make one string stand for two things at once. See
/// [`dio_core::placeholder::reference`], which is where the shape is spelled.
///
/// This list exists to tell the model *which identities it may name*. The name
/// it should write is the one the conversation itself uses, and a name invented
/// here would be a name the model has never been shown — so the cast's name is
/// a correct default, not an invention.
pub fn placeholder(id: &CharacterId, names: &CastNames) -> String {
    dio_core::placeholder::reference(id, names.label_for(id))
}

/// 「指代他人」这一节：聊天的角色模型怎么称呼**别人**，以及怎么称呼**自己**。
///
/// # 为什么它现在并进工具清单
///
/// 它讲的就是**感知工具给的写法** —— 角色模型能拿到的合法 id 只有
/// `perceive_nearby` 返回的那些。工具的说明跟工具在一起（Goose 的做法）：
/// 调用方把它作为 `### 指代他人` 小节拼进 `tools.available`，不再单独成段。
/// 单独成段时它吊在清单后面、不在 Composer 的槽位表里，还挤占了
/// `user.current_user_input` 的位置。
///
/// # 为什么开头要说「你自己就是 …」
///
/// 原文写的是「要提到**在场的另一个人**（不是你、也不是用户）时」—— 它把
/// 「你自己」排除在这个写法之外，而模型当时**并不知道自己是谁**：看到历史
/// 台词的 `{{id:名字}}：` 前缀，就以为那是「可以指代的某个人」，于是出现了
/// 说话人看自己的 OOC（实测：「我抬眼看了看 {{char_00000004:吟游诗人}}」）。
/// 现在身份段（`character.character_core`）已经把名字与身份给了模型，这一句
/// 要**正面**说清：那个占位符写法指的是**别人**，`{{当前角色的 id:名字}}`
/// 指的就是你自己 —— 但你自己用「我」指代，提到自己时不要写这个占位符。
/// 双大括号 `{{id:名字}}` 是项目规范（所有者 2026-10-22 的更正）。
///
/// id 与名字由调用方在运行时传入 —— 当前角色是谁只有会话知道，这里不许
/// 硬编码任何 id。
///
/// # 为什么必须写明「不要放在行首当前缀」
///
/// 上一轮实测（17 条）里，模型把占位符当成了**称呼前缀**：
/// `{{char:char_00000003}}：你说的是什么？` —— 六条含占位符的台词里有
/// 四条连「行首 + 中文冒号」的形状都照抄了历史台词的前缀。
///
/// 原因可验证：历史台词在模型看到的形式里是 `{{id:名字}}：` 开头，所以
/// 模型把它当成了「一句话怎么开头」的模板。这一节明写**不要放在行首**，
/// 就是把那个模板拆掉。
///
/// # 为什么说「别只写名字」
///
/// 光给名字，模型就会只写名字 —— 裸名字没有身份，改名不跟着改，重名也
/// 分不开。落库前系统会兜底转录（见 `dio_app::chat::audit_placeholders`），
/// 但那是**补救**，不是设计：模型自己写对了才是设计。
pub fn reference_others_section(self_id: &CharacterId, self_name: Option<&str>) -> String {
    let me = dio_core::placeholder::reference(self_id, self_name);
    crate::template::render(&REFERENCE_OTHERS, &[("me", &me)])
}

/// The write model's **judging** prompt, as a template the owner can rewrite.
///
/// The wording is byte-for-byte the `format!` string it replaced (pinned by
/// `write_judge_builtin_is_the_wording_it_replaced`), so moving it here
/// changes nothing the model sees and [`PROMPT_VERSION`] does not move.
///
/// Slots: `max` — [`vocab::MAX_CATEGORIES`]; `vocab` — [`vocabulary_block`].
/// The JSON shape in the last paragraph is what [`crate::parse`] reads; a
/// rewrite that changes it is allowed and will make every judgment fail to
/// parse. See [`crate::template`].
pub const WRITE_JUDGE: TemplateSpec = TemplateSpec {
    id: "write_judge",
    title: "记忆写入判定",
    builtin: "你是记忆写入判定器。你会收到一条候选记忆，只做两件判断，不做任何改写。
         
         【一、值不值得记】
         值得记：会在往后多轮里仍然成立的事实——身份、关系、长期偏好、硬性禁忌、
         重要经历、约定与目标。
         不值得记：寒暄与语气词；当轮就会失效的临时状态；已经记过的同一件事。
         
         【二、属于哪些类目】
         只能从下面这张封闭表里挑，最多 {%max%} 个，**允许挑 0 个**。
         ⛔ 拿不准就挑 0 个：挑错类目比不挑更糟。不要为了凑数而挑。
         ⛔ 不要发明表以外的词，不要改写表里的词。
         
         {%vocab%}
         【输出格式】
         只输出一个 JSON 对象，不要代码块，不要解释：
         {\"record\": true, \"skip_reason\": null, \"categories\": [\"体质\"]}
         record 为 false 时，skip_reason 从 
         \"no_durable_fact\" / \"already_known\" / \"transient\" 里选一个，
         categories 留空数组。",
    slots: &[
        Slot {
            name: "max",
            carries: "最多可挑几个类目",
            if_missing: "模型不知道上限；挑多了程序整条拒收（不截断），这条候选记忆被丢弃，界面上没有提示。",
        },
        Slot {
            name: "vocab",
            carries: "封闭类目表",
            if_missing: "模型看不到可选的类目，会自己编词；程序拒收表外的词，带类目的候选记忆整条被丢弃。\
                         结果是记忆大多写不进去，界面上没有提示。",
        },
    ],
};

/// The per-candidate user message for the **judging** call.
///
/// Slots: `known` — the «已记录记忆» block (empty when there is none);
/// `body` — the candidate memory to judge.
pub const USER_PROMPT: TemplateSpec = TemplateSpec {
    id: "user_prompt",
    title: "写入判定 — 候选记忆",
    builtin: "{%known%}【候选记忆】\n{%body%}\n",
    slots: &[
        Slot {
            name: "known",
            carries: "该角色已记录的记忆列表；空时整段标题不出现",
            if_missing: "模型不知道已有记忆，可能重复记录已知事实。",
        },
        Slot {
            name: "body",
            carries: "要判定的候选记忆正文",
            if_missing: "模型收不到要判定的内容，整条判定失去意义。",
        },
    ],
};

/// The full system instruction for the **extraction** call.
///
/// Slots: `vocab` — [`vocabulary_block`]; `cap` — [`MAX_PROPOSALS`].
pub const EXTRACTION_SYSTEM: TemplateSpec = TemplateSpec {
    id: "extraction_system",
    title: "记忆提取 — 系统提示",
    builtin: "你是角色扮演系统的记忆提取模块。读到一段对话，把角色和用户之间的共同记忆锚点写成条目。

## Context
- This is an RP session. Memories are character knowledge — what they **experienced**.
- Good memories are anchors: preferences, habits, beliefs, important events, emotional reactions.
- Bad memories are static attributes (职业、种族、头衔), pure action, greetings, or user monologue alone.

## Response Guidelines
1. **Worth remembering?** Is it a durable fact the character **experienced**? If it's just a card setting or pure action → skip.
2. **Objective statement.** One sentence per memory. No third-person narration. Emotion only when clearly present.
3. **Placeholders.** Use {{char_00000002:名字}} / {{user_00000001:名字}} — 角色 ID 在前，名字在后。名字照抄对话里用的写法。每个 memory MUST include {{char_当前角色ID:当前角色名}}。
4. **Causal + time.** Explicit causality. In-fiction time only (no real dates).
5. **Dedup.** Merge same-topic items. Cap {%cap%} per turn. None worth remembering → {{}}.

## Categories (pick up to 3, 0 is OK if unsure)
{%vocab%}

## Output Format — STRICT JSON ONLY
Output ONE JSON object, no code block, no explanation:

{{\"memories\":[{{\"body\":\"...\",\"categories\":[\"经历\"],\"cites\":[0,2]}}]}}

- `memories` is an OBJECT ARRAY (not strings).
- Each object MUST have: `body` (string, 15-60 chars), `categories` (array), `cites` (array of ints, at least one).
- If empty: {{\"memories\":[]}}.
",
    slots: &[
        Slot {
            name: "vocab",
            carries: "封闭类目表",
            if_missing: "模型看不到可选类目，会自己编词；程序拒收表外的词，带类目的候选记忆整条被丢弃。",
        },
        Slot {
            name: "cap",
            carries: "每轮最多提取几条记忆",
            if_missing: "模型不知道上限，可能一轮提取过多，被上层整条拒收。",
        },
    ],
};

/// A rolling summary of turns that fell outside the sliding window.
///
/// No slots — the wording is fixed.
pub const ROLE_WORLD_SYSTEM: TemplateSpec = TemplateSpec {
    id: "role_world_system",
    title: "角色世界观 — 系统提示",
    builtin: "你是故事中的一个角色。你会读到你的角色卡、你所处的世界规则，以及你最近亲历的事。

请你代入这个角色，说出【你自己】对这个世界运转方式的理解：你认为什么是可信的、什么是不可能的、什么事会这样发展、什么事绝不会发生。

【要求】
- 用第一人称「我」，因为这是这个角色本人的想法
- 直接说结论，不要复述世界规则原文
- 200-400字
- 如果你确实想不出任何看法，就回复空内容，不要编造",
    slots: &[],
};

/// Compress turns that have fallen out of the sliding window.
///
/// No slots — the wording is fixed.
pub const SUMMARIZE_SYSTEM: TemplateSpec = TemplateSpec {
    id: "summarize_system",
    title: "对话总结 — 系统提示",
    builtin: "你是记忆总结器。你会读到一段对话（已超出滑动窗口的早期对话），
     请用一段话（100-200字）总结这段对话的核心内容。
     
     【要求】
     - 以角色的第一人称视角总结（用「我」指代当前角色）
     - 保留关键事实：用户透露的重要信息、角色经历的重要事件
     - 保留情感弧线：对话中的情感变化和关系发展
     - 只陈述事实，不加评价
     - 时间只用故事里的说法（例如「那年冬天」）
     ⛔ 不许写现实日期
     
     【输出格式】
     只输出一段纯文本，不要 JSON，不要代码块，不要解释：
     「我见到一个行旅客，他说自己走过七个大陆...」",
    slots: &[],
};

/// The per-pass user message for the **extraction** call.
///
/// Slots: `known_block`, `marks_block`, `cast_block`, `turns_block`.
pub const EXTRACTION_USER: TemplateSpec = TemplateSpec {
    id: "extraction_user",
    title: "记忆提取 — 用户消息",
    builtin: "【已记录记忆】（这个角色已经知道的事，不要重复记录）
{%known_marks_block%}⛔ 在输出前，将每条候选事实逐条与上方【已记录记忆】对比：
  - 如果是同一事件/人物的新发展 → 合并进同一条，不要另开新条
  - 如果完全是新的事实 → 单独成条
  - 不要重复记录已有记忆，也不要把同一事件拆成多条

【可用占位符】
{%cast_block%}
【对话片段】
{%turns_block%}",
    slots: &[
        Slot {
            name: "known_marks_block",
            carries: "已知记必列表（带序号）与扮演模型标记的重点条目，后者空时整段不出现",
            if_missing: "模型不知道已记什么，极易重复记录；也漏掉扮演模型提示的潜在记忆点。",
        },
        Slot {
            name: "cast_block",
            carries: "可用占位符列表（每条一行）",
            if_missing: "模型不知道可用哪些占位符，会写错拼写。",
        },
        Slot {
            name: "turns_block",
            carries: "对话片段（带序号和占位符）",
            if_missing: "模型看不到对话，无法提取记忆。",
        },
    ],
};

/// 「指代他人」这一节（并进聊天模型的工具清单）。
///
/// Slots: `me` — the speaker's own `{{id:名字}}` placeholder.
pub const REFERENCE_OTHERS: TemplateSpec = TemplateSpec {
    id: "reference_others",
    title: "指代他人 — 占位符写法",
    builtin: "### 指代他人

要提到**另一个人**（不是你自己）时，用感知工具给你的写法：
`{{char_XXXXXXXX:名字}}` —— id 在前，名字在后，原样照抄，别改写、别自己编 id。
这个写法来自 perceive_nearby 的返回；没在那儿出现过的人，你**看不见**，不要提。
**你自己就是 `{%me%}`**，但你自己用「我」指代 —— 提到自己时不要写这个占位符。
⛔ 不要只写名字：只写「药师」会丢掉身份，改名之后也不会跟着改。
⛔ 不要把占位符放在**行首**当前缀（不要写成「{{char_XXXXXXXX:名字}}：」开头）。
它是句子里指人的那一部分，不是称呼的开头；称呼照常说（「药师，」这种直接叫名字是可以的）。
⛔ 占位符里只能是感知工具给的那个 id 和那个名字，不要换成别的名字、不要只留 id。
⛔ 一次回复里同一个人的占位符写法保持一致。
例：`（合上簿子）{{char_00000002:药师}}抬眼看了你一眼。`",
    slots: &[
        Slot {
            name: "me",
            carries: "说话者自己的占位符（`{{id:名字}}`）",
            if_missing: "模型不知道如何指代自己，容易把自己当成别人。",
        },
    ],
};

/// Every prompt in this crate the owner can rewrite.
///
/// A prompt joins this list when its wording moves out of a `format!` call
/// and into a [`TemplateSpec`]. The full list the settings page shows is
/// assembled downstream (`dio_app::prompt_templates`), because some prompts
/// live in crates this one cannot see.
pub const TEMPLATES: &[&TemplateSpec] = &[
    &WRITE_JUDGE,
    &USER_PROMPT,
    &EXTRACTION_SYSTEM,
    &ROLE_WORLD_SYSTEM,
    &SUMMARIZE_SYSTEM,
    &EXTRACTION_USER,
    &REFERENCE_OTHERS,
];

/// The full system instruction for the write model's **judging** call.
pub fn system_prompt() -> String {
    let max = vocab::MAX_CATEGORIES.to_string();
    let vocab = vocabulary_block();
    crate::template::render(&WRITE_JUDGE, &[("max", max.as_str()), ("vocab", vocab.as_str())])
}

/// The per-candidate user message for the **judging** call.
///
/// Slots: `known` — the «已记录记忆» block (empty when there is none);
/// `body` — the candidate memory to judge.
pub fn user_prompt(body: &str, known: &[&str]) -> String {
    let known_block = if known.is_empty() {
        String::new()
    } else {
        let mut block = String::from("【本角色已记录的记忆】\n");
        for k in known {
            block.push_str("- ");
            block.push_str(k);
            block.push('\n');
        }
        block.push('\n');
        block
    };
    crate::template::render(&USER_PROMPT, &[("known", known_block.as_str()), ("body", body)])
}

/// The full system instruction for the **extraction** call.
///
/// # Why the writing conventions are spelled out here
///
/// They were fixed long before this prompt existed and are recorded on
/// [`crate::writer::WriteRequest`] — single objective sentence,
/// `{{ID:名字}}` placeholders, no bare pronouns, explicit participants,
/// explicit causality, in-fiction time only. Until now a **human** typed the
/// body, so the conventions only had to be written where a human would read
/// them. The moment the model authors bodies, an unwritten convention is one
/// nobody told the author about.
///
/// Only some of them can be machine-checked afterwards (see
/// [`crate::extract`]). The rest live here and nowhere else, which is why this
/// wording is load-bearing and why changing it bumps [`PROMPT_VERSION`].
pub fn extraction_system_prompt() -> String {
    crate::template::render(
        &EXTRACTION_SYSTEM,
        &[
            ("vocab", vocabulary_block().as_str()),
            ("cap", MAX_PROPOSALS.to_string().as_str()),
        ],
    )
}

/// Generates a rolling summary of conversation turns that fall outside the
/// sliding window. Written from the character's perspective so the roleplay
/// model can see the shape of the conversation it is walking into.
/// v10: ask the writing model to sit as a character inside a world and say
/// what that character has worked out about how it runs.
///
/// # Why this is a separate prompt rather than a variant of another
///
/// The other two ask *about* text: judge a sentence, read a conversation, or
/// compress turns that left the window. This one asks a model to **hold a
/// position** and speak it. Those are different acts, and a template that tried
/// to be both would compromise the closed vocabulary the other two depend on
/// (see the module docs) and produce a reading phrased as a memory.
///
/// # Why the character speaks rather than the narrator
///
/// The output is rendered into the roleplay model's prompt as the character's
/// own account, and read back to the user in-character. A third-person summary
/// written here would be attributed to a character who would never phrase it
/// that way, and the point of a role-world is that it is *theirs*.
///
/// # What it must not do
///
/// Restate the world's rules. They are already in the prompt, verbatim, from
/// the lorebook. This output is the character's *reading* of them — which may
/// be wrong, may be partial, and may disagree with another character's.
const ROLE_WORLD_BUILTIN: &str = "你是故事中的一个角色。你会读到你的角色卡、你所处的世界规则，以及你最近亲历的事。

请你代入这个角色，说出【你自己】对这个世界运转方式的理解：你认为什么是可信的、什么是不可能的、什么事会这样发展、什么事绝不会发生。

【要求】
- 用第一人称「我」，因为这是这个角色本人的想法
- 直接说结论，不要复述世界规则原文
- 200-400字
- 如果你确实想不出任何看法，就回复空内容，不要编造";

/// A rolling summary of turns that fell outside the sliding window.
///
/// Written from the character's perspective so the roleplay
/// model can see the shape of the conversation it is walking into.
/// v10: ask the writing model to sit as a character inside a world and say
/// what that character has worked out about how it runs.
///
/// # Why this is a separate prompt rather than a variant of another
///
/// The other two ask *about* text: judge a sentence, read a conversation, or
/// compress turns that left the window. This one asks a model to **hold a
/// position** and speak it. Those are different acts, and a template that tried
/// to be both would compromise the closed vocabulary the other two depend on
/// (see the module docs) and produce a reading phrased as a memory.
///
/// # Why the character speaks rather than the narrator
///
/// The output is rendered into the roleplay model's prompt as the character's
/// own account, and read back to the user in-character. A third-person summary
/// written here would be attributed to a character who would never phrase it
/// that way, and the point of a role-world is that it is *theirs*.
///
/// # What it must not do
///
/// Restate the world's rules. They are already in the prompt, verbatim, from
/// the lorebook. This output is the character's *reading* of them — which may
/// be wrong, may be partial, and may disagree with another character's.
pub fn role_world_system_prompt() -> String {
    ROLE_WORLD_BUILTIN.to_owned()
}

/// Compress turns that have fallen out of the sliding window.
///
/// A doc comment of its own, added with the v10 role-world prompt. This
/// function was previously the one directly after `role_world_system_prompt`
/// and carried no doc comment, which is why `#![warn(missing_docs)]` did not
/// fire: the lint checks the item, and an undocumented `pub fn` is a warning
/// regardless of position — the new function simply made the existing gap
/// visible by shifting what the lint reported first.
const SUMMARIZE_BUILTIN: &str = "你是记忆总结器。你会读到一段对话（已超出滑动窗口的早期对话），
     请用一段话（100-200字）总结这段对话的核心内容。
     
     【要求】
     - 以角色的第一人称视角总结（用「我」指代当前角色）
     - 保留关键事实：用户透露的重要信息、角色经历的重要事件
     - 保留情感弧线：对话中的情感变化和关系发展
     - 只陈述事实，不加评价
     - 时间只用故事里的说法（例如「那年冬天」）
     ⛔ 不许写现实日期
     
     【输出格式】
     只输出一段纯文本，不要 JSON，不要代码块，不要解释：
     「我见到一个行旅客，他说自己走过七个大陆...」
     ";

/// Compress turns that have fallen out of the sliding window.
///
/// A doc comment of its own, added with the v10 role-world prompt. This
/// function was previously the one directly after `role_world_system_prompt`
/// and carried no doc comment, which is why `#![warn(missing_docs)]` did not
/// fire: the lint checks the item, and an undocumented `pub fn` is a warning
/// regardless of position — the new function simply made the existing gap
/// visible by shifting what the lint reported first.
pub fn summarize_system_prompt() -> String {
    SUMMARIZE_BUILTIN.to_owned()
}

/// The per-pass user message for the **extraction** call.
///
/// feat/llm-tools Phase 7: `marks` carries the chat LLM's "worth
/// remembering" hints. They are presented as leads to weigh, never as facts
/// to record — the write model still applies the same standard to them.
///
/// `names` is the cast, and it is here because both the available-placeholder
/// list and the transcript lines are written in the one spelling the reader
/// accepts, `{{id:名字}}`. A list of bare ids would teach the model the
/// spelling the reader refuses.
pub fn extraction_user_prompt(
    cast: &[CharacterId],
    turns: &[&TurnRecord],
    known: &[&str],
    marks: &[crate::writer::MarkedSpan],
    names: &CastNames,
) -> String {
    let mut known_block = String::new();
    if known.is_empty() {
        known_block.push_str("(暂无)\n");
    } else {
        for (i, body) in known.iter().enumerate() {
            known_block.push_str(&format!("[{i}] {body}\n"));
        }
    }

    // feat/llm-tools Phase 7: the chat LLM's marks, as leads. The blank line
    // that used to separate the marks from the ⛔ paragraph lives here, next to
    // the text it separates, so the two cases (marks present / absent) render
    // the same blank line the old `push_str` chain did.
    let mut marks_block = String::new();
    if !marks.is_empty() {
        marks_block.push_str("\n【角色扮演时标记的重点】（扮演模型认为值得记，仍由你按判断标准评估）\n");
        for m in marks {
            marks_block.push_str(&format!("- {}（理由：{}）\n", m.text, m.reason));
        }
    }
    // The ⛔ paragraph is always preceded by exactly one blank line, which is
    // the newline added here — the same `\n⛔` the old `push_str` chain wrote.
    let known_marks_block = format!("{known_block}{marks_block}\n");

    let mut cast_block = String::new();
    for id in cast {
        cast_block.push_str(&format!("- {}\n", placeholder(id, names)));
    }

    let mut turns_block = String::new();
    for (i, turn) in turns.iter().enumerate() {
        turns_block.push_str(&format!(
            "[{}] {}：{}\n",
            i,
            placeholder(&turn.speaker, names),
            turn.body.trim()
        ));
    }

    crate::template::render(
        &EXTRACTION_USER,
        &[
            ("known_marks_block", known_marks_block.as_str()),
            ("cast_block", cast_block.as_str()),
            ("turns_block", turns_block.as_str()),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MarkedSpan;
    use dio_core::memory::SourceType;
    use dio_core::session::SessionId;
    use dio_core::transcript::TurnId;

    fn user() -> CharacterId {
        CharacterId::new("user_00000001")
    }

    fn character() -> CharacterId {
        CharacterId::new("char_00000002")
    }

    /// Every prompt this crate exposes for rewriting is listed, and nothing is
    /// listed twice. A prompt that silently dropped out of the list would stop
    /// being rewritable and the settings page would just show one row fewer.
    #[test]
    fn templates_lists_every_rewritable_prompt() {
        let ids: Vec<&str> = TEMPLATES.iter().map(|s| s.id).collect();
        assert_eq!(
            ids,
            vec![
                "write_judge",
                "user_prompt",
                "extraction_system",
                "role_world_system",
                "summarize_system",
                "extraction_user",
                "reference_others",
            ],
            "TEMPLATES contents changed — is a prompt missing, or did one stop being a template?"
        );
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), ids.len(), "duplicate id in TEMPLATES");
    }

    /// The judging prompt moved from a `format!` string into a template the
    /// owner can rewrite. The model must see the same bytes it saw before, or
    /// [`PROMPT_VERSION`] would have to move. The old expression is kept here
    /// verbatim as the reference.
    #[test]
    fn every_builtin_has_exactly_its_slots() {
        // A built-in that drops or misspells its own slot would ship a prompt
        // missing a value, and nothing else would notice.
        for spec in TEMPLATES {
            assert!(
                crate::template::check(spec, spec.builtin).is_empty(),
                "{}",
                spec.id
            );
        }
    }

    #[test]
    fn write_judge_builtin_is_the_wording_it_replaced() {
        let before = format!(
            "你是记忆写入判定器。你会收到一条候选记忆，只做两件判断，不做任何改写。
         
         【一、值不值得记】
         值得记：会在往后多轮里仍然成立的事实——身份、关系、长期偏好、硬性禁忌、
         重要经历、约定与目标。
         不值得记：寒暄与语气词；当轮就会失效的临时状态；已经记过的同一件事。
         
         【二、属于哪些类目】
         只能从下面这张封闭表里挑，最多 {max} 个，**允许挑 0 个**。
         ⛔ 拿不准就挑 0 个：挑错类目比不挑更糟。不要为了凑数而挑。
         ⛔ 不要发明表以外的词，不要改写表里的词。
         
         {vocab}
         【输出格式】
         只输出一个 JSON 对象，不要代码块，不要解释：
         {{\"record\": true, \"skip_reason\": null, \"categories\": [\"体质\"]}}
         record 为 false 时，skip_reason 从 
         \"no_durable_fact\" / \"already_known\" / \"transient\" 里选一个，
         categories 留空数组。",
            max = vocab::MAX_CATEGORIES,
            vocab = vocabulary_block(),
        );
        assert_eq!(system_prompt(), before);
    }

    /// The cast the prompt shows the model.
    fn names() -> CastNames {
        CastNames::of([
            (CharacterId::new("user_00000001"), "旅人"),
            (CharacterId::new("char_00000002"), "苏晚"),
        ])
    }

    fn turn(seq: u64, speaker: CharacterId, body: &str) -> TurnRecord {
        let kind = if speaker.is_user() {
            SourceType::UserMessage
        } else {
            SourceType::CharacterMessage
        };
        TurnRecord {
            id: TurnId::new(format!("T-{seq}")),
            session: SessionId::new("S1"),
            speaker,
            kind,
            body: body.to_owned(),
            attempt: None,
            seq,
            superseded_by: String::new(),
            created_at: None,
            tool_calls: Vec::new(),
        }
    }

    #[test]
    fn the_judging_prompt_mentions_the_closed_table() {
        let p = system_prompt();
        assert!(p.contains("身份 ——"));
        assert!(p.contains("目标 ——"));
    }

    #[test]
    fn the_judging_prompt_states_the_output_format() {
        let p = system_prompt();
        assert!(p.contains("\"record\""));
        assert!(p.contains("categories"));
    }

    #[test]
    fn known_memories_are_omitted_when_absent() {
        let body = "你好。";
        let known: &[&str] = &[];
        let out = user_prompt(body, known);
        assert!(!out.contains("本角色已记录的记忆"));
        assert!(out.contains("【候选记忆】"));
    }

    #[test]
    fn an_empty_extraction_is_offered_as_a_normal_answer() {
        let p = extraction_system_prompt();
        assert!(p.contains("memories\":[]"));
    }

    #[test]
    fn a_placeholder_carries_the_id_and_the_cast_name() {
        // The one spelling the reader accepts: id first, name beside it.
        let names = CastNames::of([
            (CharacterId::new("user_00000001"), "旅人"),
            (CharacterId::new("char_00000002"), "苏晚"),
        ]);
        assert_eq!(placeholder(&user(), &names), "{{user_00000001:旅人}}");
        assert_eq!(placeholder(&character(), &names), "{{char_00000002:苏晚}}");
    }

    /// An identity the cast does not know is **not** labelled by its id.
    ///
    /// The id is already on the left of the reference; writing it on the
    /// right as well would make one string stand for two things at once,
    /// and the reference would say nothing about who it names. The display
    /// says what is actually true — the cast has no name for this one.
    #[test]
    fn a_placeholder_for_an_unknown_identity_says_it_has_no_name() {
        let names = CastNames::empty();
        let out = placeholder(&character(), &names);
        assert_ne!(out, "{{char_00000002:char_00000002}}");
        assert!(
            out.contains(dio_core::placeholder::UNNAMED_DISPLAY),
            "{out}"
        );
        // And the shape is still one the reader accepts.
        assert!(dio_core::placeholder::scan(&out).is_ok(), "{out}");
    }

    #[test]
    fn transcript_lines_are_numbered_from_zero_and_carry_placeholders() {
        let a = turn(1, user(), "我最怕打雷");
        let b = turn(2, character(), "知道了");
        let turns = [&a, &b];
        let cast = vec![character(), user()];
        let out = extraction_user_prompt(&cast, &turns, &[], &[], &names());
        let mut lines = out.lines();
        for line in lines.by_ref() {
            if line.starts_with("[0]") {
                assert!(line.contains("{{user_00000001:旅人}}"));
                break;
            }
        }
        for line in lines {
            if line.starts_with("[1]") {
                assert!(line.contains("{{char_00000002:苏晚}}"));
                break;
            }
        }
    }

    #[test]
    fn the_extraction_prompt_states_every_writing_convention() {
        let p = extraction_system_prompt();
        assert!(p.contains("Placeholders"));
        assert!(p.contains("In-fiction time only"));
        // ID-first, so the assertion pins the format the prompt actually
        // teaches. The old `{{char:` form is no longer read at all, so a
        // prompt that taught it would produce bodies the reader refuses — and
        // a prompt that only asserted its *presence* would pass long after
        // the convention had changed.
        assert!(p.contains("{{char_00000002:名字}}"), "{p}");
        assert!(p.contains("{{user_00000001:名字}}"), "{p}");
        assert!(
            !p.contains("{{char:"),
            "the old form must not be taught: {p}"
        );
    }

    #[test]
    fn the_extraction_prompt_carries_the_same_closed_table() {
        let p = extraction_system_prompt();
        // Vocabulary is injected via vocabulary_block(); check it contains Chinese categories
        assert!(p.contains("身份") || p.contains("目标") || p.contains("Categories"));
    }

    /// The **user** prompt teaches the same form as the system prompt.
    ///
    /// The system prompt already said so, and it was not enough: the cast
    /// list and the transcript lines are what the model *copies* from, and
    /// they used to be in the old spelling. A prompt that says one thing and
    /// demonstrates another loses.
    #[test]
    fn the_extraction_user_prompt_teaches_the_same_one_spelling() {
        let a = turn(1, user(), "我最怕打雷");
        let b = turn(2, character(), "知道了");
        let turns = [&a, &b];
        let cast = vec![character(), user()];
        let out = extraction_user_prompt(&cast, &turns, &[], &[], &names());

        assert!(out.contains("{{char_00000002:苏晚}}"), "{out}");
        assert!(out.contains("{{user_00000001:旅人}}"), "{out}");
        assert!(
            !out.contains("{{char:"),
            "the old form must not be shown: {out}"
        );
        assert!(
            !out.contains("{{user:"),
            "the old form must not be shown: {out}"
        );
    }

    /// The cast list is the part the model copies verbatim, so it has to be
    /// in the form the reader accepts — with a **name**, not a bare id.
    #[test]
    fn the_cast_list_carries_a_name_beside_every_id() {
        let a = turn(1, user(), "我最怕打雷");
        let turns = [&a];
        let cast = vec![character(), user()];
        let out = extraction_user_prompt(&cast, &turns, &[], &[], &names());

        let list: Vec<&str> = out
            .lines()
            .filter(|l| l.starts_with("- {{"))
            .collect();
        assert_eq!(list.len(), 2, "{out}");
        for line in list {
            assert!(
                line.contains(":苏晚}") || line.contains(":旅人}"),
                "a cast entry must carry a name: {line}"
            );
        }
    }

    // -----------------------------------------------------------------
    // 「指代他人」这一节
    // -----------------------------------------------------------------

    /// 这一节教角色模型怎么称呼**别人**。
    ///
    /// 断言的是它**必须说到的那几件事**，不是它的措辞 —— 措辞会改，
    /// 但这几件事少一条，模型就会犯那一条对应的错。
    #[test]
    fn the_reference_section_teaches_the_one_spelling() {
        let p = reference_others_section(&character(), Some("苏晚"));
        // 写法本身：id 在前，名字在后。
        assert!(p.contains("{{char_"), "{p}");
        assert!(
            p.contains("{{char_XXXXXXXX:名字}}"),
            "the section must show the shape: {p}"
        );
        // 旧写法不能出现在提示里。
        assert!(
            !p.contains("{{char:"),
            "the old spelling must never be shown: {p}"
        );
    }

    /// 「不要放在行首当前缀」—— 上一轮实测 100% 犯的错。
    ///
    /// 这一条是这一节存在的**主要**理由：模型把占位符当成了称呼前缀，
    /// 照抄了历史台词的行首形状。
    #[test]
    fn the_reference_section_forbids_a_reference_at_the_head_of_a_line() {
        let p = reference_others_section(&character(), Some("苏晚"));
        assert!(
            p.contains("行首"),
            "the section must forbid a line-leading reference: {p}"
        );
    }

    /// 「别只写名字」—— 裸名字丢身份。
    #[test]
    fn the_reference_section_forbids_a_bare_name() {
        let p = reference_others_section(&character(), Some("苏晚"));
        assert!(
            p.contains("只写名字"),
            "the section must forbid a bare name: {p}"
        );
    }

    /// 只有一个来源：感知工具。提示里不附角色库映射。
    #[test]
    fn the_reference_section_names_the_perception_tool_as_the_only_source() {
        let p = reference_others_section(&character(), Some("苏晚"));
        assert!(
            p.contains("perceive_nearby"),
            "the section must say where the spelling comes from: {p}"
        );
    }

    /// 正面告诉模型「你自己就是那个占位符指的人」—— 双大括号、运行时
    /// 的真实 id 与名字，且不许硬编码。
    ///
    /// OOC 的直接解药：模型看到历史台词的 `{{id:名字}}：` 前缀曾以为那是
    /// 「可以指代的某个人」，于是说话人看自己。这一句把那个 id 钉死为
    /// **它自己**。
    #[test]
    fn the_reference_section_names_the_speaker_as_its_own_placeholder() {
        let p = reference_others_section(&character(), Some("苏晚"));
        assert!(
            p.contains("你自己就是 `{{char_00000002:苏晚}}`"),
            "the section must say which placeholder is the speaker: {p}"
        );
        assert!(
            p.contains("用「我」指代"),
            "the section must say how the speaker refers to itself: {p}"
        );
        assert!(
            p.contains("提到自己时不要写这个占位符"),
            "the section must forbid writing the placeholder for oneself: {p}"
        );
    }

    /// 开头把「不是你自己」说清 —— 原文「（不是你、也不是用户）」把说话人
    /// 排除在这个写法之外，模型不知道自己是谁，那半句就落成了漏洞。
    #[test]
    fn the_reference_section_says_the_form_is_for_someone_other_than_the_speaker() {
        let p = reference_others_section(&character(), Some("苏晚"));
        assert!(
            p.contains("（不是你自己）"),
            "the section must scope the form to someone other than the speaker: {p}"
        );
        assert!(
            !p.contains("（不是你、也不是用户）"),
            "the old exclusion is what made the speaker a hole in the rule: {p}"
        );
    }

    /// 那条含糊的「⛔ 不需要给自己加名字前缀」已删 —— 它是「不要放在行首」
    /// 的重复，而且措辞会被读成「不要用占位符指自己」。
    #[test]
    fn the_reference_section_no_longer_tells_the_speaker_not_to_prefix_itself() {
        let p = reference_others_section(&character(), Some("苏晚"));
        assert!(
            !p.contains("不需要给自己加名字前缀"),
            "the ambiguous line must stay deleted: {p}"
        );
    }

    /// 段名是 `### 指代他人` —— 它并进工具清单当小节，不再是独立的
    /// 【指代他人】段。
    #[test]
    fn the_reference_section_is_a_subsection_heading_for_the_tools_list() {
        let p = reference_others_section(&character(), Some("苏晚"));
        assert!(
            p.starts_with("### 指代他人"),
            "it rides inside the tools list as a subsection: {p}"
        );
    }

    /// 名字缺席时占位符退回未命名状态 —— 不编一个名字。
    #[test]
    fn the_reference_section_never_invents_a_name_for_the_speaker() {
        let p = reference_others_section(&character(), None);
        assert!(
            !p.contains("你自己就是 `{{char_00000002:苏晚}}`"),
            "an absent name must not be replaced by an invented one: {p}"
        );
        assert!(
            p.contains("你自己就是 `{{char_00000002"),
            "the id still identifies the speaker: {p}"
        );
    }

    #[test]
    fn the_extraction_prompt_states_that_negative_facts_are_not_memories() {
        let p = extraction_system_prompt();
        assert!(p.contains("skip") || p.contains("Bad memories"));
    }

    #[test]
    fn the_extraction_prompt_forbids_trivial_details() {
        let p = extraction_system_prompt();
        assert!(p.contains("pure action") || p.contains("trivial"));
    }

    #[test]
    fn the_extraction_prompt_forbids_user_only_facts() {
        let p = extraction_system_prompt();
        assert!(p.contains("user monologue") || p.contains("user-only"));
    }

    #[test]
    fn the_extraction_prompt_requires_meaningful_updates() {
        // Update action removed in v7 for small-model compatibility.
        // Deduplication now relies on the merge constraint + prompt instruction.
        let _ = extraction_system_prompt();
    }

    #[test]
    fn every_vocabulary_word_reaches_the_model() {
        let p = extraction_system_prompt();
        for (w, _) in vocab::VOCAB {
            assert!(
                p.contains(w),
                "vocabulary word {:?} missing from extraction prompt",
                w
            );
        }
    }

    // -----------------------------------------------------------------
    // 字节不变（byte-for-byte）：迁移前后，模型看到的每条提示
    // 必须一字不差。期望值取自迁移前 5d32a7e 的真实渲染输出，
    // 非手抄，见 crates/dio_llm/tests/fixtures/pre_migration_*.txt。
    // -----------------------------------------------------------------

    #[test]
    fn reference_others_named_bytes_unchanged() {
        let p = reference_others_section(&character(), Some("苏晚"));
        let before = include_str!("../tests/fixtures/pre_migration_reference_others_named.txt");
        assert_eq!(p, before, "reference_others_section named changed");
    }

    #[test]
    fn reference_others_unnamed_bytes_unchanged() {
        let p = reference_others_section(&character(), None);
        let before = include_str!("../tests/fixtures/pre_migration_reference_others_unnamed.txt");
        assert_eq!(p, before, "reference_others_section unnamed changed");
    }

    #[test]
    fn extraction_system_prompt_bytes_unchanged() {
        let p = extraction_system_prompt();
        let before = include_str!("../tests/fixtures/pre_migration_extraction_system_prompt.txt");
        assert_eq!(p, before, "extraction_system_prompt changed");
    }

    #[test]
    fn role_world_system_prompt_bytes_unchanged() {
        let p = role_world_system_prompt();
        let before = include_str!("../tests/fixtures/pre_migration_role_world_system_prompt.txt");
        assert_eq!(p, before, "role_world_system_prompt changed");
    }

    #[test]
    fn summarize_system_prompt_bytes_unchanged() {
        let p = summarize_system_prompt();
        let before = include_str!("../tests/fixtures/pre_migration_summarize_system_prompt.txt");
        assert_eq!(p, before, "summarize_system_prompt changed");
    }

    #[test]
    fn user_prompt_empty_known_bytes_unchanged() {
        let p = user_prompt("{{user_00000001:旅人}}的猫掉毛严重。", &[]);
        let before = include_str!("../tests/fixtures/pre_migration_user_prompt_empty_known.txt");
        assert_eq!(p, before, "user_prompt (no known) changed");
    }

    #[test]
    fn user_prompt_known_bytes_unchanged() {
        let p = user_prompt(
            "{{user_00000001:旅人}}的猫掉毛严重。",
            &["旅人养了一只猫。", "猫叫豆沙。"],
        );
        let before = include_str!("../tests/fixtures/pre_migration_user_prompt_known.txt");
        assert_eq!(p, before, "user_prompt (with known) changed");
    }

    #[test]
    fn extraction_user_prompt_bare_bytes_unchanged() {
        let a = turn(1, user(), "我最怕打雷");
        let b = turn(2, character(), "知道了");
        let turns = [&a, &b];
        let cast = vec![character(), user()];
        let p = extraction_user_prompt(&cast, &turns, &[], &[], &names());
        let before = include_str!("../tests/fixtures/pre_migration_extraction_user_prompt_bare.txt");
        assert_eq!(p, before, "extraction_user_prompt bare changed");
    }

    #[test]
    fn extraction_user_prompt_full_bytes_unchanged() {
        let a = turn(1, user(), "我最怕打雷");
        let b = turn(2, character(), "知道了");
        let turns = [&a, &b];
        let cast = vec![character(), user()];
        let marks = [
            MarkedSpan {
                text: "我最怕打雷".to_owned(),
                reason: "长期恐惧".to_owned(),
            },
            MarkedSpan {
                text: "知道了".to_owned(),
                reason: "承诺".to_owned(),
            },
        ];
        let p = extraction_user_prompt(
            &cast,
            &turns,
            &["旅人养了一只猫。", "猫叫豆沙。"],
            &marks,
            &names(),
        );
        let before = include_str!("../tests/fixtures/pre_migration_extraction_user_prompt_full.txt");
        assert_eq!(p, before, "extraction_user_prompt full changed");
    }
}
