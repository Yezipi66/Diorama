//! The 立绘 lane's OpenAI-compatible backend: `POST …/images/generations`.
//!
//! # What this is
//!
//! One request, one reply. The body is `{model, prompt, n: 1, size}` plus
//! `response_format: "b64_json"`, and the image comes back inline as
//! `data[0].b64_json`. A server that answers with `data[0].url` instead (some
//! compatible gateways ignore `response_format`) is followed with one `GET`, so
//! "the server chose a URL" is not a failed portrait.
//!
//! # The route
//!
//! Endpoints for text lanes are usually typed as `https://host/v1`; a bare
//! `https://host` is also common for image gateways. A base that already ends
//! in a version segment (`/v1`, `/v2`, …) gets `/images/generations`; anything
//! else gets `/v1/images/generations`. Either way the user types the base the
//! same way the text lanes take it.
//!
//! # Size
//!
//! The card pipeline asks for 512×768 (2:3). OpenAI's own models accept only a
//! few fixed sizes and reject anything else outright, so for those the request
//! is mapped to the closest portrait size the model takes (`dall-e-3` →
//! 1024×1792, `gpt-image-*` → 1024×1536, `dall-e-2` → 512×512). Every other
//! model name — a compatible server running Flux or SDXL — gets the requested
//! `WxH` as is. Cropping to the card's frame is the frontend canvas's job
//! (design §8), so a larger image is not a problem; a rejected one is.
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

/// One OpenAI-compatible images endpoint and the model it is asked for.
pub struct OpenAiImagesProvider {
    base: String,
    model: Option<String>,
    auth: Option<reqwest::header::HeaderValue>,
    client: reqwest::blocking::Client,
}

impl std::fmt::Debug for OpenAiImagesProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiImagesProvider")
            .field("base", &self.base)
            .field("model", &self.model)
            .field("key_set", &self.auth.is_some())
            .finish_non_exhaustive()
    }
}

impl OpenAiImagesProvider {
    /// Bind to one server.
    ///
    /// `model` empty or `None` omits the field, for a gateway that serves a
    /// single model. The key, when given, is sent as `Authorization: Bearer`.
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
        let base = base.into().trim().trim_end_matches('/').to_owned();
        let client = reqwest::blocking::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|e| PortraitError::Transport(e.to_string()))?;
        Ok(Self {
            base,
            model: model.map(|m| m.trim().to_owned()).filter(|m| !m.is_empty()),
            auth: key.and_then(SecretKey::bearer_header),
            client,
        })
    }

    /// The full generations URL for this base.
    #[must_use]
    pub fn generations_url(&self) -> String {
        if ends_with_version_segment(&self.base) {
            format!("{}/images/generations", self.base)
        } else {
            format!("{}/v1/images/generations", self.base)
        }
    }

    /// The request body for one portrait.
    fn body(&self, req: &PortraitRequest) -> Value {
        let model = self.model.as_deref().unwrap_or("");
        let mut body = json!({
            "prompt": req.prompt,
            "n": 1,
            "size": size_for(model, req.width, req.height),
        });
        if let Some(model) = &self.model {
            body["model"] = Value::String(model.clone());
        }
        // `gpt-image-*` always returns base64 and rejects the parameter.
        if !model.starts_with("gpt-image") {
            body["response_format"] = Value::String("b64_json".to_owned());
        }
        body
    }

    fn authed(
        &self,
        request: reqwest::blocking::RequestBuilder,
    ) -> reqwest::blocking::RequestBuilder {
        match &self.auth {
            Some(value) => request.header(reqwest::header::AUTHORIZATION, value.clone()),
            None => request,
        }
    }

    /// Follow a `data[0].url` answer. Not authenticated: an image URL from a
    /// generations reply is a pre-signed link, and sending the gateway's key to
    /// whatever host it names would hand the credential to a third party.
    fn download(&self, url: &str) -> Result<Vec<u8>, PortraitError> {
        let response = self
            .client
            .get(url)
            .send()
            .map_err(|e| PortraitError::Transport(e.without_url().to_string()))?;
        let status = response.status();
        let bytes = response
            .bytes()
            .map_err(|e| PortraitError::Transport(e.without_url().to_string()))?;
        if !status.is_success() {
            return Err(PortraitError::Transport(format!(
                "image download answered {status}"
            )));
        }
        Ok(bytes.to_vec())
    }
}

