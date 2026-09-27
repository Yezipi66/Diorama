//! What a character says while writing a memory down, and what the user is
//! shown instead of the tool call (M5, M6).
//!
//! # Two different sentences, for two different audiences
//!
//! ⭐ Writing a memory is an **action the character performs in the scene**, so
//! it needs a line in the fiction. Which line depends on who is speaking, and
//! two audiences are waiting for different things:
//!
//! * the **model** gets a short in-fiction acknowledgement, because it has to
//!   keep acting as the character and a tool-shaped reply would break that
//!   ([`for_model`]);
//! * the **user** gets a line attributed to the character, because a tool call
//!   appearing in a chat window is the one thing that breaks the fiction
//!   outright — the user is looking at a roleplay, not at an API trace
//!   ([`for_user`]).
//!
//! # The phrasing is bound to personality, never to state
//!
//! ⭐ Read from the character card's `core_personality`, and **not** from
//! current mood, health or relationships. This is a deliberate constraint the
//! Owner set: a character's *manner* of noting something down is a habit, and a
//! habit does not change because they are upset. Tying the line to state would
//! also produce the exact failure the Owner warned about — a blunt,
//! unforgiving character handed a soft, wistful line because it was sad that
//! round. The classification below is therefore a pure function of the card, and
//! [`classify`] takes nothing else.
//!
//! The temper classes are ordered by how they were drawn, and a character
//! matches the **first** one that fits rather than the best-scoring one. A
//! character described as both 冷硬 and 沉静 is a stoic, not a contest between
//! two adjectives: the first class in the table is the one a reader would have
//! named first, and making the outcome depend on how many synonyms a card
//! happens to carry would make the phrasing unstable across edits to a card
//! that did not mean to change anything.

use dio_core::CharacterCard;

/// How many phrasings each class offers.
///
/// ⭐ More than one so a character does not say the same words every time it
/// remembers something. The set is deliberately small: a large one would start
/// carrying meaning of its own, and a phrase a character uses for *every*
/// memory becomes a tic rather than a voice.
const PHRASES: usize = 4;

/// The temper a card's personality reads as.
///
/// ⭐ Five classes, not a scale. A scale would have to interpolate between
/// 「冷硬」 and 「温柔」, and the interpolation is the bug: there is no line that
/// is half a blunt soldier's and half a courtier's, so a midpoint would be
/// invented text that fits nobody. Discrete classes mean every line handed to a
/// user is a line some class was actually written for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Temper {
    /// Few words, no self-absorption, action before feeling.
    Stoic,
    /// Blunt, direct, unimpressed.
    Blunt,
    /// Watchful, precise, economical.
    Wary,
    /// Warm, other-directed, inclined to soften.
    Gentle,
    /// Anything the table does not recognise.
    Plain,
}

/// A keyword in a card's personality, and the class it votes for.
///
/// ⭐ The keyword lists are read from the card rather than inferred, and each
/// class lists **only** words that unambiguously carry it. That is what keeps a
/// hard soldier out of the gentle bank: 冷硬, 刚烈, 寡言, 木讷 and 不苟言笑
/// are all in the stoic list and none of them appear in the gentle one, so a
/// card carrying any of them cannot reach [`Temper::Gentle`] unless it *also*
/// names a gentle word — and then the ordering decides, not a tally.
///
/// The keyword table is the design. Anything not listed is [`Temper::Plain`],
/// which is a real answer rather than a failure: an unrecognised personality
/// gets a neutral line, and a neutral line is wrong for nobody.
const TEMPER_KEYWORDS: &[(Temper, &[&str])] = &[
    (
        Temper::Stoic,
        &[
            "冷硬",
            "刚烈",
            "寡言",
            "木讷",
            "不苟言笑",
            "沉默",
            "沉默寡言",
            "坚忍",
            "沉稳",
            "克制",
            "倔",
            "执拗",
            " hardened",
            " stoic",
            " taciturn",
        ],
    ),
    (
        Temper::Blunt,
        &[
            "直率", "豪爽", "粗犷", "莽撞", "急躁", "暴躁", "爽利", "不耐", " blunt", " gruff",
        ],
    ),
    (
        Temper::Wary,
        // ⭐ No compound of an earlier class's keyword. `寡言多疑` is the
        // obvious one to want here, and it cannot be: 寡言 classifies to
        // [`Temper::Stoic`], which is consulted first, so listing the compound
        // would be a keyword that never fires. A card saying 寡言多疑 reads as
        // a stoic who is also suspicious, which is what it will get.
        &["多疑", "戒备", "阴沉", "警惕", "谨慎", "狡黠", "阴沉多疑"],
    ),
    (
        Temper::Gentle,
        &[
            "温和", "温柔", "体贴", "腼腆", "善良", "心软", "柔顺", "和善", "关切", "细腻", "优柔",
            " gentle", " soft", " kind",
        ],
    ),
];

