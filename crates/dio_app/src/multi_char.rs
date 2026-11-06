//! Multi-character conversation support.

use std::collections::HashMap;

use crate::config::ReplyStrategy;
use dio_core::session::position::{is_audible, CharacterPosition};
use dio_core::session::CharacterId;

/// Shipped ceiling on how many consecutive responses the characters may hold
/// the floor before the director *must* hand the conversation back to the user.
///
/// [`crate::Settings::hard_cap`] carries the override into
/// [`MultiCharDirector::new`]'s callers rather than this module reading it.
/// A ceiling is a taste judgement about pacing — the number differs between a
/// scene-driven story and a banter one — but the director must not be the one
/// to go looking for it: a scheduling decision that depends on the ambient
/// environment is a test that passes or fails by accident.
pub const DEFAULT_HARD_CAP: u32 = 8;

/// Shipped decay factor for [`DecayFunction::Geometric`].
///
/// [`crate::Settings::decay_factor`] carries the override, for the reason
/// [`DEFAULT_HARD_CAP`] gives. This one is not merely a taste knob: the
/// geometric rule rolls a random number against `factor^n` whenever a character
/// has already spoken this turn, so a director that read the factor from its
/// surroundings was a director whose behaviour a test could only pin by mutating
/// the whole process's environment.
pub const DEFAULT_DECAY_FACTOR: f64 = 0.7;

/// Decay function presets for the interaction limiter.
///
/// Each function maps `n` (consecutive character responses since the last user
/// turn) to the probability that *another* character response is allowed.
///
/// - `n = 0`: first character response after user input (should be ≈ 1.0)
/// - `n = 1, 2, 3, ...`: subsequent character responses (probability decays)
///
/// The function should be monotonically decreasing and approach 0 as n grows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DecayFunction {
    /// Geometric decay: `q^n` (default q=0.7).
    ///
    /// Smooth exponential falloff. Each additional character response makes
    /// the next one 70% as likely.
    ///
    /// n=0: 1.00, n=1: 0.70, n=2: 0.49, n=3: 0.34, n=4: 0.24, n=5: 0.17
    Geometric,

    /// Power law (gentle): `1 / sqrt(n + 1)`.
    ///
    /// Slow decay. Allows more character-to-character interactions before
    /// forcing user input. Good for ensemble casts that should banter.
    ///
    /// n=0: 1.00, n=1: 0.71, n=2: 0.58, n=3: 0.50, n=4: 0.45, n=5: 0.41
    PowerLawGentle,

    /// Power law (steep): `1 / (n + 1)`.
    ///
    /// Faster decay. Characters get fewer exchanges before the conversation
    /// returns to the user. Good for duologues or serious scenes.
    ///
    /// n=0: 1.00, n=1: 0.50, n=2: 0.33, n=3: 0.25, n=4: 0.20, n=5: 0.17
    PowerLawSteep,

    /// Sigmoid step: `1 / (1 + exp((n - 3)))`.
    ///
    /// Stays high for the first few responses, then drops sharply around n=3.
    /// Good for scenes where characters should exchange 2-3 lines before
    /// returning control to the user.
    ///
    /// n=0: 0.95, n=1: 0.88, n=2: 0.73, n=3: 0.50, n=4: 0.27, n=5: 0.12
    Sigmoid,

    /// Linear: `max(0, 1 - 0.15 * n)`.
    ///
    /// Predictable linear decrease. Each response reduces probability by 15%.
    ///
    /// n=0: 1.00, n=1: 0.85, n=2: 0.70, n=3: 0.55, n=4: 0.40, n=5: 0.25
    Linear,

    /// Step function: 1.0 for first N responses, then 0.0.
    ///
    /// Allows exactly `threshold` character responses before forcing user
    /// input. Deterministic — no randomness.
    ///
    /// With threshold=4: n=0..3: 1.0, n≥4: 0.0
    Step,
}

