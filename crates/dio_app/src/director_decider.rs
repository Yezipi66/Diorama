//! 导演的决策模型接口（2026-12-13）。
//!
//! 决策模型（Perplexity Decider、Jev 一类）不写文字、不调工具：给它一段
//! `state` 和若干道固定格式的题，它回每道题的概率。导演用它答三件事：
//!
//! 1. **点名**：玩家这句点名了谁。先按名字在原话里筛出候选，只对出现名字的
//!    角色各问一道是非题，避免一百人在场就发一百道题；没有名字出现、话里却有
//!    「你」时，再用一道单选题问「你」指谁（选项含「无」）。被点名的人按名字在
//!    原话里出现的先后排队，导演在本回合先让他们开口。
//! 2. **下一位发言者**：一道单选题。第一名的概率至少是第二名的
//!    [`DeciderTuning::decide_ratio`] 倍才直接采纳；否则在「概率不低于第一名 /
//!    倍数」的几个人里挑本会话发言最少的。用第二名作比较对象而不是平均值：两人
//!    在场时平均值是 50%，「两倍于平均」永远达不到（所有者 2026-12-13 指出）。
//! 3. **是否需要新角色**：一道是非题，门槛 [`DeciderTuning::new_char_threshold`]，
//!    提过一次或提案被拒之后冷却 [`DeciderTuning::new_char_cooldown`] 个用户回合。
//!    决策模型写不出「来的是什么人」，所以登记草稿时把玩家这句和最近对话原样
//!    交给角色卡通道，由车卡模型去写。
//!
//! 题面都是可改写的提示词（`director_decide_*`），在设置「高级」页导演一栏。

use std::sync::Mutex;

use dio_core::card_gen::Importance;
use dio_core::character_card::CharacterCard;
use dio_core::session::position::HealthStatus;
use dio_core::session::CharacterId;
use serde_json::{json, Map, Value};

use crate::director_cast::{CastVerdict, CastWriter};
use crate::director_llm::{CardGenSubmitter, DirectorError, DirectorLlm};
use crate::prompt_templates::{
    template, DIRECTOR_DECIDE_ADDRESSEE, DIRECTOR_DECIDE_IMPORTANCE,
    DIRECTOR_DECIDE_IMPORTANCE_OPTIONS, DIRECTOR_DECIDE_NAMED, DIRECTOR_DECIDE_NEW_CHAR,
    DIRECTOR_DECIDE_NEXT,
};

/// 一个候选：`(id, card, health, 本会话已发言次数)`，与 [`DirectorLlm`] 同形。
pub type Candidate = (CharacterId, CharacterCard, HealthStatus, u32);

/// 「无」选项的码。角色 ID 一律以 `char_` / `user_` 开头，撞不上它。
const NOBODY: &str = "none";

/// 决策接口：一份 `state` 加一组题，返回 `answers` 对象（题名 → 答案）。
pub trait DecisionBackend: Send + Sync {
    /// 发一次请求。`Err` 是可读的失败原因（传输、HTTP 状态、响应形状）。
    fn ask(&self, state: &str, questions: &Value) -> Result<Map<String, Value>, String>;
}

/// 四个旋钮，来自设置的导演页「高级」。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeciderTuning {
    /// 第一名对第二名的倍数门槛（≥ 1）。
    pub decide_ratio: f64,
    /// 点名判定的概率门槛。
    pub named_threshold: f64,
    /// 新角色判定的概率门槛。
    pub new_char_threshold: f64,
    /// 两次新角色判定之间至少隔的用户回合数。
    pub new_char_cooldown: u32,
}

impl DeciderTuning {
    /// 从设置读出。
    pub fn from_settings(settings: &crate::config::Settings) -> Self {
        DeciderTuning {
            decide_ratio: settings.director_decide_ratio,
            named_threshold: settings.director_named_threshold,
            new_char_threshold: settings.director_new_char_threshold,
            new_char_cooldown: settings.director_new_char_cooldown,
        }
    }
}

impl Default for DeciderTuning {
    fn default() -> Self {
        DeciderTuning {
            decide_ratio: crate::config::DEFAULT_DIRECTOR_DECIDE_RATIO,
            named_threshold: crate::config::DEFAULT_DIRECTOR_NAMED_THRESHOLD,
            new_char_threshold: crate::config::DEFAULT_DIRECTOR_NEW_CHAR_THRESHOLD,
            new_char_cooldown: crate::config::DEFAULT_DIRECTOR_NEW_CHAR_COOLDOWN,
        }
    }
}