/// ⭐ Bilingual-ready: the acknowledgement the **model** reads after its write
/// landed, one per temper.
///
/// Kept separate from the user line on purpose. The model needs to be told the
/// write happened in the fiction so it continues in character; the user needs
/// to see a line that reads as the character acting. Merging them would make
/// one of the two audiences read a sentence written for the other.
static MODEL_LINES: [(Temper, [&str; PHRASES]); 5] = [
    (
        Temper::Stoic,
        [
            "（你把这一笔记在心里，什么也没说。）",
            "（你在心里过了一遍，便不再想它。）",
            "（你把它搁在心上，像搁下一件工具。）",
            "（这一笔落定了，你继续手上的事。）",
        ],
    ),
    (
        Temper::Blunt,
        [
            "（你把事情记下了，没多说什么。）",
            "（你干脆利落地记了一笔。）",
            "（你记下了，然后就把话岔开了。）",
            "（这一笔你记得干脆。）",
        ],
    ),
    (
        Temper::Wary,
        [
            "（你把它记在心里，目光没有移开。）",
            "（你记下了这一笔，连同你看见的其余部分。）",
            "（你把它收好，什么也没有多问。）",
            "（你记住了，并且留了心。）",
        ],
    ),
    (
        Temper::Gentle,
        [
            "（你轻轻把这一件事记在了心里。）",
            "（你想着这件事，把它记下了。）",
            "（你记下了，也在心里替对方留了一席。）",
            "（你把这一笔收好，抬头时神色已经平了。）",
        ],
    ),
    (
        Temper::Plain,
        [
            "（你把这件事记了下来。）",
            "（你记下了这一件事。）",
            "（这一件被记下了。）",
            "（你记了一笔，然后继续。）",
        ],
    ),
];

/// ⭐ Bilingual-ready: the line the **user** sees in place of the tool call.
///
/// The tool name and the arguments appear nowhere here, and that is the whole
/// point of M6: a user watching a roleplay should not be able to tell that a
/// database write happened at all. The lines are in the fiction and describe
/// the character's action, which is also why they are per-temper rather than
/// one shared line — a shared line would be a caption, and a caption is the
/// thing that tells a reader they are watching a system.
static USER_LINES: [(Temper, [&str; PHRASES]); 5] = [
    (
        Temper::Stoic,
        [
            "嗯……（仿佛若有所思地记着什么）",
            "（他没作声，像是把一件事收进了心里）",
            "（她停了一瞬，什么也没说出口）",
            "（他垂下眼，那点事已经记住了）",
        ],
    ),
    (
        Temper::Blunt,
        [
            "（他把这一件事记下了，语气平淡）",
            "（她干脆地把这一笔记在心里）",
            "（他记下来，接着说别的事）",
            "（她没把这事当回事，却记住了）",
        ],
    ),
    (
        Temper::Wary,
        [
            "（他记下了，视线却没有移开）",
            "（她把这一笔收好，什么也没多问）",
            "（他记下了，也留了心）",
            "（她记住了这一件事，和它周围的其余）",
        ],
    ),
    (
        Temper::Gentle,
        [
            "（她轻轻把这一件事记在了心里）",
            "（她想着这件事，把它记下了）",
            "（他把这一件事收好，神色未变）",
            "（她记下了，也替对方留了一席）",
        ],
    ),
    (
        Temper::Plain,
        [
            "（她把这件事记了下来）",
            "（他记下这一件事）",
            "（这一件被记下了）",
            "（他记了一笔，然后继续）",
        ],
    ),
];

/// Read a card's temper from its `core_personality`.
///
/// ⭐ Card only. Takes no state, no mood and no relationship, for the reason the
/// module header gives: phrasing is a habit, and a habit that changes with the
/// weather is not a habit — and it is how a hard soldier ends up delivered a
/// soft line.
///
/// First match wins, in the order [`TEMPER_KEYWORDS`] is written. A card with
/// no personality at all, or one whose words are all unrecognised, is
/// [`Temper::Plain`].
pub fn classify(card: &CharacterCard) -> Temper {
    let personality = card.core.core_personality.join(" ");
    classify_words(&personality)
}