impl DecayFunction {
    /// Evaluate the decay function at `n` (consecutive character responses
    /// since last user turn). Returns probability in [0, 1].
    ///
    /// For `Geometric`, uses `factor` (the configured
    /// [`crate::Settings::decay_factor`]).
    pub fn evaluate(&self, n: u32, factor: f64) -> f64 {
        match self {
            Self::Geometric => factor.powi(n as i32),
            Self::PowerLawGentle => 1.0 / ((n + 1) as f64).sqrt(),
            Self::PowerLawSteep => 1.0 / (n + 1) as f64,
            Self::Sigmoid => 1.0 / (1.0 + ((n as f64 - 3.0).exp())),
            Self::Linear => (1.0 - 0.15 * n as f64).max(0.0),
            Self::Step => 1.0, // threshold handled separately
        }
    }

    /// Evaluate with a default factor of 0.7 (for backward compatibility in tests).
    #[cfg(test)]
    pub fn evaluate_default(&self, n: u32) -> f64 {
        self.evaluate(n, 0.7)
    }

    /// For Step function: evaluate with explicit threshold.
    pub fn evaluate_with_threshold(&self, n: u32, threshold: u32, factor: f64) -> f64 {
        match self {
            Self::Step => {
                if n < threshold {
                    1.0
                } else {
                    0.0
                }
            }
            _ => self.evaluate(n, factor),
        }
    }
}

/// Multi-character director state.
#[derive(Debug)]
pub struct MultiCharDirector {
    characters: Vec<CharacterId>,
    positions: HashMap<CharacterId, CharacterPosition>,
    /// Consecutive character responses since the last user turn.
    consecutive_responses: u32,
    round_robin_index: usize,
    /// Selected decay function for interaction limiting.
    decay: DecayFunction,
    /// Hard ceiling for consecutive character responses.
    hard_cap: u32,
    /// For Step function: the threshold.
    step_threshold: u32,
    /// Decay factor for Geometric decay (overrides 0.7 default).
    decay_factor: f64,
    /// Reply strategy: how the next speaker is picked when the director LLM
    /// is not consulted (or as the overriding mode).
    reply_strategy: ReplyStrategy,
    /// Per-character speech counts, used by [`ReplyStrategy::Auto`] to pick
    /// whoever has spoken least.
    speech_counts: HashMap<CharacterId, u32>,
}

impl MultiCharDirector {
    /// Create a new director with the given characters and the shipped pacing
    /// defaults.
    ///
    /// A caller holding a [`crate::Settings`] — which is every production
    /// caller — chains [`Self::with_hard_cap`] and [`Self::with_decay_factor`]
    /// onto this. Nothing here reads an environment variable any more, so a
    /// director's behaviour is decided entirely by what it was handed: the two
    /// values the settings page owns used to arrive by a side door, and the
    /// conversation that ran past them reported nothing.
    pub fn new(characters: Vec<CharacterId>) -> Self {
        Self {
            characters,
            positions: HashMap::new(),
            consecutive_responses: 0,
            round_robin_index: 0,
            decay: DecayFunction::Geometric,
            hard_cap: DEFAULT_HARD_CAP,
            step_threshold: 4,
            decay_factor: DEFAULT_DECAY_FACTOR,
            reply_strategy: ReplyStrategy::default(),
            speech_counts: HashMap::new(),
        }
    }

    /// Remove a character from rotation (e.g., Dead/Unconscious/Sleeping/Absent).
    pub fn remove_character(&mut self, character: &CharacterId) {
        self.characters.retain(|c| c != character);
    }

    /// Re-add a character to rotation (e.g., recovered from injury).
    pub fn add_character(&mut self, character: CharacterId) {
        if !self.characters.contains(&character) {
            self.characters.push(character);
        }
    }

    /// Set the decay function for interaction limiting.
    #[must_use]
    pub fn with_decay(mut self, decay: DecayFunction) -> Self {
        self.decay = decay;
        self
    }

