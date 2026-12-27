//! Mechanical import of Character Card V1/V2/V3 files.
//!
//! This module only parses an external document and normalizes its common
//! fields. It never mints an id, writes a card, or persists an asset. The
//! original JSON and world-book entries remain available to the later product
//! mapping stage.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{Cursor, Read, Seek};
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Largest accepted input file (64 MiB).
pub const MAX_INPUT_BYTES: u64 = 64 * 1024 * 1024;
/// Largest decoded card JSON document (8 MiB).
pub const MAX_JSON_BYTES: usize = 8 * 1024 * 1024;
/// Largest individual image or emotion asset (32 MiB).
pub const MAX_ASSET_BYTES: usize = 32 * 1024 * 1024;
const MAX_TEXT_CHUNK_BYTES: usize = 12 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 4_096;
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Mechanical import result. No local identity is allocated here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CharacterImportDto {
    /// Card `name`.
    pub name: String,
    /// Other names the card answers to (`data.aliases`).
    pub aliases: Vec<String>,
    /// Card `description`.
    pub description: String,
    /// Card `personality`.
    pub personality: String,
    /// Card `scenario`.
    pub scenario: String,
    /// Card `mes_example` (example dialogue), kept verbatim.
    pub mes_example: String,
    /// Card `first_mes` (opening line).
    pub first_mes: String,
    /// Card `alternate_greetings`.
    pub alternate_greetings: Vec<String>,
    /// Card `creator_notes`; shown to the user, never sent to a model.
    pub creator_notes: String,
    /// The selected, complete card JSON (including the V2/V3 `data` wrapper).
    pub raw_json: Value,
    /// Original PNG/APNG bytes, or the selected charx main image.
    pub main_image: Option<ImportAsset>,
    /// Expression images bundled with the card (charx assets, RisuAI emotions).
    pub emotion_assets: Vec<ImportAsset>,
    /// Original `character_book.entries`, without discarding entry extensions.
    pub world_book_entries: Vec<Value>,
    /// `data.alternate_characters` (RisuAI / CCv3), parsed with the same
    /// mechanical rules as the main card. #82: each companion becomes its own
    /// approval proposal — never silently merged into the main card.
    pub companions: Vec<CharacterImportDto>,
}

/// A byte asset and its portable source name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportAsset {
    /// Source file name inside the card or archive.
    pub name: String,
    /// MIME type, e.g. `image/png`.
    pub media_type: String,
    /// Raw bytes.
    pub data: Vec<u8>,
}

/// Parsing failures at the untrusted input boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CharInteropError {
    /// A size cap was hit; `what` names the part, `limit` the cap in bytes.
    TooLarge {
        /// Which part was too large.
        what: &'static str,
        /// The cap, in bytes.
        limit: u64,
    },
    /// Not a card format this importer knows.
    InvalidFormat(String),
    /// An embedded base64 chunk did not decode.
    InvalidBase64(String),
    /// The card text is not valid JSON.
    InvalidJson(String),
    /// The file holds no character card.
    MissingCard,
    /// The card has no usable name.
    MissingName,
    /// An archive entry tried to escape its folder or is otherwise unsafe.
    UnsafeEntry(String),
    /// The archive itself could not be read.
    Archive(String),
}

impl fmt::Display for CharInteropError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { what, limit } => write!(f, "{what} exceeds the {limit}-byte limit"),
            Self::InvalidFormat(e) => write!(f, "invalid character file: {e}"),
            Self::InvalidBase64(e) => write!(f, "invalid character base64: {e}"),
            Self::InvalidJson(e) => write!(f, "invalid character JSON: {e}"),
            Self::MissingCard => write!(f, "the file contains no character card"),
            Self::MissingName => write!(f, "the character card has no non-empty name"),
            Self::UnsafeEntry(name) => write!(f, "unsafe charx entry path: {name:?}"),
            Self::Archive(e) => write!(f, "cannot read charx archive: {e}"),
        }
    }
}

impl std::error::Error for CharInteropError {}