/// Classify from a personality string, for callers that hold the words rather
/// than a card.
///
/// Split out so the decision is testable on its own: the interesting cases are
/// all about which words win, and building a whole card to ask that question
/// would bury it.
pub fn classify_words(personality: &str) -> Temper {
    let lowered = personality.to_lowercase();
    for (temper, keywords) in TEMPER_KEYWORDS {
        if keywords.iter().any(|k| lowered.contains(k)) {
            return *temper;
        }
    }
    Temper::Plain
}

/// The line the model reads after a write landed, for a card's temper.
///
/// ⭐ `salt` varies the choice so a character does not repeat itself. It is a
/// caller-supplied number rather than a clock or a random draw, so the same
/// write produces the same line on a re-run — a test that asserts a line can
/// assert *that* line, and a replay of a session does not change its own
/// transcript.
pub fn for_model(card: &CharacterCard, salt: u64) -> &'static str {
    pick(&MODEL_LINES, classify(card), salt)
}

/// The line the user sees in place of the tool call, for a card's temper.
///
/// ⭐ This is M6's payload: the tool name, the arguments and the stored body are
/// all absent, and what remains reads as the character acting. The line is
/// chosen by temper, so a blunt character's acknowledgement is blunt.
pub fn for_user(card: &CharacterCard, salt: u64) -> &'static str {
    pick(&USER_LINES, classify(card), salt)
}