    /// Set the hard ceiling for consecutive character responses.
    #[must_use]
    pub fn with_hard_cap(mut self, cap: u32) -> Self {
        self.hard_cap = cap;
        self
    }

    /// Set the decay factor (only used with DecayFunction::Geometric).
    #[must_use]
    pub fn with_decay_factor(mut self, factor: f64) -> Self {
        self.decay_factor = factor;
        self
    }

    /// Set the step threshold (only used with DecayFunction::Step).
    #[must_use]
    pub fn with_step_threshold(mut self, threshold: u32) -> Self {
        self.step_threshold = threshold;
        self
    }

    /// Set the reply strategy for multi-character mode.
    #[must_use]
    pub fn with_reply_strategy(mut self, strategy: ReplyStrategy) -> Self {
        self.reply_strategy = strategy;
        self
    }

    /// Set a character's current position.
    pub fn set_position(&mut self, character: CharacterId, position: CharacterPosition) {
        self.positions.insert(character, position);
    }

    /// Get a character's current position.
    pub fn position(&self, character: &CharacterId) -> Option<&CharacterPosition> {
        self.positions.get(character)
    }

    /// Check whether another character response should be allowed.
    ///
    /// Returns `true` if the conversation can continue (another character may
    /// speak), `false` if it should return to the user.
    ///
    /// This is the decay check extracted from [`decide_responder`] so it can be
    /// applied BEFORE the director LLM is consulted. Without this, the director
    /// LLM path would bypass decay entirely and the inner loop would never stop.
    ///
    /// @mention handling is NOT included here — it is a hard bypass that should
    /// be checked separately.
    pub fn should_continue(&self, rng: &mut impl rand::Rng) -> bool {
        // Hard ceiling: always stop after hard_cap consecutive responses
        if self.consecutive_responses >= self.hard_cap {
            return false;
        }
        // First response after user input: always allowed
        if self.consecutive_responses == 0 {
            return true;
        }
        // Decay-based probability for subsequent responses
        let probability = self.decay.evaluate_with_threshold(
            self.consecutive_responses,
            self.step_threshold,
            self.decay_factor,
        );
        rng.gen::<f64>() <= probability
    }

    /// Check whether the hard ceiling has been reached, ignoring decay.
    ///
    /// `force_next_selection` needs this: it wants to give the next character
    /// one more chance, not to ignore the ceiling. The old code reused
    /// `should_continue`, which skipped the hard-cap check entirely.
    pub fn within_hard_cap(&self) -> bool {
        self.consecutive_responses < self.hard_cap
    }

    /// Peek at the current round-robin index (for fallback pickers).
    pub fn round_robin_index(&self) -> usize {
        self.round_robin_index
    }

    /// Decide who should respond next.
    ///
    /// Returns `None` if characters have been talking too long without
    /// user input — the conversation goes back to the user.
    ///
    /// Decision logic (in order):
    /// 1. `@mention` → that character speaks (bypasses all checks)
    /// 2. Hard cap (`hard_cap` consecutive responses) → force user input
    /// 3. Decay probability → with probability `f(n)`, allow another
    ///    character response; otherwise force user input
    /// 4. Round-robin → pick the next character after the last speaker
    ///
    /// The strategy picks from `self.characters` (the whole roster). A caller
    /// that must restrict *who may speak this turn* — 一次说完 excludes whoever
    /// already spoke, the health filter excludes whoever is unconscious — uses
    /// [`Self::decide_responder_from`] instead: the restriction lives in the
    /// caller's state (kernel health, this turn's replies), not in here.
    pub fn decide_responder(
        &self,
        mentions: &[crate::director::Mention],
        known: &[(CharacterId, String)],
        rng: &mut impl rand::Rng,
    ) -> Option<CharacterId> {
        self.decide_responder_from(mentions, known, &self.characters, rng)
    }

