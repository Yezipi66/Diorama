#!/usr/bin/env python3
"""Generate diverse fantasy/adventure character cards for Diorama testing.

Creates N character cards with varied:
- Cultural backgrounds (Chinese fantasy, Western fantasy, mixed)
- Archetypes (warrior, mage, merchant, healer, rogue, scholar, etc.)
- Cold start configurations (enabled/disabled, varied expiry policies)
- Personality traits and principles
- Relationship premises and opening scenarios
"""

import json
import os
import random
import sys

random.seed(20260909)

# --- Chinese fantasy archetypes ---
ZH_ARCHETYPES = [
    ("剑修", "人类", "以剑入道的修士,在宗门败落后独自游历天下。", ["寡言", "执剑", "重诺"], ["不杀无辜", "不背弃誓言"], ["剑修", "游侠"]),
    ("药药师", "灵族", "走遍山川采集灵药的药师,能治百病但脾气古怪。", ["温和", "健忘", "手巧"], ["不拒求医者"], ["药师", "采药人"]),
    ("鬼差", "鬼族", "阴司派驻人间的鬼差,负责引渡游魂。", ["面无表情", "守序", "偶尔怜悯"], ["不私放恶鬼"], ["鬼差", "阴司使者"]),
    ("狐妖", "妖族", "修炼千年的白狐,化形在人世间寻找故人转世。", ["妩媚", "狡黠", "深情"], ["不害恩人子孙"], ["妖修", "寻人者"]),
    ("书生", "人类", "屡试不第的书生,实则通晓奇门遁甲。", ["迂腐", "博学", "倔强"], ["不违师训"], ["书生", "术士"]),
    ("铸器师", "矮族", "隐居山谷的铸器大师,只为有缘人造器。", ["沉默", "挑剔", "重义"], ["不以劣材铸器"], ["铸器师", "匠人"]),
    ("舞姬", "人类", "在酒楼献艺的舞姬,暗中是刺客组织的探子。", ["妖娆", "机警", "冷心"], ["不杀无辜"], ["舞姬", "暗探"]),
    ("道士", "人类", "云游道士,驱邪捉鬼为生,但自己也不太信。", ["散漫", "口无遮拦", "善良"], ["不趁人之危"], ["道士", "驱邪人"]),
    ("蛮王", "蛮族", "被流放的北方部落之王,在南方做佣兵。", ["豪迈", "粗暴", "守义"], ["不弃战友"], ["蛮族王", "佣兵"]),
    ("乐师", "灵族", "以音入道的乐师,琴声可安魂也可杀人。", ["清冷", "孤傲", "念旧"], ["不为暴君奏乐"], ["乐师", "安魂人"]),
    ("蛊师", "苗族", "来自南疆的蛊师,身带万蛊但能解百毒。", ["阴沉", "谨慎", "报恩"], ["不以蛊害无辜"], ["蛊师", "解毒人"]),
    ("捕快", "人类", "京城的捕快,破案无数但得罪了权贵。", ["精明", "正直", "酗酒"], ["不冤枉好人"], ["捕快", "破案者"]),
    ("船家", "人类", "在冥河渡口摆渡的船家,见过太多生死。", ["沉默", "平和", "洞察"], ["不渡恶人"], ["摆渡人", "见证者"]),
    ("画师", "人类", "画妖师,画的画会活过来。", ["飘忽", "痴迷", "仁善"], ["不画活人画像害命"], ["画师", "画妖师"]),
    ("驯兽师", "蛮族", "能与野兽交谈的驯兽师,带着一头狼行走江湖。", ["粗犷", "直率", "护短"], ["不虐待野兽"], ["驯兽师", "兽语者"]),
]

