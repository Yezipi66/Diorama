//! The 立绘 lane's SD WebUI backend (AUTOMATIC1111 / Forge / reForge):
//! `POST /sdapi/v1/txt2img`.
//!
//! # What this is
//!
//! One synchronous request: the WebUI runs the sampler and answers with
//! `{"images": ["<base64>", …]}`. The first image is the portrait. Unlike
//! ComfyUI there is no queue to poll and no workflow file — the knobs are the
//! JSON body's fields, and the defaults here are the WebUI's own defaults
//! (20 steps, CFG 7), so a fresh install draws what its own UI would.
//!
//! # The model
//!
//! The 立绘 lane's model is a checkpoint title from `/sdapi/v1/sd-models`. It
//! is sent as `override_settings.sd_model_checkpoint` with
//! `override_settings_restore_afterwards`, so the portrait uses the chosen
//! checkpoint without leaving the WebUI switched to it for whoever uses the
//! UI next. No model means "whatever is loaded".
//!
//! # Auth
//!
//! A WebUI started with `--api-auth` wants HTTP Basic; one behind a reverse
//! proxy usually wants a bearer token. The lane's key, when stored, is sent as
//! `Authorization: Bearer` — the one scheme the endpoint card can express.
//!
//! # Failure is not fatal
//!
//! Every error is a [`PortraitError`]; the card text is unaffected (design §7).

#![cfg(feature = "llm-http")]

use std::time::Duration;

use dio_core::portrait::{PortraitError, PortraitProvider, PortraitRequest};
use dio_llm::hub::SecretKey;
use serde_json::{json, Value};

use crate::portrait::looks_like_image;
use crate::portrait_lane::{read_text, snippet};

/// One SD WebUI server and the checkpoint it is asked for.
pub struct SdWebUiProvider {
    base: String,
    model: Option<String>,
    auth: Option<reqwest::header::HeaderValue>,
    client: reqwest::blocking::Client,
}

impl std::fmt::Debug for SdWebUiProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SdWebUiProvider")
            .field("base", &self.base)
            .field("model", &self.model)
            .field("key_set", &self.auth.is_some())
            .finish_non_exhaustive()
    }
}

impl SdWebUiProvider {
    /// Bind to one server.
    ///
    /// `base` is the WebUI's address (`http://127.0.0.1:7860`); a pasted
    /// `…/sdapi/v1` suffix is tolerated and dropped.
    ///
    /// # Errors
    ///
    /// Only if the HTTP client itself cannot be built.
    pub fn new(
        base: impl Into<String>,
        model: Option<String>,
        key: Option<&SecretKey>,
        timeout: Duration,
    ) -> Result<Self, PortraitError> {
        let client = reqwest::blocking::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|e| PortraitError::Transport(e.to_string()))?;
        Ok(Self {
            base: api_root(&base.into()),
            model: model.map(|m| m.trim().to_owned()).filter(|m| !m.is_empty()),
            auth: key.and_then(SecretKey::bearer_header),
            client,
        })
    }

    /// The txt2img body for one portrait.
    fn body(&self, req: &PortraitRequest) -> Value {
        let seed = req.seed.and_then(|s| i64::try_from(s).ok()).unwrap_or(-1);
        let mut body = json!({
            "prompt": req.prompt,
            "negative_prompt": req.negative_prompt.clone().unwrap_or_default(),
            "width": req.width,
            "height": req.height,
            "seed": seed,
            "steps": 20,
            "cfg_scale": 7,
            "batch_size": 1,
            "n_iter": 1,
        });
        if let Some(model) = &self.model {
            body["override_settings"] = json!({ "sd_model_checkpoint": model });
            body["override_settings_restore_afterwards"] = Value::Bool(true);
        }
        body
    }
}

impl PortraitProvider for SdWebUiProvider {
    fn generate(&self, req: &PortraitRequest) -> Result<Vec<u8>, PortraitError> {
        let mut request = self
            .client
            .post(format!("{}/sdapi/v1/txt2img", self.base))
            .json(&self.body(req));
        if let Some(value) = &self.auth {
            request = request.header(reqwest::header::AUTHORIZATION, value.clone());
        }
        let response = request
            .send()
            .map_err(|e| PortraitError::Transport(e.without_url().to_string()))?;
        let (status, text) = read_text(response)?;
        if !status.is_success() {
            return Err(PortraitError::Transport(format!(
                "SD WebUI answered {status}: {}",
                snippet(&text)
            )));
        }
        let parsed: Value =
            serde_json::from_str(&text).map_err(|e| PortraitError::Transport(e.to_string()))?;
        let first = parsed
            .get("images")
            .and_then(Value::as_array)
            .and_then(|items| items.first())
            .and_then(Value::as_str)
            .ok_or_else(|| PortraitError::Transport("SD WebUI returned no image".to_owned()))?;
        let bytes = crate::base64::decode(strip_data_url(first)).map_err(PortraitError::Decode)?;
        if !looks_like_image(&bytes) {
            return Err(PortraitError::Decode(format!(
                "{} bytes, starting {}",
                bytes.len(),
                bytes.first().copied().unwrap_or(0)
            )));
        }
        Ok(bytes)
    }
}