/// 用决策模型做导演。
pub struct DeciderDirector<B: DecisionBackend> {
    backend: B,
    tuning: DeciderTuning,
    /// 还要等几个用户回合才能再问「是否需要新角色」。0 = 可以问。
    cooldown: Mutex<u32>,
    /// 在场、听得见、但此刻开不了口的人（昏迷、昏睡等）。只进名册当背景，
    /// 不进候选：「包不同醒了没有」要靠它知道包不同是谁、谁跟他最近。
    bystanders: Mutex<Vec<Candidate>>,
    /// 本世界已有、此刻不在场的人：只给选角层核对「来者是不是旧识」，
    /// 不进决策模型的名册。
    offstage: Mutex<Vec<(CharacterId, CharacterCard)>>,
    /// 设定集 + 当前场景，只给选角层：来者要贴合这个世界的题材。
    world: Mutex<String>,
    /// 选角层（角色卡那一路）。没有时退回旧路：最近原话直接当意图。
    cast: Option<Box<dyn CastWriter>>,
    /// 本回合已按顺序说过话的人。非空 = 导演掌握话筒且有人接过话，下一位
    /// 可以是「玩家」（交回话筒）。
    turn_order: Mutex<Vec<(CharacterId, String)>>,
}

impl<B: DecisionBackend> DeciderDirector<B> {
    /// 新建；冷却从 0 开始（会话第一回合就可以判断）。
    pub fn new(backend: B, tuning: DeciderTuning) -> Self {
        DeciderDirector {
            backend,
            tuning,
            cooldown: Mutex::new(0),
            bystanders: Mutex::new(Vec::new()),
            offstage: Mutex::new(Vec::new()),
            world: Mutex::new(String::new()),
            cast: None,
            turn_order: Mutex::new(Vec::new()),
        }
    }

    /// 接上选角层。
    #[must_use]
    pub fn with_cast_writer(mut self, cast: Box<dyn CastWriter>) -> Self {
        self.cast = Some(cast);
        self
    }

    fn reset_cooldown(&self) {
        *self.cooldown.lock().unwrap_or_else(|e| e.into_inner()) = self.tuning.new_char_cooldown;
    }

    fn state(&self, candidates: &[Candidate], recent_turns: &[String], user_input: &str) -> String {
        let bystanders = self
            .bystanders
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let bystanders: Vec<Candidate> = bystanders
            .into_iter()
            .filter(|(id, ..)| !candidates.iter().any(|(cid, ..)| cid == id))
            .collect();
        let mut state = render_state(candidates, &bystanders, recent_turns, user_input);
        let order = self
            .turn_order
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if !order.is_empty() {
            let names: Vec<String> = order.iter().map(|(_, name)| name.clone()).collect();
            state.push_str(&format!(
                "\n本回合已发言（按顺序）：{}\n",
                names.join(" → ")
            ));
        }
        state
    }

    fn cooled_down(&self) -> bool {
        *self.cooldown.lock().unwrap_or_else(|e| e.into_inner()) == 0
    }

    fn choose(
        &self,
        candidates: &[Candidate],
        recent_turns: &[String],
        user_input: &str,
        card_gen: Option<CardGenSubmitter<'_>>,
        allow_new_char: bool,
    ) -> Result<CharacterId, DirectorError> {
        if candidates.is_empty() {
            return Err(DirectorError::NoCandidates);
        }
        let state = self.state(candidates, recent_turns, user_input);
        let ask_new = allow_new_char && card_gen.is_some() && self.cooled_down();

        let can_yield = !self
            .turn_order
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty();
        let mut questions = Map::new();
        if candidates.len() > 1 || can_yield {
            questions.insert(
                "next_speaker".into(),
                next_speaker_question(candidates, can_yield),
            );
        }
        if ask_new {
            questions.insert(
                "need_new_character".into(),
                json!({"type": "noul", "instructions": template::render(&DIRECTOR_DECIDE_NEW_CHAR, &[])}),
            );
        }

        let answers = if questions.is_empty() {
            Map::new()
        } else {
            self.backend
                .ask(&state, &Value::Object(questions))
                .map_err(DirectorError::LlmFailed)?
        };

        if ask_new {
            let p = noul_of(&answers, "need_new_character");
            if p.is_some_and(|p| p >= self.tuning.new_char_threshold) {
                // 提过就进冷却，不论草稿登记成没成：一次失败的登记不该让下一回合
                // 立刻再问一遍。
                self.reset_cooldown();
                if let Some(submitter) = card_gen {
                    if let Some(draft) = self.cast_draft(&state, recent_turns, user_input) {
                        if let Ok(_id) = crate::card_gen_tool::stage_with_hints(
                            submitter.cards_dir,
                            submitter.session,
                            draft.intent,
                            draft.importance,
                            crate::card_gen::ProposalCaller::Director,
                            submitter.position,
                            draft.name_hint,
                            draft.species_hint,
                        ) {
                            *submitter.available = false;
                        }
                    }
                }
            }
        }

        if candidates.len() == 1 && !can_yield {
            return Ok(candidates[0].0.clone());
        }
        let probabilities = choice_probabilities(&answers, "next_speaker")
            .ok_or_else(|| DirectorError::InvalidResponse("next_speaker 没有给出概率".into()))?;
        if can_yield && player_leads(&probabilities) {
            return Err(DirectorError::PlayerTurn);
        }
        Ok(pick_next(
            candidates,
            &probabilities,
            self.tuning.decide_ratio,
        ))
    }

