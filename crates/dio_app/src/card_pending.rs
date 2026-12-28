//! Staging and approval of generated card proposals (design §3/§4, stage 1).
//! Proposals live in `<cards>/.pending/{proposal_id}/`; approval admits the card
//! into the library only — no state, no memory, no session membership.

use std::fmt;
use std::path::{Path, PathBuf};

use dio_core::session::CharacterId;
use dio_store::SqliteCharacterMemoryRepository;

use crate::card_apply::seed_baseline;
use crate::card_gen::CardProposal;
use crate::cards::{card_json_for_disk, mint_id, IdNamespace, CARD_EXTENSION};

/// Everything that can go wrong staging, reading, or approving a proposal.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PendingError {
    /// A filesystem operation failed. Carries the OS message.
    Io(String),
    /// A proposal file is not valid JSON, or not the shape it must be.
    Json(String),
    /// No proposal with that id is staged. Carries the id asked for.
    NotFound(String),
    /// The target proposal dir or card file already exists. Carries what.
    AlreadyExists(String),
    /// A character id could not be minted. Carries the mint error's message.
    Mint(String),
    /// The staged body is not a card, or the card file could not be written.
    Card(String),
    /// The v0 baseline could not be recorded. Carries the store's message.
    Baseline(String),
    /// 这个动作在这张提案当前的状态上不存在（例如在草稿上「保存」）。
    WrongState(crate::card_gen::IllegalTransition),
}

impl fmt::Display for PendingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "pending proposal I/O failed: {msg}"),
            Self::Json(msg) => write!(f, "pending proposal JSON is invalid: {msg}"),
            Self::NotFound(id) => write!(f, "no staged proposal {id:?}"),
            Self::AlreadyExists(what) => write!(f, "{what} already exists"),
            Self::Mint(msg) => write!(f, "cannot mint a character id: {msg}"),
            Self::Card(msg) => write!(f, "card approval failed: {msg}"),
            Self::Baseline(msg) => write!(f, "cannot record the v0 baseline: {msg}"),
            Self::WrongState(t) => write!(f, "proposal state machine refused: {t}"),
        }
    }
}

impl std::error::Error for PendingError {}

fn io_err(e: std::io::Error) -> PendingError {
    PendingError::Io(e.to_string())
}

fn json_err(e: serde_json::Error) -> PendingError {
    PendingError::Json(e.to_string())
}

fn read_json(path: &Path) -> Result<serde_json::Value, PendingError> {
    let text = std::fs::read_to_string(path).map_err(io_err)?;
    serde_json::from_str(&text).map_err(json_err)
}

fn write_json(path: &Path, value: &serde_json::Value) -> Result<(), PendingError> {
    let mut text = serde_json::to_string_pretty(value).map_err(json_err)?;
    text.push('\n');
    std::fs::write(path, text).map_err(io_err)
}

/// The `.pending/` staging area of one cards directory.
#[derive(Debug, Clone)]
pub struct PendingStore {
    cards_dir: PathBuf,
}

impl PendingStore {
    /// Bind to a cards directory. Creates nothing until [`Self::stage`] is called.
    pub fn new(cards_dir: impl Into<PathBuf>) -> Self {
        Self {
            cards_dir: cards_dir.into(),
        }
    }

    /// The cards directory this store stages beside.
    pub fn cards_dir(&self) -> &Path {
        &self.cards_dir
    }

    pub(crate) fn proposal_dir(&self, proposal_id: &str) -> PathBuf {
        self.cards_dir.join(".pending").join(proposal_id)
    }