    /// The same decision order as [`Self::decide_responder`], but the strategy
    /// picks from `pool` instead of the whole roster.
    ///
    /// `known` is only ever used to *resolve an `@` mention* — passing a roster
    /// in here does not restrict anything, because the selection below reads
    /// `self.characters`. That is exactly why this method takes the pool.
    pub fn decide_responder_from(
        &self,
        mentions: &[crate::director::Mention],
        known: &[(CharacterId, String)],
        pool: &[CharacterId],
        rng: &mut impl rand::Rng,
    ) -> Option<CharacterId> {
        // @mention always takes precedence, but only when it names someone we
        // can identify. An unresolvable name is not a character, so the round
        // below handles the turn exactly as it would without the @.
        //
        //  It deliberately bypasses `pool` **and the health/scene filters**: an
        //  explicit mention is the user's instruction, not a scheduling opinion.
        //  That is an existing, tested contract — `mention_bypasses_health_filter`,
        //  `mention_bypasses_scene_filter` and
        //  `director::tests::both_schedulers_agree_on_every_mention` pin it — so
        //  this function must not quietly restrict it. It is also only honoured
        //  on the first iteration of a user turn, where nobody has spoken yet,
        //  so it can never resurrect a character who already had their turn.
        if let Some(id) = mentions
            .first()
            .and_then(|m| crate::director::resolve_mention(m, known))
        {
            return Some(id);
        }

        // Hard ceiling: always force user input after hard_cap consecutive responses
        if self.consecutive_responses >= self.hard_cap {
            return None;
        }

        // Decay-based probability: each additional character response makes the
        // next one less likely according to the selected decay function.
        if self.consecutive_responses > 0 {
            let probability = self.decay.evaluate_with_threshold(
                self.consecutive_responses,
                self.step_threshold,
                self.decay_factor,
            );
            if rng.gen::<f64>() > probability {
                return None;
            }
        }

        self.select_from(pool)
    }

    /// Pick from `pool` by the configured strategy, in pool order.
    ///
    /// No mention / ceiling / decay judgement here — those belong to
    /// [`Self::decide_responder_from`]. An empty pool yields `None` (nothing to
    /// pick, the turn is over), never a panic on the modulo.
    ///
    /// # 关于顺序（Hark #10 第 1 条）
    ///
    /// `round_robin_index` 是**全局**旋转指针，而 `pool` 每轮都会缩短（说过话的
    /// 人被拿掉），所以 `index % pool.len()` 的落点不是「上一位的下一个」—— 池子
    /// 变短时它会跳人。这里**只保证不重复**，不保证名单顺序；要「下一个」得改成
    /// 「按上一位说话者在名册里的位置往后找」，那是另一件事（会改既有旋转语义）。
    /// 说清楚，比让它看起来像轮转更诚实。
    fn select_from(&self, pool: &[CharacterId]) -> Option<CharacterId> {
        if pool.is_empty() {
            return None;
        }
        match self.reply_strategy {
            ReplyStrategy::Natural => {
                // Round-robin: pick the next character using round_robin_index
                let idx = self.round_robin_index % pool.len();
                pool.get(idx).cloned()
            }
            ReplyStrategy::List => {
                // Strict list order: always pick the first character, advance index
                let idx = self.round_robin_index % pool.len();
                pool.get(idx).cloned()
            }
            ReplyStrategy::Auto => {
                // Pick the character with the fewest replies
                pool.iter()
                    .min_by_key(|c| self.speech_counts.get(*c).copied().unwrap_or(0))
                    .cloned()
            }
        }
    }

    /// Advance the round-robin index (call when a character is selected).
    ///
    /// This is the rotation pointer — it must move at selection time so the
    /// next `decide_responder` picks the following character in rotation,
    /// regardless of whether the selected character's reply succeeds.
    pub fn advance_round_robin(&mut self) {
        self.round_robin_index += 1;
    }

