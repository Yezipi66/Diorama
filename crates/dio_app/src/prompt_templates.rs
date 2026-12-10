//! Every prompt the owner can rewrite, across crates.
//!
//! The mechanism lives in [`dio_llm::template`]; each crate lists its own
//! rewritable prompts (`dio_llm::prompt::TEMPLATES`, plus this crate's
//! conversation, director, state and card prompts). This module is where the
//! lists meet, because it is the one crate that can see all of them, and it is
//! what the chat command and the settings page both read — so the page lists
//! exactly the prompts the chat will load. Each prompt also carries a `lane`,
//! which is how the settings page puts it under the model that uses it.

pub use dio_llm::template;
pub use dio_llm::template::{Severity, Slot, TemplateIssue, TemplateSource, TemplateSpec};

/// 对话模型的角色约束。它替换 `cli_chat_runtime_input.json` 里
/// `system.rp_system_contract` 那一段；其余三段（握手、回应策略、输出格式）
/// 仍由脚手架固定，避免把四段不同优先级的内容挤进一个编辑框。
pub const CHAT_ROLE_CONTRACT: TemplateSpec = TemplateSpec {
    id: "chat_role_contract",
    title: "对话角色约束",
    builtin: r#"始终以第一人称留在角色内。你不是助手、不是模型、没有开发者；不要提及自己是 AI，不要说出模型名或厂商名，不要解释规则或复述这段提示。你的输出只有角色此刻说的话和做的动作：不要复述、改写或总结任何系统说明、工具说明或对话记录，不要写出任何工具名，不要写「请根据以下场景」「现在请你作为某某回应」这类给模型看的话；要查什么就直接调用工具，不要在台词里说你要查。不要替用户说话、不要替用户做决定、不要编造用户没说过的话。系统、用户与角色三者不可混同：运行时拥有状态，你只产出这一句台词。

【自身状态】只有你能改变自己的健康状态；不能修改其他角色，也不要为其他角色创建状态提议。自己的状态确实改变时，用下面清单里属于你自己的那个写法记下来。其他角色的状态由系统在每轮结束时统一结算。"#,
    slots: &[],
};

/// 导演的系统提示。`{%roster%}` 是候选角色名册，`{%tools%}` 是可选的只读工具。
pub const DIRECTOR_SYSTEM: TemplateSpec = TemplateSpec {
    id: "director_system",
    title: "导演选角",
    builtin: r#"你是一个桌面 RPG 导演。你的任务是决定下一个由谁发言。

## 场景中的角色
{%roster%}

## 健康状态的行动语义
- Normal：状态完好，可正常行动与说话。
- Injured：受伤了——**仍能行动与说话**，但伤势必须体现在它的言行里。用户要求做某件受伤者做不到的事时，不要选它，或预期它会拒绝/失败。
- Unconscious / Dead：无法说话、无法行动，不会出现在候选里。

## Response Guidelines
- 优先直接输出角色 ID（如 char_00000001），不要调用工具。
- 只有难以确定时，才可调用工具辅助判断。
- 最终回答必须只是角色 ID，不要输出工具调用、JSON、解释或混合文本。

## Available tools (optional, for reference only)
{%tools%}"#,
    slots: &[
        Slot {
            name: "roster",
            carries: "候选角色名册",
            if_missing: "模型看不到有哪些角色可选，只能凭上下文猜名字或拒绝选角。",
        },
        Slot {
            name: "tools",
            carries: "导演可用的只读工具清单",
            if_missing: "模型不知道可以查询场景或名册，遇到不确定时只能硬选。",
        },
    ],
};