    /// 判定要新人之后：选角层写清来者是谁；选角层认出旧识或否决时不建草稿。
    /// 选角层没接或调用失败，退回旧路（最近原话当意图、决策模型判分量）。
    fn cast_draft(
        &self,
        state: &str,
        recent_turns: &[String],
        user_input: &str,
    ) -> Option<crate::director_cast::CastBrief> {
        if let Some(cast) = &self.cast {
            let offstage = self
                .offstage
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let world = self.world.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let context = format!(
                "{}{}{}",
                world,
                state,
                crate::director_cast::render_offstage(&offstage)
            );
            match cast.brief(&context) {
                Ok(CastVerdict::New(brief)) => return Some(brief),
                Ok(CastVerdict::Existing(_)) | Ok(CastVerdict::NotNeeded) => return None,
                Err(_) => {}
            }
        }
        Some(crate::director_cast::CastBrief {
            intent: synthesize_intent(recent_turns, user_input),
            name_hint: None,
            species_hint: None,
            importance: self.ask_importance(state).unwrap_or(Importance::Minor),
        })
    }

    fn ask_importance(&self, state: &str) -> Option<Importance> {
        let question = json!({
            "importance": {
                "type": "choice",
                "instructions": template::render(&DIRECTOR_DECIDE_IMPORTANCE, &[]),
                "criteria": importance_criteria(),
            }
        });
        let answers = self.backend.ask(state, &question).ok()?;
        let raw = answers.get("importance")?.get("choice")?.as_str()?;
        serde_json::from_value(Value::String(raw.to_owned())).ok()
    }
}

impl<B: DecisionBackend> DirectorLlm for DeciderDirector<B> {
    fn decide(
        &self,
        candidates: &[Candidate],
        recent_turns: &[String],
        user_input: &str,
        card_gen: Option<CardGenSubmitter<'_>>,
    ) -> Result<CharacterId, DirectorError> {
        self.choose(candidates, recent_turns, user_input, card_gen, true)
    }

    fn decide_after_rejection(
        &self,
        candidates: &[Candidate],
        recent_turns: &[String],
        user_input: &str,
        _card_gen: Option<CardGenSubmitter<'_>>,
    ) -> Result<CharacterId, DirectorError> {
        // 被拒同样进冷却：刚否掉的人，下一回合又提一遍只会让玩家再拒一次。
        self.reset_cooldown();
        self.choose(candidates, recent_turns, user_input, None, false)
    }

    fn set_bystanders(&self, bystanders: &[Candidate]) {
        *self.bystanders.lock().unwrap_or_else(|e| e.into_inner()) = bystanders.to_vec();
    }

    fn set_offstage(&self, offstage: &[(CharacterId, CharacterCard)]) {
        *self.offstage.lock().unwrap_or_else(|e| e.into_inner()) = offstage.to_vec();
    }

    fn set_world(&self, world: &str) {
        *self.world.lock().unwrap_or_else(|e| e.into_inner()) = world.to_owned();
    }

    fn set_turn_order(&self, order: &[(CharacterId, String)], owns_turn: bool) {
        *self.turn_order.lock().unwrap_or_else(|e| e.into_inner()) = if owns_turn {
            order.to_vec()
        } else {
            Vec::new()
        };
    }

    fn begin_turn(&self) {
        let mut left = self.cooldown.lock().unwrap_or_else(|e| e.into_inner());
        *left = left.saturating_sub(1);
    }

    fn addressed(
        &self,
        candidates: &[Candidate],
        recent_turns: &[String],
        user_input: &str,
    ) -> Vec<CharacterId> {
        if candidates.len() < 2 || user_input.trim().is_empty() {
            return Vec::new();
        }
        let state = self.state(candidates, recent_turns, user_input);
        let mentioned = names_in_order(candidates, user_input);
        if !mentioned.is_empty() {
            let mut questions = Map::new();
            for (index, id) in mentioned.iter().enumerate() {
                let name = name_of(candidates, id);
                questions.insert(
                    format!("named_{index}"),
                    json!({"type": "noul", "instructions": template::render(&DIRECTOR_DECIDE_NAMED, &[("name", name.as_str())])}),
                );
            }
            let Ok(answers) = self.backend.ask(&state, &Value::Object(questions)) else {
                return Vec::new();
            };
            return mentioned
                .into_iter()
                .enumerate()
                .filter(|(index, _)| {
                    noul_of(&answers, &format!("named_{index}"))
                        .is_some_and(|p| p >= self.tuning.named_threshold)
                })
                .map(|(_, id)| id)
                .collect();
        }
        // 没有名字出现：只有话里用「你」称呼人时才值得问一句。
        if !(user_input.contains('你') || user_input.contains('您')) {
            return Vec::new();
        }
        let mut criteria = Map::new();
        for (id, card, _, _) in candidates {
            criteria.insert(
                id.as_str().to_owned(),
                Value::String(card.core.name.clone()),
            );
        }
        criteria.insert(NOBODY.into(), Value::String("泛指众人，或无法确定".into()));
        let question = json!({
            "addressee": {
                "type": "choice",
                "instructions": template::render(&DIRECTOR_DECIDE_ADDRESSEE, &[]),
                "criteria": criteria,
            }
        });
        let Ok(answers) = self.backend.ask(&state, &question) else {
            return Vec::new();
        };
        let Some(probabilities) = choice_probabilities(&answers, "addressee") else {
            return Vec::new();
        };
        let best = probabilities
            .iter()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|(code, p)| code != NOBODY && *p >= self.tuning.named_threshold);
        best.and_then(|(code, _)| candidates.iter().find(|(id, ..)| id.as_str() == code))
            .map(|(id, ..)| vec![id.clone()])
            .unwrap_or_default()
    }
}