/// Import `.json`, `.png`/`.apng`, or `.charx`, selected by content rather than
/// trusting the extension. The player display name is used for `{{user}}`.
pub fn import_character_file(
    path: impl AsRef<Path>,
    user_name: &str,
) -> Result<CharacterImportDto, CharInteropError> {
    let path = path.as_ref();
    let file = std::fs::File::open(path).map_err(|e| {
        CharInteropError::InvalidFormat(format!("cannot open {}: {e}", path.display()))
    })?;
    let size = file
        .metadata()
        .map_err(|e| CharInteropError::InvalidFormat(format!("cannot inspect input: {e}")))?
        .len();
    if size > MAX_INPUT_BYTES {
        return Err(CharInteropError::TooLarge {
            what: "input file",
            limit: MAX_INPUT_BYTES,
        });
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(MAX_INPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| CharInteropError::InvalidFormat(format!("cannot read input: {e}")))?;
    if bytes.len() as u64 > MAX_INPUT_BYTES {
        return Err(CharInteropError::TooLarge {
            what: "input file",
            limit: MAX_INPUT_BYTES,
        });
    }
    import_character_bytes(&bytes, user_name)
}

/// Parse bytes as PNG/APNG, charx zip, or plain JSON, in that order.
pub fn import_character_bytes(
    bytes: &[u8],
    user_name: &str,
) -> Result<CharacterImportDto, CharInteropError> {
    if bytes.len() as u64 > MAX_INPUT_BYTES {
        return Err(CharInteropError::TooLarge {
            what: "input file",
            limit: MAX_INPUT_BYTES,
        });
    }
    if bytes.starts_with(PNG_SIGNATURE) {
        parse_png(bytes, user_name)
    } else if bytes.starts_with(b"PK\x03\x04") {
        parse_charx(Cursor::new(bytes), user_name)
    } else {
        parse_json(bytes, user_name, None)
    }
}

/// Parse a plain V1/V2/V3 JSON document.
pub fn parse_json(
    bytes: &[u8],
    user_name: &str,
    main_image: Option<ImportAsset>,
) -> Result<CharacterImportDto, CharInteropError> {
    if bytes.len() > MAX_JSON_BYTES {
        return Err(CharInteropError::TooLarge {
            what: "card JSON",
            limit: MAX_JSON_BYTES as u64,
        });
    }
    let raw_json: Value =
        serde_json::from_slice(bytes).map_err(|e| CharInteropError::InvalidJson(e.to_string()))?;
    normalize_card(raw_json, user_name, main_image, Vec::new())
}

/// Parse tEXt metadata from PNG/APNG. `ccv3` takes precedence over `chara`
/// regardless of chunk order; ancillary animation chunks are simply skipped.
pub fn parse_png(bytes: &[u8], user_name: &str) -> Result<CharacterImportDto, CharInteropError> {
    if bytes.len() as u64 > MAX_INPUT_BYTES {
        return Err(CharInteropError::TooLarge {
            what: "PNG",
            limit: MAX_INPUT_BYTES,
        });
    }
    if !bytes.starts_with(PNG_SIGNATURE) {
        return Err(CharInteropError::InvalidFormat(
            "bad PNG signature".to_string(),
        ));
    }
    let mut offset = PNG_SIGNATURE.len();
    let mut saw_header = false;
    let mut saw_end = false;
    let mut diorama = None;
    let mut ccv3 = None;
    let mut chara = None;
    while offset < bytes.len() {
        if bytes.len() - offset < 12 {
            return Err(CharInteropError::InvalidFormat(
                "truncated PNG chunk".to_string(),
            ));
        }
        let length = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
        let kind = &bytes[offset + 4..offset + 8];
        let data_start = offset.checked_add(8).unwrap();
        let data_end = data_start.checked_add(length).ok_or_else(|| {
            CharInteropError::InvalidFormat("PNG chunk length overflow".to_string())
        })?;
        let end = data_end.checked_add(4).ok_or_else(|| {
            CharInteropError::InvalidFormat("PNG chunk length overflow".to_string())
        })?;
        if end > bytes.len() {
            return Err(CharInteropError::InvalidFormat(
                "truncated PNG chunk data".to_string(),
            ));
        }
        if !saw_header && kind != b"IHDR" {
            return Err(CharInteropError::InvalidFormat(
                "IHDR is not the first PNG chunk".to_string(),
            ));
        }
        if kind == b"IHDR" {
            saw_header = true;
        }
        if kind == b"tEXt" {
            if length > MAX_TEXT_CHUNK_BYTES {
                return Err(CharInteropError::TooLarge {
                    what: "PNG tEXt chunk",
                    limit: MAX_TEXT_CHUNK_BYTES as u64,
                });
            }
            let data = &bytes[data_start..data_end];
            let separator = data.iter().position(|b| *b == 0).ok_or_else(|| {
                CharInteropError::InvalidFormat("tEXt chunk has no keyword separator".to_string())
            })?;
            let keyword = std::str::from_utf8(&data[..separator]).map_err(|_| {
                CharInteropError::InvalidFormat("non-Latin-1 tEXt keyword".to_string())
            })?;
            let text = std::str::from_utf8(&data[separator + 1..]).map_err(|_| {
                CharInteropError::InvalidFormat("non-UTF-8 character metadata".to_string())
            })?;
            match keyword {
                // Keep the first value of each key: duplicate metadata is not
                // allowed to turn chunk order into a different selection rule.
                // 自家块优先：导回无损；没有自家块时按 ccv3 > chara 读别家的。
                "diorama" if diorama.is_none() => diorama = Some(text.to_string()),
                "ccv3" if ccv3.is_none() => ccv3 = Some(text.to_string()),
                "chara" if chara.is_none() => chara = Some(text.to_string()),
                _ => {}
            }
        }
        offset = end;
        if kind == b"IEND" {
            saw_end = true;
            break;
        }
    }
    if !saw_header || !saw_end {
        return Err(CharInteropError::InvalidFormat(
            "PNG lacks IHDR or IEND".to_string(),
        ));
    }
    let (encoded, source) = match (diorama, ccv3, chara) {
        (Some(value), _, _) => (value, "diorama"),
        (None, Some(value), _) => (value, "ccv3"),
        (None, None, Some(value)) => (value, "chara"),
        (None, None, None) => return Err(CharInteropError::MissingCard),
    };
    let decoded = crate::base64::decode(&encoded)
        .map_err(|e| CharInteropError::InvalidBase64(format!("{source}: {e}")))?;
    if decoded.len() > MAX_JSON_BYTES {
        return Err(CharInteropError::TooLarge {
            what: "decoded card JSON",
            limit: MAX_JSON_BYTES as u64,
        });
    }
    let image = ImportAsset {
        name: if bytes.windows(4).any(|c| c == b"acTL") {
            "main.apng"
        } else {
            "main.png"
        }
        .to_string(),
        media_type: "image/png".to_string(),
        data: bytes.to_vec(),
    };
    // 自家块是完整的 CharacterCard：直接 serde 反序列化，不走外部卡归一化
    // ——往返无损的意义就在这里（归一化会丢接口层与 extensions）。
    if source == "diorama" {
        let value: serde_json::Value = serde_json::from_slice(&decoded)
            .map_err(|e| CharInteropError::InvalidJson(format!("diorama block: {e}")))?;
        let card: dio_core::character_card::CharacterCard =
            serde_json::from_value(value.clone())
                .map_err(|e| CharInteropError::InvalidJson(format!("diorama block: {e}")))?;
        let description = card.core.core_identity.clone();
        let personality = card.core.core_personality.join("\n");
        let aliases = card.core.aliases.clone();
        return Ok(CharacterImportDto {
            name: card.core.name.clone(),
            aliases,
            description,
            personality,
            scenario: String::new(),
            mes_example: String::new(),
            first_mes: String::new(),
            alternate_greetings: Vec::new(),
            creator_notes: String::new(),
            raw_json: value,
            main_image: Some(image),
            emotion_assets: Vec::new(),
            world_book_entries: Vec::new(),
            companions: Vec::new(),
        });
    }
    parse_json(&decoded, user_name, Some(image))
}

/// Parse the root `card.json`, main image, and emotion assets of a charx zip.
pub fn parse_charx<R: Read + Seek>(
    reader: R,
    user_name: &str,
) -> Result<CharacterImportDto, CharInteropError> {
    let mut archive =
        zip::ZipArchive::new(reader).map_err(|e| CharInteropError::Archive(e.to_string()))?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err(CharInteropError::Archive("too many entries".to_string()));
    }
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|e| CharInteropError::Archive(e.to_string()))?;
        let name = entry.name().to_string();
        validate_entry_name(&name)?;
    }
    let card = read_archive_entry(&mut archive, "card.json", MAX_JSON_BYTES)?
        .ok_or(CharInteropError::MissingCard)?;
    let mut dto = parse_json(&card, user_name, None)?;
    let main_name = find_main_image(&mut archive)?;
    dto.main_image = match &main_name {
        Some(name) => {
            read_archive_entry(&mut archive, name, MAX_ASSET_BYTES)?.map(|data| ImportAsset {
                media_type: media_type(name),
                name: name.clone(),
                data,
            })
        }
        None => None,
    };
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|e| CharInteropError::Archive(e.to_string()))?;
        let name = entry.name().to_string();
        drop(entry);
        if !is_emotion_asset(&name) || main_name.as_deref() == Some(name.as_str()) {
            continue;
        }
        if let Some(data) = read_archive_entry(&mut archive, &name, MAX_ASSET_BYTES)? {
            dto.emotion_assets.push(ImportAsset {
                media_type: media_type(&name),
                name,
                data,
            });
        }
    }
    Ok(dto)
}

