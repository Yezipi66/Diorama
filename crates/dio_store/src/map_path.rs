//! Resolving a position to a place on the map, and putting missing places on it.
//!
//! # What a position is
//!
//! A character stands at a [`CharacterPosition`]: a realm, a zone, a scene, and
//! an optional free-form detail. The map is a three-layer tree of the same
//! three names — realm(1) / zone(2) / scene(3) — and the detail is not a node:
//! it is what you are standing on *within* a scene ("by the water", "under the
//! bridge"), and it does not need a row of its own.
//!
//! So the question this module answers is: **is there a place on the map that
//! this position names, and if not, which layer is missing?**
//!
//! # 界也按名字找（多界）
//!
//! 一个世界可以有多个界：仙界 / 人界 / 妖界 / 地狱…… 顶层每个节点就是一个界，
//! 按名字区分，和域/场/处一样在上一层下面找。
//!
//! 旧数据是另一回事：那时候每个世界只有一个界，名字取自世界名（"世界1"），而
//! 角色位置里的 `realm` 是它自己对那块地的叫法（"冥界"、"渡口边"），两者本来
//! 就不相等。所以 [`find_realm`] 留了一条兜底：顶层找不到同名界、但顶层只有
//! 一个界时，就用那一个 —— 旧库的位置因此继续有效，而多界世界按名字匹配。
//!
//! Matching them by name rather than by "nearest match" is deliberate. A
//! fuzzy match would let a character walk into "渡口边" and end up standing
//! in "渡口" because the strings look alike, and the map would quietly grow
//! two names for one place. Exact means exact: the same string is the same
//! place, and a different string is a place that does not exist yet.
//!
//! # What happens when a layer is missing
//!
//! Nothing is created here. Creating a node is the user's call — a place that
//! does not exist on the map is a proposal, and proposals are answered by a
//! human ([`crate::sqlite::SqliteCharacterMemoryRepository::add_pending_map_change`]).
//! This module reports *which* layer is missing so the caller can queue the
//! right proposal, and [`ensure_path`] puts the layers in place once the user
//! has said yes.

use dio_core::session::position::CharacterPosition;

use crate::sqlite::{MapState, SqliteCharacterMemoryRepository, StoreError};

/// The layer a map node sits on.
///
/// The numbers are the ones `map_states.layer` stores: 1 = realm, 2 = zone,
/// 3 = scene.
pub const LAYER_REALM: i64 = 1;
pub const LAYER_ZONE: i64 = 2;
pub const LAYER_SCENE: i64 = 3;

/// 旧库里那个「唯一界」的固定 id。
///
/// v-早期一个世界只有一个界，id 写死成这个值，名字等于世界名。现在界可以有很多
/// （仙界 / 人界 / 妖界…），新界的 id 由创建方发号；这个常量只用来认出旧数据，
/// 以及让「旧库读位置」的兜底规则能找到那一个界。
pub const REALM_ROOT_ID: &str = "realm_root";

/// 按名字找界；找不到时，如果顶层恰好只有一个界，就落到它。
///
/// # 为什么有那条兜底
///
/// 旧库只有 `realm_root` 一个界，名字是世界名；而角色位置里的 `realm` 是角色
/// 自己对那块地的叫法（「冥界」「渡口边」），两者本来就不相等。多界之后按名字
/// 匹配是对的，但旧数据不能被这条新规则判成「站在不存在的地方」。所以：
/// 顶层有同名界 → 就是它；没有同名界但顶层只有一个界 → 就是那一个；否则才是
/// 真的找不到。
fn find_realm(
    repo: &SqliteCharacterMemoryRepository,
    session: &str,
    name: &str,
) -> Result<Option<MapState>, StoreError> {
    let roots: Vec<MapState> = repo
        .list_map_children(session, "")?
        .into_iter()
        .filter(|node| node.status == "active")
        .collect();
    if let Some(hit) = roots.iter().find(|node| node.name == name) {
        return Ok(Some(hit.clone()));
    }
    if roots.len() == 1 {
        return Ok(roots.into_iter().next());
    }
    Ok(None)
}

/// What a path resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapPath {
    /// Every layer of the path is on the map.
    ///
    /// The ids are the nodes' own ids, so a caller that needs to hang
    /// something off a node has the id to do it with.
    Complete {
        /// The realm node's id.
        realm_id: String,
        /// The zone node's id.
        zone_id: String,
        /// The scene node's id.
        scene_id: String,
    },
    /// The path stops at a layer: everything below `missing_layer` is absent.
    ///
    /// `parent_id` is the id of the node the missing layer would hang under —
    /// for a missing zone that is the realm, for a missing scene that is the
    /// zone. It is empty only when the realm itself is missing, which cannot
    /// happen in a world with a seeded map and is reported as
    /// [`MapPath::Missing`] with `parent_id` empty rather than as a fourth
    /// variant, so a caller has one shape to handle.
    Missing {
        /// The layer that is not on the map yet.
        missing_layer: i64,
        /// The name that was looked for.
        missing_name: String,
        /// The id of the node it would hang under, empty if there is none.
        parent_id: String,
    },
}

impl MapPath {
    /// Whether every layer of the path exists.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        matches!(self, Self::Complete { .. })
    }
}

/// Look up the map node for `name` among `parent_id`'s children.
///
/// An empty `parent_id` means the realm layer, which is the one node the
/// world always has.
fn find_child(
    repo: &SqliteCharacterMemoryRepository,
    session: &str,
    parent_id: &str,
    name: &str,
) -> Result<Option<MapState>, StoreError> {
    let children = repo.list_map_children(session, parent_id)?;
    Ok(children.into_iter().find(|c| c.name == name))
}

