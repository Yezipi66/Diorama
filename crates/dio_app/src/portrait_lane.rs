//! The 立绘 lane: pick the image backend its endpoint's kind names, and ask
//! that backend which models it has.
//!
//! # Why one seam
//!
//! The card pipeline wants "a [`PortraitProvider`], or none". Which of the
//! three clients that is — [`ComfyUiProvider`], [`OpenAiImagesProvider`],
//! [`SdWebUiProvider`] — follows from `Settings::portrait_kind`, and the choice
//! is made once, here, so no caller grows its own `match` over kinds that could
//! drift from this one.
//!
//! # Unset is not a failure
//!
//! No `DIORAMA_PORTRAIT_ENDPOINT` is `Ok(None)`: the lane is unbound, the card
//! is generated without a portrait, and nothing is reported as broken
//! (design §7).
//!
//! # The credential
//!
//! The lane's key lives in `keys.toml` under `portrait`, written by the
//! settings page like every other lane's. It is optional for all three kinds;
//! when stored, it is sent as `Authorization: Bearer`.

#![cfg(feature = "llm-http")]

use std::time::Duration;

use dio_core::portrait::{PortraitError, PortraitProvider};
use dio_llm::hub::{ChainKeyStore, KeyStore, SecretKey};
use serde_json::Value;

use crate::endpoints::EndpointKind;
use crate::portrait::ComfyUiProvider;
use crate::portrait_openai::OpenAiImagesProvider;
use crate::portrait_sdwebui::{api_root, SdWebUiProvider};

/// The `keys.toml` role holding the 立绘 lane's credential.
pub const PORTRAIT_KEY_ROLE: &str = "portrait";

/// Budget for one portrait when the lane sets no timeout.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

/// Budget for a model-list probe. A button press; nobody waits two minutes.
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);

/// The 立绘 lane's provider, or `None` when the lane is unbound.
///
/// Reads the lane's credential from the standard key chain (environment, then
/// `keys.toml`). A key store that cannot be read is treated as "no key": the
/// image services this lane talks to mostly need none, and a portrait is not
/// worth failing a card over.
///
/// # Errors
///
/// Only what the chosen provider's own construction reports — for ComfyUI a
/// workflow file that cannot be read or parsed.
pub fn provider_from_settings(
    settings: &crate::config::Settings,
) -> Result<Option<Box<dyn PortraitProvider>>, PortraitError> {
    if settings.portrait_endpoint.is_none() {
        return Ok(None);
    }
    let key = ChainKeyStore::standard()
        .lookup(&dio_llm::Role::new(PORTRAIT_KEY_ROLE))
        .ok()
        .flatten();
    provider_with_key(settings, key.as_ref())
}

/// [`provider_from_settings`] with the credential handed in. The seam tests use.
///
/// # Errors
///
/// See [`provider_from_settings`].
pub fn provider_with_key(
    settings: &crate::config::Settings,
    key: Option<&SecretKey>,
) -> Result<Option<Box<dyn PortraitProvider>>, PortraitError> {
    let Some(endpoint) = settings
        .portrait_endpoint
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    else {
        return Ok(None);
    };
    let timeout = settings.portrait_timeout.unwrap_or(DEFAULT_TIMEOUT);
    let provider: Box<dyn PortraitProvider> = match settings.portrait_kind {
        EndpointKind::ComfyUi => match ComfyUiProvider::from_settings(settings, key)? {
            Some(p) => Box::new(p),
            None => return Ok(None),
        },
        EndpointKind::OpenAi => Box::new(OpenAiImagesProvider::new(
            endpoint,
            settings.portrait_model.clone(),
            key,
            timeout,
        )?),
        EndpointKind::SdWebUi => Box::new(SdWebUiProvider::new(
            endpoint,
            settings.portrait_model.clone(),
            key,
            timeout,
        )?),
    };
    Ok(Some(provider))
}

