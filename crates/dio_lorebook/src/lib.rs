//! Diorama's worldbuilding layer: the lorebook and a character's role-world.
//!
//! # Why this is its own crate
//!
//! Because a world is not a character.
//!
//! The lorebook is **one world's canon, shared**: two people standing in the
//! same room are reading the same laws, so nothing in this crate is keyed by a
//! character. That is not a simplification — it is the invariant the type
//! signatures exist to hold, because a store that took a `CharacterId` would
//! let two people in one room read different laws, and every test written
//! against a single chain would still pass.
//!
//! A card belongs to a character and is revised by them. A lorebook belongs to
//! the world and is revised by its author; the people in it have no standing
//! to change it. Those are different lifecycles, and putting them in one module
//! would imply an authority relationship that does not exist.
//!
//! # What lives here, and what deliberately does not
//!
//! - [`lorebook::Lorebook`] — the world's rules, canon plus optional detail.
//! - [`lorebook::LoreRevision`] — one version of them, in one single line.
//! - [`lorebook::LorebookStore`] — persistence, as a trait so `dio_store`
//!   implements it and this crate never depends on SQLite.
//!
//! It does **not** depend on `dio_store`, and that is the constraint worth
//! stating: the moment this crate reaches for a database it can hold, the
//! dependency runs `dio_lorebook -> dio_store` while `dio_store` already
//! depends on the core, and the shape of the system stops being explainable in
//! one sentence. Persistence arrives as an implementation of a trait declared
//! here, never as a call into a store.
//!
//! The companion type — `RoleWorld`, a character's own understanding of these
//! rules — is declared here for the same reason it lives here: it is generated
//! *from* the lorebook, so the two must be able to see each other's contracts
//! without either reaching sideways.

pub mod lorebook;
pub mod roleworld;