    /// Write a proposal to `.pending/{proposal_id}/`: `card.json`, `meta.json`,
    /// and `raw.png` only when `raw` is `Some`. Refuses an existing proposal dir.
    pub fn stage(&self, proposal: &CardProposal) -> Result<(), PendingError> {
        let root = self.cards_dir.join(".pending");
        std::fs::create_dir_all(&root).map_err(io_err)?;
        let dir = root.join(&proposal.proposal_id);
        // create_dir, not create_dir_all: an existing dir is a collision to
        // report, not a place to write into.
        match std::fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(PendingError::AlreadyExists(proposal.proposal_id.clone()));
            }
            Err(e) => return Err(io_err(e)),
        }
        // 草稿没有卡体：`card.json` 缺席就是「还没生成」这个事实本身。
        // 写一个空对象进去会让「有没有生成过」变成需要看别的字段才知道。
        if proposal.status != crate::card_gen::ProposalStatus::Draft {
            write_json(&dir.join("card.json"), &proposal.card)?;
        }
        let mut meta = serde_json::to_value(proposal).map_err(json_err)?;
        if let Some(object) = meta.as_object_mut() {
            object.remove("card");
            object.remove("raw");
        }
        write_json(&dir.join("meta.json"), &meta)?;
        if let Some(raw) = &proposal.raw {
            std::fs::write(dir.join("raw.png"), raw).map_err(io_err)?;
        }
        Ok(())
    }

    /// Rewrite the `meta.json` of a **draft that already exists**.
    ///
    /// 用户能在草稿上改输入（意图 / 等级 / 名字与物种提示），改完得存回去 ——
    /// 否则生成失败重试一次，他刚才改的那几行就没了。
    ///
    /// 只对草稿开这个口：成品有 `card.json`，那条路径改的是卡体，走
    /// [`super::card_gen::fill_draft`] 与批准时的 `edits`，不在这里。
    pub fn rewrite_draft(&self, proposal: &CardProposal) -> Result<(), PendingError> {
        if proposal.status != crate::card_gen::ProposalStatus::Draft {
            return Err(PendingError::Card(
                "only a draft can be rewritten in place".to_string(),
            ));
        }
        let dir = self.proposal_dir(&proposal.proposal_id);
        if !dir.is_dir() {
            return Err(PendingError::NotFound(proposal.proposal_id.clone()));
        }
        let mut meta = serde_json::to_value(proposal).map_err(json_err)?;
        if let Some(object) = meta.as_object_mut() {
            object.remove("card");
            object.remove("raw");
        }
        write_json(&dir.join("meta.json"), &meta)
    }

    /// Rewrite `card.json` of an already-staged **non-draft** proposal in place.
    ///
    /// 精修（#82）只在整体成功后覆盖机械结果：`meta.json` 不携带卡体，
    /// 所以只需重写 `card.json`，其余元数据原样不动。
    pub fn rewrite_staged_card(&self, proposal: &CardProposal) -> Result<(), PendingError> {
        if proposal.status == crate::card_gen::ProposalStatus::Draft {
            return Err(PendingError::Card(
                "a draft is rewritten via rewrite_draft".to_string(),
            ));
        }
        let dir = self.proposal_dir(&proposal.proposal_id);
        if !dir.is_dir() {
            return Err(PendingError::NotFound(proposal.proposal_id.clone()));
        }
        write_json(&dir.join("card.json"), &proposal.card)
    }

    /// Every staged proposal, oldest first. Unreadable entries are skipped;
    /// a missing `.pending/` is an empty list, not an error.
    pub fn list(&self) -> Result<Vec<CardProposal>, PendingError> {
        self.list_at(&self.cards_dir.join(".pending"))
    }

    /// 草稿箱里的提案，最旧在前。草稿箱不存在就是空列表。
    ///
    /// 这些卡已经生成过、被拒绝过，但不销毁 —— 用户还得能看见它们、把其中
    /// 一张放回审批。
    pub fn list_drafts(&self) -> Result<Vec<CardProposal>, PendingError> {
        self.list_at(&self.drafts_root())
    }

    fn list_at(&self, root: &Path) -> Result<Vec<CardProposal>, PendingError> {
        let entries = match std::fs::read_dir(root) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_err(e)),
        };
        let mut proposals = Vec::new();
        for entry in entries {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if let Ok(proposal) = self.read_at(root, name) {
                proposals.push(proposal);
            }
        }
        proposals.sort_by_key(|p| p.created_at);
        Ok(proposals)
    }

    /// Reconstruct one staged proposal from its directory.
    pub fn read(&self, proposal_id: &str) -> Result<CardProposal, PendingError> {
        self.read_at(&self.cards_dir.join(".pending"), proposal_id)
    }

    /// 读草稿箱里的一张。它仍然是同一种提案，只是不在 `.pending/`。
    pub fn read_draft(&self, proposal_id: &str) -> Result<CardProposal, PendingError> {
        self.read_at(&self.drafts_root(), proposal_id)
    }

    fn read_at(&self, root: &Path, proposal_id: &str) -> Result<CardProposal, PendingError> {
        let dir = root.join(proposal_id);
        if !dir.is_dir() {
            return Err(PendingError::NotFound(proposal_id.to_owned()));
        }
        // 草稿没有 `card.json`；其它阶段的缺失才是损坏（不是空卡）。
        let card_path = dir.join("card.json");
        let card = if card_path.exists() {
            read_json(&card_path)?
        } else {
            serde_json::json!({})
        };
        let mut meta = read_json(&dir.join("meta.json"))?;
        let raw = match std::fs::read(dir.join("raw.png")) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(io_err(e)),
        };
        let object = meta
            .as_object_mut()
            .ok_or_else(|| PendingError::Json("meta.json is not a JSON object".to_owned()))?;
        object.insert("card".to_owned(), card);
        object.insert(
            "raw".to_owned(),
            serde_json::to_value(raw).map_err(json_err)?,
        );
        serde_json::from_value(meta).map_err(json_err)
    }

    /// Delete a staged proposal (reject). A missing proposal is `NotFound`.
    /// 草稿箱的根：`<cards>/.drafts/`。
    ///
    /// 一张已经生成过的卡**不销毁**。提案被拒绝时，卡从 `.pending/` 挪到这里：
    /// 它已经花过钱，是资产；「不落盘」只是说它没进 `<cards>/`，不是说不存在了。
    pub fn drafts_root(&self) -> PathBuf {
        self.cards_dir.join(".drafts")
    }

    /// 把一张已生成的提案移进草稿箱（`.pending/{id}` → `.drafts/{id}`）。
    ///
    /// 同盘 `rename`：`.pending/` 与 `.drafts/` 都在 `<cards>/` 下面，所以不搬数据。
    pub fn park(&self, proposal_id: &str) -> Result<PathBuf, PendingError> {
        let from = self.proposal_dir(proposal_id);
        if !from.is_dir() {
            return Err(PendingError::NotFound(proposal_id.to_owned()));
        }
        let root = self.drafts_root();
        std::fs::create_dir_all(&root).map_err(io_err)?;
        let to = root.join(proposal_id);
        if to.exists() {
            return Err(PendingError::AlreadyExists(to.display().to_string()));
        }
        std::fs::rename(&from, &to).map_err(io_err)?;
        Ok(to)
    }

    /// 删掉一份提案的整个目录（驳回）；目录不在时报 `NotFound`。
    pub fn remove(&self, proposal_id: &str) -> Result<(), PendingError> {
        match std::fs::remove_dir_all(self.proposal_dir(proposal_id)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(PendingError::NotFound(proposal_id.to_owned()))
            }
            Err(e) => Err(io_err(e)),
        }
    }

    /// 把一张草稿箱里的卡放回审批（`.drafts/{id}` → `.pending/{id}`）。
    ///
    /// 同盘 `rename`，卡体、原图、元数据都不动；放回之后它就是一条普通的
    /// 待决提案，用户可以保存，也可以再拒绝。
    pub fn restore_draft(&self, proposal_id: &str) -> Result<PathBuf, PendingError> {
        let from = self.drafts_root().join(proposal_id);
        if !from.is_dir() {
            return Err(PendingError::NotFound(proposal_id.to_owned()));
        }
        let root = self.cards_dir.join(".pending");
        std::fs::create_dir_all(&root).map_err(io_err)?;
        let to = root.join(proposal_id);
        if to.exists() {
            return Err(PendingError::AlreadyExists(to.display().to_string()));
        }
        std::fs::rename(&from, &to).map_err(io_err)?;
        Ok(to)
    }
}

