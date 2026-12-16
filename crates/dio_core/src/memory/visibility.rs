//! What one character could hear, answered from the transcript's own columns.
//!
//! A memory is what a character experienced, not what happened in the story.
//! That distinction needs two facts per line: **where the speaker stood** when
//! it said the line, and **where the listener stood** at that same moment.
//!
//! The first is recorded (`turns.scene_id`, frozen at append time — v32). The
//! second is derived from the character's own recorded moves
//! (`state_history.at_seq`), because a character that says nothing for forty
//! rounds still moves around in them. Together they make the question a
//! predicate rather than a table:
//!
//! ```text
//! hears(R, X) = R.speaker == X                                  // its own words
//!            OR ( R.scene_id ≠ ''                               // speaker placeable
//!                 AND R.scene_id == where(X, R.seq) )           // same room, then
//! ```
//!
//! # Why this replaced the "current positions" comparison
//!
//! The previous rule compared every line against where its speaker stands
//! **now**. A character that moves therefore had all of its older lines
//! re-judged against the new room: lines it said in the tavern became inaudible
//! once it walked into the alley, and the reverse leak was worse — a character
//! arriving in the tavern inherited the last forty rounds said there. Its own
//! doc comment named the fix ("the honest fix is a position column on the
//! turn"), and this module is that fix.
//!
//! # Why there is no "arrived at" term
//!
//! An earlier draft also required `R.user_round >= arrived(X, scene)`, where
//! `arrived` was the start of the character's **last continuous** stay in that
//! scene. It was wrong, and wrong in the direction that costs the most: a
//! character that was in the tavern on round 3, left, and came back on round 8
//! *did* hear round 3, and that term made round 3 invisible to it. Removing the
//! term is not a loss of strictness — `where(X, R.seq)` already answers "was it
//! here at that moment", including on the earlier stay.
//!
//! # Unknown is absent
//!
//! The same direction [`crate::session::position::is_audible`] chose, for the
//! same reason: a character that heard nothing can still say "I do not know",
//! while one that was handed a secret cannot give it back. An empty
//! `turns.scene_id` next to a placed listener is not "everywhere"; it is a line
//! whose speaker had no position on record.
//!
//! The one exception is when **neither** side is placed. A session with no
//! places at all has one room, and there is nowhere else a line could have been
//! said. Reading that as absence would empty the memory of every unmapped
//! session down to the character's own lines — the previous rule avoided that by
//! exempting the user's lines outright, which protected the right sessions for
//! the wrong reason (the user is a speaker like any other).

use crate::session::CharacterId;
use crate::transcript::TurnRecord;

/// A character's own trail through the world, in transcript order.
///
/// Built from `state_history`: each stop is "at this transcript seq, the
/// character was here". `at_seq` is the seq of the newest turn written when the
/// move happened, so a stop is comparable with [`TurnRecord::seq`] directly —
/// no clock, no round arithmetic, no state machine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SceneTrail {
    /// `(at_seq, scene, active)` ascending, `scene` rendered `realm/zone/scene`.
    ///
    /// `active` = 这一刻能不能参与对话（`is_communicative`）。它和位置一起
    /// 决定听不听得见：昏着、睡着、死了的人没有听见任何话。
    stops: Vec<(u64, String, bool)>,
    /// Where the character was before the first recorded stop.
    ///
    /// Two cases, and they are not the same question:
    ///
    /// * **No stops at all** — the character never moved, so its present
    ///   position is also its whole past. This is the common case: the opening
    ///   cast is placed once and stays put.
    /// * **Stops exist** — before the earliest stop the character **was not
    ///   anywhere yet**. It entered the story there, and the lines said before
    ///   it walked in are not its memory, even when they were said in the room
    ///   it entered. Answering with the earliest stop's scene instead — which
    ///   this used to do — hands a newcomer everything said in that room before
    ///   it arrived, which is the inheritance the whole module exists to stop.
    ///
    /// Read it as a branch: a scene is a line of history, a turn is a commit on
    /// it, a move is a checkout, and being bound mid-story is a tag at that
    /// point. A commit before your tag is on the branch, but it is not yours.
    fallback: String,
    /// 场景之外的那道闸：私语名单与心声读者（[`super::privacy`]）。
    ///
    /// 挂在轨迹上，因为轨迹本来就是「这一个观察者的视角」—— 每个判定点都已经
    /// 拿着它。默认是空表：没有私语、没有心声读者，于是 [`judge_turns`] 的判定
    /// 与加这一格之前完全一样，而心声（在 [`Self::perceive`] 里）对谁都剥掉。
    privacy: super::privacy::TurnPrivacy,
    /// 这个世界是不是一屋：地图完全为空（[`crate::session::scene_map`]）。
    ///
    /// 为真时 [`judge_turns`] 不再比较地点 —— 地图上没有地方，就没有「在别处」
    /// 可言，站位列里那些地图之外的地点一律不算。私密那道闸与「昏着听不见」
    /// 照旧：它们不是地点。默认为假，判定与加这一格之前完全一样。
    one_room: bool,
}