impl PortraitProvider for OpenAiImagesProvider {
    fn generate(&self, req: &PortraitRequest) -> Result<Vec<u8>, PortraitError> {
        let response = self
            .authed(self.client.post(self.generations_url()))
            .json(&self.body(req))
            .send()
            .map_err(|e| PortraitError::Transport(e.without_url().to_string()))?;
        let (status, text) = read_text(response)?;
        if !status.is_success() {
            return Err(PortraitError::Transport(format!(
                "images API answered {status}: {}",
                error_message(&text)
            )));
        }
        let parsed: Value =
            serde_json::from_str(&text).map_err(|e| PortraitError::Transport(e.to_string()))?;
        let first = parsed
            .get("data")
            .and_then(Value::as_array)
            .and_then(|items| items.first())
            .ok_or_else(|| PortraitError::Transport("images API returned no data".to_owned()))?;
        let bytes = if let Some(b64) = first.get("b64_json").and_then(Value::as_str) {
            crate::base64::decode(b64).map_err(PortraitError::Decode)?
        } else if let Some(url) = first.get("url").and_then(Value::as_str) {
            self.download(url)?
        } else {
            return Err(PortraitError::Transport(
                "images API returned neither b64_json nor url".to_owned(),
            ));
        };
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

/// Whether the base already ends in `/v<digits>`.
fn ends_with_version_segment(base: &str) -> bool {
    base.rsplit('/').next().is_some_and(|last| {
        last.len() > 1 && last.starts_with('v') && last[1..].chars().all(|c| c.is_ascii_digit())
    })
}

/// The `size` field for this model and requested dimensions.
fn size_for(model: &str, width: u32, height: u32) -> String {
    let portrait = height >= width;
    if model.starts_with("dall-e-3") {
        return if portrait { "1024x1792" } else { "1792x1024" }.to_owned();
    }
    if model.starts_with("gpt-image") {
        return if portrait { "1024x1536" } else { "1536x1024" }.to_owned();
    }
    if model.starts_with("dall-e-2") {
        return "512x512".to_owned();
    }
    format!("{width}x{height}")
}

/// The server's own error text: `error.message` when the body is OpenAI's
/// error shape, else the first 200 characters.
fn error_message(text: &str) -> String {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| e.get("message").or(Some(e)))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| snippet(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_http::{seen, spawn, Reply};

    const PNG_BYTES: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

    fn request() -> PortraitRequest {
        PortraitRequest {
            prompt: "a ranger at dusk".to_owned(),
            negative_prompt: Some("blurry".to_owned()),
            width: 512,
            height: 768,
            seed: Some(7),
            workflow: None,
            init_images: Vec::new(),
        }
    }

    #[test]
    fn posts_model_prompt_size_with_bearer_and_decodes_b64() {
        let (base, log) = spawn(|_| {
            Reply::json(
                200,
                &json!({"data": [{"b64_json": crate::base64::encode(PNG_BYTES)}]}),
            )
        });
        let key = SecretKey::new("sk-img");
        let provider = OpenAiImagesProvider::new(
            format!("{base}/v1/"),
            Some("flux-dev".to_owned()),
            Some(&key),
            Duration::from_secs(5),
        )
        .expect("provider");
        assert_eq!(provider.generate(&request()).expect("image"), PNG_BYTES);

        let seen = seen(&log);
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].method, "POST");
        assert_eq!(seen[0].path, "/v1/images/generations");
        assert_eq!(seen[0].header("authorization"), Some("Bearer sk-img"));
        let body: Value = serde_json::from_str(&seen[0].body).expect("json body");
        assert_eq!(body["model"], "flux-dev");
        assert_eq!(body["prompt"], "a ranger at dusk");
        assert_eq!(body["size"], "512x768");
        assert_eq!(body["n"], 1);
        assert_eq!(body["response_format"], "b64_json");
    }