/// 让一张提案离开提案区：这就是「拒绝」，草稿与成品走的是同一条边。
///
/// 两态留下的东西不同（草稿删意图，成品把卡收进草稿箱），但提案得到的回答相同：拒绝。
/// 所以判据在这里按状态选**善后方式**，再由状态机确认这条边存在。
pub fn withdraw_proposal(
    pending: &PendingStore,
    proposal_id: &str,
) -> Result<Withdrawal, PendingError> {
    let proposal = pending.read(proposal_id)?;
    proposal
        .status
        .then(crate::card_gen::ProposalAction::Reject)
        .map_err(PendingError::WrongState)?;
    //  有卡就进草稿箱，没卡才删意图。卡是花过钱的资产 —— 「不落盘」不等于「不存在」。
    match proposal.status {
        crate::card_gen::ProposalStatus::Generated => {
            Ok(Withdrawal::Parked(pending.park(proposal_id)?))
        }
        crate::card_gen::ProposalStatus::Draft => {
            pending.remove(proposal_id)?;
            Ok(Withdrawal::Removed)
        }
    }
}

/// 拒绝之后，这张提案留下的东西。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Withdrawal {
    /// 没生成过：意图随目录一起删掉。
    Removed,
    /// 已经生成过：卡没有销毁，移进了草稿箱。
    Parked(PathBuf),
}

/// One image landed with an approval: bytes plus the extension (no dot).
#[derive(Debug, Clone)]
pub struct ApprovalImage {
    /// The encoded image bytes, verbatim.
    pub bytes: Vec<u8>,
    /// The container extension without a dot: `png`, `jpeg`, or `webp`.
    pub ext: String,
}

/// The images and crop boxes the frontend chose for the approved card.
#[derive(Debug, Clone, Default)]
pub struct ApprovalAssets {
    /// The framed 立绘, when the author picked one.
    pub portrait: Option<ApprovalImage>,
    /// The square 头像, when the author picked one.
    pub avatar: Option<ApprovalImage>,
    /// The 立绘 crop box, verbatim from the crop editor.
    pub portrait_crop: Option<serde_json::Value>,
    /// The 头像 crop box, verbatim from the crop editor.
    pub avatar_crop: Option<serde_json::Value>,
}

/// Sniff an image's container from its magic bytes; `png` when nothing matches.
pub fn sniff_ext(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "jpeg"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "webp"
    } else {
        "png"
    }
}

/// Approve a staged proposal: mint an id, land the raw/portrait/avatar images,
/// write the card, record its v0 baseline, then delete the staging dir.
/// Scan an import proposal's standard-expression assets staged beside `card.json`.
///
/// Filenames are `expression_<standard-label>.<ext>`; anything else is not
/// guessed and stays out of the card.
fn staged_expression_images(
    pending: &PendingStore,
    proposal_id: &str,
) -> Vec<(dio_core::expression::StandardExpression, String, Vec<u8>)> {
    let root = pending.proposal_dir(proposal_id);
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let path = entry.path();
            let name = path.file_name()?.to_str()?.to_owned();
            let rest = name.strip_prefix("expression_")?;
            let (label, ext) = rest.split_once('.')?;
            let label = dio_core::expression::StandardExpression::parse_label(label)?;
            let bytes = std::fs::read(path).ok()?;
            Some((label, ext.to_ascii_lowercase(), bytes))
        })
        .collect()
}