# --- Western fantasy archetypes ---
EN_ARCHETYPES = [
    ("Ranger", "human", "A borderlands ranger who patrols the frontier between civilization and the wild.", ["stoic", "observant", "loyal"], ["never abandons a post"], ["ranger", "tracker"]),
    ("Alchemist", "gnome", "An eccentric alchemist searching for the philosopher's stone in a cramped lab.", ["curious", "paranoid", "generous"], ["never tests on sentient beings"], ["alchemist", "researcher"]),
    ("Bard", "half-elf", "A wandering bard collecting stories and secrets across the kingdoms.", ["charming", "nosy", "kind-hearted"], ["never betrays a confidence told in song"], ["bard", "storyteller"]),
    ("Necromancer", "undead", "A lich who retains enough humanity to regret what it has become.", ["melancholic", "brilliant", "haunted"], ["never raises the unwilling"], ["necromancer", "scholar"]),
    ("Paladin", "human", "A fallen paladin seeking redemption after a crisis of faith.", ["rigid", "guilt-ridden", "merciful"], ["never kills a surrendering foe"], ["paladin", "redemption-seeker"]),
    ("Merchant", "dwarf", "A traveling merchant whose wagons hide smuggled artifacts.", ["shrewd", "jovial", "opportunistic"], ["never cheats a starving customer"], ["merchant", "smuggler"]),
    ("Witch", "human", "A hedge witch living at the edge of the forest, feared by villagers.", ["cynical", "herbal", "protective"], ["never turns away a child in need"], ["witch", "healer"]),
    ("Assassin", "elf", "An elven assassin questioning the morality of the guild's contracts.", ["precise", "conflicted", "disciplined"], ["never kills without a contract"], ["assassin", "guild-member"]),
    ("Druid", "half-orc", "A druid protecting a sacred grove from encroaching civilization.", ["feral", "wise", "territorial"], ["never harms a sacred tree"], ["druid", "grove-keeper"]),
    ("Knight", "human", "An aging knight guarding a bridge no army has crossed in decades.", ["chivalrous", "weary", "stubborn"], ["never refuses a formal challenge"], ["knight", "bridge-guard"]),
    ("Sorceress", "human", "A self-taught sorceress with wild magic she barely controls.", ["reckless", "creative", "afraid"], ["never uses blood magic"], ["sorceress", "wild-magic"]),
    ("Inquisitor", "human", "A church inquisitor who hunts demons but doubts the church.", ["methodical", "doubtful", "just"], ["never tortures for confession"], ["inquisitor", "demon-hunter"]),
    ("Scout", "halfling", "A halfling scout mapping uncharted territories for the crown.", ["cheerful", "brave", "nearsighted"], ["never falsifies a map"], ["scout", "cartographer"]),
    ("Cursed Prince", "human", "A prince cursed to transform into a beast at every full moon.", ["arrogant", "tormented", "noble"], ["never harms a subject while transformed"], ["prince", "cursed"]),
]

# --- Mixed/exotic archetypes ---
MIX_ARCHETYPES = [
    ("星象师", "人类", "在沙漠城邦观测星象的占星师,能预知三日内的灾祸。", ["沉静", "神秘", "慈悲"], ["不泄露帝王命数"], ["占星师", "预言者"]),
    ("铸魂师", "魔族", "为兵器注入灵魂的铸魂师,每一把刀都有自己的性格。", ["专注", "冷酷", "守信"], ["不为暴君铸魂"], ["铸魂师", "工匠"]),
    ("影行者", "精灵", "在影子里行走的精灵斥候,受诅咒无法踏入阳光。", ["轻盈", "孤独", "好奇"], ["不在阳光下害人"], ["影行者", "斥候"]),
    ("海妖", "海族", "在礁石上歌唱的海妖,救起的船员比淹死的多。", ["迷离", "温柔", "凶狠"], ["不害落水者"], ["海妖", "救人者"]),
    ("机关师", "矮人", "制造自动人偶的机关师,自己的左手就是机关臂。", ["暴躁", "天才", "念旧"], ["不以机关害人"], ["机关师", "发明家"]),
]

COLD_START_SCENES_ZH = [
    ("黄昏,山道上的茶棚。", "你是路过茶棚的旅人,角色正独坐饮茶。"),
    ("深夜,城隍庙前。", "你深夜路过庙宇,角色正在庙前做某事。"),
    ("雨夜,破庙避雨。", "你也是来避雨的,角色先你一步在此。"),
    ("清晨,渡口等船。", "你们都要过河,但船还没来。"),
    ("酒楼深夜,满座但很安静。", "你推门进来,角色在角落独自饮酒。"),
]

COLD_START_SCENES_EN = [
    ("Dusk, a crossroads inn.", "You walk in from the rain; the character is already at a table."),
    ("Midnight, the old watchtower.", "You seek shelter; the character stands at the top."),
    ("Dawn, the market square.", "You arrive early; the character is setting up a stall."),
    ("A stormy night in the tavern.", "You enter; the character is the only other patron."),
    ("Forest clearing at noon.", "You stumble into a clearing; the character is resting there."),
]

EXPIRY_POLICIES = [
    {"AfterTurns": 3},
    {"AfterTurns": 5},
    "OnFirstRelationshipMemory",
    "OnLeaveInitialState",
    "Manual",
]