    /// Record that a character actually spoke (call after reply is persisted).
    ///
    /// This is the decay counter — it must only move when a reply truly
    /// lands, so that transport failures, silence, and `timing=now` do not
    /// consume a `hard_cap` slot. Without this, `hard_cap` counts attempts
    /// rather than actual speech, and the two counters diverge permanently
    /// on failure paths.
    pub fn record_speech(&mut self, character: &CharacterId) {
        self.consecutive_responses += 1;
        // Track per-character speech counts for ReplyStrategy::Auto
        let count = self.speech_counts.entry(character.clone()).or_insert(0);
        *count += 1;
    }

    /// Record that a character spoke (increments consecutive counter + round_robin_index).
    ///
    /// **Deprecated:** use [`advance_round_robin`](Self::advance_round_robin) at
    /// selection time and [`record_speech`](Self::record_speech) after the reply
    /// is persisted. This wrapper is kept for backward compatibility with
    /// existing tests.
    #[deprecated(
        since = "0.1.0",
        note = "use advance_round_robin at selection time and record_speech after reply persists"
    )]
    pub fn record_speaker(&mut self, character: &CharacterId) {
        self.advance_round_robin();
        self.record_speech(character);
    }

    /// Record that the user spoke (resets consecutive counter + decay,
    /// but NOT round_robin_index — rotation continues across user turns).
    pub fn record_user_input(&mut self) {
        self.consecutive_responses = 0;
    }

    /// Filter transcript text based on witness position.
    ///
    /// # Why this records nothing
    ///
    /// The v24 visibility matrix wants a verdict recorded wherever this filter
    /// runs, and this is one of the three places that decide whether a line
    /// reaches another character. Three things about it make recording the wrong
    /// move here rather than a missing one:
    ///
    /// 1. **It has no production caller.** `MultiCharDirector`'s positions are
    ///    a *scheduling* view — the director decides who speaks next — and
    ///    `chat.rs` filters its history from the **kernel**, not from here.
    ///    Every caller of this method is a test.
    /// 2. **It holds no session and no turn id.** `text: &str` is the only
    ///    thing handed in; a verdict recorded from here could not be keyed to
    ///    a turn even if a session were reachable.
    /// 3. **`self` borrows `&self`, with no store behind it.** `MultiCharDirector`
    ///    lives in a crate that reaches persistence only through the caller.
    ///
    /// A verdict written from a function like this would be a guess about
    /// which render it belonged to. The call site that *does* hold the turn
    /// id, the observer and the session is `chat.rs`'s history rebuild, and
    /// that is the one that records.
    ///
    /// `dio_core::composer` holds the third `filter_witness_view` call site
    /// (prompt assembly) and records nothing for the same reason plus one: it
    /// is inside `dio_core`, which has no dependency on `dio_store`.
    ///
    /// # `None` 是"听不到"，不是"没有答案"
    ///
    /// 判据只有一个：[`dio_core::session::position::is_audible`]。定位不到（这张
    /// 调度视图里没有这个人）和**定位到了但三级皆空**是同一种不知道，所以都算
    /// 不在场；跨场景也照样不在场 —— 那句话不是这个观察者的，没有文本可给。
    ///
    /// 以前这里跨场景走 [`filter_witness_view`]：剪掉动作与旁白，把台词给出去，
    /// 而提示词那一头（`chat.rs` 的历史重建、`dio_core::composer`）整段都不给。
    /// 同一个人在三条通道上听见不同的东西，就是同一句话有三种事实。现在三个
    /// 调用点共用 `is_audible`，剪枝只留给"同场景"这一种它本来就不需要的情形。
    pub fn filter_transcript(
        &self,
        text: &str,
        speaker: &CharacterId,
        observer: &CharacterId,
    ) -> Option<String> {
        let speaker_pos = self
            .positions
            .get(speaker)
            .filter(|pos| pos.is_placed());
        let observer_pos = self
            .positions
            .get(observer)
            .filter(|pos| pos.is_placed());
        is_audible(speaker_pos, observer_pos).then(|| text.to_string())
    }
}