/// 批准一份提案：按 `namespace` 铸新 id，先写图再写卡，记下首个基线修订，
/// 最后清掉提案。任何一步失败都撤回本次写入，提案留着可重试。
pub fn approve_proposal(
    pending: &PendingStore,
    proposal_id: &str,
    revision_store: &SqliteCharacterMemoryRepository,
    recorded_at: i64,
    assets: ApprovalAssets,
    // 铸哪种号：角色走 `Cast`，用户卡走 `User`。**由调用方给**而不是在这里
    // 猜 —— 同一个提案目录既能出角色也能出用户卡，区别只在批准时选了哪一种。
    namespace: IdNamespace,
    // 用户在预览里改过的字段：`(字段路径, 新值)`，只传改过的。
    //
    // 为什么要这个参数：预览与角色管理页共用同一套字段表，改完的值必须能落进
    // 卡里，否则「改了保存不上」——而用户是照着界面改的，界面说改了他就以为改了。
    edits: &[(String, String)],
) -> Result<CharacterId, PendingError> {
    let proposal = pending.read(proposal_id)?;
    //  先问状态机，再动手：草稿上「保存」没有卡体可存，以前是 `to_card({})` 报
    //  「缺 schema_version」——说的是字段，而不是「这个状态不接受这个动作」。
    proposal
        .status
        .then(crate::card_gen::ProposalAction::Save)
        .map_err(PendingError::WrongState)?;
    let id =
        mint_id(pending.cards_dir(), namespace).map_err(|e| PendingError::Mint(e.to_string()))?;
    let mut card = proposal
        .to_card(&id)
        .map_err(|e| PendingError::Card(e.to_string()))?;
    // 走**和角色管理页同一个**校验器：两处能编辑同一个字段，就必须由同一段
    // 代码判定什么算合法，否则同一个值在一处能存、在另一处被静默丢掉。
    for (field, value) in edits {
        dio_core::card_field::set_card_field_value(&mut card, field, value)
            .map_err(|e| PendingError::Card(format!("{field}: {e}")))?;
    }
    let cards_dir = pending.cards_dir();
    let path = cards_dir.join(format!("{id}.{CARD_EXTENSION}"));
    if path.exists() {
        return Err(PendingError::AlreadyExists(path.display().to_string()));
    }

    // Images first, then the card that references them. Every write is tracked
    // so a failure takes back exactly what this call made. The three refs start
    // cleared: a body the model wrote must not leave a dangling ref behind when
    // this approval writes no asset for that slot.
    card.extensions.raw_ref = None;
    card.extensions.profile_image_ref = None;
    card.extensions.avatar_ref = None;
    let mut planned: Vec<(PathBuf, &Vec<u8>)> = Vec::new();
    if let Some(raw) = &proposal.raw {
        let ext = sniff_ext(raw);
        planned.push((cards_dir.join(format!("{id}_raw.{ext}")), raw));
        card.extensions.raw_ref = Some(format!("{id}_raw.{ext}"));
    }
    if let Some(img) = &assets.portrait {
        planned.push((
            cards_dir.join(format!("{id}_portrait.{}", img.ext)),
            &img.bytes,
        ));
        card.extensions.profile_image_ref = Some(format!("{id}_portrait.{}", img.ext));
    }
    if let Some(img) = &assets.avatar {
        planned.push((
            cards_dir.join(format!("{id}_avatar.{}", img.ext)),
            &img.bytes,
        ));
        card.extensions.avatar_ref = Some(format!("{id}_avatar.{}", img.ext));
    }
    // Imported standard-expression assets land with the same rollback contract
    // as portraits: the refs are written only after every file succeeded.
    let expression_images: Vec<(String, Vec<u8>)> = staged_expression_images(pending, proposal_id)
        .into_iter()
        .map(|(label, ext, bytes)| {
            let file = format!("{id}_expression_{}.{}", label.as_str(), ext);
            card.extensions
                .expression_refs
                .insert(label.as_str().to_string(), file.clone());
            (file, bytes)
        })
        .collect();
    for (file, bytes) in &expression_images {
        planned.push((cards_dir.join(file), bytes));
    }
    card.extensions.portrait_crop = assets.portrait_crop;
    card.extensions.avatar_crop = assets.avatar_crop;

    // #82 世界书随卡：源卡的 `character_book.entries` 原样存成
    // `{id}_worldbook.json`，卡里只存文件名。机械保真优先 —— 格式转换
    // （keys/comment/enabled → 本地设定集）延迟到「导入本世界」那一刻，
    // 批准阶段不发明结构。没有世界书的卡不写空文件。
    let world_book_bytes: Option<(String, Vec<u8>)> = card
        .extensions
        .import_source_card
        .as_ref()
        .and_then(|source| {
            source
                .get("data")
                .unwrap_or(source)
                .get("character_book")
                .and_then(|book| book.get("entries"))
                .cloned()
        })
        .filter(|entries| entries.as_array().is_some_and(|items| !items.is_empty()))
        .and_then(|entries| {
            serde_json::to_vec_pretty(&entries)
                .ok()
                .map(|body| (format!("{id}_worldbook.json"), body))
        });
    if let Some((file, body)) = &world_book_bytes {
        planned.push((cards_dir.join(file), body));
        card.extensions.world_book_ref = Some(file.clone());
    }

    let mut written: Vec<PathBuf> = Vec::new();
    for (file, bytes) in &planned {
        if let Err(e) = std::fs::write(file, bytes) {
            for done in &written {
                let _ = std::fs::remove_file(done);
            }
            return Err(io_err(e));
        }
        written.push(file.clone());
    }

    let json = card_json_for_disk(&card).map_err(PendingError::Card)?;
    if let Err(e) = std::fs::write(&path, format!("{json}\n")) {
        for done in &written {
            let _ = std::fs::remove_file(done);
        }
        return Err(io_err(e));
    }
    if let Err(e) = seed_baseline(revision_store, &id, &card, recorded_at) {
        // The card and its images are this call's own writes; taking them back
        // leaves the proposal retryable instead of admitting a card with no chain.
        let _ = std::fs::remove_file(&path);
        for done in &written {
            let _ = std::fs::remove_file(done);
        }
        return Err(PendingError::Baseline(e.to_string()));
    }
    pending.remove(proposal_id)?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use dio_core::card_gen::Importance;
    use dio_core::character_card::{CharacterCore, Gender, CARD_SCHEMA_VERSION};
    use dio_core::session::SessionId;
    use tempfile::TempDir;

    use super::*;
    use crate::card_gen::ProposalCaller;
    use crate::cards::CardLibrary;

    struct Fixture {
        dir: TempDir,
        cards: PathBuf,
        repo: SqliteCharacterMemoryRepository,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().expect("tempdir");
        let cards = dir.path().join("cards");
        std::fs::create_dir_all(&cards).expect("cards dir");
        let repo =
            SqliteCharacterMemoryRepository::open(dir.path().join("store.db")).expect("store");
        Fixture { dir, cards, repo }
    }

    fn a_draft_request() -> crate::card_gen_handler::CardGenRequest {
        crate::card_gen_handler::CardGenRequest {
            intent: "一个在渡口等人的人".to_owned(),
            importance: Importance::Minor,
            caller: ProposalCaller::Chat,
            session_id: None,
            source_turn_ids: Vec::new(),
            created_at: 7,
            name_hint: Some("苏晚".to_owned()),
            species_hint: None,
            position: None,
        }
    }

    /// 草稿上「保存」是**不存在的动作**：状态机先拒绝，不再走到 `to_card({})`。
    ///
    /// 旧行为：`to_card` 把 `{}` 塞进 `CharacterCard`，serde 报「缺 schema_version」——
    /// 用户看到的是字段缺失，而不是「这张提案还没生成」。
    #[test]
    fn saving_a_draft_is_refused_by_the_state_machine() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        let draft = crate::card_gen::stage_draft(&store, &a_draft_request()).expect("stage draft");

        let err = approve_proposal(
            &store,
            &draft.proposal_id,
            &f.repo,
            7,
            ApprovalAssets::default(),
            crate::cards::IdNamespace::Cast,
            &[],
        )
        .expect_err("草稿上没有「保存」这条边");

        match err {
            PendingError::WrongState(t) => {
                assert_eq!(t.status, crate::card_gen::ProposalStatus::Draft);
                assert_eq!(t.action, crate::card_gen::ProposalAction::Save);
            }
            other => panic!("要的是状态错误，拿到 {other}"),
        }
    }

    /// 拒绝一张**没生成过**的提案：意图随目录一起走。
    #[test]
    fn rejecting_a_draft_removes_the_intent() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        let draft = crate::card_gen::stage_draft(&store, &a_draft_request()).expect("stage draft");

        assert_eq!(
            withdraw_proposal(&store, &draft.proposal_id).expect("reject draft"),
            Withdrawal::Removed
        );
        assert!(store.list().expect("list").is_empty());
        assert!(matches!(
            withdraw_proposal(&store, &draft.proposal_id),
            Err(PendingError::NotFound(_))
        ));
    }

    /// 拒绝一张**已生成**的提案：卡不销毁，进草稿箱。
    ///
    /// owner 的模型里「不落盘」不等于「不存在」：卡是花过钱的资产，拒绝只是回答
    /// 「这个人这次不进故事」，不是把资产扔掉。
    #[test]
    fn rejecting_a_generated_proposal_parks_the_card() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        // 直接铺一个已生成态提案（带卡体）：这条用例不碰模型。
        let proposal = crate::card_gen::CardProposal {
            status: crate::card_gen::ProposalStatus::Generated,
            proposal_id: "prop_parked".to_owned(),
            session_id: None,
            caller: ProposalCaller::Chat,
            importance: Importance::Minor,
            intent: "一个在渡口等人的人".to_owned(),
            name_hint: None,
            species_hint: None,
            created_at: 7,
            source_turn_ids: Vec::new(),
            card: serde_json::json!({
                "schema_version": CARD_SCHEMA_VERSION,
                "core": {
                    "name": "苏晚",
                    "species": "人类",
                    "core_identity": "渡口等人的人",
                    "core_personality": [],
                    "core_principles": [],
                    "role_anchors": [],
                    "long_term_goals": [],
                    "gender": "unspecified"
                },
                "cold_start": null,
                "adaptive_interface": {},
                "extensions": {}
            }),
            portrait_prompt: None,
            portrait_crop: None,
            avatar_crop: None,
            raw: None,
            position: None,
        };
        store.stage(&proposal).expect("stage generated");

        let outcome = withdraw_proposal(&store, "prop_parked").expect("reject");
        assert!(matches!(outcome, Withdrawal::Parked(_)), "{outcome:?}");
        // 提案区空了，草稿箱里有它，卡体还在。
        assert!(store.list().expect("list").is_empty());
        let parked = store.drafts_root().join("prop_parked");
        assert!(parked.join("card.json").is_file(), "卡体不该被删掉");
    }

    /// 草稿箱里的卡要能被列出来、读回来，也能放回审批 —— 否则「不销毁」只是
    /// 一句看不见的承诺。
    #[test]
    fn a_parked_card_can_be_listed_read_and_restored() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        store.stage(&proposal("prop-parked", 3)).expect("stage");
        withdraw_proposal(&store, "prop-parked").expect("reject generated");

        let drafts = store.list_drafts().expect("list drafts");
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].proposal_id, "prop-parked");
        assert_eq!(
            store.read_draft("prop-parked").expect("read").card,
            proposal("prop-parked", 3).card
        );

        store.restore_draft("prop-parked").expect("restore");
        assert!(store.list_drafts().expect("drafts").is_empty());
        assert_eq!(store.list().expect("pending").len(), 1, "放回之后回到待决");
        assert!(matches!(
            store.restore_draft("prop-parked"),
            Err(PendingError::NotFound(_))
        ));
    }

    /// 草稿：能列出来、能读回来、`card` 为空 —— 而且**没有** `card.json`。
    ///
    /// 这一条是两阶段的地基：待批准的东西必须能被列表看到，否则用户永远不知道
    /// 有个请求在等他。
    #[test]
    fn a_draft_is_listed_and_has_no_card_body() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        let draft = crate::card_gen::stage_draft(&store, &a_draft_request()).expect("stage draft");

        assert_eq!(draft.status, crate::card_gen::ProposalStatus::Draft);
        let listed = store.list().expect("list");
        assert_eq!(listed.len(), 1, "草稿要在列表里");
        assert_eq!(listed[0].status, crate::card_gen::ProposalStatus::Draft);
        assert!(
            listed[0].card.as_object().is_some_and(|o| o.is_empty()),
            "草稿没有卡体"
        );
        assert_eq!(
            listed[0].name_hint.as_deref(),
            Some("苏晚"),
            "预填提示要留着"
        );
        assert!(
            !f.cards
                .join(".pending")
                .join(&draft.proposal_id)
                .join("card.json")
                .exists(),
            "草稿目录里不该有 card.json：它的缺席就是「还没生成」"
        );
    }

    /// 旧提案没有 `status` 字段：读回来必须是**已生成**，不能变成空草稿。
    #[test]
    fn a_proposal_from_before_this_change_reads_as_generated() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        let dir = f.cards.join(".pending").join("prop_old");
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(
            dir.join("card.json"),
            serde_json::to_string_pretty(&sample_body()).expect("json"),
        )
        .expect("card");
        std::fs::write(
            dir.join("meta.json"),
            serde_json::json!({
                "proposal_id": "prop_old",
                "session_id": null,
                "caller": "user",
                "importance": "minor",
                "intent": "旧提案",
                "created_at": 1,
                "source_turn_ids": []
            })
            .to_string(),
        )
        .expect("meta");

        let read = store.read("prop_old").expect("read");
        assert_eq!(
            read.status,
            crate::card_gen::ProposalStatus::Generated,
            "缺 status 的旧数据按已生成处理，否则卡片内容会被当成空表单"
        );
        assert!(read.card.as_object().is_some_and(|o| !o.is_empty()));
    }

    /// 草稿的输入能被改，而且改完立刻读得回来。
    ///
    /// 这是「批准之前可以改意图」的地基：用户改的那几行存在 `.pending/` 里，
    /// 生成失败重试一次不会丢。
    #[test]
    fn a_draft_can_be_rewritten_in_place() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        let mut draft = crate::card_gen::stage_draft(&store, &a_draft_request()).expect("stage");

        draft.intent = "一个在渡口等了三天的信使".to_string();
        draft.importance = Importance::Major;
        store.rewrite_draft(&draft).expect("rewrite");

        let read = store.read(&draft.proposal_id).expect("read");
        assert_eq!(read.intent, "一个在渡口等了三天的信使");
        assert_eq!(read.importance, Importance::Major);
        assert_eq!(
            read.name_hint.as_deref(),
            Some("苏晚"),
            "没改的那一行要留着"
        );
        assert!(
            !f.cards
                .join(".pending")
                .join(&draft.proposal_id)
                .join("card.json")
                .exists(),
            "改写草稿不该长出一张卡体"
        );
    }

    /// 成品不能被 `rewrite_draft` 改写：它有自己的副本与版本链。
    #[test]
    fn rewriting_a_generated_proposal_is_refused() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        store.stage(&proposal("prop-1", 0)).expect("stage");
        let err = store
            .rewrite_draft(&proposal("prop-1", 0))
            .expect_err("成品不能原地改写");
        assert!(
            matches!(err, PendingError::Card(_)),
            "错误类别要是卡，不是 IO"
        );
    }

    /// 批准时把预览里改过的字段落进卡 —— 与角色管理页同一个校验器。
    ///
    /// 没有这一条，「改了保存不上」就是一个界面看不出来的缺陷：保存成功、
    /// 卡里还是旧的。
    #[test]
    fn approval_applies_the_fields_edited_in_the_preview() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        store.stage(&proposal("prop-1", 0)).expect("stage");

        let id = approve_proposal(
            &store,
            "prop-1",
            &f.repo,
            42,
            ApprovalAssets::default(),
            IdNamespace::Cast,
            &[
                ("core.name".to_string(), "林小晚".to_string()),
                (
                    "core.core_personality".to_string(),
                    "沉静; 嘴硬".to_string(),
                ),
            ],
        )
        .expect("approve");

        let library = CardLibrary::load_dir(&f.cards).expect("library");
        let loaded = library.get(&id).expect("card loaded");
        assert_eq!(loaded.card.core.name, "林小晚");
        assert_eq!(
            loaded.card.core.core_personality,
            vec!["沉静".to_string(), "嘴硬".to_string()],
            "列表字段按分号重新拆开"
        );
    }

    /// 校验失败就整笔拒绝，不留半张卡。
    #[test]
    fn an_invalid_edit_refuses_the_whole_approval() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        store.stage(&proposal("prop-1", 0)).expect("stage");

        let err = approve_proposal(
            &store,
            "prop-1",
            &f.repo,
            42,
            ApprovalAssets::default(),
            IdNamespace::Cast,
            // 性别是闭集，写错就是错 —— 与角色管理页同一个 `set_card_field_value`。
            // （姓名可以清空：那个字段后端只要求非空的是**列表**与**策略**。）
            &[("core.gender".to_string(), "femlae".to_string())],
        )
        .expect_err("闭集字段写错要被拒");
        assert!(matches!(err, PendingError::Card(_)), "错误类别要是卡");
        assert!(
            CardLibrary::load_dir(&f.cards)
                .expect("library")
                .iter()
                .next()
                .is_none(),
            "拒绝之后一张卡都不该落盘"
        );
        assert!(
            store.read("prop-1").is_ok(),
            "提案还在，用户可以改完再存一次"
        );
    }

    fn sample_body() -> serde_json::Value {
        let card = dio_core::character_card::CharacterCard {
            schema_version: CARD_SCHEMA_VERSION.to_string(),
            character_id: Default::default(),
            core: CharacterCore {
                name: "林晚".to_string(),
                species: "人类".to_string(),
                core_identity: "驿站的女驿丞".to_string(),
                core_personality: vec!["沉静".to_string(), "记性极好".to_string()],
                core_principles: vec![],
                role_anchors: vec!["驿丞".to_string()],
                long_term_goals: vec![],
                gender: Gender::Female,
                public_title: String::new(),
                aliases: Vec::new(),
            },
            cold_start: None,
            adaptive_interface: Default::default(),
            extensions: Default::default(),
        };
        let mut value = serde_json::to_value(&card).expect("card json");
        value
            .as_object_mut()
            .expect("card object")
            .remove("character_id");
        value
    }

    fn proposal(id: &str, created_at: i64) -> CardProposal {
        CardProposal {
            status: crate::card_gen::ProposalStatus::Generated,
            proposal_id: id.to_string(),
            session_id: Some("story_00000001".to_string()),
            name_hint: None,
            species_hint: None,
            caller: ProposalCaller::Chat,
            importance: Importance::Minor,
            intent: "一个在驿站帮忙的沉默女人".to_string(),
            created_at,
            source_turn_ids: vec!["t-1".to_string()],
            card: sample_body(),
            portrait_prompt: Some("a quiet woman at a relay station".to_string()),
            portrait_crop: Some(serde_json::json!({"x": 0.1, "y": 0.0, "w": 0.8, "h": 1.0})),
            avatar_crop: Some(serde_json::json!({"x": 0.25, "y": 0.0, "size": 0.5})),
            raw: Some(vec![0x89, b'P', b'N', b'G', 1, 2, 3]),
            position: None,
        }
    }

    /// The 1x1 transparent PNG, as raw bytes.
    const TINY_PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0xDA, 0x63, 0x64,
        0x60, 0xF8, 0x5F, 0x0F, 0x00, 0x02, 0x87, 0x01, 0x80, 0xEB, 0x47, 0xBA, 0x92, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn stage_list_read_round_trip() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        let p = proposal("prop-1", 100);
        store.stage(&p).expect("stage");

        let dir = f.cards.join(".pending/prop-1");
        assert!(dir.join("card.json").is_file());
        assert!(dir.join("raw.png").is_file());
        let meta: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("meta.json")).expect("meta"))
                .expect("meta json");
        assert!(meta.get("card").is_none());
        assert!(meta.get("raw").is_none());
        assert_eq!(meta["proposal_id"], "prop-1");

        assert_eq!(store.list().expect("list"), vec![p.clone()]);
        assert_eq!(store.read("prop-1").expect("read"), p);
    }

    #[test]
    fn staging_without_raw_writes_no_png() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        let mut p = proposal("prop-2", 0);
        p.raw = None;
        store.stage(&p).expect("stage");
        assert!(!f.cards.join(".pending/prop-2/raw.png").exists());
        assert_eq!(store.read("prop-2").expect("read"), p);
        assert_eq!(store.list().expect("list"), vec![p]);
    }

    #[test]
    fn list_is_sorted_by_created_at_and_skips_malformed_entries() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        store.stage(&proposal("new", 200)).expect("stage new");
        store.stage(&proposal("old", 100)).expect("stage old");
        let bad = f.cards.join(".pending/bad");
        std::fs::create_dir_all(&bad).expect("bad dir");
        std::fs::write(bad.join("card.json"), "not json").expect("bad card");

        let listed = store.list().expect("list");
        let ids: Vec<&str> = listed.iter().map(|p| p.proposal_id.as_str()).collect();
        assert_eq!(ids, vec!["old", "new"]);
    }

    #[test]
    fn approval_admits_the_card_and_seeds_v0_only() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        store.stage(&proposal("prop-1", 0)).expect("stage");

        let id = approve_proposal(
            &store,
            "prop-1",
            &f.repo,
            42,
            ApprovalAssets::default(),
            IdNamespace::Cast,
            &[],
        )
        .expect("approve");
        assert!(f.cards.join(format!("{id}.json")).is_file());
        let library = CardLibrary::load_dir(&f.cards).expect("library");
        assert_eq!(library.len(), 1);
        let loaded = library.get(&id).expect("card loaded");
        assert_eq!(loaded.card.character_id, id);
        assert_eq!(loaded.card.core.name, "林晚");

        assert!(!f.cards.join(".pending/prop-1").exists());
        assert!(store.list().expect("list").is_empty());

        let history = crate::card_apply::history(&f.repo, &id).expect("history");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].version, 0);
        assert_eq!(history[0].recorded_at, 42);

        let session = SessionId::new("story_00000001");
        assert!(f
            .repo
            .all_character_states(&session)
            .expect("states")
            .is_empty());
        let conn = rusqlite::Connection::open(f.dir.path().join("store.db")).expect("db");
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM character_states", [], |r| r.get(0))
            .expect("count");
        assert_eq!(rows, 0);
    }

    #[test]
    fn approval_lands_raw_portrait_avatar_and_crops() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        store.stage(&proposal("prop-1", 0)).expect("stage");
        let assets = ApprovalAssets {
            portrait: Some(ApprovalImage {
                bytes: TINY_PNG.to_vec(),
                ext: "png".to_string(),
            }),
            avatar: Some(ApprovalImage {
                bytes: TINY_PNG.to_vec(),
                ext: "png".to_string(),
            }),
            portrait_crop: Some(serde_json::json!({"x": 0.1, "y": 0.0, "w": 0.8, "h": 1.0})),
            avatar_crop: Some(serde_json::json!({"x": 0.25, "y": 0.0, "size": 0.5})),
        };

        let id = approve_proposal(
            &store,
            "prop-1",
            &f.repo,
            42,
            assets,
            IdNamespace::Cast,
            &[],
        )
        .expect("approve");
        let library = CardLibrary::load_dir(&f.cards).expect("library");
        let loaded = library.get(&id).expect("card loaded");
        assert_eq!(
            loaded.card.extensions.raw_ref.as_deref(),
            Some(format!("{id}_raw.png").as_str())
        );
        assert_eq!(
            loaded.card.extensions.profile_image_ref.as_deref(),
            Some(format!("{id}_portrait.png").as_str())
        );
        assert_eq!(
            loaded.card.extensions.avatar_ref.as_deref(),
            Some(format!("{id}_avatar.png").as_str())
        );
        assert_eq!(
            loaded.card.extensions.portrait_crop,
            Some(serde_json::json!({"x": 0.1, "y": 0.0, "w": 0.8, "h": 1.0}))
        );
        assert_eq!(
            loaded.card.extensions.avatar_crop,
            Some(serde_json::json!({"x": 0.25, "y": 0.0, "size": 0.5}))
        );
        assert!(f.cards.join(format!("{id}_raw.png")).is_file());
        assert!(f.cards.join(format!("{id}_portrait.png")).is_file());
        assert!(f.cards.join(format!("{id}_avatar.png")).is_file());

        let history = crate::card_apply::history(&f.repo, &id).expect("history");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].version, 0);
        assert!(!f.cards.join(".pending/prop-1").exists());
    }

    #[test]
    fn approval_without_raw_or_assets_is_text_only() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        let mut p = proposal("prop-1", 0);
        p.raw = None;
        store.stage(&p).expect("stage");

        let id = approve_proposal(
            &store,
            "prop-1",
            &f.repo,
            42,
            ApprovalAssets::default(),
            IdNamespace::Cast,
            &[],
        )
        .expect("approve");
        let library = CardLibrary::load_dir(&f.cards).expect("library");
        let loaded = library.get(&id).expect("card loaded");
        assert_eq!(loaded.card.extensions.raw_ref, None);
        assert_eq!(loaded.card.extensions.profile_image_ref, None);
        assert_eq!(loaded.card.extensions.avatar_ref, None);
        assert_eq!(loaded.card.extensions.portrait_crop, None);
        assert_eq!(loaded.card.extensions.avatar_crop, None);
        assert!(!f.cards.join(format!("{id}_raw.png")).exists());
        assert!(!f.cards.join(format!("{id}_portrait.png")).exists());
        assert!(!f.cards.join(format!("{id}_avatar.png")).exists());

        let history = crate::card_apply::history(&f.repo, &id).expect("history");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].version, 0);
        assert!(!f.cards.join(".pending/prop-1").exists());
    }

    #[test]
    fn sniff_ext_recognizes_png_jpeg_webp_and_defaults() {
        assert_eq!(sniff_ext(TINY_PNG), "png");
        assert_eq!(sniff_ext(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10]), "jpeg");
        assert_eq!(sniff_ext(b"RIFF\x00\x00\x00\x00WEBPVP8 "), "webp");
        assert_eq!(sniff_ext(&[1, 2, 3]), "png");
    }

    #[test]
    fn reject_removes_the_proposal_and_leaves_the_library_empty() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        store.stage(&proposal("prop-1", 0)).expect("stage");
        store.remove("prop-1").expect("reject");
        assert!(!f.cards.join(".pending/prop-1").exists());
        assert!(store.list().expect("list").is_empty());
        assert!(CardLibrary::load_dir(&f.cards).expect("library").is_empty());
        assert!(matches!(
            store.remove("prop-1"),
            Err(PendingError::NotFound(_))
        ));
    }

    #[test]
    fn staging_twice_refuses_to_clobber() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        let p = proposal("prop-1", 0);
        store.stage(&p).expect("first stage");
        let mut changed = p.clone();
        changed.intent = "another idea".to_string();
        let err = store.stage(&changed).unwrap_err();
        assert!(matches!(err, PendingError::AlreadyExists(_)), "{err:?}");
        assert_eq!(store.read("prop-1").expect("read"), p);
    }

    #[test]
    fn list_without_pending_dir_is_empty() {
        let f = fixture();
        let store = PendingStore::new(&f.cards);
        assert!(!f.cards.join(".pending").exists());
        assert!(store.list().expect("list").is_empty());
        assert!(matches!(store.read("nope"), Err(PendingError::NotFound(_))));
    }
}

