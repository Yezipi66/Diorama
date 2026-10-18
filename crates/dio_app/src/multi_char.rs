//! Multi-character conversation support.

use std::collections::HashMap;

use crate::config::ReplyStrategy;
use dio_core::session::position::{filter_witness_view, CharacterPosition};
use dio_core::session::CharacterId;

/// Hard ceiling: characters may respond at most this many consecutive responses
/// before the director *must* hand the conversation back to the user.
const DEFAULT_HARD_CAP: u32 = 8;

/// Default decay factor for Geometric decay.
const DEFAULT_DECAY_FACTOR: f64 = 0.7;

/// Get the hard cap from `DIORAMA_HARD_CAP` env var,
/// falling back to [`DEFAULT_HARD_CAP`] if absent or unparseable.
pub fn hard_cap() -> u32 {
    std::env::var("DIORAMA_HARD_CAP")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_HARD_CAP)
}

/// Get the decay factor from `DIORAMA_DECAY_FACTOR` env var,
/// falling back to [`DEFAULT_DECAY_FACTOR`] if absent or unparseable.
pub fn decay_factor() -> f64 {
    std::env::var("DIORAMA_DECAY_FACTOR")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_DECAY_FACTOR)
}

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
    /// For `Geometric`, uses `factor` (the configured `DIORAMA_DECAY_FACTOR`).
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
    /// Create a new director with the given characters.
    pub fn new(characters: Vec<CharacterId>) -> Self {
        Self {
            characters,
            positions: HashMap::new(),
            consecutive_responses: 0,
            round_robin_index: 0,
            decay: DecayFunction::Geometric,
            hard_cap: hard_cap(),
            step_threshold: 4,
            decay_factor: decay_factor(),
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
    /// runs, and this is one of the `filter_witness_view` call sites. Three
    /// things about it make recording the wrong move here rather than a
    /// missing one:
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
    pub fn filter_transcript(
        &self,
        text: &str,
        speaker: &CharacterId,
        observer: &CharacterId,
    ) -> String {
        match (self.positions.get(speaker), self.positions.get(observer)) {
            (Some(s), Some(o)) => filter_witness_view(text, s, o),
            _ => text.to_string(),
        }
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
    /// These four tests set and remove the same two process-global variables.
    ///
    /// The test harness runs them on separate threads, and the environment is
    /// shared by the whole process, so `decay_factor_from_env_var` could read a
    /// value another test had just removed and fall back to the default — the
    /// assertion then fails, or passes, depending on the interleaving. It was
    /// a coin flip rather than a bug in either test.
    ///
    /// `std::env::set_var` is process-wide, so there is no way to scope this
    /// per-test. Holding one mutex across each set/assert/remove is the fix:
    /// it cannot make the tests wrong, only unable to overlap.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Take the environment lock, run `f`, and release it — including when `f`
    /// panics, so a failing assertion does not leave every later test blocked.
    fn with_env_lock(f: impl FnOnce()) {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        f();
    }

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

    #[test]
    fn witness_filter_strips_content_for_distant_observers() {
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
        let filtered = d.filter_transcript(text, &cid("char_00000001"), &cid("char_00000002"));
        assert_eq!(filtered, "你好");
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
        assert_eq!(filtered, "你好*看看四周*(挥了挥手)");
    }

    #[test]
    fn hard_cap_forces_user_input() {
        // Pin the cap explicitly rather than relying on the env-derived default:
        // `DIORAMA_HARD_CAP` is process-global, and another test in this module
        // sets and removes it. This test asserts the cap's *behaviour*, not its
        // default value (that is `hard_cap_invalid_env_var_uses_default`'s job),
        // so pinning makes the outcome independent of test interleaving.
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
    fn hard_cap_from_env_var() {
        with_env_lock(|| {
            std::env::set_var("DIORAMA_HARD_CAP", "12");
            assert_eq!(super::hard_cap(), 12);
            std::env::remove_var("DIORAMA_HARD_CAP");
        });
    }

    #[test]
    fn hard_cap_invalid_env_var_uses_default() {
        with_env_lock(|| {
            std::env::set_var("DIORAMA_HARD_CAP", "not_a_number");
            assert_eq!(super::hard_cap(), DEFAULT_HARD_CAP);
            std::env::remove_var("DIORAMA_HARD_CAP");
        });
    }

    #[test]
    fn decay_factor_from_env_var() {
        with_env_lock(|| {
            std::env::set_var("DIORAMA_DECAY_FACTOR", "0.5");
            assert!((super::decay_factor() - 0.5).abs() < 0.001);
            std::env::remove_var("DIORAMA_DECAY_FACTOR");
        });
    }

    #[test]
    fn decay_factor_invalid_env_var_uses_default() {
        with_env_lock(|| {
            std::env::set_var("DIORAMA_DECAY_FACTOR", "not_a_float");
            assert!((super::decay_factor() - DEFAULT_DECAY_FACTOR).abs() < 0.001);
            std::env::remove_var("DIORAMA_DECAY_FACTOR");
        });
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