impl SceneTrail {
    /// 带上这个世界的私密记录（私语名单、心声读者）。
    #[must_use]
    pub fn with_privacy(mut self, privacy: super::privacy::TurnPrivacy) -> Self {
        self.privacy = privacy;
        self
    }

    /// 标上「这个世界是一屋」（地图完全为空）。见 [`Self::is_one_room`]。
    #[must_use]
    pub fn with_one_room(mut self, one_room: bool) -> Self {
        self.one_room = one_room;
        self
    }

    /// 这条轨迹是不是在一屋里判：地图完全为空，地点不参与判定。
    #[must_use]
    pub fn is_one_room(&self) -> bool {
        self.one_room
    }

    /// 这条轨迹带着的私密记录。
    #[must_use]
    pub fn privacy(&self) -> &super::privacy::TurnPrivacy {
        &self.privacy
    }

    /// `character` 的视角下这些发言是什么样：私语听不见的去掉，心声读不到的
    /// 剥掉。场景规则不在这里判 —— 那是 [`judge_turns`] 的事；两道闸各管一件。
    #[must_use]
    pub fn perceive(&self, character: &CharacterId, turns: Vec<TurnRecord>) -> Vec<TurnRecord> {
        self.privacy.perceive(character, turns)
    }

    /// A trail from `(at_seq, scene)` stops, plus what to answer before them.
    ///
    /// `present` is the character's position now, and it is only consulted when
    /// there are no stops — see the field docs.
    #[must_use]
    pub fn new(mut stops: Vec<(u64, String, bool)>, present: impl Into<String>) -> Self {
        // Stable, because two changes can share an `at_seq` (a move and a
        // wound recorded at the same seq): the later row must win, and a stable
        // sort preserves the store's insertion order for equals.
        stops.sort_by_key(|(at, _, _)| *at);
        let fallback = match stops.first() {
            //  Entered mid-story: nothing before the tag is its memory. Empty
            //  is "not on any branch yet", which `judge_turns` reads as
            //  `Verdict::Unknown` — not heard, and not a lie about why.
            Some(_) => String::new(),
            None => present.into(),
        };
        Self {
            stops,
            fallback,
            privacy: Default::default(),
            one_room: false,
        }
    }

    /// Where the character stood at transcript position `seq`.
    ///
    /// The last stop **strictly before** `seq`. Strict, because `at_seq` is the
    /// seq of the newest turn *already written* when the change happened: the
    /// change had not happened yet while that turn was being said, so the old
    /// place still holds for it and the new one starts with the next turn.
    /// Applying it to the turn it was stamped after would move the character in
    /// a line it had not yet taken.
    #[must_use]
    pub fn scene_at(&self, seq: u64) -> &str {
        match self.stops.partition_point(|(at, _, _)| *at < seq) {
            0 => &self.fallback,
            n => &self.stops[n - 1].1,
        }
    }

    /// Whether this character could take part in the conversation at `seq`.
    ///
    /// The same strict-before convention as [`Self::scene_at`]. No stops means
    /// "never recorded anything", and the conservative answer is `true` —
    /// a character with no history is not thereby asleep.
    #[must_use]
    pub fn active_at(&self, seq: u64) -> bool {
        match self.stops.partition_point(|(at, _, _)| *at < seq) {
            0 => true,
            n => self.stops[n - 1].2,
        }
    }

    /// Whether this character has any recorded move.
    #[must_use]
    pub fn is_unmoved(&self) -> bool {
        self.stops.is_empty()
    }