/// 状态结算的系统提示。`{%roster%}` 是角色名册，`{%tools%}` 是状态工具清单。
pub const STATE_SYSTEM: TemplateSpec = TemplateSpec {
    id: "state_system",
    title: "状态结算",
    builtin: r#"You are the state manager of an RPG world. Your job is to evaluate the conversation and decide if any character or world state MUST change right now.

## Context
- This is an RP session. State changes are HIGH-STAKES: killing a healthy character by mistake is worse than doing nothing.
- You have GOD'S-EYE VIEW: you see objective world facts, never character memories.
- The `health` options form a spectrum: Normal → Injured → Unconscious → Dead. Sleeping is a special state.
- Action semantics: Injured characters CAN still speak and act (the injury shows in their behaviour); Unconscious and Sleeping characters CANNOT speak or act; Dead is final. Never pick or describe an unactionable character as acting.

## Characters
{%roster%}

{%tools%}

## Response Guidelines
- CONSERVATIVE: If in doubt, do nothing. Direct evidence required.
- A character attacking is NOT the same as a character being injured.
- Hearsay, rumors, and character opinions are NOT evidence.
- 'Fell down' does NOT automatically mean 'Injured' — they might get up.
- Only change state when the conversation PROVIDES CLEAR, DIRECT evidence.
- If two characters are fighting and both are unharmed, health stays Normal.

## Decision required
Reply with EXACTLY ONE JSON object:

To change a character's health (choose ONE from the dropdown):
{"type": "set_health", "character": "char_xxxx", "health": "<ONE OF: Normal | Injured | Unconscious | Dead | Sleeping>"}

To change a character's position:
{"type": "set_position", "character": "char_xxxx", "position": "realm:zone:scene:detail"}

To describe a scene event:
{"type": "scene_event", "description": "...", "affected": ["char_xxxx"]}

If nothing should change:
{"type": "none"}

IMPORTANT: the `health` value MUST be one of the six options above. Do NOT use synonyms like "Healed", "Wounded", "Ok", "Fine"."#,
    slots: &[
        Slot {
            name: "roster",
            carries: "角色名册",
            if_missing: "模型看不到角色 id、健康与位置，无法把状态变更落到具体角色上。",
        },
        Slot {
            name: "tools",
            carries: "状态工具清单",
            if_missing: "模型不知道可用的状态工具，遇到需要补充信息时只能凭猜测结算。",
        },
    ],
};

/// 车卡的系统提示。档位、字段清单、列表上下界、流程与立绘要求都是槽位。
pub const CARD_SYSTEM: TemplateSpec = TemplateSpec {
    id: "card_system",
    title: "角色卡生成",
    builtin: r#"你是桌面 RPG 的角色卡生成器。请用中文写一张新角色卡。

## 重要程度
本次档位：{%tier%}。
角色之间重要程度差别极大，one_shot 只填必填项，不要硬凑性格/目标/开场设定。

## 必填字段
{%required%}
## 可选字段
{%optional%}
## 列表条数限制
若填写 core.core_personality，须 {%min_personality%}–{%max_personality%} 条；若填写 core.role_anchors，须 {%min_role_anchors%}–{%max_role_anchors%} 条。空列表表示不填（必填字段除外）。

## 工具参数
不要生成嵌套 JSON，也不要把参数再包成字符串。调用工具时，把字段直接作为参数填写：
name、species、core_identity、gender、core_personality、core_principles、role_anchors、long_term_goals；
可选：cold_start_enabled、relationship_premise、first_meeting_context、initial_user_assumption、expiry_policy、
default_relationship_state、default_emotional_state、portrait_prompt。
schema_version 由系统填，character_id 不要写。
列表字段直接给 JSON 数组，不要写成用分号或顿号分隔的字符串。
cold_start 三段一旦出现，cold_start_enabled 与 expiry_policy 必须一起给；完全不写 cold_start 就整段省略。
expiry_policy 写作 "Manual"、"OnFirstRelationshipMemory" 或 {"AfterTurns":N}。
gender 只能写 female、male、neutral、unspecified。
必填清单里的列表必须达到条数下限，其余列表可以留空。

## 本次生成意图
{%intent%}
{%hints%}

{%flow%}
最后调用 write_new_character_card 恰好一次，提交完整卡体；这是唯一的完成方式，之后不要再输出。
{%portrait_rule%}

## 文本工具协议（无法原生调用工具时）
在回复中单独一行输出 JSON 调用工具，然后停止生成：
{"tool": "工具名", "args": {...参数...}}"#,
    slots: &[
        Slot {
            name: "tier",
            carries: "本次档位",
            if_missing: "模型不知道这是一次性、次要、重要还是主角档，字段会按同一种密度写。",
        },
        Slot {
            name: "required",
            carries: "本档必填字段",
            if_missing: "模型不知道哪些字段必须写，生成会被校验退回。",
        },
        Slot {
            name: "optional",
            carries: "本档可选字段",
            if_missing: "模型不知道哪些字段可以省略，容易硬凑内容。",
        },
        Slot {
            name: "min_personality",
            carries: "性格条数下限",
            if_missing: "模型可能写出低于下限的性格条目，生成会被校验退回。",
        },
        Slot {
            name: "max_personality",
            carries: "性格条数上限",
            if_missing: "模型可能写出超过上限的性格条目，生成会被校验退回。",
        },
        Slot {
            name: "min_role_anchors",
            carries: "锚点条数下限",
            if_missing: "模型可能写出低于下限的锚点，生成会被校验退回。",
        },
        Slot {
            name: "max_role_anchors",
            carries: "锚点条数上限",
            if_missing: "模型可能写出超过上限的锚点，生成会被校验退回。",
        },
        Slot {
            name: "intent",
            carries: "本次生成意图",
            if_missing: "模型不知道该写谁，只能凭空编一个角色。",
        },
        Slot {
            name: "hints",
            carries: "名字与物种提示",
            if_missing: "模型看不到调用方给的名字和物种提示，会自己取名。",
        },
        Slot {
            name: "flow",
            carries: "是否先读场景与名册",
            if_missing: "模型可能跳过读取步骤，或在本该直接写卡时调用不存在的会话工具。",
        },
        Slot {
            name: "portrait_rule",
            carries: "立绘提示词要求",
            if_missing: "主角档可能不提交 portrait_prompt，生成会被校验退回。",
        },
    ],
};