fn normalize_card(
    raw_json: Value,
    user_name: &str,
    main_image: Option<ImportAsset>,
    emotion_assets: Vec<ImportAsset>,
) -> Result<CharacterImportDto, CharInteropError> {
    let root = raw_json
        .as_object()
        .ok_or_else(|| CharInteropError::InvalidJson("card root must be an object".to_string()))?;
    if let Some(spec) = root.get("spec").and_then(Value::as_str) {
        if spec != "chara_card_v2" && spec != "chara_card_v3" {
            return Err(CharInteropError::InvalidFormat(format!(
                "unsupported character spec {spec:?}"
            )));
        }
    }
    let data = root.get("data").and_then(Value::as_object).unwrap_or(root);
    let name = string_field(data, "name")
        .unwrap_or_default()
        .trim()
        .to_string();
    if name.is_empty() {
        return Err(CharInteropError::MissingName);
    }
    let aliases = data
        .get("aliases")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let text = |field: &str| {
        string_field(data, field)
            .map(|v| replace_macros(v, &name, user_name))
            .unwrap_or_default()
    };
    let alternate_greetings = data
        .get("alternate_greetings")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(|v| replace_macros(v, &name, user_name))
                .collect()
        })
        .unwrap_or_default();
    let description = text("description");
    let personality = text("personality");
    let scenario = text("scenario");
    let mes_example = text("mes_example");
    let first_mes = text("first_mes");
    let creator_notes = text("creator_notes");
    let world_book_entries = data
        .get("character_book")
        .and_then(Value::as_object)
        .and_then(|book| book.get("entries"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    //  #82 配角：与主卡同一套机械规则，但**宽松**——没有名字的条目跳过，
    //  单个配角解析失败也不阻塞主卡。配角是可选内容，主卡导入成功优先；
    //  被跳过的配角不冒充成已导入。
    let mut companions = Vec::new();
    if let Some(entries) = data.get("alternate_characters").and_then(Value::as_array) {
        for entry in entries {
            let Some(object) = entry.as_object() else {
                continue;
            };
            //  允许 `{spec, data}` 包装，也允许字段直接铺在条目上。
            let companion_card = if object.contains_key("data") {
                entry.clone()
            } else {
                serde_json::json!({ "data": entry })
            };
            if let Ok(dto) = normalize_card(companion_card, user_name, None, Vec::new()) {
                companions.push(dto);
            }
        }
    }
    Ok(CharacterImportDto {
        name,
        aliases,
        description,
        personality,
        scenario,
        mes_example,
        first_mes,
        alternate_greetings,
        creator_notes,
        raw_json,
        main_image,
        emotion_assets,
        world_book_entries,
        companions,
    })
}

fn string_field<'a>(data: &'a Map<String, Value>, field: &str) -> Option<&'a str> {
    data.get(field).and_then(Value::as_str)
}