/// The checkpoints a ComfyUI server can load: the `ckpt_name` choices
/// `CheckpointLoaderSimple` advertises in `/object_info`.
///
/// Two shapes exist in the wild: the classic `[[names…], {…}]` and the newer
/// `["COMBO", {"options": [names…]}]`. Both are read. A server without the
/// route (or without the node) is an empty list, the same contract as the
/// OpenAI probe; a transport failure is an error.
///
/// # Errors
///
/// A message for the settings page, never containing the URL (a key can ride
/// in a query string).
pub fn probe_comfyui_checkpoints(base_url: &str, api_key: &str) -> Result<Vec<String>, String> {
    let base = base_url.trim().trim_end_matches('/');
    let Some(parsed) = get_json(
        &format!("{base}/object_info/CheckpointLoaderSimple"),
        api_key,
    )?
    else {
        return Ok(Vec::new());
    };
    let choices = parsed
        .get("CheckpointLoaderSimple")
        .and_then(|node| node.get("input"))
        .and_then(|input| input.get("required"))
        .and_then(|required| required.get("ckpt_name"))
        .and_then(Value::as_array);
    let Some(choices) = choices else {
        return Ok(Vec::new());
    };
    let names = match choices.first() {
        Some(Value::Array(list)) => list.clone(),
        Some(Value::String(tag)) if tag == "COMBO" => choices
            .get(1)
            .and_then(|opts| opts.get("options"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    Ok(strings(&names))
}

/// The checkpoint titles an SD WebUI offers, from `/sdapi/v1/sd-models`.
///
/// The `title` (`name.safetensors [hash]`) rather than `model_name`, because
/// that is the spelling `sd_model_checkpoint` matches first.
///
/// # Errors
///
/// As [`probe_comfyui_checkpoints`].
pub fn probe_sdwebui_models(base_url: &str, api_key: &str) -> Result<Vec<String>, String> {
    let base = api_root(base_url);
    let Some(parsed) = get_json(&format!("{base}/sdapi/v1/sd-models"), api_key)? else {
        return Ok(Vec::new());
    };
    let titles = parsed
        .as_array()
        .map(|models| {
            models
                .iter()
                .filter_map(|m| {
                    m.get("title")
                        .or_else(|| m.get("model_name"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(titles)
}

/// `GET` one JSON route. `Ok(None)` for 404/405 (the route is not there).
fn get_json(url: &str, api_key: &str) -> Result<Option<Value>, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(PROBE_TIMEOUT)
        .build()
        .map_err(|e| format!("无法建立连接：{}", e.without_url()))?;
    let mut request = client.get(url);
    if let Some(value) = SecretKey::new(api_key).bearer_header() {
        request = request.header(reqwest::header::AUTHORIZATION, value);
    }
    let response = request
        .send()
        .map_err(|e| format!("连接失败：{}", e.without_url()))?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::METHOD_NOT_ALLOWED
    {
        return Ok(None);
    }
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err(format!("服务拒绝了请求（{status}），密钥可能有误。"));
    }
    if !status.is_success() {
        return Err(format!("服务返回 {status}。"));
    }
    let text = response
        .text()
        .map_err(|e| format!("读取响应失败：{}", e.without_url()))?;
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|_| "响应不是 JSON，地址可能不是该类型的服务。".to_owned())
}

fn strings(values: &[Value]) -> Vec<String> {
    values
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// Status and body text of a response, with transport errors stripped of the URL.
pub(crate) fn read_text(
    response: reqwest::blocking::Response,
) -> Result<(reqwest::StatusCode, String), PortraitError> {
    let status = response.status();
    let text = response
        .text()
        .map_err(|e| PortraitError::Transport(e.without_url().to_string()))?;
    Ok((status, text))
}

/// The first 200 characters of a server's answer, for an error message.
pub(crate) fn snippet(text: &str) -> String {
    text.chars().take(200).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Settings;
    use crate::test_http::{seen, spawn, Reply};
    use dio_core::portrait::PortraitRequest;
    use serde_json::json;

    const PNG_BYTES: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

    fn request() -> PortraitRequest {
        PortraitRequest {
            prompt: "p".to_owned(),
            negative_prompt: None,
            width: 512,
            height: 768,
            seed: None,
            workflow: None,
            init_images: Vec::new(),
        }
    }

    #[test]
    fn an_unbound_lane_is_no_provider_not_an_error() {
        let settings = Settings::default();
        assert!(provider_with_key(&settings, None).expect("ok").is_none());
        let blank = Settings {
            portrait_endpoint: Some("   ".to_owned()),
            ..Settings::default()
        };
        assert!(provider_with_key(&blank, None).expect("ok").is_none());
    }

    #[test]
    fn the_kind_picks_the_protocol() {
        // One server that answers all three protocols; which route is hit
        // shows which client the factory built.
        let (base, log) = spawn(|seen| {
            if seen.path == "/v1/images/generations" {
                Reply::json(
                    200,
                    &json!({"data": [{"b64_json": crate::base64::encode(PNG_BYTES)}]}),
                )
            } else if seen.path == "/sdapi/v1/txt2img" {
                Reply::json(200, &json!({"images": [crate::base64::encode(PNG_BYTES)]}))
            } else if seen.path == "/prompt" {
                Reply::json(200, &json!({"prompt_id": "p1"}))
            } else if seen.path.starts_with("/history/") {
                Reply::json(
                    200,
                    &json!({"p1": {"outputs": {"7": {"images": [{"filename": "x.png"}]}}}}),
                )
            } else {
                Reply::bytes("image/png", PNG_BYTES)
            }
        });
        for (kind, route) in [
            (EndpointKind::OpenAi, "/v1/images/generations"),
            (EndpointKind::SdWebUi, "/sdapi/v1/txt2img"),
            (EndpointKind::ComfyUi, "/prompt"),
        ] {
            let settings = Settings {
                portrait_endpoint: Some(base.clone()),
                portrait_kind: kind,
                portrait_model: Some("m".to_owned()),
                ..Settings::default()
            };
            let provider = provider_with_key(&settings, None)
                .expect("build")
                .expect("bound");
            let before = seen(&log).len();
            assert_eq!(provider.generate(&request()).expect("image"), PNG_BYTES);
            assert_eq!(seen(&log)[before].path, route, "{kind:?}");
        }
    }

    #[test]
    fn a_bad_workflow_file_is_still_reported_for_comfyui() {
        let settings = Settings {
            portrait_endpoint: Some("http://127.0.0.1:1".to_owned()),
            portrait_kind: EndpointKind::ComfyUi,
            portrait_workflow: Some("/definitely/not/here.json".into()),
            ..Settings::default()
        };
        assert!(provider_with_key(&settings, None).is_err());
        // The other kinds have no workflow and ignore the knob.
        let sd = Settings {
            portrait_kind: EndpointKind::SdWebUi,
            ..settings
        };
        assert!(provider_with_key(&sd, None).expect("build").is_some());
    }

    #[test]
    fn comfyui_probe_reads_both_object_info_shapes() {
        let (base, log) = spawn(|_| {
            Reply::json(
                200,
                &json!({"CheckpointLoaderSimple": {"input": {"required": {
                    "ckpt_name": [["a.safetensors", "b.ckpt"], {}]
                }}}}),
            )
        });
        assert_eq!(
            probe_comfyui_checkpoints(&format!("{base}/"), "tok").expect("probe"),
            vec!["a.safetensors".to_owned(), "b.ckpt".to_owned()]
        );
        let seen = seen(&log);
        assert_eq!(seen[0].path, "/object_info/CheckpointLoaderSimple");
        assert_eq!(seen[0].header("authorization"), Some("Bearer tok"));

        let (base, _) = spawn(|_| {
            Reply::json(
                200,
                &json!({"CheckpointLoaderSimple": {"input": {"required": {
                    "ckpt_name": ["COMBO", {"options": ["c.safetensors"]}]
                }}}}),
            )
        });
        assert_eq!(
            probe_comfyui_checkpoints(&base, "").expect("probe"),
            vec!["c.safetensors".to_owned()]
        );
    }

    #[test]
    fn sdwebui_probe_lists_titles_and_a_missing_route_is_empty() {
        let (base, log) = spawn(|_| {
            Reply::json(
                200,
                &json!([
                    {"title": "anything-v5.safetensors [7f96a1a9ca]", "model_name": "anything-v5"},
                    {"model_name": "only-name"}
                ]),
            )
        });
        assert_eq!(
            probe_sdwebui_models(&base, "").expect("probe"),
            vec![
                "anything-v5.safetensors [7f96a1a9ca]".to_owned(),
                "only-name".to_owned()
            ]
        );
        let seen = seen(&log);
        assert_eq!(seen[0].path, "/sdapi/v1/sd-models");
        assert_eq!(seen[0].header("authorization"), None);

        let (base, _) = spawn(|_| Reply::json(404, &json!({"detail": "Not Found"})));
        assert!(probe_sdwebui_models(&base, "").expect("probe").is_empty());
        assert!(probe_comfyui_checkpoints(&base, "")
            .expect("probe")
            .is_empty());
    }

    #[test]
    fn a_rejected_key_and_a_dead_port_are_errors() {
        let (base, _) = spawn(|_| Reply::json(401, &json!({})));
        let msg = probe_sdwebui_models(&base, "bad").expect_err("401");
        assert!(msg.contains("密钥"), "{msg}");
        assert!(probe_comfyui_checkpoints("http://127.0.0.1:1", "").is_err());
    }
}