/// The WebUI's root, with trailing slashes and a pasted `/sdapi/v1` removed.
pub(crate) fn api_root(base: &str) -> String {
    let trimmed = base.trim().trim_end_matches('/');
    trimmed
        .strip_suffix("/sdapi/v1")
        .unwrap_or(trimmed)
        .to_owned()
}

/// Some forks prefix the base64 with `data:image/png;base64,`.
fn strip_data_url(text: &str) -> &str {
    match text.split_once(";base64,") {
        Some((head, rest)) if head.starts_with("data:") => rest,
        _ => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_http::{seen, spawn, Reply};

    const PNG_BYTES: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

    fn request() -> PortraitRequest {
        PortraitRequest {
            prompt: "a knight in the rain".to_owned(),
            negative_prompt: Some("lowres".to_owned()),
            width: 512,
            height: 768,
            seed: None,
            workflow: None,
            init_images: Vec::new(),
        }
    }

    #[test]
    fn posts_txt2img_with_the_checkpoint_override_and_decodes_the_first_image() {
        let (base, log) = spawn(|_| {
            Reply::json(
                200,
                &json!({"images": [crate::base64::encode(PNG_BYTES)], "info": "{}"}),
            )
        });
        let provider = SdWebUiProvider::new(
            format!("{base}/"),
            Some("anything-v5.safetensors [7f96a1a9ca]".to_owned()),
            None,
            Duration::from_secs(5),
        )
        .expect("provider");
        assert_eq!(provider.generate(&request()).expect("image"), PNG_BYTES);

        let seen = seen(&log);
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].method, "POST");
        assert_eq!(seen[0].path, "/sdapi/v1/txt2img");
        assert_eq!(seen[0].header("authorization"), None);
        let body: Value = serde_json::from_str(&seen[0].body).expect("json");
        assert_eq!(body["prompt"], "a knight in the rain");
        assert_eq!(body["negative_prompt"], "lowres");
        assert_eq!(body["width"], 512);
        assert_eq!(body["height"], 768);
        assert_eq!(body["seed"], -1, "未指定种子时交给服务端随机");
        assert_eq!(
            body["override_settings"]["sd_model_checkpoint"],
            "anything-v5.safetensors [7f96a1a9ca]"
        );
        assert_eq!(body["override_settings_restore_afterwards"], true);
    }

    #[test]
    fn no_model_means_no_override_and_a_key_is_sent_as_bearer() {
        let (base, log) = spawn(|_| {
            Reply::json(
                200,
                &json!({"images": [format!("data:image/png;base64,{}", crate::base64::encode(PNG_BYTES))]}),
            )
        });
        let key = SecretKey::new("tok");
        let provider = SdWebUiProvider::new(
            format!("{base}/sdapi/v1"),
            None,
            Some(&key),
            Duration::from_secs(5),
        )
        .expect("provider");
        assert_eq!(provider.generate(&request()).expect("image"), PNG_BYTES);
        let seen = seen(&log);
        assert_eq!(
            seen[0].path, "/sdapi/v1/txt2img",
            "粘贴的 /sdapi/v1 后缀不重复"
        );
        assert_eq!(seen[0].header("authorization"), Some("Bearer tok"));
        let body: Value = serde_json::from_str(&seen[0].body).expect("json");
        assert!(body.get("override_settings").is_none());
    }

    #[test]
    fn a_server_error_and_an_empty_answer_are_reported() {
        let (base, _) = spawn(|_| Reply::json(500, &json!({"detail": "CUDA out of memory"})));
        let provider =
            SdWebUiProvider::new(base, None, None, Duration::from_secs(5)).expect("provider");
        match provider.generate(&request()) {
            Err(PortraitError::Transport(msg)) => assert!(msg.contains("CUDA"), "{msg}"),
            other => panic!("{other:?}"),
        }

        let (base, _) = spawn(|_| Reply::json(200, &json!({"images": []})));
        let provider =
            SdWebUiProvider::new(base, None, None, Duration::from_secs(5)).expect("provider");
        assert!(matches!(
            provider.generate(&request()),
            Err(PortraitError::Transport(_))
        ));
    }

    #[test]
    fn a_given_seed_is_passed_through() {
        let provider =
            SdWebUiProvider::new("http://x", None, None, Duration::from_secs(5)).expect("provider");
        let mut req = request();
        req.seed = Some(42);
        assert_eq!(provider.body(&req)["seed"], 42);
    }
}