impl Clone for MultiCharDirector {
    fn clone(&self) -> Self {
        Self {
            characters: self.characters.clone(),
            positions: self.positions.clone(),
            consecutive_responses: self.consecutive_responses,
            round_robin_index: self.round_robin_index,
            decay: self.decay,
            hard_cap: self.hard_cap,
            step_threshold: self.step_threshold,
            decay_factor: self.decay_factor,
            reply_strategy: self.reply_strategy,
            speech_counts: self.speech_counts.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::StdRng;
    use rand::SeedableRng;

    fn cid(s: &str) -> CharacterId {
        CharacterId::new(s)
    }

    #[test]
    fn director_routes_by_mention() {
        let mut d = MultiCharDirector::new(vec![cid("char_00000001"), cid("char_00000002")]);
        d.set_position(
            cid("char_00000001"),
            CharacterPosition::new("realm", "zone", "scene"),
        );
        d.set_position(
            cid("char_00000002"),
            CharacterPosition::new("realm", "zone", "scene"),
        );

        let known = vec![
            (cid("char_00000001"), "药师".to_string()),
            (cid("char_00000002"), "渔翁".to_string()),
        ];
        let mentions = crate::director::parse_mentions("@渔翁 你好");
        let mut rng = StdRng::seed_from_u64(42);
        let responder = d.decide_responder(&mentions, &known, &mut rng);
        assert_eq!(responder.unwrap().as_str(), "char_00000002");
    }

    /// 跨场景 = 听不到，不是"听到剪过的版本"。
    ///
    /// 这一支以前返回 `"你好"`（剪掉动作与旁白），而提示词那一头整段不给 ——
    /// 同一个人在这条通道上听见了另一条通道上没有的东西。
    #[test]
    fn a_cross_scene_line_is_not_audible_rather_than_stripped() {
        let mut d = MultiCharDirector::new(vec![cid("char_00000001"), cid("char_00000002")]);
        d.set_position(
            cid("char_00000001"),
            CharacterPosition::new("realm", "zone", "scene_a"),
        );
        d.set_position(
            cid("char_00000002"),
            CharacterPosition::new("other", "zone", "scene_b"),
        );

        let text = "你好*看看四周*(挥了挥手)";
        assert_eq!(
            d.filter_transcript(text, &cid("char_00000001"), &cid("char_00000002")),
            None,
            "三级场景不一致就是听不到，没有剪过的文本可给"
        );
    }

    /// 定位不到的那一方 = 不在场，所以**没有文本可给**。
    ///
    /// 这一支以前原样返回文本，是这道泄漏里最短的一条：一个说不出自己站在哪
    /// 的说话人，成了每个人都能听见的人。
    #[test]
    fn an_unplaceable_speaker_or_observer_is_not_audible_at_all() {
        let mut d = MultiCharDirector::new(vec![cid("char_00000001"), cid("char_00000002")]);
        d.set_position(
            cid("char_00000001"),
            CharacterPosition::new("realm", "zone", "scene"),
        );

        let text = "你好*看看四周*";
        // 观察者没位置。
        assert_eq!(
            d.filter_transcript(text, &cid("char_00000001"), &cid("char_00000002")),
            None
        );
        // 说话人没位置 —— 反过来的同一条判断。
        assert_eq!(
            d.filter_transcript(text, &cid("char_00000002"), &cid("char_00000001")),
            None
        );

        // 有位置、但三级皆空（加载器现在就是这么如实交出来的）= 同一种不知道。
        d.set_position(
            cid("char_00000002"),
            CharacterPosition::new("", "", ""),
        );
        assert_eq!(
            d.filter_transcript(text, &cid("char_00000001"), &cid("char_00000002")),
            None,
            "空三级不是「站在某个场景里」，别和真场景比出个相同来"
        );
    }

    #[test]
    fn witness_filter_keeps_content_for_same_scene() {
        let mut d = MultiCharDirector::new(vec![cid("char_00000001"), cid("char_00000002")]);
        d.set_position(
            cid("char_00000001"),
            CharacterPosition::new("realm", "zone", "scene"),
        );
        d.set_position(
            cid("char_00000002"),
            CharacterPosition::new("realm", "zone", "scene"),
        );

        let text = "你好*看看四周*(挥了挥手)";
        let filtered = d.filter_transcript(text, &cid("char_00000001"), &cid("char_00000002"));
        assert_eq!(filtered.unwrap(), "你好*看看四周*(挥了挥手)");
    }

    #[test]
    fn hard_cap_forces_user_input() {
        let mut d = MultiCharDirector::new(vec![cid("char_00000001"), cid("char_00000002")])
            .with_hard_cap(8);
        for _ in 0..10 {
            d.record_speaker(&cid("char_00000001"));
        }
        let known = vec![
            (cid("char_00000001"), "药师".to_string()),
            (cid("char_00000002"), "渔翁".to_string()),
        ];
        let mut rng = StdRng::seed_from_u64(42);
        let responder = d.decide_responder(&[], &known, &mut rng);
        assert!(
            responder.is_none(),
            "Should require user input after hard cap"
        );
    }

    /// A fresh director holds the shipped pacing values and nothing else.
    ///
    /// This is the seam that used to be missing: `new()` read
    /// `DIORAMA_HARD_CAP`/`DIORAMA_DECAY_FACTOR` off the process, so which
    /// schedule a test got depended on what the machine's environment happened
    /// to say, and the settings page's copy of both names reached the engine
    /// only by accident. Both now arrive as data from [`crate::Settings`], and
    /// the only way a director acquires them is the caller handing them over.
    #[test]
    fn a_fresh_director_holds_the_shipped_pacing_and_no_ambient_value() {
        let d = MultiCharDirector::new(vec![cid("char_00000001")]);
        assert_eq!(d.hard_cap, DEFAULT_HARD_CAP);
        assert_eq!(d.decay_factor, DEFAULT_DECAY_FACTOR);
    }

    #[test]
    fn decay_function_geometric() {
        use super::DecayFunction;
        let f = DecayFunction::Geometric;
        assert!((f.evaluate_default(0) - 1.0).abs() < 0.01);
        assert!((f.evaluate_default(1) - 0.7).abs() < 0.01);
        assert!((f.evaluate_default(2) - 0.49).abs() < 0.01);
        assert!((f.evaluate_default(3) - 0.34).abs() < 0.01);
        assert!(f.evaluate_default(10) < 0.05);
    }

    #[test]
    fn decay_function_geometric_custom_factor() {
        use super::DecayFunction;
        let f = DecayFunction::Geometric;
        assert!((f.evaluate(0, 0.5) - 1.0).abs() < 0.01);
        assert!((f.evaluate(1, 0.5) - 0.5).abs() < 0.01);
        assert!((f.evaluate(2, 0.5) - 0.25).abs() < 0.01);
        assert!((f.evaluate(3, 0.5) - 0.125).abs() < 0.01);
    }

    #[test]
    fn decay_function_step() {
        use super::DecayFunction;
        let f = DecayFunction::Step;
        assert!((f.evaluate_with_threshold(0, 3, 0.7) - 1.0).abs() < 0.01);
        assert!((f.evaluate_with_threshold(2, 3, 0.7) - 1.0).abs() < 0.01);
        assert!((f.evaluate_with_threshold(3, 3, 0.7) - 0.0).abs() < 0.01);
        assert!((f.evaluate_with_threshold(10, 3, 0.7) - 0.0).abs() < 0.01);
    }

    #[test]
    fn director_with_decay_function() {
        let chars = vec![cid("char_00000001"), cid("char_00000002")];
        let d = MultiCharDirector::new(chars)
            .with_decay(DecayFunction::PowerLawGentle)
            .with_hard_cap(12);
        assert_eq!(d.hard_cap, 12);
        assert_eq!(d.decay, DecayFunction::PowerLawGentle);
    }

    #[test]
    fn user_input_resets_consecutive_counter() {
        let mut d = MultiCharDirector::new(vec![cid("char_00000001"), cid("char_00000002")]);
        d.record_speaker(&cid("char_00000001"));
        d.record_speaker(&cid("char_00000002"));
        d.record_user_input();
        let known = vec![
            (cid("char_00000001"), "药师".to_string()),
            (cid("char_00000002"), "渔翁".to_string()),
        ];
        let mut rng = StdRng::seed_from_u64(42);
        let responder = d.decide_responder(&[], &known, &mut rng);
        assert!(
            responder.is_some(),
            "Should allow character response after user input"
        );
    }

    #[test]
    fn mention_bypasses_health_filter() {
        // A character NOT in the rotation (e.g., dead/unconscious) can still
        // be @-mentioned. The mention path uses `known` (all characters) not
        // the filtered `characters` Vec, so health never blocks the response.
        let d = MultiCharDirector::new(vec![cid("char_00000001")]);
        let known = vec![
            (cid("char_00000001"), "药师".to_string()),
            (cid("char_00000002"), "渔翁".to_string()),
        ];
        // 渔翁 is NOT in the rotation (simulating dead/absent), but known
        // contains them, so @mention can still resolve.
        let mentions = crate::director::parse_mentions("@渔翁 你好");
        let mut rng = StdRng::seed_from_u64(42);
        let responder = d.decide_responder(&mentions, &known, &mut rng);
        assert_eq!(responder.unwrap().as_str(), "char_00000002");
    }

    #[test]
    fn mention_bypasses_scene_filter() {
        // A character in a different scene can still be @-mentioned. The
        // mention resolution is purely by name/id, not by location.
        let mut d = MultiCharDirector::new(vec![cid("char_00000001")]);
        d.set_position(
            cid("char_00000001"),
            CharacterPosition::new("realm", "zone", "scene_a"),
        );
        let known = vec![
            (cid("char_00000001"), "药师".to_string()),
            (cid("char_00000002"), "渔翁".to_string()),
        ];
        // 渔翁 is in scene_b (different scene), but @mention still resolves.
        let mentions = crate::director::parse_mentions("@渔翁 你好");
        let mut rng = StdRng::seed_from_u64(42);
        let responder = d.decide_responder(&mentions, &known, &mut rng);
        assert_eq!(responder.unwrap().as_str(), "char_00000002");
    }

    #[test]
    fn mention_resolves_case_insensitive() {
        // resolve_mention uses eq_ignore_ascii_case for name matching.
        let d = MultiCharDirector::new(vec![cid("char_00000001")]);
        let known = vec![
            (cid("char_00000001"), "Pharmacist".to_string()),
            (cid("char_00000002"), "Fisher".to_string()),
        ];
        let mentions = crate::director::parse_mentions("@fisher 你好");
        let mut rng = StdRng::seed_from_u64(42);
        let responder = d.decide_responder(&mentions, &known, &mut rng);
        assert_eq!(responder.unwrap().as_str(), "char_00000002");
    }

    #[test]
    fn mention_by_char_id_always_resolves() {
        // @char_XXXX always resolves to that id, regardless of health or scene.
        let d = MultiCharDirector::new(vec![cid("char_00000001")]);
        let known = vec![(cid("char_00000001"), "药师".to_string())];
        let mentions = crate::director::parse_mentions("@char_00000001 你好");
        let mut rng = StdRng::seed_from_u64(42);
        let responder = d.decide_responder(&mentions, &known, &mut rng);
        assert_eq!(responder.unwrap().as_str(), "char_00000001");
    }
}