/// Replace only the two identity macros, remove comments and all remaining
/// `{{...}}` control macros, and leave ordinary braces untouched.
#[must_use]
pub fn replace_macros(input: &str, character_name: &str, user_name: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("{{") {
        output.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            // 不完整的控制片段只丢弃片段本身，之前已经收集的正常文本原样保留。
            return output;
        };
        let token = after[..end].trim();
        if token.eq_ignore_ascii_case("char") {
            output.push_str(character_name);
        } else if token.eq_ignore_ascii_case("user") {
            output.push_str(user_name);
        }
        rest = &after[end + 2..];
    }
    output.push_str(rest);
    output
}

fn validate_entry_name(name: &str) -> Result<(), CharInteropError> {
    if name.is_empty() || name.starts_with('/') || name.contains('\\') || name.contains('\0') {
        return Err(CharInteropError::UnsafeEntry(name.to_string()));
    }
    let path = Path::new(name);
    if path
        .components()
        .any(|part| !matches!(part, Component::Normal(_)))
        || name
            .split('/')
            .next()
            .is_some_and(|part| part.contains(':'))
    {
        return Err(CharInteropError::UnsafeEntry(name.to_string()));
    }
    Ok(())
}

fn read_archive_entry<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
    limit: usize,
) -> Result<Option<Vec<u8>>, CharInteropError> {
    let entry = match archive.by_name(name) {
        Ok(entry) => entry,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(CharInteropError::Archive(e.to_string())),
    };
    if entry.is_dir() {
        return Ok(None);
    }
    if entry.size() > limit as u64 {
        return Err(CharInteropError::TooLarge {
            what: "charx entry",
            limit: limit as u64,
        });
    }
    let mut bytes = Vec::with_capacity(entry.size() as usize);
    entry
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| CharInteropError::Archive(format!("{name}: {e}")))?;
    if bytes.len() > limit {
        return Err(CharInteropError::TooLarge {
            what: "charx entry",
            limit: limit as u64,
        });
    }
    Ok(Some(bytes))
}