#[cfg(test)]
mod world_book_tests {
    use super::*;
    use tempfile::TempDir;

    /// #82 世界书随卡：带 `character_book.entries` 的导入提案在批准时把
    /// entries 原样存成 `{id}_worldbook.json`，卡里存文件名；没有世界书的
    /// 卡不写文件、不带 ref。
    #[test]
    fn approving_an_import_lands_the_world_book_beside_the_card() {
        let dir = TempDir::new().unwrap();
        let cards = dir.path().join("cards");
        std::fs::create_dir_all(&cards).unwrap();
        let repo = SqliteCharacterMemoryRepository::open(dir.path().join("store.db")).unwrap();
        let source = serde_json::json!({
            "spec": "chara_card_v2",
            "data": {
                "name": "苏晚",
                "description": "守灯人",
                "character_book": {
                    "entries": [
                        { "keys": ["灯"], "content": "灯塔在渡口以北", "enabled": true }
                    ]
                }
            }
        });
        let dto = crate::char_interop::dto_from_raw_json(&source, "玩家").unwrap();
        let proposal = crate::char_interop::stage_import_proposal(&cards, &dto).unwrap();
        let store = PendingStore::new(&cards);

        let id = approve_proposal(
            &store,
            &proposal.proposal_id,
            &repo,
            7,
            ApprovalAssets::default(),
            crate::cards::IdNamespace::Cast,
            &[],
        )
        .unwrap();

        let file = cards.join(format!("{id}_worldbook.json"));
        assert!(file.exists(), "the world book lands beside the card");
        let entries: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(
            entries[0]["content"], "灯塔在渡口以北",
            "entries stay verbatim"
        );

        let saved = crate::cards::load_card(cards.join(format!("{id}.json"))).unwrap();
        assert_eq!(
            saved.extensions.world_book_ref.as_deref(),
            Some(format!("{id}_worldbook.json").as_str()),
        );
    }