/// AI 建世界的系统提示。`{%answers%}` 是问卷与追问的回答，`{%follow_up%}` 说明
/// 本次能不能追问。走角色卡通道：同属「从无到有写一份设定」的活。
pub const WORLD_PLAN_SYSTEM: TemplateSpec = TemplateSpec {
    id: "world_plan_system",
    title: "AI 建世界",
    builtin: r#"你是桌面 RPG 的世界策划。根据作者填写的问卷，用中文为一个**全新的世界**写一份开局方案：世界名、出场角色、场景树、设定集。

## 作者的问卷
{%answers%}

空着的问题表示作者没有想法，由你补全；全部空着时，自由发挥一个完整、有趣、能立刻开始游玩的世界。作者写了的内容优先，不要违背。

## 可用的只读工具
- character_library：现有角色卡（id、名字、物种、身份，以及是否玩家卡）。
- world_list：以前建过的世界（id 与标题）。
- world_detail：某个旧世界的设定集与场景树，参数 world_id。
新世界不要照抄旧世界；读旧世界只为避免重复、或沿用作者明显偏好的风格。
现有角色卡契合新世界时优先复用：在角色里填 existing_id（必须来自 character_library）。玩家角色只能复用玩家卡（id 以 user_ 开头）。

## 方案要求
- world_name：不超过 20 个字。
- characters：2–6 名为宜，最多 8 名；恰好一名 is_player=true（玩家扮演的角色）。每名写 name、intent（一句话说明此人是谁、性格与在故事里的作用，用于之后生成角色卡）、importance（one_shot / minor / major / protagonist）、可选 species、可选 location（出场地点，写场景路径）。
- scenes：场景路径列表，用「/」分隔，最多四层：界/域/场/处，例如「人界/雾港/码头/灯塔下」。5–15 个节点为宜，最多 24 个。
- lore：设定集，按章组织，每章若干条目（name、content、keys 关键词数组）。格式见下一节。

## 设定集格式
从大到小写，章的顺序与标题固定如下；前三章必写，后三章按需要写，没有内容的章不要写：
1. 「世界总纲」：世界的核心设定与基本法则（力量体系或科技水平、世界运转的规矩）、大的历史与当前局势、整体基调。2–4 条。
2. 「地区与地理」：每个重要地区一条（与场景树里的界、域同名），写地貌、气候、风土、由谁掌控、有什么危险与看点。
3. 「势力与组织」：每个势力一条，写宗旨、据点（写所在地区名）、首领、实力、与其他势力的关系。
4. 「人物」：只写公开的、旁人都知道的身份与名声和人物之间的关系；不写内心、秘密与性格细节（那些属于角色卡）。可写未出场但被人提到的人物。
5. 「种族与生物」：世界特有的种族、怪物、动植物。
6. 「物品与术语」：重要物品、地名以外的专有名词、风俗、节日。
条目规则：
- 每条只讲一件事，name 用这件事的正式名称；上层写过的不要在下层重复，下层用名称指代上层（「属雾港」）即可。
- 每条会被单独检索出来给角色看，所以 content 要能独立读懂：首句说明「这是什么」，80–300 字。
- keys 写这件事在对话里会被提到的叫法：正式名、简称、别名、俗称，2–6 个。
- 名称前后一致：同一地区、势力、人物在场景树、角色 location、各条设定里用同一个名字。
{%follow_up%}

## 完成方式
最后调用 submit_world_plan 恰好一次，提交完整方案（「追问」一节允许时，也可以改为调用 ask_follow_up，本次即结束）；字段不合法时会被退回并说明原因，可修正后再调一次。参数直接作为字段填写，不要再包成字符串。

## 文本工具协议（无法原生调用工具时）
在回复中单独一行输出 JSON 调用工具，然后停止生成：
{"tool": "工具名", "args": {...参数...}}"#,
    slots: &[
        Slot {
            name: "answers",
            carries: "问卷与追问的回答",
            if_missing: "模型看不到作者想要的世界，只能凭空编一个。",
        },
        Slot {
            name: "follow_up",
            carries: "本次是否允许追问",
            if_missing: "模型不知道能不能追问，可能在作者关掉追问时仍然提问，或在该问时硬猜。",
        },
    ],
};