/// Resolve a position's three names against the map.
///
/// The realm is taken as the world's one realm, whatever the position calls
/// it; the zone and the scene are looked up by name under the layer above.
pub fn resolve_path(
    repo: &SqliteCharacterMemoryRepository,
    session: &str,
    position: &CharacterPosition,
) -> Result<MapPath, StoreError> {
    let Some(realm) = find_realm(repo, session, position.realm.as_str())? else {
        // No realm at all: the world has no map yet, so the very first layer
        // is missing. The parent is empty because there is nothing to hang it
        // under.
        return Ok(MapPath::Missing {
            missing_layer: LAYER_REALM,
            missing_name: position.realm.as_str().to_owned(),
            parent_id: String::new(),
        });
    };

    let Some(zone) = find_child(repo, session, &realm.id, position.zone.as_str())? else {
        return Ok(MapPath::Missing {
            missing_layer: LAYER_ZONE,
            missing_name: position.zone.as_str().to_owned(),
            parent_id: realm.id.clone(),
        });
    };

    let Some(scene) = find_child(repo, session, &zone.id, position.scene.as_str())? else {
        return Ok(MapPath::Missing {
            missing_layer: LAYER_SCENE,
            missing_name: position.scene.as_str().to_owned(),
            parent_id: zone.id.clone(),
        });
    };

    Ok(MapPath::Complete {
        realm_id: realm.id,
        zone_id: zone.id,
        scene_id: scene.id,
    })
}

/// The ids a path resolves to, or the first layer that is missing.
pub fn resolve_scene_id(
    repo: &SqliteCharacterMemoryRepository,
    session: &str,
    position: &CharacterPosition,
) -> Result<Result<String, MapPath>, StoreError> {
    match resolve_path(repo, session, position)? {
        MapPath::Complete { scene_id, .. } => Ok(Ok(scene_id)),
        missing @ MapPath::Missing { .. } => Ok(Err(missing)),
    }
}

/// Put every layer of a path on the map, creating what is absent.
///
/// This is the "user said yes" half: the caller queues a proposal for a
/// missing layer, the user approves it, and *then* this runs. It creates the
/// missing layers along the path — a missing scene needs its zone to exist
/// too, and a missing zone needs its realm, and a path that names a zone
/// that does not exist cannot have a scene under it.
///
/// Returns the scene node's id.
///
/// # Ids
///
/// Created nodes get their id from the pending row that authorised them
/// (`map_{:08}`), so a node's id and the approval that created it are the
/// same fact. Nodes created to *support* an approved path (the zone under a
/// scene, say) get an id derived from the same row with the layer appended,
/// so one approval produces one family of ids and no two of them collide.
pub fn ensure_path(
    repo: &SqliteCharacterMemoryRepository,
    session: &str,
    position: &CharacterPosition,
    approval_id: i64,
) -> Result<String, StoreError> {
    ensure_named_path(
        repo,
        session,
        position.realm.as_str(),
        position.zone.as_str(),
        position.scene.as_str(),
        approval_id,
    )
}

/// Put a named path on the map, creating what is absent.
///
/// The names, not a [`CharacterPosition`], because the caller that holds a
/// path is often holding three strings it read out of a queue row — and a
/// position with empty segments would create a node with an empty name.
pub fn ensure_named_path(
    repo: &SqliteCharacterMemoryRepository,
    session: &str,
    realm_name: &str,
    zone_name: &str,
    scene_name: &str,
    approval_id: i64,
) -> Result<String, StoreError> {
    //  主人批准的地点：记 `approved`、没有来源（§5.10），删除对话不撤（v49 记账）。
    let approved = crate::StateSource::new(crate::StateActor::Approved, Vec::<String>::new());
    // 界按名字找：多界世界里「仙界」和「人界」是两个地方。旧库只有一个界时
    // `find_realm` 会兜底到它，所以角色嘴里那个叫法不会因为改规则而失去落脚点。
    let realm = match find_realm(repo, session, realm_name)? {
        Some(realm) => realm,
        None => {
            let id = node_id(approval_id, LAYER_REALM);
            repo.insert_map_state_by(
                session,
                LAYER_REALM,
                &id,
                None,
                realm_name,
                None,
                "llm_move",
                &approved,
            )?;
            repo.load_map_state(session, &id)?.ok_or_else(|| {
                StoreError::Sqlite("the realm node was written but cannot be read back".to_string())
            })?
        }
    };

    let zone = match find_child(repo, session, &realm.id, zone_name)? {
        Some(zone) => zone,
        None => {
            let id = node_id(approval_id, LAYER_ZONE);
            repo.insert_map_state_by(
                session,
                LAYER_ZONE,
                &id,
                Some(&realm.id),
                zone_name,
                None,
                "llm_move",
                &approved,
            )?;
            repo.load_map_state(session, &id)?.ok_or_else(|| {
                StoreError::Sqlite("the zone node was written but cannot be read back".to_string())
            })?
        }
    };

    let scene = match find_child(repo, session, &zone.id, scene_name)? {
        Some(scene) => scene,
        None => {
            let id = node_id(approval_id, LAYER_SCENE);
            repo.insert_map_state_by(
                session,
                LAYER_SCENE,
                &id,
                Some(&zone.id),
                scene_name,
                None,
                "llm_move",
                &approved,
            )?;
            repo.load_map_state(session, &id)?.ok_or_else(|| {
                StoreError::Sqlite("the scene node was written but cannot be read back".to_string())
            })?
        }
    };

    Ok(scene.id)
}

/// The id of a node created under one approval.
///
/// The layer is part of the id because one approval can create up to three
/// nodes (a scene plus the zone under it plus the realm under that), and they
/// all have to be distinct.
fn node_id(approval_id: i64, layer: i64) -> String {
    format!("map_{approval_id:08}_{layer}")
}