fn find_main_image<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
) -> Result<Option<String>, CharInteropError> {
    // 三级优先：icon/main 显式标记 → assets 根下的第一张图（RisuAI 的惯例
    // 是主图放 assets 根、表情放 assets/emotions/）→ ccdefault。
    // 没有这级根图兜底时，不写 icon 元数据的卡（实测的 RisuAI 导出就是）
    // 会把主图连同表情一起收进表情集 —— 主图丢了，表情里还混进一张主图。
    let mut root_image = None;
    let mut fallback = None;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|e| CharInteropError::Archive(e.to_string()))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name();
        let base = name.rsplit('/').next().unwrap_or(name);
        let stem = Path::new(base)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(base);
        if matches!(stem, "icon" | "main") {
            return Ok(Some(name.to_string()));
        }
        if root_image.is_none()
            && name.starts_with("assets/")
            && !name.starts_with("assets/emotions/")
            && crate::char_interop::is_image_entry(name)
        {
            root_image = Some(name.to_string());
        }
        if fallback.is_none() && stem == "ccdefault" {
            fallback = Some(name.to_string());
        }
    }
    Ok(root_image.or(fallback))
}

/// assets 下的图是不是主图候选（根图与 emotions/ 表情之外的都不算表情）。
fn is_image_entry(name: &str) -> bool {
    matches!(
        Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("png") | Some("apng") | Some("jpg") | Some("jpeg") | Some("webp") | Some("gif")
    )
}