/// 交给决策模型的 `state`：名册、最近对话、玩家这句。与对话模型导演看到的是
/// 同一份公开事实（名字、健康、发言次数），不含任何角色卡内容。
fn render_state(
    candidates: &[Candidate],
    bystanders: &[Candidate],
    recent_turns: &[String],
    user_input: &str,
) -> String {
    let mut state = String::from("## 在场角色\n");
    let rows = candidates
        .iter()
        .map(|c| (c, false))
        .chain(bystanders.iter().map(|c| (c, true)));
    for ((id, card, health, replies), silent) in rows {
        //  公开身份与称呼是旁人都知道的事，决策模型靠它认出「测试」「方丈」
        //  「魏卿」指的是谁。卡的其余内容仍然不进来。
        let mut known = String::new();
        let title = card.core.public_title.trim();
        if !title.is_empty() {
            known.push_str(title);
            known.push('；');
        }
        let aliases: Vec<&str> = card
            .core
            .aliases
            .iter()
            .map(|a| a.trim())
            .filter(|a| !a.is_empty())
            .collect();
        if !aliases.is_empty() {
            known.push_str("称呼：");
            known.push_str(&aliases.join("、"));
            known.push('；');
        }
        let silent = if silent { "，无法接话" } else { "" };
        state.push_str(&format!(
            "- {} {}（{}健康：{}{}，本会话已发言 {} 次）\n",
            id.as_str(),
            card.core.name,
            known,
            health,
            silent,
            replies
        ));
    }
    if !recent_turns.is_empty() {
        state.push_str("## 最近对话（从旧到新）\n");
        let skip = recent_turns.len().saturating_sub(5);
        for turn in &recent_turns[skip..] {
            state.push_str(turn);
            state.push('\n');
        }
    }
    state.push_str("## 玩家这句\n");
    state.push_str(user_input.trim());
    state.push('\n');
    state
}

/// 「交回玩家」这个选项在单选题里的码。
pub const PLAYER_CHOICE: &str = "player";

fn next_speaker_question(candidates: &[Candidate], can_yield: bool) -> Value {
    let mut criteria = Map::new();
    for (id, card, _, _) in candidates {
        criteria.insert(
            id.as_str().to_owned(),
            Value::String(card.core.name.clone()),
        );
    }
    if can_yield {
        criteria.insert(
            PLAYER_CHOICE.to_owned(),
            Value::String("玩家（这句话已经回应够了，或接下来该玩家开口）".into()),
        );
    }
    json!({
        "type": "choice",
        "instructions": template::render(&DIRECTOR_DECIDE_NEXT, &[]),
        "criteria": criteria,
    })
}

/// 「玩家」一项概率最高（并列也算）：交回话筒。
fn player_leads(probabilities: &[(String, f64)]) -> bool {
    let player = probabilities
        .iter()
        .find(|(c, _)| c == PLAYER_CHOICE)
        .map(|(_, p)| *p)
        .unwrap_or(0.0);
    player > 0.0
        && probabilities
            .iter()
            .all(|(c, p)| c == PLAYER_CHOICE || *p <= player + 1e-9)
}

/// 是非题的「是」概率。`refusal` 或缺字段 = 没答。
fn noul_of(answers: &Map<String, Value>, name: &str) -> Option<f64> {
    let answer = answers.get(name)?;
    if answer.get("refusal").is_some_and(|r| !r.is_null()) {
        return None;
    }
    answer.get("noul")?.as_f64()
}

/// 单选题每个选项的概率。
fn choice_probabilities(answers: &Map<String, Value>, name: &str) -> Option<Vec<(String, f64)>> {
    let answer = answers.get(name)?;
    if answer.get("refusal").is_some_and(|r| !r.is_null()) {
        return None;
    }
    let probabilities = answer.get("probabilities")?.as_object()?;
    let list: Vec<(String, f64)> = probabilities
        .iter()
        .filter_map(|(code, p)| Some((code.clone(), p.as_f64()?)))
        .collect();
    (!list.is_empty()).then_some(list)
}

