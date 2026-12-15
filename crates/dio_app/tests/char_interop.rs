use std::io::{Cursor, Write};

use dio_app::char_interop::{
    import_character_bytes, import_character_file, parse_charx, parse_json, parse_png,
    replace_macros, CharInteropError, MAX_INPUT_BYTES,
};
use serde_json::{json, Value};
use zip::write::SimpleFileOptions;

fn card_v1(name: &str) -> Value {
    json!({
        "name": name,
        "description": "{{char}} meets {{user}}.{{// hidden}} {{unknown}}",
        "personality": "curious",
        "scenario": "a bookshop",
        "first_mes": "Hello {{user}}",
        "mes_example": "{{char}}: Welcome{{comment: remove this}}",
        "creator_notes": "author's note",
        "system_prompt": "formatting instructions must not become character prose",
        "post_history_instructions": "jailbreak instructions must not become character prose"
    })
}

fn chunk(bytes: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    bytes.extend_from_slice(&(data.len() as u32).to_be_bytes());
    bytes.extend_from_slice(kind);
    bytes.extend_from_slice(data);
    // The parser deliberately treats a PNG as a bounded chunk container; test
    // fixtures need no valid pixels or CRC implementation.
    bytes.extend_from_slice(&0u32.to_be_bytes());
}

fn text_chunk(keyword: &str, value: &str) -> Vec<u8> {
    let mut data = keyword.as_bytes().to_vec();
    data.push(0);
    data.extend_from_slice(value.as_bytes());
    data
}