fn is_emotion_asset(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name);
    let stem = Path::new(base)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(base);
    if stem == "ccdefault" || !base.contains('.') || !is_image(name) {
        return false;
    }
    // 表情只认 emotions/ 目录（assets/emotions/ 或 emotions/）：assets 根下
    // 放的是主图与头像 —— 旧语义把整个 assets/ 都当表情，实测 RisuAI 导出
    // 会把头像 APNG 与主图一起混进表情集。
    let parent = name
        .rsplit_once('/')
        .map(|(parent, _)| parent)
        .unwrap_or("");
    parent == "assets/emotions"
        || parent.starts_with("assets/emotions/")
        || parent == "emotions"
        || parent.starts_with("emotions/")
}

fn is_image(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "png" | "apng" | "jpg" | "jpeg" | "webp" | "gif"
            )
        })
}

fn media_type(name: &str) -> String {
    match Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png")
        .to_ascii_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "image/png",
    }
    .to_string()
}

/// Unknown extension keys are kept here rather than flattened into the card
/// editor. This alias documents the generic map used by the import DTO stage.
pub type ExtensionMap = BTreeMap<String, Value>;

/// Rebuild the mechanical DTO from a proposal's `import_source_card`, so a
/// later stage (e.g. #82 refinement) reads exactly the fields the mechanical
/// stage saw. No assets are attached: refinement only consumes text.
pub fn dto_from_raw_json(
    raw_json: &Value,
    user_name: &str,
) -> Result<CharacterImportDto, CharInteropError> {
    normalize_card(raw_json.clone(), user_name, None, Vec::new())
}