/// Choose one phrase of the set for `temper`.
fn pick(table: &'static [(Temper, [&str; PHRASES])], temper: Temper, salt: u64) -> &'static str {
    table
        .iter()
        .find(|(t, _)| *t == temper)
        .map(|(_, phrases)| phrases[(salt as usize) % PHRASES])
        .unwrap_or_else(|| {
            // Unreachable while every `Temper` has a row; a neutral line is the
            // right thing to return anyway, because a missing row must not take
            // a chat turn down with it.
            table
                .iter()
                .find(|(t, _)| *t == Temper::Plain)
                .map(|(_, phrases)| phrases[0])
                .unwrap_or("")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(personality: &[&str]) -> CharacterCard {
        serde_json::from_value(serde_json::json!({
            "schema_version": "v0",
            "character_id": "char_00000101",
            "core": {
                "name": "某",
                "species": "人类",
                "core_identity": "x",
                "core_personality": personality,
            }
        }))
        .unwrap()
    }

    // ---- the hard-soldier rule --------------------------------------------

    /// ⭐ The rule the Owner set explicitly: a hard, blunt character must never
    /// be handed a soft line. Asserted on the words themselves, so a later edit
    /// that moves 冷硬 out of the stoic list fails here rather than in a play
    /// test months later.
    #[test]
    fn a_hard_soldier_is_never_classed_gentle() {
        for words in [
            vec!["冷硬"],
            vec!["刚烈", "寡言"],
            vec!["沉默寡言", "不苟言笑"],
            vec!["粗犷", "豪爽"],
            vec!["直率", "暴躁"],
            vec!["坚忍", "倔强"],
        ] {
            let temper = classify_words(&words.join(" "));
            assert_ne!(
                temper,
                Temper::Gentle,
                "a card reading {words:?} must not be gentle: the Owner called this \
                 out as the failure to avoid"
            );
        }
    }

    /// ⭐ And the softer half of the same rule, stated as a property over the
    /// line tables rather than over the classification: **no line in the gentle
    /// bank appears anywhere in another bank**. If the banks ever overlap, a
    /// misclassification becomes a tone error the user sees, so the tables are
    /// checked for disjointness directly.
    #[test]
    fn the_line_banks_are_pairwise_disjoint() {
        for (name, table) in [("model", &MODEL_LINES), ("user", &USER_LINES)] {
            for (i, (temper_a, bank_a)) in table.iter().enumerate() {
                for (temper_b, bank_b) in table.iter().skip(i + 1) {
                    for line in bank_a {
                        assert!(
                            !bank_b.contains(line),
                            "{name} banks {temper_a:?} and {temper_b:?} share {line:?}: \
                             a misclassified character would be given another \
                             class's voice"
                        );
                    }
                }
            }
        }
    }

    /// ⭐ A blunt soldier's user line contains none of the tender markers the
    /// gentle bank is built from. Belt-and-braces with the disjointness test
    /// above, and the one that would actually catch a line *authored* into the
    /// wrong bank.
    #[test]
    fn no_line_outside_the_gentle_bank_carries_a_tender_marker() {
        const TENDER: [&str; 5] = ["轻轻", "温柔", "体贴", "柔顺", "和善"];
        for (temper, bank) in &USER_LINES {
            if *temper == Temper::Gentle {
                continue;
            }
            for line in bank {
                for marker in TENDER {
                    assert!(
                        !line.contains(marker),
                        "{temper:?} line {line:?} carries the tender marker {marker:?}"
                    );
                }
            }
        }
    }

    // ---- classification ---------------------------------------------------

    #[test]
    fn each_class_is_reachable_from_its_own_words() {
        for (temper, keywords) in TEMPER_KEYWORDS {
            for keyword in *keywords {
                assert_eq!(
                    classify_words(keyword),
                    *temper,
                    "{keyword:?} was listed under {temper:?} but does not classify to it"
                );
            }
        }
    }

    /// First match wins, so the outcome does not depend on how many synonyms a
    /// card happens to carry — editing a card to add a word must not change the
    /// voice it already had.
    #[test]
    fn ordering_decides_and_a_tally_does_not() {
        // One gentle word against two stoic words: still stoic, because the
        // stoic row comes first.
        assert_eq!(
            classify_words("冷硬 寡言 温柔"),
            Temper::Stoic,
            "a card that reads stoic first reads stoic, however many gentle words follow"
        );
    }

    #[test]
    fn an_unrecognised_or_empty_personality_is_plain() {
        assert_eq!(classify_words(""), Temper::Plain);
        assert_eq!(classify_words("第二章式"), Temper::Plain);
        assert_eq!(classify(&card(&[])), Temper::Plain);
    }

    #[test]
    fn english_words_classify_too() {
        assert_eq!(classify_words("a hardened veteran"), Temper::Stoic);
        assert_eq!(classify_words("kind and gentle"), Temper::Gentle);
    }

    // ---- the lines --------------------------------------------------------

    #[test]
    fn a_card_selects_its_own_bank() {
        let soldier = card(&["冷硬", "寡言"]);
        let courtier = card(&["温和", "体贴"]);
        for salt in 0..8 {
            let a = for_user(&soldier, salt);
            let b = for_user(&courtier, salt);
            assert_ne!(a, b, "two different tempers, two different voices");
            let gentle: Vec<&str> = USER_LINES
                .iter()
                .find(|(t, _)| *t == Temper::Gentle)
                .map(|(_, b)| b.to_vec())
                .unwrap();
            assert!(
                !gentle.contains(&a),
                "the soldier was handed a courtier's line: {a}"
            );
        }
    }

    #[test]
    fn salt_varies_the_line_and_the_same_salt_repeats_it() {
        let c = card(&["温和"]);
        let first = for_user(&c, 3);
        assert_eq!(
            first,
            for_user(&c, 3),
            "a replay must not change its own line"
        );
        let others: Vec<&str> = (0..PHRASES as u64).map(|s| for_user(&c, s)).collect();
        assert!(
            others.iter().any(|l| *l != first),
            "the bank offers {PHRASES} lines and salt picks among them"
        );
    }

    /// ⭐ M6's actual requirement: a user watching the scene sees no trace of
    /// the mechanism. The tool name, the argument names and the stored body all
    /// have to be absent from every line the user can be shown.
    #[test]
    fn no_user_line_mentions_the_tool_or_its_arguments() {
        for (temper, bank) in &USER_LINES {
            for line in bank {
                for leak in [
                    "write_own_memory",
                    "actor_id",
                    "action",
                    "outcome",
                    "char_",
                    "tool",
                ] {
                    assert!(
                        !line.contains(leak),
                        "{temper:?} line {line:?} leaks {leak:?} into the user's view"
                    );
                }
            }
        }
    }

    /// The model-side line and the user-side line are not the same sentence, so
    /// one audience is never handed the other's text.
    #[test]
    fn the_model_and_user_lines_are_different_sentences() {
        let c = card(&["沉静"]);
        for salt in 0..8 {
            assert_ne!(for_model(&c, salt), for_user(&c, salt));
        }
    }
}