/// 按倍数规则选人。
///
/// 第一名 ≥ 第二名 × `ratio` 时直接采纳；否则「概率 ≥ 第一名 / ratio」的人
/// 构成一个近似平局的集合，在里面挑本会话发言最少的（同票取概率高者）。
/// 模型给的码不在候选里时忽略；全都对不上时取发言最少的候选。
pub fn pick_next(
    candidates: &[Candidate],
    probabilities: &[(String, f64)],
    ratio: f64,
) -> CharacterId {
    let mut ranked: Vec<(&Candidate, f64)> = candidates
        .iter()
        .map(|c| {
            let p = probabilities
                .iter()
                .find(|(code, _)| code == c.0.as_str())
                .map(|(_, p)| *p)
                .unwrap_or(0.0);
            (c, p)
        })
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    let ratio = if ratio.is_finite() && ratio >= 1.0 {
        ratio
    } else {
        1.0
    };
    let top = ranked[0].1;
    if top <= 0.0 {
        return candidates
            .iter()
            .min_by_key(|c| c.3)
            .map(|c| c.0.clone())
            .unwrap_or_else(|| candidates[0].0.clone());
    }
    let second = ranked.get(1).map(|r| r.1).unwrap_or(0.0);
    //  1e-9：0.6 对 0.4 × 1.5 在浮点里差一丝，不该因此判成平局。
    if top + 1e-9 >= second * ratio {
        return ranked[0].0 .0.clone();
    }
    ranked
        .iter()
        .filter(|(_, p)| *p + 1e-9 >= top / ratio)
        .min_by(|a, b| a.0 .3.cmp(&b.0 .3).then(b.1.total_cmp(&a.1)))
        .map(|(c, _)| c.0.clone())
        .unwrap_or_else(|| ranked[0].0 .0.clone())
}

/// 在玩家原话里出现名字或称呼的候选，按第一次出现的位置排序。长的先认：
/// 「小二」与「小二哥」同在时，「小二哥」那一段不再算给「小二」；
/// 名字与称呼一视同仁，「李四」不会吃掉「李四海」的那一段。
pub fn names_in_order(candidates: &[Candidate], user_input: &str) -> Vec<CharacterId> {
    let mut terms: Vec<(&str, &CharacterId)> = Vec::new();
    for candidate in candidates {
        let name = candidate.1.core.name.trim();
        if !name.is_empty() {
            terms.push((name, &candidate.0));
        }
        for alias in &candidate.1.core.aliases {
            let alias = alias.trim();
            if !alias.is_empty() {
                terms.push((alias, &candidate.0));
            }
        }
    }
    terms.sort_by_key(|(term, _)| std::cmp::Reverse(term.chars().count()));
    let mut taken: Vec<(usize, usize)> = Vec::new();
    let mut first: Vec<(usize, CharacterId)> = Vec::new();
    for (term, id) in terms {
        for (start, _) in user_input.match_indices(term) {
            let end = start + term.len();
            if taken.iter().any(|(s, e)| start < *e && *s < end) {
                continue;
            }
            taken.push((start, end));
            match first.iter_mut().find(|(_, seen)| seen == id) {
                Some(slot) => slot.0 = slot.0.min(start),
                None => first.push((start, id.clone())),
            }
        }
    }
    first.sort_by_key(|(position, _)| *position);
    first.into_iter().map(|(_, id)| id).collect()
}

fn name_of(candidates: &[Candidate], id: &CharacterId) -> String {
    candidates
        .iter()
        .find(|c| &c.0 == id)
        .map(|c| c.1.core.name.clone())
        .unwrap_or_else(|| id.as_str().to_owned())
}

/// 「新角色分量」各档说明，读自可改写的模板；改坏了（一档都读不出）就用内置的。
fn importance_criteria() -> Map<String, Value> {
    let parse = |text: &str| {
        let mut out = Map::new();
        for line in text.lines() {
            let Some((key, desc)) = line.split_once('：').or_else(|| line.split_once(':')) else {
                continue;
            };
            let key = key.trim();
            if matches!(key, "one_shot" | "minor" | "major" | "protagonist")
                && !desc.trim().is_empty()
            {
                out.insert(key.to_owned(), Value::String(desc.trim().to_owned()));
            }
        }
        out
    };
    let rendered = parse(&template::render(&DIRECTOR_DECIDE_IMPORTANCE_OPTIONS, &[]));
    if rendered.is_empty() {
        parse(DIRECTOR_DECIDE_IMPORTANCE_OPTIONS.builtin)
    } else {
        rendered
    }
}

/// 决策模型写不出新角色的设想，这里把上下文原样交给车卡模型。
fn synthesize_intent(recent_turns: &[String], user_input: &str) -> String {
    let mut intent = String::from(
        "导演判断眼下情节需要一位在场名单之外的人物登场。按下面的情境推断来者是谁、为何此时出现。\n",
    );
    if !recent_turns.is_empty() {
        intent.push_str("最近对话：\n");
        let skip = recent_turns.len().saturating_sub(5);
        for turn in &recent_turns[skip..] {
            intent.push_str(turn);
            intent.push('\n');
        }
    }
    intent.push_str("玩家刚说：");
    intent.push_str(user_input.trim());
    intent
}

/// 决策接口的地址。
///
/// - 已经以 `/decisions` 结尾：原样使用。
/// - OpenRouter（对话接口填的是 `…/api/v1`）：决策接口在 `/api/v1/decisions`
///   （2026-12 起的正式路由；旧的 `/api/alpha/decisions` 仍在但已被取代）。
/// - 其他（Perplexity `https://api.perplexity.ai/v1` 等）：`{base}/decisions`。
pub fn decisions_url(base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    if base.ends_with("/decisions") {
        return base.to_owned();
    }
    if let Some(root) = base
        .find("openrouter.ai")
        .map(|i| &base[..i + "openrouter.ai".len()])
    {
        return format!("{root}/api/v1/decisions");
    }
    format!("{base}/decisions")
}