/// Map a mechanically parsed external card to a staged approval proposal.
///
/// This is the no-model fallback and the prefill layer for model-assisted
/// import: it never invents text, only reshuffles what the source card said.
/// The original JSON travels with the proposal so a later conversion or
/// export can reuse it.
pub fn stage_import_proposal(
    cards_dir: impl AsRef<Path>,
    dto: &CharacterImportDto,
) -> Result<crate::card_gen::CardProposal, String> {
    use crate::card_gen::{CardProposal, ProposalCaller, ProposalStatus};
    use crate::card_pending::PendingStore;
    use dio_core::character_card::CARD_SCHEMA_VERSION;
    use serde_json::json;

    let degraded_identity = if dto.description.is_empty() && dto.personality.is_empty() {
        String::new()
    } else if dto.description.is_empty() {
        dto.personality.clone()
    } else if dto.personality.is_empty() {
        dto.description.clone()
    } else {
        format!("{}\n\n{}", dto.description, dto.personality)
    };
    let card = json!({
        "schema_version": CARD_SCHEMA_VERSION,
        "core": {
            "name": dto.name,
            "species": "",
            "core_identity": degraded_identity,
            "core_personality": [],
            "core_principles": [],
            "role_anchors": [],
            "long_term_goals": [],
            //  Gender 走小写 serde rename（`unspecified`）；StateOwnership 没有
            //  rename，必须写精确变体名 `External` —— 小写会在用户确认后的
            //  to_card 反序列化时才炸，机械暂存阶段看不出来。
            "gender": "unspecified",
            "public_title": "",
            "aliases": dto.aliases,
        },
        "adaptive_interface": {
            "dynamic_field_declarations": [],
            "state_ownership": "External",
        },
        "extensions": {
            "import_source_card": dto.raw_json,
        },
    });
    let proposal = CardProposal {
        status: ProposalStatus::Generated,
        proposal_id: format!("prop_import_{:016x}", rand::random::<u64>()),
        session_id: None,
        caller: ProposalCaller::User,
        importance: dio_core::card_gen::Importance::Minor,
        intent: format!("外部角色卡导入：{}", dto.name),
        name_hint: Some(dto.name.clone()),
        species_hint: None,
        created_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or_default(),
        source_turn_ids: Vec::new(),
        card,
        portrait_prompt: None,
        portrait_crop: None,
        avatar_crop: None,
        raw: dto.main_image.as_ref().map(|asset| asset.data.clone()),
        position: None,
    };
    let pending = PendingStore::new(cards_dir.as_ref());
    pending.stage(&proposal).map_err(|e| e.to_string())?;
    // #83：标准 Character Expressions 文件名直接映射；自由命名的表情等模型
    // 分类或用户在确认页指定后再补，这里不猜。
    for asset in &dto.emotion_assets {
        let stem = Path::new(&asset.name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let Some(label) = dio_core::expression::StandardExpression::parse_label(stem) else {
            continue;
        };
        let ext = Path::new(&asset.name)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_else(|| match asset.media_type.as_str() {
                "image/jpeg" => "jpg".to_string(),
                "image/webp" => "webp".to_string(),
                "image/gif" => "gif".to_string(),
                _ => "png".to_string(),
            });
        let path = pending.proposal_dir(&proposal.proposal_id).join(format!(
            "expression_{}.{}",
            label.as_str(),
            ext
        ));
        if let Err(e) = std::fs::write(path, &asset.data) {
            return Err(format!("暂存表情图片失败：{e}"));
        }
    }
    Ok(proposal)
}

/// #82 配角分离：主卡与每个配角各自暂存一份待确认提案。
///
/// 第一份是主卡；配角的 intent 标注「（配角）」，走同一条确认链 —— 用户在
/// 提案页逐份批准或拒绝，配角不冒充主卡的一部分悄悄入库。配角暂存失败
/// 不回滚主卡（主卡提案已落盘、用户可见），只返回跳过数由调用方如实报告。
pub fn stage_import_proposals(
    cards_dir: impl AsRef<Path>,
    dto: &CharacterImportDto,
) -> Result<(Vec<crate::card_gen::CardProposal>, usize), String> {
    let mut staged = Vec::new();
    let main = stage_import_proposal(&cards_dir, dto)?;
    staged.push(main);
    let mut skipped = 0usize;
    for companion in &dto.companions {
        match stage_import_proposal(&cards_dir, companion) {
            Ok(mut proposal) => {
                proposal.intent = format!("外部角色卡导入（配角）：{}", companion.name);
                staged.push(proposal);
            }
            Err(_) => skipped += 1,
        }
    }
    Ok((staged, skipped))
}

// ── PNG 导出：自家块 + ccv3 投影写入 tEXt ─────────────────────────────────

/// CRC32（PNG chunk 校验，多项式 0xEDB88320）。
fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, entry) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xEDB88320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            *entry = c;
        }
        t
    });
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c = table[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 12);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(data.len() + 4);
    crc_input.extend_from_slice(kind);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    out
}

fn text_chunk(keyword: &str, text: &str) -> Result<Vec<u8>, CharInteropError> {
    // tEXt 的 keyword 与值都是 Latin-1：base64 只含 ASCII，必然安全；
    // 任何越界字节在这里被拦下，而不是生成一张别家读不出的坏图。
    for b in keyword.bytes() {
        if b == 0 || b > 0x7F {
            return Err(CharInteropError::InvalidFormat(
                "non-Latin-1 tEXt keyword".to_string(),
            ));
        }
    }
    for b in text.bytes() {
        if b == 0 || b > 0x7F {
            return Err(CharInteropError::InvalidFormat(
                "tEXt value must be base64 (ASCII); encode the payload first".to_string(),
            ));
        }
    }
    let mut data = Vec::with_capacity(keyword.len() + 1 + text.len());
    data.extend_from_slice(keyword.as_bytes());
    data.push(0);
    data.extend_from_slice(text.as_bytes());
    Ok(png_chunk(b"tEXt", &data))
}