    /// 这个角色**在任何时刻**有过位置吗。
    ///
    /// 「一屋」只留给这个会话根本没有地点可言的情形：谁都没被落过位。一个人
    /// 有过去的站位、只是这一刻还没到场，不算一屋 —— 那是「入场之前」，对它
    /// 来说那些话不存在。
    #[must_use]
    pub fn was_never_placed(&self) -> bool {
        //  fallback 也算：一个没搬过家的人，它的「现在」就是它的全部过去。
        //  只看 stops 会把它当成从没落过位，于是别人的话全按「一屋」放进来。
        self.fallback.is_empty() && self.stops.iter().all(|(_, scene, _)| scene.is_empty())
    }
}

/// Why one line was or was not shown to one character.
///
/// The vocabulary `turn_visibility.verdict` stores, kept beside the rule so the
/// audit trail cannot drift from the judgement that produced it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The character's own words.
    Own,
    /// Heard: both sides in the same scene at that moment.
    Full,
    /// Not heard: both sides placeable, different scenes.
    Dropped,
    /// Not heard because something could not be placed — this line, or the
    /// character at that moment. A different fact from [`Self::Dropped`], and
    /// the audit keeps them apart: one is a rule working, the other is missing
    /// data.
    Unknown,
}

impl Verdict {
    /// The token stored in `turn_visibility.verdict`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Own => "own",
            Self::Full => "full",
            Self::Dropped => "dropped",
            Self::Unknown => "unknown",
        }
    }

    /// Whether the character could hear the line.
    #[must_use]
    pub fn is_visible(self) -> bool {
        matches!(self, Self::Own | Self::Full)
    }
}

/// Which of `turns` `character` could hear, and why, in order.
///
/// The one rule, in one place: see the module docs. Turning this into a SQL
/// predicate instead would be faster, but it is asked per (character × window)
/// in a process that already holds those rows, and a second implementation of a
/// presence rule is how the two drift.
#[must_use]
pub fn judge_turns<'a>(
    character: &CharacterId,
    turns: &'a [TurnRecord],
    trail: &SceneTrail,
) -> Vec<(&'a TurnRecord, Verdict)> {
    turns
        .iter()
        .map(|t| {
            if &t.speaker == character && trail.privacy.speaker_owns(t) {
                // Its own words, always. A character knows what it said even
                // when nothing can say where it was standing, and filtering
                // those out would make it forget its own lines — a worse lie
                // than remembering something it might not have heard.
                return (t, Verdict::Own);
            }
            if !trail.privacy.may_hear(t, character) {
                // 私语：隐身寄宿者对宿主说的话，或者整句都是心声的玩家发言。
                // 和「在别处」同一个后果 —— 同处一室也没听见。
                return (t, Verdict::Dropped);
            }
            if !trail.active_at(t.seq) {
                // 昏着、睡着、死了：那一刻听不见任何话。它不是「缺数据」
                // （`Unknown`），也不是「在别处」（`Dropped`），但后果一样 ——
                // 这条进不了它的记忆。醒来之后那一段整段没有，与「离开期间
                // 整段没有」同一条规矩。
                return (t, Verdict::Dropped);
            }
            if trail.one_room {
                // 地图完全为空：这个世界只有一间屋子。站位列里写着的地点（状态
                // 结算编的、卡上带的、玩家被挪过的）都不在地图上，场景页上看
                // 不见，不能拿来把人隔开。私语与昏迷已经在上面判过了。
                return (t, Verdict::Full);
            }
            let here = trail.scene_at(t.seq);
            if t.scene_id.is_empty() && trail.was_never_placed() {
                // Neither side is placed: this session has no places at all, so
                // there is nowhere else the line could have been said. That is
                // not "unknown is agreement" — it is the one-room case, and it
                // is the common one: a world whose map was never seeded, where
                // the player and the cast stand nowhere in particular together.
                //
                // Reading it as absence would empty the memory of every
                // unmapped session down to the character's own lines, which is
                // the failure the previous rule avoided by exempting the user's
                // lines outright. Exempting the user was the wrong lever —
                // the user is a speaker like any other — and this is the same
                // protection applied for the right reason.
                return (t, Verdict::Full);
            }
            if t.scene_id.is_empty() || here.is_empty() {
                // One side placed, the other not. Nothing can be said about
                // whether they were together, and absence is not presence.
                return (t, Verdict::Unknown);
            }
            if t.scene_id == here {
                (t, Verdict::Full)
            } else {
                (t, Verdict::Dropped)
            }
        })
        .collect()
}