/// 走 HTTP 的决策接口。
#[cfg(feature = "llm-http")]
pub struct HttpDecisionBackend {
    client: reqwest::blocking::Client,
    url: String,
    model: String,
    auth: Option<reqwest::header::HeaderValue>,
}

#[cfg(feature = "llm-http")]
impl HttpDecisionBackend {
    /// `base_url` 是导演端点（见 [`decisions_url`]），`key` 是导演的密钥。
    pub fn new(
        base_url: &str,
        model: &str,
        key: Option<&dio_llm::hub::SecretKey>,
        timeout: std::time::Duration,
    ) -> Result<Self, String> {
        let client = reqwest::blocking::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(HttpDecisionBackend {
            client,
            url: decisions_url(base_url),
            model: model.to_owned(),
            auth: key.and_then(dio_llm::hub::SecretKey::bearer_header),
        })
    }
}

#[cfg(feature = "llm-http")]
impl DecisionBackend for HttpDecisionBackend {
    fn ask(&self, state: &str, questions: &Value) -> Result<Map<String, Value>, String> {
        // 只发三个顶层字段：Perplexity 对未知顶层字段回 400。
        let body = json!({"model": self.model, "state": state, "questions": questions});
        let mut request = self.client.post(&self.url).json(&body);
        if let Some(auth) = &self.auth {
            request = request.header(reqwest::header::AUTHORIZATION, auth.clone());
        }
        let response = request
            .send()
            .map_err(|e| format!("决策接口请求失败：{e}"))?;
        let status = response.status();
        let text = response
            .text()
            .map_err(|e| format!("决策接口响应读取失败：{e}"))?;
        if !status.is_success() {
            let snippet: String = text.chars().take(300).collect();
            return Err(format!("决策接口 HTTP {}：{snippet}", status.as_u16()));
        }
        let value: Value =
            serde_json::from_str(&text).map_err(|e| format!("决策接口响应不是 JSON：{e}"))?;
        value
            .get("answers")
            .and_then(Value::as_object)
            .cloned()
            .ok_or_else(|| "决策接口响应缺少 answers".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn card(name: &str) -> CharacterCard {
        CharacterCard {
            schema_version: "v1".into(),
            character_id: CharacterId::new("char_00000001"),
            core: dio_core::character_card::CharacterCore {
                name: name.into(),
                species: "human".into(),
                core_identity: String::new(),
                core_personality: vec![],
                core_principles: vec![],
                role_anchors: vec![],
                long_term_goals: vec![],
                gender: dio_core::character_card::Gender::Unspecified,
                public_title: String::new(),
                aliases: Vec::new(),
            },
            cold_start: None,
            adaptive_interface: Default::default(),
            extensions: Default::default(),
        }
    }

    fn cand(n: u32, name: &str, replies: u32) -> Candidate {
        (
            CharacterId::new(format!("char_{n:08}")),
            card(name),
            HealthStatus::Normal,
            replies,
        )
    }

    fn probs(pairs: &[(u32, f64)]) -> Vec<(String, f64)> {
        pairs
            .iter()
            .map(|(n, p)| (format!("char_{n:08}"), *p))
            .collect()
    }

    #[test]
    fn two_people_are_not_forced_to_alternate() {
        // 2 人时 0.6 对 0.4 = 1.5 倍，直接采纳第一名（哪怕它说得更多）。
        let c = vec![cand(1, "药师", 9), cand(2, "渔翁", 0)];
        assert_eq!(
            pick_next(&c, &probs(&[(1, 0.6), (2, 0.4)]), 1.5).as_str(),
            "char_00000001"
        );
    }

    #[test]
    fn a_near_tie_goes_to_whoever_spoke_least() {
        let c = vec![cand(1, "药师", 9), cand(2, "渔翁", 2), cand(3, "小二", 0)];
        // 0.45 / 0.40 < 1.5：前两名平局；小二 0.15 < 0.45/1.5 = 0.3，不入局。
        let p = probs(&[(1, 0.45), (2, 0.40), (3, 0.15)]);
        assert_eq!(pick_next(&c, &p, 1.5).as_str(), "char_00000002");
    }

    #[test]
    fn a_hundred_people_with_a_clear_leader() {
        let c: Vec<Candidate> = (1..=100).map(|n| cand(n, &format!("人{n}"), 0)).collect();
        let mut p: Vec<(String, f64)> = (1..=100)
            .map(|n| (format!("char_{n:08}"), 0.0095))
            .collect();
        p[41].1 = 0.05;
        assert_eq!(pick_next(&c, &p, 1.5).as_str(), "char_00000042");
    }

    #[test]
    fn longer_names_win_and_order_follows_the_text() {
        let c = vec![cand(1, "小二", 0), cand(2, "小二哥", 0), cand(3, "药师", 0)];
        let got = names_in_order(&c, "药师，小二哥呢？");
        assert_eq!(
            got.iter().map(|id| id.as_str()).collect::<Vec<_>>(),
            ["char_00000003", "char_00000002"]
        );
    }

    fn with_profile(mut c: Candidate, title: &str, aliases: &[&str]) -> Candidate {
        c.1.core.public_title = title.into();
        c.1.core.aliases = aliases.iter().map(|a| (*a).to_owned()).collect();
        c
    }

    #[test]
    fn aliases_count_as_names_and_keep_text_order() {
        let c = vec![
            with_profile(cand(1, "魏征", 0), "御史大夫", &["魏卿"]),
            with_profile(cand(2, "钱多多", 0), "盐商", &["钱老板"]),
            cand(3, "李四", 0),
            with_profile(cand(4, "李四海", 0), "", &["李公子"]),
        ];
        let got = names_in_order(&c, "钱老板，魏卿刚才说的李四海你认得吗？李四也在。");
        assert_eq!(
            got.iter().map(|id| id.as_str()).collect::<Vec<_>>(),
            [
                "char_00000002",
                "char_00000001",
                "char_00000004",
                "char_00000003"
            ]
        );
    }

    // 所有者 2026-12-26：有人接过话之后，「玩家」也是下一位的一个选项。
    #[test]
    fn player_option_appears_only_after_someone_has_spoken() {
        let c = vec![cand(1, "小周", 3), cand(2, "老王", 1)];
        let without = next_speaker_question(&c, false);
        assert!(without["criteria"].get(PLAYER_CHOICE).is_none());
        let with = next_speaker_question(&c, true);
        assert!(with["criteria"].get(PLAYER_CHOICE).is_some());
    }

    #[test]
    fn player_leads_only_when_its_probability_is_the_highest() {
        let p = |v: &[(&str, f64)]| {
            v.iter()
                .map(|(c, x)| (c.to_string(), *x))
                .collect::<Vec<_>>()
        };
        assert!(player_leads(&p(&[("player", 0.6), ("char_00000001", 0.4)])));
        assert!(player_leads(&p(&[("player", 0.5), ("char_00000001", 0.5)])));
        assert!(!player_leads(&p(&[
            ("player", 0.3),
            ("char_00000001", 0.7)
        ])));
        assert!(!player_leads(&p(&[("char_00000001", 1.0)])));
    }

    #[test]
    fn state_carries_public_title_and_aliases_only() {
        let mut c = with_profile(cand(1, "小周", 3), "测试工程师", &["周工"]);
        c.1.core.core_identity = "其实是竞争对手派来的卧底".into();
        let state = render_state(&[c], &[], &[], "测试呢？");
        assert!(
            state.contains("- char_00000001 小周（测试工程师；称呼：周工；健康："),
            "{state}"
        );
        assert!(!state.contains("卧底"), "{state}");
    }

    #[test]
    fn bystanders_are_listed_as_unable_to_answer() {
        let mut down = with_profile(cand(2, "包不同", 4), "慕容家臣", &["包三哥"]);
        down.2 = HealthStatus::Unconscious;
        let state = render_state(&[cand(1, "风波恶", 1)], &[down], &[], "包不同醒了没有？");
        assert!(
            state.contains("包不同（慕容家臣；称呼：包三哥；健康："),
            "{state}"
        );
        assert!(state.contains("，无法接话，本会话已发言 4 次"), "{state}");
        assert!(!state.contains("风波恶（健康：正常，无法接话"), "{state}");
    }

    #[test]
    fn openrouter_and_perplexity_urls() {
        assert_eq!(
            decisions_url("https://openrouter.ai/api/v1"),
            "https://openrouter.ai/api/v1/decisions"
        );
        assert_eq!(
            decisions_url("https://api.perplexity.ai/v1/"),
            "https://api.perplexity.ai/v1/decisions"
        );
        assert_eq!(
            decisions_url("http://x/y/decisions"),
            "http://x/y/decisions"
        );
    }

    /// 按题名回放固定答案，并记下每次收到的题名。
    struct Scripted {
        answers: Value,
        asked: Arc<Mutex<Vec<Vec<String>>>>,
    }

    impl DecisionBackend for Scripted {
        fn ask(&self, _state: &str, questions: &Value) -> Result<Map<String, Value>, String> {
            let names: Vec<String> = questions.as_object().unwrap().keys().cloned().collect();
            self.asked.lock().unwrap().push(names.clone());
            let all = self.answers.as_object().unwrap();
            Ok(names
                .into_iter()
                .filter_map(|n| all.get(&n).map(|v| (n, v.clone())))
                .collect())
        }
    }

    type Asked = Arc<Mutex<Vec<Vec<String>>>>;

    fn director(answers: Value) -> (DeciderDirector<Scripted>, Asked) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let backend = Scripted {
            answers,
            asked: asked.clone(),
        };
        (
            DeciderDirector::new(backend, DeciderTuning::default()),
            asked,
        )
    }

    #[test]
    fn named_characters_queue_in_text_order_and_mentions_drop_out() {
        let c = vec![cand(1, "药师", 0), cand(2, "渔翁", 0), cand(3, "小二", 0)];
        let (d, asked) = director(json!({
            "named_0": {"type": "noul", "noul": 0.99},
            "named_1": {"type": "noul", "noul": 0.05},
            "named_2": {"type": "noul", "noul": 0.98},
        }));
        let got = d.addressed(&c, &[], "渔翁，药师说小二……小二你过来！");
        // 文本顺序：渔翁(0) 药师(1) 小二(2)；药师只是被提及。
        assert_eq!(
            got.iter().map(|id| id.as_str()).collect::<Vec<_>>(),
            ["char_00000002", "char_00000003"]
        );
        // 只问出现名字的三个人，没有一百道题。
        assert_eq!(asked.lock().unwrap()[0].len(), 3);
    }

    #[test]
    fn no_name_and_no_you_asks_nothing() {
        let c = vec![cand(1, "药师", 0), cand(2, "渔翁", 0)];
        let (d, asked) = director(json!({}));
        assert!(d.addressed(&c, &[], "大家好。").is_empty());
        assert!(asked.lock().unwrap().is_empty());
    }

    #[test]
    fn you_resolves_through_a_single_choice() {
        let c = vec![cand(1, "药师", 0), cand(2, "渔翁", 0)];
        let (d, _) = director(json!({
            "addressee": {"type": "choice", "choice": "char_00000002",
                "probabilities": {"char_00000001": 0.1, "char_00000002": 0.85, "none": 0.05}}
        }));
        let got = d.addressed(&c, &["渔翁: 今天鱼多。".into()], "你昨天打的鱼呢？");
        assert_eq!(
            got.iter().map(|id| id.as_str()).collect::<Vec<_>>(),
            ["char_00000002"]
        );
    }

    #[test]
    fn the_new_character_question_respects_the_cooldown() {
        let c = vec![cand(1, "药师", 0), cand(2, "渔翁", 0)];
        let (d, asked) = director(json!({
            "next_speaker": {"type": "choice", "choice": "char_00000001",
                "probabilities": {"char_00000001": 0.9, "char_00000002": 0.1}},
            "need_new_character": {"type": "noul", "noul": 0.1},
        }));
        let dir = tempfile::tempdir().unwrap();
        let session = dio_core::session::SessionId::new("sess_00000001");
        let mut available = true;
        let submitter = CardGenSubmitter {
            cards_dir: dir.path().to_str().unwrap(),
            session: &session,
            available: &mut available,
            position: None,
        };
        let id = d.decide(&c, &[], "走吧", Some(submitter)).unwrap();
        assert_eq!(id.as_str(), "char_00000001");
        assert!(asked.lock().unwrap()[0].contains(&"need_new_character".to_string()));
        // 被拒之后进冷却：下一回合即便给了工具也不再问。
        d.decide_after_rejection(&c, &[], "走吧", None).unwrap();
        d.begin_turn();
        let mut available = true;
        let submitter = CardGenSubmitter {
            cards_dir: dir.path().to_str().unwrap(),
            session: &session,
            available: &mut available,
            position: None,
        };
        d.decide(&c, &[], "走吧", Some(submitter)).unwrap();
        assert!(!asked
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .contains(&"need_new_character".to_string()));
    }

    /// 真实 HTTP 形状：只发 model/state/questions 三个顶层字段，带 Bearer，读 answers。
    #[cfg(feature = "llm-http")]
    #[test]
    fn http_backend_sends_three_fields_and_reads_answers() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = vec![0u8; 65536];
            let mut got = Vec::new();
            loop {
                let n = stream.read(&mut buf).unwrap();
                got.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&got).to_string();
                if let Some(head_end) = text.find("\r\n\r\n") {
                    let len = text[..head_end]
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if got.len() >= head_end + 4 + len {
                        break;
                    }
                }
            }
            let body = r#"{"answers":{"q":{"type":"noul","noul":0.9}}}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
            String::from_utf8_lossy(&got).to_string()
        });
        let key = dio_llm::hub::SecretKey::new("tok");
        let backend = HttpDecisionBackend::new(
            &format!("http://127.0.0.1:{port}/v1"),
            "m",
            Some(&key),
            std::time::Duration::from_secs(5),
        )
        .unwrap();
        let answers = backend
            .ask("s", &json!({"q": {"type": "noul", "instructions": "?"}}))
            .unwrap();
        assert_eq!(noul_of(&answers, "q"), Some(0.9));
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /v1/decisions "));
        assert!(request
            .to_ascii_lowercase()
            .contains("authorization: bearer tok"));
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        let mut keys: Vec<_> = body.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["model", "questions", "state"]);
    }

    #[test]
    fn a_refusal_is_not_an_answer() {
        let c = vec![cand(1, "药师", 0), cand(2, "渔翁", 0)];
        let (d, _) = director(json!({
            "next_speaker": {"type": "choice", "refusal": "no"},
        }));
        assert!(matches!(
            d.decide(&c, &[], "嗯", None),
            Err(DirectorError::InvalidResponse(_))
        ));
    }
}