fn png(chunks: Vec<([u8; 4], Vec<u8>)>) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut bytes, b"IHDR", &[0; 13]);
    for (kind, data) in chunks {
        chunk(&mut bytes, &kind, &data);
    }
    chunk(&mut bytes, b"IEND", &[]);
    bytes
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for group in bytes.chunks(3) {
        let n = ((group[0] as u32) << 16)
            | ((*group.get(1).unwrap_or(&0) as u32) << 8)
            | *group.get(2).unwrap_or(&0) as u32;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if group.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if group.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

fn charx(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let cursor = Cursor::new(Vec::new());
    let mut writer = zip::ZipWriter::new(cursor);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in entries {
        writer.start_file(*name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn v1_imports_common_fields_and_keeps_raw_json() {
    let original = card_v1("Ada");
    let dto = parse_json(serde_json::to_string(&original).unwrap().as_bytes(), "Lin", None).unwrap();
    assert_eq!(dto.name, "Ada");
    assert_eq!(dto.description, "Ada meets Lin. ");
    assert_eq!(dto.personality, "curious");
    assert_eq!(dto.scenario, "a bookshop");
    assert_eq!(dto.first_mes, "Hello Lin");
    assert_eq!(dto.mes_example, "Ada: Welcome");
    assert_eq!(dto.creator_notes, "author's note");
    assert_eq!(dto.raw_json, original, "raw JSON retains the discarded formatting fields");
    assert!(dto.main_image.is_none());
    assert!(dto.world_book_entries.is_empty());
}

#[test]
fn v2_unwraps_data_for_fields_and_imports_world_book_without_flattening() {
    let original = json!({
        "spec": "chara_card_v2",
        "spec_version": "2.0",
        "data": {
            "name": "V2 Name",
            "description": "v2",
            "alternate_greetings": ["Hi {{user}}", "{{char}} waves"],
            "character_book": {
                "name": "Setting",
                "entries": [{
                    "keys": ["inn"], "content": "The inn is old", "enabled": true,
                    "extensions": {"unknown_future_setting": 42}
                }],
                "extensions": {"book_level": true}
            }
        }
    });
    let dto = parse_json(original.to_string().as_bytes(), "Player", None).unwrap();
    assert_eq!(dto.name, "V2 Name");
    assert_eq!(dto.alternate_greetings, ["Hi Player", "V2 Name waves"]);
    assert_eq!(dto.raw_json, original);
    assert_eq!(dto.world_book_entries[0]["extensions"]["unknown_future_setting"], 42);
    assert_eq!(dto.world_book_entries[0]["content"], "The inn is old");
}

#[test]
fn v3_reads_aliases_and_all_normalized_prose() {
    let original = json!({
        "spec": "chara_card_v3", "spec_version": "3.0",
        "data": {
            "name": "V3", "aliases": ["Third", "Three"],
            "description": "d", "personality": "p", "scenario": "s",
            "mes_example": "m", "first_mes": "f", "creator_notes": "n"
        }
    });
    let dto = import_character_bytes(original.to_string().as_bytes(), "u").unwrap();
    assert_eq!(dto.aliases, ["Third", "Three"]);
    assert_eq!((dto.description.as_str(), dto.personality.as_str(), dto.scenario.as_str()), ("d", "p", "s"));
    assert_eq!((dto.mes_example.as_str(), dto.first_mes.as_str(), dto.creator_notes.as_str()), ("m", "f", "n"));
}

#[test]
fn png_chara_metadata_imports_and_preserves_original_image() {
    let bytes = png(vec![(*b"tEXt", text_chunk("chara", &base64(card_v1("Png").to_string().as_bytes())))]);
    let dto = parse_png(&bytes, "u").unwrap();
    assert_eq!(dto.name, "Png");
    assert_eq!(dto.main_image.unwrap().data, bytes);
}

#[test]
fn ccv3_wins_over_chara_even_when_chara_appears_first_and_is_invalid() {
    let v3 = json!({"spec":"chara_card_v3", "data": card_v1("New")});
    let bytes = png(vec![
        (*b"tEXt", text_chunk("chara", "not base64!")),
        (*b"tEXt", text_chunk("ccv3", &base64(v3.to_string().as_bytes()))),
    ]);
    let dto = import_character_bytes(&bytes, "u").unwrap();
    assert_eq!(dto.name, "New");
    assert_eq!(dto.raw_json["spec"], "chara_card_v3");
}

#[test]
fn apng_animation_chunks_do_not_hide_metadata() {
    let bytes = png(vec![
        (*b"acTL", vec![0; 8]),
        (*b"fcTL", vec![0; 26]),
        (*b"tEXt", text_chunk("chara", &base64(card_v1("Animated").to_string().as_bytes()))),
        (*b"fdAT", vec![0, 0, 0, 1, 2, 3]),
    ]);
    let dto = parse_png(&bytes, "u").unwrap();
    assert_eq!(dto.name, "Animated");
    let image = dto.main_image.unwrap();
    assert_eq!(image.name, "main.apng");
    assert_eq!(image.data, bytes);
}

#[test]
fn invalid_base64_json_and_truncated_png_are_errors() {
    let bad64 = png(vec![(*b"tEXt", text_chunk("chara", "%%%"))]);
    assert!(matches!(parse_png(&bad64, "u"), Err(CharInteropError::InvalidBase64(_))));
    let bad_json = png(vec![(*b"tEXt", text_chunk("chara", &base64(b"{broken")))]);
    assert!(matches!(parse_png(&bad_json, "u"), Err(CharInteropError::InvalidJson(_))));
    assert!(matches!(parse_json(b"{broken", "u", None), Err(CharInteropError::InvalidJson(_))));
    assert!(matches!(parse_json(b"[]", "u", None), Err(CharInteropError::InvalidJson(_))));
    assert!(matches!(parse_json(br#"{"name":42}"#, "u", None), Err(CharInteropError::MissingName)));
    let mut truncated = png(vec![]);
    truncated.truncate(truncated.len() - 3);
    assert!(matches!(parse_png(&truncated, "u"), Err(CharInteropError::InvalidFormat(_))));
    assert!(matches!(import_character_bytes(&vec![0; MAX_INPUT_BYTES as usize + 1], "u"), Err(CharInteropError::TooLarge { .. })));
}

#[test]
fn macro_replacement_is_mechanical_and_removes_unterminated_controls() {
    assert_eq!(replace_macros("{{char}}/{{ user }}", "A", "U"), "A/U");
    assert_eq!(replace_macros("x{{// a }}y{{comment: b }}z{{if a}}q{{/if}}", "A", "U"), "xyzq");
    assert_eq!(replace_macros("ordinary {braces} stay", "A", "U"), "ordinary {braces} stay");
    assert_eq!(replace_macros("keep this{{char", "A", "U"), "keep this");
}

#[test]
fn charx_reads_root_card_main_image_and_emotions() {
    let bytes = charx(&[
        ("card.json", json!({"spec":"chara_card_v3", "data":card_v1("Zip")}).to_string().as_bytes()),
        ("assets/icon/main.png", b"main image"),
        ("assets/ccdefault.png", b"fallback must not win"),
        ("assets/emotions/happy.webp", b"happy"),
        ("emotions/sad.png", b"sad"),
        ("assets/other/readme.txt", b"not an emotion image"),
    ]);
    let dto = parse_charx(Cursor::new(bytes), "u").unwrap();
    assert_eq!(dto.name, "Zip");
    assert_eq!(dto.main_image.unwrap().data, b"main image");
    assert_eq!(dto.emotion_assets.len(), 2);
    assert_eq!(dto.emotion_assets[0].data, b"happy");
    assert_eq!(dto.emotion_assets[1].data, b"sad");
}

#[test]
fn charx_icon_main_wins_over_ccdefault_and_ccdefault_is_fallback() {
    let card = card_v1("Zip").to_string();
    let with_main = charx(&[("card.json", card.as_bytes()), ("ccdefault", b"default"), ("icon", b"icon")]);
    assert_eq!(parse_charx(Cursor::new(with_main), "u").unwrap().main_image.unwrap().data, b"icon");
    let fallback = charx(&[("card.json", card.as_bytes()), ("ccdefault", b"default")]);
    let image = parse_charx(Cursor::new(fallback), "u").unwrap().main_image.unwrap();
    assert_eq!(image.data, b"default");
    assert_eq!(image.media_type, "image/png");
}

#[test]
fn charx_rejects_path_traversal_before_reading_assets() {
    for bad in ["../outside.png", "/absolute.png", "assets\\..\\outside.png", "C:/outside.png"] {
        let bytes = charx(&[("card.json", card_v1("Zip").to_string().as_bytes()), (bad, b"bad")]);
        assert!(matches!(parse_charx(Cursor::new(bytes), "u"), Err(CharInteropError::UnsafeEntry(_))), "{bad}");
    }
}

#[test]
fn file_entry_point_handles_json_png_and_charx_without_persisting_output() {
    let temp = tempfile::tempdir().unwrap();
    let json_path = temp.path().join("one.json");
    std::fs::write(&json_path, card_v1("File").to_string()).unwrap();
    assert_eq!(import_character_file(&json_path, "u").unwrap().name, "File");

    let png_path = temp.path().join("two.png");
    std::fs::write(&png_path, png(vec![(*b"tEXt", text_chunk("chara", &base64(card_v1("FilePng").to_string().as_bytes())))])).unwrap();
    assert_eq!(import_character_file(&png_path, "u").unwrap().name, "FilePng");

    let charx_path = temp.path().join("three.charx");
    std::fs::write(&charx_path, charx(&[("card.json", card_v1("FileZip").to_string().as_bytes())])).unwrap();
    assert_eq!(import_character_file(&charx_path, "u").unwrap().name, "FileZip");
    assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 3, "parser writes no product files");
}

#[test]
fn companions_are_parsed_with_the_same_rules_and_macros() {
    let original = json!({
        "spec": "chara_card_v3",
        "data": {
            "name": "Main",
            "description": "main card",
            "alternate_characters": [
                {
                    "name": "Side {{char}}",
                    "description": "Side meets {{user}}",
                    "personality": "quiet"
                },
                { "description": "no name here" },
                "not even an object"
            ]
        }
    });
    let dto = parse_json(original.to_string().as_bytes(), "Player", None).unwrap();
    assert_eq!(dto.companions.len(), 1, "a nameless companion is skipped, not invented");
    let side = &dto.companions[0];
    //  宏按配角自己的卡渲染：{{user}} = 玩家；name 字段保持原文
    //  （{{char}} 是自引用，与主卡同一规则不做替换）。
    assert_eq!(side.name, "Side {{char}}");
    assert_eq!(side.description, "Side meets Player");
    assert_eq!(side.personality, "quiet");
}

#[test]
fn companions_stage_as_their_own_proposals() {
    let temp = tempfile::tempdir().unwrap();
    let original = json!({
        "spec": "chara_card_v3",
        "data": {
            "name": "Main",
            "description": "main",
            "alternate_characters": [
                { "name": "Side", "description": "side" },
                { "name": "Other", "description": "other" }
            ]
        }
    });
    let dto = parse_json(original.to_string().as_bytes(), "P", None).unwrap();
    let (proposals, skipped) = dio_app::char_interop::stage_import_proposals(temp.path(), &dto).unwrap();
    assert_eq!(skipped, 0);
    assert_eq!(proposals.len(), 3, "the main card and each companion stage separately");
    assert_eq!(proposals[0].name_hint.as_deref(), Some("Main"));
    assert!(!proposals[0].intent.contains("配角"));
    for companion in &proposals[1..] {
        assert!(companion.intent.contains("配角"), "{}", companion.intent);
    }
    // 每一份都是独立落盘的提案：.pending 里能逐份读回。
    let pending = dio_app::card_pending::PendingStore::new(temp.path());
    assert_eq!(pending.list().unwrap().len(), 3);
}

#[test]
fn dto_from_raw_json_carries_companions_for_the_refinement_stage() {
    let original = json!({
        "spec": "chara_card_v3",
        "data": {
            "name": "Main",
            "description": "main",
            "alternate_characters": [{ "name": "Side", "description": "side" }]
        }
    });
    let dto = dio_app::char_interop::dto_from_raw_json(&original, "P").unwrap();
    assert_eq!(dto.companions.len(), 1);
    assert_eq!(dto.companions[0].name, "Side");
}