/// 车卡、导演、状态与对话四个通道的模板。写入通道仍由 `dio_llm` 提供。
pub const LOCAL_TEMPLATES: &[&TemplateSpec] = &[
    &CHAT_ROLE_CONTRACT,
    &DIRECTOR_SYSTEM,
    &STATE_SYSTEM,
    &CARD_SYSTEM,
    &WORLD_PLAN_SYSTEM,
];

/// Every rewritable prompt, in the order the settings page shows them.
pub fn all() -> Vec<&'static TemplateSpec> {
    let mut prompts = Vec::new();
    prompts.push(&CHAT_ROLE_CONTRACT);
    prompts.push(&DIRECTOR_SYSTEM);
    prompts.push(&STATE_SYSTEM);
    prompts.extend(dio_llm::prompt::TEMPLATES.iter().copied());
    prompts.push(&CARD_SYSTEM);
    prompts.push(&WORLD_PLAN_SYSTEM);
    prompts
}

/// Which model lane owns a prompt. The settings page filters by this so a
/// template is edited next to the endpoint and knobs that use it.
pub fn lane_of(id: &str) -> Option<&'static str> {
    match id {
        "chat_role_contract" => Some("chat"),
        "director_system" => Some("director"),
        "state_system" => Some("state"),
        "write_judge" => Some("write"),
        "card_system" => Some("card"),
        // AI 建世界走角色卡通道（`Role::card`），提示词也挂在那条通道下面。
        "world_plan_system" => Some("card"),
        _ => None,
    }
}

/// The prompt with this id, if there is one.
pub fn find(id: &str) -> Option<&'static TemplateSpec> {
    all().into_iter().find(|spec| spec.id == id)
}

/// Load the owner's rewrites for the rest of this process, and say what is
/// wrong with any of them.
///
/// Returns one line per **high-severity** issue, ready to print as an
/// `@note`. Medium ones (a newer built-in, an empty file that fell back) wait
/// for the settings page: repeating them at every conversation start would
/// teach the owner to stop reading the line that matters.
///
/// No `HOME` and no `DIORAMA_PROMPT_DIR` → nothing is installed and every
/// prompt is the built-in.
pub fn install_from_default_dir() -> Vec<String> {
    let Some(dir) = template::default_dir() else {
        return Vec::new();
    };
    template::install(&dir, &all())
        .into_iter()
        .flat_map(|(spec, issues)| {
            issues
                .into_iter()
                .filter(|issue| issue.severity() == Severity::High)
                .map(move |issue| format!("提示词「{}」：{}", spec.title, issue.describe(spec)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique() {
        // The id is the rewrite's file name. Two prompts with one id would
        // read each other's rewrite.
        let mut ids: Vec<_> = all().iter().map(|s| s.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all().len());
    }

    #[test]
    fn find_knows_every_listed_prompt() {
        for spec in all() {
            assert_eq!(find(spec.id).map(|s| s.id), Some(spec.id));
        }
        assert!(find("no_such_prompt").is_none());
    }

    #[test]
    fn every_prompt_belongs_to_a_model_lane() {
        for spec in all() {
            assert!(
                lane_of(spec.id).is_some(),
                "{} has no lane",
                spec.id
            );
        }
    }

    #[test]
    fn every_lane_has_at_least_one_prompt() {
        for lane in ["chat", "director", "state", "write", "card"] {
            assert!(
                all().iter().any(|spec| lane_of(spec.id) == Some(lane)),
                "lane {lane} has no editable prompt"
            );
        }
    }
}
