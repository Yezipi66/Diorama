//! Stage 0 of the auto character-card generation system: the portrait provider
//! contract.
//!
//! # Why this module exists
//!
//! A generated card may carry a portrait, and the portrait is produced by an
//! external image service (ComfyUI). The card-generation pipeline must not care
//! *which* service it is talking to, only that it can hand over a prompt and
//! get bytes back — so the contract lives here, in `dio_core`, with no HTTP
//! dependency and no I/O. The real client is `dio_app::portrait::ComfyUiProvider`.
//!
//! # The boundary this module draws
//!
//! * **No cropping.** The bytes returned here are the untouched generated image.
//!   Framing a portrait or an avatar out of it is the frontend canvas's job
//!   (design §8); a second crop implementation on the Rust side would be a
//!   second answer to "where is the face".
//! * **No card schema.** `PortraitRequest` / `PortraitError` are not card
//!   fields. `portrait_prompt` is a proposal-level field, deliberately absent
//!   from [`crate::card_field::CARD_FIELD_PATHS`].
//! * **Failure is not fatal.** [`PortraitError::Unset`] exists so a caller can
//!   tell "no image service is configured" from "the image service failed"; the
//!   design says a failed image must not block the card text.

use serde::{Deserialize, Serialize};

/// One portrait-generation request.
///
/// A plain data carrier: the provider reads it, fills in whatever defaults its
/// workflow needs, and returns bytes. `workflow` is the escape hatch — when it
/// is `None` the provider uses its built-in minimal txt2img template, and when
/// it is `Some` it is a **template** overriding that one. Either way the
/// provider does the placeholder substitution; the caller does not pre-bake
/// the graph, because then the two halves would each own a copy of the token
/// vocabulary and could drift.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortraitRequest {
    /// The positive prompt.
    pub prompt: String,
    /// The negative prompt, if the workflow has a slot for one.
    pub negative_prompt: Option<String>,
    /// Output width in pixels.
    pub width: u32,
    /// Output height in pixels.
    pub height: u32,
    /// Deterministic seed. `None` lets the provider choose one.
    pub seed: Option<u64>,
    /// A caller-supplied ComfyUI workflow, already placeholder-substituted.
    /// `None` selects the provider's built-in workflow.
    pub workflow: Option<serde_json::Value>,
    /// Reference images to condition on (img2img / ControlNet init images).
    /// Empty for a pure txt2img call.
    pub init_images: Vec<Vec<u8>>,
}

/// Why a portrait could not be produced.
///
/// Deliberately coarse: the card pipeline only needs to know whether to retry,
/// to surface a message, or to continue without an image. The variants are
/// ordered from "nothing was asked" to "something was asked and the service
/// answered badly".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortraitError {
    /// No image service is configured. Not a failure of a call — there was no
    /// call to make, and the card text is unaffected.
    Unset,
    /// The request never reached the service, or the response could not be
    /// read as HTTP. Carries the underlying message.
    Transport(String),
    /// The service accepted the prompt and the workflow reported node errors.
    /// Carries the service's error text.
    NodeErrors(String),
    /// The service did not finish within the caller's budget.
    Timeout,
    /// The service returned bytes that are not a decodable image.
    Decode(String),
}

impl std::fmt::Display for PortraitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unset => write!(f, "no portrait provider is configured"),
            Self::Transport(msg) => write!(f, "portrait transport error: {msg}"),
            Self::NodeErrors(msg) => write!(f, "portrait workflow reported errors: {msg}"),
            Self::Timeout => write!(f, "portrait generation timed out"),
            Self::Decode(msg) => write!(f, "portrait bytes could not be decoded: {msg}"),
        }
    }
}

impl std::error::Error for PortraitError {}

/// Something that can turn a [`PortraitRequest`] into image bytes.
///
/// A trait rather than a concrete type so the card pipeline can be tested
/// without a network, and so a second backend (a local diffusion process, a
/// different HTTP service) can be added without touching the caller.
pub trait PortraitProvider {
    /// Generate one image.
    ///
    /// # Errors
    ///
    /// [`PortraitError`] for every way the call can fail. A caller must treat
    /// all of them as "no image", never as "no card".
    fn generate(&self, req: &PortraitRequest) -> Result<Vec<u8>, PortraitError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_serde_round_trips() {
        let req = PortraitRequest {
            prompt: "a fox".to_string(),
            negative_prompt: Some("blurry".to_string()),
            width: 512,
            height: 768,
            seed: Some(42),
            workflow: Some(serde_json::json!({"class_type": "KSampler"})),
            init_images: vec![vec![1, 2, 3]],
        };
        let json = serde_json::to_string(&req).expect("serializes");
        let back: PortraitRequest = serde_json::from_str(&json).expect("deserializes");
        assert_eq!(back, req);
    }

    #[test]
    fn error_messages_are_human_readable() {
        assert_eq!(
            PortraitError::Unset.to_string(),
            "no portrait provider is configured"
        );
        assert!(PortraitError::Timeout.to_string().contains("timed out"));
        assert!(PortraitError::Transport("boom".into())
            .to_string()
            .contains("boom"));
    }
}