/// [`judge_turns`] with the unheard ones dropped.
#[must_use]
pub fn visible_turns<'a>(
    character: &CharacterId,
    turns: &'a [TurnRecord],
    trail: &SceneTrail,
) -> Vec<&'a TurnRecord> {
    judge_turns(character, turns, trail)
        .into_iter()
        .filter_map(|(t, verdict)| verdict.is_visible().then_some(t))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::SourceType;
    use crate::session::SessionId;
    use crate::transcript::TurnId;

    const USER: &str = "user_00000001";
    const A: &str = "char_00000002";
    const B: &str = "char_00000003";

    fn turn(seq: u64, speaker: &str, scene: &str) -> TurnRecord {
        TurnRecord {
            id: TurnId::new(format!("T-{seq}")),
            session: SessionId::new("s1"),
            speaker: CharacterId::new(speaker),
            kind: if speaker.starts_with("user_") {
                SourceType::UserMessage
            } else {
                SourceType::CharacterMessage
            },
            body: format!("{speaker}@{scene}"),
            attempt: None,
            seq,
            created_at: None,
            superseded_by: String::new(),
            tool_calls: Vec::new(),
            scene_id: scene.to_string(),
            user_round: seq,
            actor_round: 1,
        }
    }

    fn id(s: &str) -> CharacterId {
        CharacterId::new(s)
    }

    /// 昏着的人一句都听不见：不是缺数据（`Unknown`），是规则（`Dropped`）。
    /// 醒来之后那一段整段没有，与「离开期间整段没有」同一条规矩。
    #[test]
    fn an_unconscious_character_hears_nothing() {
        let turns = vec![
            turn(1, A, "world/tavern/hall"),
            turn(2, A, "world/tavern/hall"),
            turn(3, A, "world/tavern/hall"),
        ];
        //  B 一直站在大厅里，但从头到尾昏着（at_seq=0 = 故事开始前就变了）。
        let trail = SceneTrail::new(
            vec![(0, "world/tavern/hall".to_string(), false)],
            "world/tavern/hall",
        );
        let heard = judge_turns(&id(B), &turns, &trail);
        assert_eq!(
            heard.iter().map(|(t, _)| t.seq).collect::<Vec<_>>(),
            vec![1, 2, 3],
            "三条都要有判定"
        );
        assert!(
            heard
                .iter()
                .all(|(_, verdict)| *verdict == Verdict::Dropped),
            "同处不等于听见：昏着就是没听见"
        );
        assert!(
            visible_turns(&id(B), &turns, &trail).is_empty(),
            "一句都不该进它的窗口"
        );
    }

    #[test]
    fn a_line_is_heard_when_both_sides_are_in_the_same_room() {
        let turns = vec![
            turn(1, A, "world/tavern/hall"),
            turn(2, A, "world/alley/back"),
            turn(3, A, "world/tavern/hall"),
        ];
        // B is in the hall the whole time and never moved.
        let trail = SceneTrail::new(vec![], "world/tavern/hall");
        let heard = visible_turns(&id(B), &turns, &trail);
        assert_eq!(
            heard.iter().map(|t| t.seq).collect::<Vec<_>>(),
            vec![1, 3],
            "only the two hall lines; the alley line is not B's to know"
        );
    }

    #[test]
    fn an_earlier_stay_is_not_forgotten_after_leaving_and_returning() {
        // The case the retracted `arrived` term got wrong: B was in the hall
        // on round 1, left for the alley, and came back on round 3. The round-1
        // line was heard when it was said, and no later move may retract it.
        let turns = vec![
            turn(1, A, "world/tavern/hall"),
            turn(2, A, "world/tavern/hall"),
            turn(3, A, "world/tavern/hall"),
        ];
        // B is in the hall, leaves for the alley after round 1, and is back
        // before round 3. Round 2 is the line it was not there for.
        //
        // The stops are stamped 1 and 2, not 2 and 3: `at_seq` is the newest
        // turn already written when the move happened, so a stamp of 1 means
        // "from turn 2 on" (see `a_change_stamped_at_a_turn_applies_from_the_next_one`).
        let trail = SceneTrail::new(
            vec![
                (0, "world/tavern/hall".to_string(), true),
                (1, "world/alley/back".to_string(), true),
                (2, "world/tavern/hall".to_string(), true),
            ],
            "world/tavern/hall",
        );
        assert_eq!(trail.scene_at(1), "world/tavern/hall");
        assert_eq!(trail.scene_at(2), "world/alley/back");
        let heard = visible_turns(&id(B), &turns, &trail);
        assert_eq!(
            heard.iter().map(|t| t.seq).collect::<Vec<_>>(),
            vec![1, 3],
            "the round-1 line was heard and stays heard; round 2 happened while B was out"
        );
    }

    #[test]
    fn a_newcomer_does_not_inherit_what_was_said_before_it_arrived() {
        // B is bound to the hall after the third line: a tag on that branch,
        // not a checkout of its whole history. The three hall lines come
        // before the tag and are not B's memory — saying otherwise is the
        // inheritance this module exists to stop, and it is the case the
        // retracted `arrived` term was reaching for.
        let turns = vec![
            turn(1, A, "world/tavern/hall"),
            turn(2, A, "world/tavern/hall"),
            turn(3, A, "world/tavern/hall"),
            turn(4, A, "world/tavern/hall"),
        ];
        let trail = SceneTrail::new(vec![(3, "world/tavern/hall".to_string(), true)], "");
        assert_eq!(
            trail.scene_at(1),
            "",
            "before the tag it is on no branch at all"
        );
        assert_eq!(
            trail.scene_at(3),
            "",
            "and the line the tag was stamped after is still before it"
        );
        assert_eq!(
            trail.scene_at(4),
            "world/tavern/hall",
            "from the next line on it is here"
        );
        assert_eq!(
            visible_turns(&id(B), &turns, &trail)
                .iter()
                .map(|t| t.seq)
                .collect::<Vec<_>>(),
            vec![4],
            "only what was said after it walked in"
        );
    }

    #[test]
    fn its_own_words_survive_even_when_the_listener_cannot_be_placed() {
        // B has no place on record; A does. B cannot say where it was when A
        // spoke, but it certainly knows what it said itself.
        let turns = vec![turn(1, B, ""), turn(2, A, "world/tavern/hall")];
        let heard = visible_turns(&id(B), &turns, &SceneTrail::default());
        assert_eq!(heard.len(), 1);
        assert_eq!(heard[0].seq, 1);
    }

    #[test]
    fn an_unplaced_character_hears_nothing_from_others() {
        let turns = vec![turn(1, A, "world/tavern/hall")];
        assert!(visible_turns(&id(B), &turns, &SceneTrail::default()).is_empty());
    }

    #[test]
    fn a_session_with_no_places_is_one_room() {
        // No map, nothing placed: the player and the cast stand nowhere in
        // particular, together. This is the case that must not lose its memory.
        let turns = vec![turn(1, USER, ""), turn(2, A, ""), turn(3, B, "")];
        let heard = visible_turns(&id(B), &turns, &SceneTrail::default());
        assert_eq!(
            heard.len(),
            3,
            "one room: the user, the other character, and B itself"
        );
    }

    #[test]
    fn an_unplaced_line_is_not_one_room_for_somebody_who_has_not_arrived() {
        //  说话人那一行没有坐标、听者还没到场。这不是「一屋」：会话说得出位置
        //  （听者后来落了位），所以这一刻属于「入场之前 + 说不清」，两句都不
        //  成立，一句都不给。
        let turns = vec![turn(1, A, "")];
        let trail = SceneTrail::new(vec![(2, "world/tavern/hall".to_string(), true)], "");
        assert!(visible_turns(&id(B), &turns, &trail).is_empty());
    }

    #[test]
    fn a_placed_character_does_not_hear_an_unplaced_one() {
        // Half the world has places and half does not. That is not "together".
        let turns = vec![turn(1, A, ""), turn(2, A, "world/tavern/hall")];
        let trail = SceneTrail::new(vec![], "world/tavern/hall");
        let heard = visible_turns(&id(B), &turns, &trail);
        assert_eq!(heard.iter().map(|t| t.seq).collect::<Vec<_>>(), vec![2]);
    }

    #[test]
    fn the_users_lines_are_filtered_by_the_users_own_scene() {
        // The user is a speaker like any other: a line said in the alley does
        // not reach a character in the hall.
        let turns = vec![
            turn(1, USER, "world/tavern/hall"),
            turn(2, USER, "world/alley/back"),
        ];
        let trail = SceneTrail::new(vec![], "world/tavern/hall");
        let heard = visible_turns(&id(B), &turns, &trail);
        assert_eq!(heard.iter().map(|t| t.seq).collect::<Vec<_>>(), vec![1]);
    }

    #[test]
    fn a_change_stamped_at_a_turn_applies_from_the_next_one() {
        // `at_seq` is the newest turn **already written** when the move
        // happened, so the move belongs to what comes after it. Applying it to
        // turn 5 itself would walk the character off in a line it was still
        // standing still for.
        let trail = SceneTrail::new(
            vec![
                (0, "world/tavern/hall".to_string(), true),
                (5, "world/alley/back".to_string(), true),
            ],
            "",
        );
        assert_eq!(trail.scene_at(5), "world/tavern/hall");
        assert_eq!(trail.scene_at(6), "world/alley/back");
    }

    /// 隐身寄宿者对宿主说的话：同处一室的第三人也听不见（私语），宿主与它
    /// 自己照常。场景规则不变，只是多了一道名单闸。
    #[test]
    fn a_hidden_residents_line_is_dropped_for_a_bystander_in_the_same_room() {
        use crate::memory::privacy::{PrivacyRow, TurnPrivacy};
        let turns = vec![
            turn(1, A, "world/tavern/hall"),
            turn(2, USER, "world/tavern/hall"),
        ];
        let privacy = TurnPrivacy::new([(
            "T-1".to_string(),
            PrivacyRow {
                audience: Some(vec![id(USER)]),
                inner_readers: Vec::new(),
            },
        )]);
        let trail = SceneTrail::new(vec![], "world/tavern/hall").with_privacy(privacy);
        let heard = judge_turns(&id(B), &turns, &trail);
        assert_eq!(heard[0].1, Verdict::Dropped, "私语对旁人不存在");
        assert_eq!(heard[1].1, Verdict::Full, "玩家的话照常听得见");
        assert_eq!(judge_turns(&id(A), &turns, &trail)[0].1, Verdict::Own);
    }

    // ─── 一屋：地图完全为空 ─────────────────────────────────────────────────

    /// 地图完全为空时没有「在别处」：站位列里那些地图之外的地点（状态结算
    /// 编的、玩家被挪过的）不能把人隔开。owner：「如果场景完全为空（无实际
    /// 有意义的内容），就没有任何视角阻断了」。
    ///
    /// 复现的形状：玩家没落位（用户行 `scene_id` 为空），B 被结算挪到了一个
    /// 地图上不存在的「酒馆」，A 被挪到「巷子」。修之前 B 听不见玩家
    /// （`Unknown`）、也听不见 A（`Dropped`）。
    #[test]
    fn an_empty_map_is_one_room_whatever_the_position_columns_say() {
        let turns = vec![
            turn(1, USER, ""),
            turn(2, A, "world/alley/back"),
            turn(3, USER, ""),
        ];
        let trail = SceneTrail::new(vec![(0, "world/tavern/hall".to_string(), true)], "")
            .with_one_room(true);
        let judged = judge_turns(&id(B), &turns, &trail);
        assert!(
            judged.iter().all(|(_, verdict)| *verdict == Verdict::Full),
            "一屋里谁说的都听得见：{judged:?}"
        );

        //  同一份轨迹不标一屋，就是原来的规则：说明上面放行的确实是这一格。
        let walled = SceneTrail::new(vec![(0, "world/tavern/hall".to_string(), true)], "");
        let judged = judge_turns(&id(B), &turns, &walled);
        assert_eq!(judged[0].1, Verdict::Unknown);
        assert_eq!(judged[1].1, Verdict::Dropped);
    }

    /// 一屋不绕过私语与心声：那不是地点。昏着听不见也照旧 —— 那是身体。
    #[test]
    fn one_room_keeps_the_privacy_gate_and_the_body() {
        use crate::memory::privacy::{PrivacyRow, TurnPrivacy};
        let turns = vec![turn(1, A, ""), turn(2, USER, ""), turn(5, USER, "")];
        let privacy = TurnPrivacy::new([(
            "T-1".to_string(),
            PrivacyRow {
                audience: Some(vec![id(USER)]),
                inner_readers: Vec::new(),
            },
        )]);
        let trail = SceneTrail::new(
            vec![(0, "".to_string(), true), (3, "".to_string(), false)],
            "",
        )
        .with_privacy(privacy)
        .with_one_room(true);
        let judged = judge_turns(&id(B), &turns, &trail);
        assert_eq!(judged[0].1, Verdict::Dropped, "私语对旁人仍然不存在");
        assert_eq!(judged[1].1, Verdict::Full);
        assert_eq!(judged[2].1, Verdict::Dropped, "昏过去之后仍然听不见");
    }
}