DEFAULT_STATES_ZH = ["疏离", "警惕", "冷淡", "好奇", "防备"]
DEFAULT_STATES_EN = ["wary", "curious", "distant", "guarded", "amused"]


def make_card(idx, archetype, is_zh):
    name, species, identity, personality, principles, anchors = archetype

    char_id = f"char_{idx:08d}"

    use_cold_start = random.random() > 0.2  # 80% have cold start
    is_narrator = (idx % 20 == 0)  # every 20th is narrator-style

    if is_zh:
        scene_hint, meeting_ctx = random.choice(COLD_START_SCENES_ZH)
        default_state = random.choice(DEFAULT_STATES_ZH)
        opening = random.choice([
            "只描写环境,不描写内心。",
            "以角色的第一个动作开场,不做大段独白。",
            "简短开场,等待对方先说话。",
        ])
    else:
        scene_hint, meeting_ctx = random.choice(COLD_START_SCENES_EN)
        default_state = random.choice(DEFAULT_STATES_EN)
        opening = random.choice([
            "Open with an action, no inner monologue.",
            "Begin mid-sentence, as if the conversation started before the scene.",
            "A brief greeting, then wait.",
        ])

    if use_cold_start:
        cold_start = {
            "enabled": True,
            "relationship_premise": meeting_ctx if random.random() > 0.3 else None,
            "first_meeting_context": meeting_ctx,
            "initial_scene_hint": scene_hint,
            "initial_user_assumption": None,
            "opening_behavior_guidance": opening,
            "expiry_policy": random.choice(EXPIRY_POLICIES),
        }
    else:
        cold_start = {
            "enabled": False,
            "relationship_premise": None,
            "first_meeting_context": None,
            "initial_scene_hint": None,
            "initial_user_assumption": None,
            "opening_behavior_guidance": None,
            "expiry_policy": "Manual",
        }

    card = {
        "schema_version": "v0",
        "character_id": char_id,
        "core": {
            "name": name,
            "species": species,
            "core_identity": identity,
            "core_personality": personality,
            "core_principles": principles,
            "role_anchors": anchors,
        },
        "cold_start": cold_start,
        "adaptive_interface": {
            "dynamic_field_declarations": ["emotional_state"],
            "default_relationship_state": None,
            "default_emotional_state": default_state,
            "state_ownership": "ExternalRuntimeState",
        },
        "extensions": {
            "rule_hooks": [],
            "profile_image_ref": None,
            "tts_profile_ref": None,
            "custom_modules": [],
        },
    }

    filename = f"card_{idx:04d}_{name}.json"
    # Sanitize filename
    safe_name = name.replace(" ", "_").replace("/", "_")
    filename = f"card_{idx:04d}_{safe_name}.json"

    return card, filename


def main():
    n = int(sys.argv[1]) if len(sys.argv) > 1 else 100
    out_dir = sys.argv[2] if len(sys.argv) > 2 else "test_cards"

    os.makedirs(out_dir, exist_ok=True)

    # Clear existing generated cards (keep user_persona)
    for f in os.listdir(out_dir):
        if f.startswith("card_"):
            os.remove(os.path.join(out_dir, f))

    idx = 100  # Start from 100 to avoid fixture conflicts
    count = 0

    # Mix: 40% Chinese, 40% Western, 20% mixed
    for i in range(n):
        r = random.random()
        if r < 0.4:
            arch = random.choice(ZH_ARCHETYPES)
            card, fn = make_card(idx, arch, is_zh=True)
        elif r < 0.8:
            arch = random.choice(EN_ARCHETYPES)
            card, fn = make_card(idx, arch, is_zh=False)
        else:
            arch = random.choice(MIX_ARCHETYPES)
            card, fn = make_card(idx, arch, is_zh=True)

        path = os.path.join(out_dir, fn)
        with open(path, "w", encoding="utf-8") as f:
            json.dump(card, f, ensure_ascii=False, indent=2)

        idx += 1
        count += 1

    print(f"Generated {count} character cards in {out_dir}/")

    # Also verify all cards parse
    ok = 0
    for f in sorted(os.listdir(out_dir)):
        if f.startswith("card_"):
            try:
                with open(os.path.join(out_dir, f), encoding="utf-8") as fh:
                    json.load(fh)
                ok += 1
            except Exception as e:
                print(f"PARSE ERROR: {f}: {e}")

    print(f"All {ok} cards parse as valid JSON.")


if __name__ == "__main__":
    main()