    #[test]
    fn a_bare_host_gets_the_v1_prefix_and_no_key_means_no_header() {
        let (base, log) = spawn(|_| {
            Reply::json(
                200,
                &json!({"data": [{"b64_json": crate::base64::encode(PNG_BYTES)}]}),
            )
        });
        let provider =
            OpenAiImagesProvider::new(base, None, None, Duration::from_secs(5)).expect("provider");
        provider.generate(&request()).expect("image");
        let seen = seen(&log);
        assert_eq!(seen[0].path, "/v1/images/generations");
        assert_eq!(seen[0].header("authorization"), None);
        let body: Value = serde_json::from_str(&seen[0].body).expect("json body");
        assert!(body.get("model").is_none(), "未选模型时不发 model 字段");
    }

    #[test]
    fn a_url_answer_is_followed_without_the_key() {
        let (base, log) = spawn(move |seen| {
            if seen.path.ends_with("/images/generations") {
                // The handler does not know its own port; the Host header does.
                let host = seen.header("host").unwrap_or_default().to_owned();
                Reply::json(
                    200,
                    &json!({"data": [{"url": format!("http://{host}/files/a.png")}]}),
                )
            } else {
                Reply::bytes("image/png", PNG_BYTES)
            }
        });
        let key = SecretKey::new("sk-img");
        let provider = OpenAiImagesProvider::new(
            format!("{base}/v1"),
            Some("x".to_owned()),
            Some(&key),
            Duration::from_secs(5),
        )
        .expect("provider");
        assert_eq!(provider.generate(&request()).expect("image"), PNG_BYTES);
        let seen = seen(&log);
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[1].path, "/files/a.png");
        assert_eq!(
            seen[1].header("authorization"),
            None,
            "密钥不能带去第三方地址"
        );
    }

    #[test]
    fn an_api_error_carries_the_servers_message() {
        let (base, _) = spawn(|_| Reply::json(400, &json!({"error": {"message": "Invalid size"}})));
        let provider =
            OpenAiImagesProvider::new(base, Some("m".into()), None, Duration::from_secs(5))
                .expect("provider");
        let error = provider.generate(&request()).expect_err("must fail");
        match error {
            PortraitError::Transport(msg) => assert!(msg.contains("Invalid size"), "{msg}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn non_image_bytes_are_a_decode_error() {
        let (base, _) = spawn(|_| {
            Reply::json(
                200,
                &json!({"data": [{"b64_json": crate::base64::encode(b"<html>")}]}),
            )
        });
        let provider =
            OpenAiImagesProvider::new(base, None, None, Duration::from_secs(5)).expect("provider");
        assert!(matches!(
            provider.generate(&request()),
            Err(PortraitError::Decode(_))
        ));
    }

    #[test]
    fn openai_models_get_a_size_they_accept() {
        assert_eq!(size_for("dall-e-3", 512, 768), "1024x1792");
        assert_eq!(size_for("gpt-image-1", 512, 768), "1024x1536");
        assert_eq!(size_for("dall-e-2", 512, 768), "512x512");
        assert_eq!(size_for("flux-schnell", 512, 768), "512x768");
    }

    #[test]
    fn gpt_image_omits_response_format() {
        let provider = OpenAiImagesProvider::new(
            "https://api.openai.com/v1",
            Some("gpt-image-1".into()),
            None,
            Duration::from_secs(5),
        )
        .expect("provider");
        let body = provider.body(&request());
        assert!(body.get("response_format").is_none());
        assert_eq!(
            provider.generations_url(),
            "https://api.openai.com/v1/images/generations"
        );
    }
}