/// ccv3 投影：自家卡字段按 V3 结构的合理投影（别家可读的最小集合）。
fn ccv3_projection(
    card: &dio_core::character_card::CharacterCard,
    user_name: &str,
) -> serde_json::Value {
    serde_json::json!({
        "spec": "chara_card_v3",
        "spec_version": "3.0",
        "data": {
            "name": card.core.name,
            "description": card.core.core_identity,
            "personality": card.core.core_personality.join(", "),
            "scenario": "",
            "extensions": {
                "exported_by": format!("Diorama（{user_name} 的世界）"),
            },
        },
    })
}

/// 导出角色为 PNG：立绘或头像源图（必须已是 PNG）内插入两个 tEXt 块 ——
/// `diorama`（完整 CharacterCard，导回无损）与 `ccv3`（V3 投影，别家可读）。
/// chunk 顺序：签名、IHDR、两个 tEXt、源图其余 chunk 原样（含 IEND）。
/// CRC 全部重算。
pub fn export_character_png(
    cards_dir: &Path,
    character: &dio_core::session::CharacterId,
    kind: PngExportKind,
    user_name: &str,
) -> Result<Vec<u8>, CharInteropError> {
    use dio_core::character_card::CharacterCard;
    let card: CharacterCard = crate::cards::load_card(
        cards_dir.join(format!("{character}.{}", crate::cards::CARD_EXTENSION)),
    )
    .map_err(|e| CharInteropError::InvalidFormat(format!("cannot load the card: {e}")))?;
    let reference = match kind {
        PngExportKind::Portrait => card.extensions.profile_image_ref.as_deref(),
        PngExportKind::Avatar => card.extensions.avatar_ref.as_deref(),
    }
    .filter(|s| !s.is_empty())
    .ok_or(CharInteropError::MissingCard)?;
    // 与前端读图同一条安全规则：拒绝越出卡目录的参照。
    if reference.contains("..") || reference.starts_with('/') || reference.contains('\\') {
        return Err(CharInteropError::UnsafeEntry(reference.to_string()));
    }
    let bytes = std::fs::read(cards_dir.join(reference))
        .map_err(|e| CharInteropError::InvalidFormat(format!("cannot read the image: {e}")))?;
    if !bytes.starts_with(PNG_SIGNATURE) {
        return Err(CharInteropError::InvalidFormat(
            "PNG export needs a PNG source (portrait or avatar); use .char export for other formats"
                .to_string(),
        ));
    }

    let home_json = serde_json::to_string(&card)
        .map_err(|e| CharInteropError::InvalidFormat(format!("cannot serialize the card: {e}")))?;
    let home = crate::base64::encode(home_json.as_bytes());
    let projection = ccv3_projection(&card, user_name);
    let ccv3_json = serde_json::to_vec(&projection)
        .map_err(|e| CharInteropError::InvalidFormat(format!("cannot serialize ccv3: {e}")))?;
    let ccv3 = crate::base64::encode(&ccv3_json);

    let home_chunk = text_chunk("diorama", &home)?;
    let ccv3_chunk = text_chunk("ccv3", &ccv3)?;

    let mut out = Vec::with_capacity(bytes.len() + home_chunk.len() + ccv3_chunk.len());
    out.extend_from_slice(PNG_SIGNATURE);
    let mut offset = PNG_SIGNATURE.len();
    let mut inserted = false;
    while offset < bytes.len() {
        let length = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
        let chunk_len = length + 12;
        let chunk = &bytes[offset..offset + chunk_len];
        if !inserted && &bytes[offset + 4..offset + 8] != b"IHDR" {
            out.extend_from_slice(&home_chunk);
            out.extend_from_slice(&ccv3_chunk);
            inserted = true;
        }
        out.extend_from_slice(chunk);
        offset += chunk_len;
        if &bytes[offset - 12..offset - 8] == b"IEND" {
            break;
        }
    }
    if !inserted {
        return Err(CharInteropError::InvalidFormat(
            "PNG lacks IHDR".to_string(),
        ));
    }
    Ok(out)
}

/// 导出用哪张图。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PngExportKind {
    /// 立绘。
    Portrait,
    /// 头像。
    Avatar,
}