    #[test]
    fn a_card_without_a_world_book_writes_no_world_book_file() {
        let dir = TempDir::new().unwrap();
        let cards = dir.path().join("cards");
        std::fs::create_dir_all(&cards).unwrap();
        let repo = SqliteCharacterMemoryRepository::open(dir.path().join("store.db")).unwrap();
        let source = serde_json::json!({
            "spec": "chara_card_v2",
            "data": { "name": "苏晚", "description": "守灯人" }
        });
        let dto = crate::char_interop::dto_from_raw_json(&source, "玩家").unwrap();
        let proposal = crate::char_interop::stage_import_proposal(&cards, &dto).unwrap();
        let store = PendingStore::new(&cards);

        let id = approve_proposal(
            &store,
            &proposal.proposal_id,
            &repo,
            7,
            ApprovalAssets::default(),
            crate::cards::IdNamespace::Cast,
            &[],
        )
        .unwrap();

        let entries: Vec<_> = std::fs::read_dir(&cards)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|name| name.contains("worldbook"))
            .collect();
        assert!(
            entries.is_empty(),
            "no world book file without a book: {entries:?}"
        );
        let saved = crate::cards::load_card(cards.join(format!("{id}.json"))).unwrap();
        assert!(saved.extensions.world_book_ref.is_none());
    }
}
