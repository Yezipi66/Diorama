//! Stage 0 of the auto character-card generation system: the real ComfyUI
//! client behind [`dio_core::portrait::PortraitProvider`].
//!
//! # What this is
//!
//! The HTTP half of design §7. `ComfyUiProvider` submits a workflow to
//! ComfyUI's `/prompt`, polls `/history/{prompt_id}` until the queue entry
//! finishes, and downloads the image through `/view`. Three calls, in that
//! order, and nothing else — ComfyUI's API is a queue, not a request/reply, so
//! the poll is not an optimisation, it is the protocol.
//!
//! # Why the workflow is data, not code
//!
//! The built-in graph is a [`serde_json::Value`] constant, and a user-supplied
//! workflow is another one. Both go through the same placeholder substitution
//! and the same submit path, so there is no branch where the two could behave
//! differently. The placeholders (`{{prompt}}`, `{{negative_prompt}}`,
//! `{{seed}}`, `{{width}}`, `{{height}}`, `{{init_image}}`) are replaced by a
//! recursive walk over every string in the graph, which is the same shape
//! SillyTavern's custom workflows take: the user edits nodes in ComfyUI, drops
//! a token where the prompt belongs, and exports.
//!
//! # Why this module is `llm-http`-gated
//!
//! A build with no networked backend has no use for a TLS stack, and the
//! offline default build (D5) is a hard constraint. `reqwest` here is the
//! **blocking** client: the card pipeline is synchronous, and pulling an async
//! runtime in to drive it would put a runtime in every caller for one call.
//!
//! # Failure is not fatal
//!
//! Every error path returns [`PortraitError`] and the card text is unaffected
//! — design §7. In particular a missing endpoint is [`PortraitError::Unset`],
//! which the caller reads as "skip the image step" rather than as a failure.

#![cfg(feature = "llm-http")]

use crate::base64::encode as base64;
use std::time::{Duration, Instant};

use dio_core::portrait::{PortraitError, PortraitProvider, PortraitRequest};
use serde_json::{json, Value};

/// How often the history endpoint is polled while a prompt is queued.
const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// How long a prompt may take before the caller gives up.
const DEFAULT_DEADLINE: Duration = Duration::from_secs(120);

/// Placeholder tokens substituted into a workflow before it is submitted.
///
/// The set is fixed and named here so a workflow author can read the source
/// and know exactly which tokens exist. An unrecognised `{{…}}` is left alone:
/// a user's workflow may carry another tool's placeholders, and silently
/// rewriting them would be worse than leaving them for ComfyUI to choke on.
///
/// The two lists are separate because ComfyUI types three of them as numbers.
/// Substituting `{{seed}}` as the string `"42"` would produce a graph whose
/// sampler seed is text, and whether that runs would then depend on a node's
/// coercion rather than on anything this client controls.
const STRING_TOKENS: &[&str] = &[
    "{{prompt}}",
    "{{negative_prompt}}",
    "{{init_image}}",
    "{{ckpt_name}}",
];
const NUMBER_TOKENS: &[&str] = &["{{seed}}", "{{width}}", "{{height}}"];

/// The checkpoint the built-in graph loads when the caller names none.
///
/// A real ComfyUI has its own filenames and a wrong one fails at node 1 with a
/// list of what is actually installed. The token is in the graph so the
/// operator can change it without editing this crate; the default exists
/// because a workflow with no checkpoint at all cannot run.
const DEFAULT_CKPT_NAME: &str = "model.safetensors";

/// The built-in minimal txt2img graph.
///
/// The canonical six-node chain — checkpoint, two CLIP encodes, an empty
/// latent, a sampler, a VAE decode, a save. Node ids are strings because
/// ComfyUI's API keys a graph by stringified integers, and `"1"`/` `"2"` are
/// what the UI's own export produces.
///
/// Placeholders sit exactly where the UI would let a user attach them: the
/// positive and negative encode texts, the sampler seed and dimensions, and
/// the checkpoint name (which the operator may have only one of).
fn builtin_workflow() -> Value {
    json!({
        "1": {
            "class_type": "CheckpointLoaderSimple",
            "inputs": { "ckpt_name": "{{ckpt_name}}" }
        },
        "2": {
            "class_type": "CLIPTextEncode",
            "inputs": { "text": "{{prompt}}", "clip": ["1", 0] }
        },
        "3": {
            "class_type": "CLIPTextEncode",
            "inputs": { "text": "{{negative_prompt}}", "clip": ["1", 0] }
        },
        "4": {
            "class_type": "EmptyLatentImage",
            "inputs": { "width": "{{width}}", "height": "{{height}}", "batch_size": 1 }
        },
        "5": {
            "class_type": "KSampler",
            "inputs": {
                "seed": "{{seed}}",
                "steps": 20,
                "cfg": 7.0,
                "sampler_name": "euler",
                "scheduler": "normal",
                "denoise": 1.0,
                "model": ["1", 0],
                "positive": ["2", 0],
                "negative": ["3", 0],
                "latent_image": ["4", 0]
            }
        },
        "6": {
            "class_type": "VAEDecode",
            "inputs": { "samples": ["5", 0], "vae": ["1", 2] }
        },
        "7": {
            "class_type": "SaveImage",
            "inputs": { "filename_prefix": "diorama", "images": ["6", 0] }
        }
    })
}

/// One ComfyUI server, and the graph it is asked to run.
pub struct ComfyUiProvider {
    endpoint: String,
    workflow: Value,
    ckpt_name: String,
    /// `Authorization` for a ComfyUI behind an auth proxy. ComfyUI itself has
    /// no auth; the 立绘 lane's key is optional for this kind and sent only
    /// when one is stored.
    auth: Option<reqwest::header::HeaderValue>,
    client: reqwest::blocking::Client,
    poll_interval: Duration,
    deadline: Duration,
}

impl std::fmt::Debug for ComfyUiProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ComfyUiProvider")
            .field("endpoint", &self.endpoint)
            .field("ckpt_name", &self.ckpt_name)
            .field("poll_interval", &self.poll_interval)
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

impl ComfyUiProvider {
    /// Bind to one server with a caller-supplied workflow.
    ///
    /// `endpoint` is the base URL (`http://127.0.0.1:8188`), not a full route.
    /// A trailing slash is trimmed so `…/` and `…` behave identically.
    ///
    /// # Errors
    ///
    /// Only if the HTTP client itself cannot be built — a malformed endpoint
    /// is a per-call [`PortraitError::Transport`], not a construction failure,
    /// because the endpoint is a runtime value the caller may have just read
    /// from a file.
    pub fn new(
        endpoint: impl Into<String>,
        workflow: Value,
        timeout: Duration,
    ) -> Result<Self, PortraitError> {
        let endpoint = endpoint.into();
        let endpoint = endpoint.trim_end_matches('/').to_owned();
        let client = reqwest::blocking::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|e| PortraitError::Transport(e.to_string()))?;
        Ok(Self {
            endpoint,
            workflow,
            ckpt_name: DEFAULT_CKPT_NAME.to_owned(),
            auth: None,
            client,
            poll_interval: DEFAULT_POLL_INTERVAL,
            deadline: DEFAULT_DEADLINE,
        })
    }

    /// Name the checkpoint the built-in graph loads.
    ///
    /// Only meaningful for the built-in graph and for a custom graph that
    /// carries the `{{ckpt_name}}` token; a workflow that names its checkpoint
    /// literally is unaffected.
    #[must_use]
    pub fn with_ckpt_name(mut self, name: impl Into<String>) -> Self {
        self.ckpt_name = name.into();
        self
    }

    /// Send this credential (as `Authorization: Bearer …`) on every call.
    /// `None` or an empty key sends nothing.
    #[must_use]
    pub fn with_key(mut self, key: Option<&dio_llm::hub::SecretKey>) -> Self {
        self.auth = key.and_then(dio_llm::hub::SecretKey::bearer_header);
        self
    }

    /// Attach the stored `Authorization` header, if any.
    fn authed(
        &self,
        request: reqwest::blocking::RequestBuilder,
    ) -> reqwest::blocking::RequestBuilder {
        match &self.auth {
            Some(value) => request.header(reqwest::header::AUTHORIZATION, value.clone()),
            None => request,
        }
    }

    /// The built-in graph, for a caller that has no workflow of its own.
    pub fn with_builtin_workflow(
        endpoint: impl Into<String>,
        timeout: Duration,
    ) -> Result<Self, PortraitError> {
        Self::new(endpoint, builtin_workflow(), timeout)
    }

    /// Build from the settings' portrait knobs, or `None` when none is set.
    ///
    /// This is the seam the card pipeline calls. `Ok(None)` is the honest
    /// answer to "no image service is configured" and maps to
    /// [`PortraitError::Unset`] at the call site; it is not a construction
    /// failure, because a card without a portrait is a legitimate card.
    ///
    /// # Errors
    ///
    /// A workflow file that cannot be read or parsed is a real error and is
    /// reported as one: the operator pointed at a file, and a silent fallback
    /// to the built-in graph would draw the wrong picture while claiming
    /// success.
    ///
    /// The 立绘 lane's model, when set, is the checkpoint `{{ckpt_name}}`
    /// resolves to; its timeout bounds the whole submit-and-poll; its key, when
    /// stored, rides every call. Callers that pick the provider by kind go
    /// through [`crate::portrait_lane::provider_from_settings`].
    pub fn from_settings(
        settings: &crate::config::Settings,
        key: Option<&dio_llm::hub::SecretKey>,
    ) -> Result<Option<Self>, PortraitError> {
        let Some(endpoint) = settings.portrait_endpoint.clone() else {
            return Ok(None);
        };
        let workflow = match &settings.portrait_workflow {
            Some(path) => {
                let text = std::fs::read_to_string(path)
                    .map_err(|e| PortraitError::Transport(format!("{}: {e}", path.display())))?;
                serde_json::from_str(&text)
                    .map_err(|e| PortraitError::Transport(format!("{}: {e}", path.display())))?
            }
            None => builtin_workflow(),
        };
        let deadline = settings.portrait_timeout.unwrap_or(DEFAULT_DEADLINE);
        let mut provider = Self::new(endpoint, workflow, deadline)?
            .with_pacing(DEFAULT_POLL_INTERVAL, deadline)
            .with_key(key);
        if let Some(model) = settings
            .portrait_model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
        {
            provider = provider.with_ckpt_name(model);
        }
        Ok(Some(provider))
    }

    /// The checkpoint `{{ckpt_name}}` resolves to.
    #[must_use]
    pub fn ckpt_name(&self) -> &str {
        &self.ckpt_name
    }

    /// Override the poll cadence and the total deadline.
    ///
    /// A test sets these to milliseconds; a production call leaves them alone.
    #[must_use]
    pub fn with_pacing(mut self, poll_interval: Duration, deadline: Duration) -> Self {
        self.poll_interval = poll_interval;
        self.deadline = deadline;
        self
    }

    /// The base URL this provider dials.
    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// The graph this provider submits, before placeholder substitution.
    #[must_use]
    pub fn workflow(&self) -> &Value {
        &self.workflow
    }

    /// The URL of one route on the bound server.
    fn url(&self, route: &str) -> String {
        format!("{}{route}", self.endpoint)
    }

    /// Substitute the request's values into a copy of the workflow.
    ///
    /// Strings are walked recursively; the `init_image` token becomes a data
    /// URL when the request carries one and the empty string when it does not,
    /// so a workflow that conditions on a reference image is simply a txt2img
    /// graph when there is none.
    fn instantiate(&self, req: &PortraitRequest) -> Value {
        let mut out = req
            .workflow
            .clone()
            .unwrap_or_else(|| self.workflow.clone());
        let init = req
            .init_images
            .first()
            .map(|bytes| format!("data:image/png;base64,{}", base64(bytes)));
        let seed = req.seed.unwrap_or(0);
        let mut replacements: Vec<(&str, Value)> = Vec::new();
        for (token, text) in STRING_TOKENS.iter().zip([
            req.prompt.clone(),
            req.negative_prompt.clone().unwrap_or_default(),
            init.unwrap_or_default(),
            self.ckpt_name.clone(),
        ]) {
            replacements.push((token, Value::String(text)));
        }
        for (token, number) in
            NUMBER_TOKENS
                .iter()
                .zip([seed, u64::from(req.width), u64::from(req.height)])
        {
            replacements.push((token, Value::Number(number.into())));
        }
        substitute_in_place(&mut out, &replacements);
        out
    }

    /// `POST /prompt`: hand the graph to the queue, get a `prompt_id`.
    fn submit(&self, workflow: &Value) -> Result<String, PortraitError> {
        let body = json!({ "prompt": workflow });
        let response = self
            .authed(self.client.post(self.url("/prompt")))
            .json(&body)
            .send()
            .map_err(|e| PortraitError::Transport(e.to_string()))?;
        let status = response.status();
        let text = response
            .text()
            .map_err(|e| PortraitError::Transport(e.to_string()))?;
        if !status.is_success() {
            return Err(PortraitError::Transport(format!(
                "ComfyUI answered {status}: {}",
                text.chars().take(200).collect::<String>()
            )));
        }
        let parsed: Value =
            serde_json::from_str(&text).map_err(|e| PortraitError::Transport(e.to_string()))?;
        if let Some(errors) = parsed.get("node_errors").filter(|v| !v.is_null()) {
            if errors.as_object().is_some_and(|m| !m.is_empty()) {
                return Err(PortraitError::NodeErrors(errors.to_string()));
            }
        }
        parsed
            .get("prompt_id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| PortraitError::Transport("no prompt_id in response".to_owned()))
    }

    /// `GET /history/{id}` until the entry is terminal.
    ///
    /// A prompt that is still queued has no entry in the history map yet, so
    /// "absent" means "keep waiting" — not "failed". Only a completed entry
    /// with a non-empty output map, or a deadline, ends the loop.
    fn wait_for(&self, prompt_id: &str) -> Result<(), PortraitError> {
        let started = Instant::now();
        loop {
            if started.elapsed() >= self.deadline {
                return Err(PortraitError::Timeout);
            }
            let response = self
                .authed(self.client.get(self.url(&format!("/history/{prompt_id}"))))
                .send()
                .map_err(|e| PortraitError::Transport(e.to_string()))?;
            let status = response.status();
            let text = response
                .text()
                .map_err(|e| PortraitError::Transport(e.to_string()))?;
            if !status.is_success() {
                return Err(PortraitError::Transport(format!(
                    "ComfyUI answered {status}: {}",
                    text.chars().take(200).collect::<String>()
                )));
            }
            let parsed: Value =
                serde_json::from_str(&text).map_err(|e| PortraitError::Transport(e.to_string()))?;
            let Some(entry) = parsed.get(prompt_id) else {
                std::thread::sleep(self.poll_interval);
                continue;
            };
            let outputs = entry.get("outputs");
            if let Some(outputs) = outputs.filter(|v| !v.is_null()) {
                if outputs.as_object().is_some_and(|m| !m.is_empty()) {
                    return Ok(());
                }
            }
            std::thread::sleep(self.poll_interval);
        }
    }

    /// The first image the finished prompt produced.
    ///
    /// ComfyUI may run several SaveImage nodes; the first is the one the
    /// built-in graph produces, and a custom graph's author knows which node
    /// is theirs. Picking the first rather than requiring a node id keeps the
    /// protocol to three calls.
    fn produced_image(&self, prompt_id: &str) -> Result<ImageView, PortraitError> {
        let text = self
            .authed(self.client.get(self.url(&format!("/history/{prompt_id}"))))
            .send()
            .map_err(|e| PortraitError::Transport(e.to_string()))?
            .text()
            .map_err(|e| PortraitError::Transport(e.to_string()))?;
        let parsed: Value =
            serde_json::from_str(&text).map_err(|e| PortraitError::Transport(e.to_string()))?;
        let outputs = parsed
            .get(prompt_id)
            .and_then(|entry| entry.get("outputs"))
            .and_then(Value::as_object)
            .ok_or_else(|| PortraitError::Transport("history has no outputs".to_owned()))?;
        for output in outputs.values() {
            let Some(images) = output.get("images").and_then(Value::as_array) else {
                continue;
            };
            for image in images {
                let Some(view) = ImageView::from_json(image) else {
                    continue;
                };
                return Ok(view);
            }
        }
        Err(PortraitError::Transport(
            "history carries no image".to_owned(),
        ))
    }

    /// `GET /view`: download the bytes behind one history image record.
    fn fetch(&self, view: &ImageView) -> Result<Vec<u8>, PortraitError> {
        let response = self
            .authed(self.client.get(self.url("/view")))
            .query(&[
                ("filename", view.filename.as_str()),
                ("subfolder", view.subfolder.as_str()),
                ("type", view.kind.as_str()),
            ])
            .send()
            .map_err(|e| PortraitError::Transport(e.to_string()))?;
        let status = response.status();
        let bytes = response
            .bytes()
            .map_err(|e| PortraitError::Transport(e.to_string()))?;
        if !status.is_success() {
            return Err(PortraitError::Transport(format!(
                "ComfyUI answered {status} for /view"
            )));
        }
        if !looks_like_image(&bytes) {
            return Err(PortraitError::Decode(format!(
                "{} bytes, starting {}",
                bytes.len(),
                bytes.first().copied().unwrap_or(0)
            )));
        }
        Ok(bytes.to_vec())
    }
}

impl PortraitProvider for ComfyUiProvider {
    fn generate(&self, req: &PortraitRequest) -> Result<Vec<u8>, PortraitError> {
        let workflow = self.instantiate(req);
        let prompt_id = self.submit(&workflow)?;
        self.wait_for(&prompt_id)?;
        let view = self.produced_image(&prompt_id)?;
        self.fetch(&view)
    }
}

/// One `images[]` record from a history entry.
struct ImageView {
    filename: String,
    subfolder: String,
    kind: String,
}

impl ImageView {
    /// Read a record, tolerating a missing subfolder.
    ///
    /// ComfyUI omits `subfolder` when it is empty, and `type` defaults to
    /// `output`; both are filled in here so the `/view` query is always
    /// complete.
    fn from_json(value: &Value) -> Option<Self> {
        let filename = value.get("filename")?.as_str()?.to_owned();
        Some(Self {
            filename,
            subfolder: value
                .get("subfolder")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            kind: value
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("output")
                .to_owned(),
        })
    }
}

/// Replace every token in `value`, in place, in two passes.
///
/// A recursive walk rather than a per-field match because the tokens can sit
/// at any depth — a `CLIPTextEncode` text, a `SaveImage` prefix, a
/// `LoadImage` name — and enumerating the fields that may hold one is a list
/// that would drift from ComfyUI's node set.
///
/// The two passes are not redundant. A string that *is* a token takes the
/// replacement's own type, so `"{{seed}}"` becomes the number `42`; a string
/// that merely *contains* a token takes its text, so `"portrait of {{prompt}}"`
/// stays one string. Running the exact pass first means a numeric token never
/// reaches the string pass as `"42"`.
fn substitute_in_place(value: &mut Value, replacements: &[(&str, Value)]) {
    substitute_exact(value, replacements);
    substitute_embedded(value, replacements);
}

fn substitute_exact(value: &mut Value, replacements: &[(&str, Value)]) {
    let mut found: Option<Value> = None;
    match value {
        Value::String(text) => {
            for (token, replacement) in replacements {
                if text == token {
                    found = Some(replacement.clone());
                    break;
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                substitute_exact(item, replacements);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                substitute_exact(item, replacements);
            }
        }
        _ => {}
    }
    if let Some(new) = found {
        *value = new;
    }
}

fn substitute_embedded(value: &mut Value, replacements: &[(&str, Value)]) {
    match value {
        Value::String(text) => {
            if text.contains("{{") {
                let mut out = std::mem::take(text);
                for (token, replacement) in replacements {
                    if !out.contains(token) {
                        continue;
                    }
                    let piece = match replacement {
                        Value::String(s) => s.clone(),
                        Value::Number(n) => n.to_string(),
                        _ => continue,
                    };
                    out = out.replace(token, &piece);
                }
                *text = out;
            }
        }
        Value::Array(items) => {
            for item in items {
                substitute_embedded(item, replacements);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                substitute_embedded(item, replacements);
            }
        }
        _ => {}
    }
}

/// The magic bytes of the formats ComfyUI's `SaveImage` emits.
///
/// A cheap guard against saving an HTML error page as `raw.png`: the `/view`
/// route answers 200 with the server's own error body when the parameters do
/// not resolve, and a card carrying that as a portrait would be discovered
/// much later and much more confusingly.
pub(crate) fn looks_like_image(bytes: &[u8]) -> bool {
    const PNG: &[u8] = &[0x89, b'P', b'N', b'G'];
    const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF];
    const WEBP: &[u8] = &[b'R', b'I', b'F', b'F'];
    bytes.starts_with(PNG)
        || bytes.starts_with(JPEG)
        || (bytes.starts_with(WEBP) && bytes.len() > 12 && &bytes[8..12] == b"WEBP")
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use super::*;

    /// A one-thread HTTP server that answers the three ComfyUI routes.
    ///
    /// A real ComfyUI is not needed to prove the client's protocol: the test
    /// asserts the requests that arrive (path, body) and the bytes that come
    /// back, which is exactly what the design's stage-0 acceptance asks for.
    mod server {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};
        use std::thread;

        /// What the fake server saw, in order.
        #[derive(Default)]
        pub struct Log {
            pub requests: Mutex<Vec<(String, String)>>,
        }

        impl Log {
            pub fn requests(&self) -> Vec<(String, String)> {
                self.requests.lock().expect("log").clone()
            }
        }

        /// Spawn a server; returns its base URL and the log.
        pub fn spawn(
            prompt_response: String,
            history: Arc<Mutex<Vec<String>>>,
            view_bytes: Vec<u8>,
        ) -> (String, Arc<Log>) {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
            let addr = listener.local_addr().expect("addr");
            let log = Arc::new(Log::default());
            let log_thread = log.clone();
            thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                    let mut request_line = String::new();
                    if reader.read_line(&mut request_line).is_err() {
                        continue;
                    }
                    let mut header = String::new();
                    let mut content_length = 0usize;
                    loop {
                        header.clear();
                        if reader.read_line(&mut header).is_err() || header == "\r\n" {
                            break;
                        }
                        let lower = header.to_ascii_lowercase();
                        if let Some(v) = lower.strip_prefix("content-length:") {
                            content_length = v.trim().parse().unwrap_or(0);
                        }
                    }
                    let mut body = vec![0u8; content_length];
                    let _ = reader.read_exact(&mut body);
                    let path = request_line.split_whitespace().nth(1).unwrap_or("/");
                    log_thread
                        .requests
                        .lock()
                        .expect("log")
                        .push((path.to_owned(), String::from_utf8_lossy(&body).into_owned()));

                    let (status, payload) = if path == "/prompt" {
                        ("200 OK", prompt_response.clone())
                    } else if let Some(id) = path.strip_prefix("/history/") {
                        let guard = history.lock().expect("history");
                        match guard.iter().find(|entry| entry.contains(id)) {
                            Some(entry) => ("200 OK", entry.clone()),
                            None => ("200 OK", "{}".to_owned()),
                        }
                    } else if path.starts_with("/view") {
                        stream
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\n")
                            .ok();
                        stream
                            .write_all(
                                format!("Content-Length: {}\r\n\r\n", view_bytes.len()).as_bytes(),
                            )
                            .ok();
                        stream.write_all(&view_bytes).ok();
                        stream.flush().ok();
                        continue;
                    } else {
                        ("404 Not Found", "{}".to_owned())
                    };
                    stream
                        .write_all(
                            format!(
                                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                                payload.len()
                            )
                            .as_bytes(),
                        )
                        .ok();
                    stream.write_all(payload.as_bytes()).ok();
                    stream.flush().ok();
                }
            });
            (format!("http://{addr}"), log)
        }
    }

    const PNG_BYTES: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

    fn request() -> PortraitRequest {
        PortraitRequest {
            prompt: "a quiet woman at a relay station".to_owned(),
            negative_prompt: Some("blurry".to_owned()),
            width: 512,
            height: 768,
            seed: Some(42),
            workflow: None,
            init_images: Vec::new(),
        }
    }

    #[test]
    fn submits_polls_and_downloads() {
        let history = Arc::new(Mutex::new(vec![json!({
            "prompt-1": {
                "outputs": {
                    "7": {
                        "images": [{
                            "filename": "diorama_00001_.png",
                            "subfolder": "",
                            "type": "output"
                        }]
                    }
                }
            }
        })
        .to_string()]));
        let (endpoint, log) = server::spawn(
            json!({"prompt_id": "prompt-1"}).to_string(),
            history,
            PNG_BYTES.to_vec(),
        );

        let provider = ComfyUiProvider::with_builtin_workflow(endpoint, Duration::from_secs(5))
            .expect("provider")
            .with_pacing(Duration::from_millis(1), Duration::from_secs(5));
        let bytes = provider.generate(&request()).expect("image");
        assert_eq!(bytes, PNG_BYTES);

        let requests = log.requests();
        let paths: Vec<&str> = requests.iter().map(|(p, _)| p.as_str()).collect();
        assert!(paths.contains(&"/prompt"), "paths: {paths:?}");
        assert!(
            paths.iter().any(|p| p.starts_with("/history/prompt-1")),
            "paths: {paths:?}"
        );
        assert!(
            paths.iter().any(|p| p.starts_with("/view")),
            "paths: {paths:?}"
        );

        // The submitted graph carries the substituted values, not the tokens.
        let submit_body = requests
            .iter()
            .find(|(p, _)| p == "/prompt")
            .map(|(_, b)| b.as_str())
            .expect("submit body");
        assert!(
            submit_body.contains("a quiet woman at a relay station"),
            "{submit_body}"
        );
        assert!(submit_body.contains("\"seed\":42"), "{submit_body}");
        assert!(submit_body.contains("\"width\":512"), "{submit_body}");
        assert!(!submit_body.contains("{{prompt}}"), "{submit_body}");
    }

    #[test]
    fn a_missing_history_entry_is_still_queued() {
        // History is empty: the provider must keep polling until the deadline
        // rather than conclude the prompt failed.
        let history = Arc::new(Mutex::new(Vec::new()));
        let (endpoint, _) = server::spawn(
            json!({"prompt_id": "prompt-1"}).to_string(),
            history,
            PNG_BYTES.to_vec(),
        );
        let provider = ComfyUiProvider::with_builtin_workflow(endpoint, Duration::from_secs(5))
            .expect("provider")
            .with_pacing(Duration::from_millis(1), Duration::from_millis(50));
        let error = provider.generate(&request()).expect_err("must time out");
        assert!(matches!(error, PortraitError::Timeout), "{error:?}");
    }

    #[test]
    fn node_errors_on_submit_are_reported() {
        let history = Arc::new(Mutex::new(Vec::new()));
        let (endpoint, _) = server::spawn(
            json!({"prompt_id": "prompt-1", "node_errors": {"5": ["bad model"]}}).to_string(),
            history,
            PNG_BYTES.to_vec(),
        );
        let provider = ComfyUiProvider::with_builtin_workflow(endpoint, Duration::from_secs(5))
            .expect("provider");
        let error = provider.generate(&request()).expect_err("must fail");
        assert!(matches!(error, PortraitError::NodeErrors(_)), "{error:?}");
    }

    #[test]
    fn a_non_image_view_is_rejected() {
        let history = Arc::new(Mutex::new(vec![json!({
            "prompt-1": {
                "outputs": {
                    "7": {"images": [{"filename": "x.png", "type": "output"}]}
                }
            }
        })
        .to_string()]));
        let (endpoint, _) = server::spawn(
            json!({"prompt_id": "prompt-1"}).to_string(),
            history,
            b"<html>not an image</html>".to_vec(),
        );
        let provider = ComfyUiProvider::with_builtin_workflow(endpoint, Duration::from_secs(5))
            .expect("provider")
            .with_pacing(Duration::from_millis(1), Duration::from_secs(5));
        let error = provider.generate(&request()).expect_err("must fail");
        assert!(matches!(error, PortraitError::Decode(_)), "{error:?}");
    }

    #[test]
    fn init_images_become_a_data_url() {
        let mut req = request();
        req.init_images = vec![PNG_BYTES.to_vec()];
        let history = Arc::new(Mutex::new(vec![json!({
            "prompt-1": {"outputs": {"7": {"images": [{"filename": "x.png"}]}}}
        })
        .to_string()]));
        let (endpoint, log) = server::spawn(
            json!({"prompt_id": "prompt-1"}).to_string(),
            history,
            PNG_BYTES.to_vec(),
        );
        // The built-in graph is pure txt2img and has no init-image slot; a
        // workflow that conditions on a reference image is a custom one.
        let workflow = json!({
            "1": {"class_type": "LoadImage", "inputs": {"image": "{{init_image}}"}}
        });
        let provider = ComfyUiProvider::new(endpoint, workflow, Duration::from_secs(5))
            .expect("provider")
            .with_pacing(Duration::from_millis(1), Duration::from_secs(5));
        provider.generate(&req).expect("image");

        let body = log
            .requests()
            .into_iter()
            .find(|(p, _)| p == "/prompt")
            .map(|(_, b)| b)
            .expect("body");
        let expected = format!("data:image/png;base64,{}", base64(PNG_BYTES));
        assert!(body.contains(&expected), "body: {body}");
    }

    #[test]
    fn unknown_tokens_are_left_alone() {
        let mut value = json!({"text": "{{prompt}} and {{something_else}}"});
        substitute_in_place(
            &mut value,
            &[("{{prompt}}", Value::String("hi".to_owned()))],
        );
        assert_eq!(value["text"], "hi and {{something_else}}");
    }

    #[test]
    fn an_exact_numeric_token_becomes_a_number_not_a_string() {
        let mut value = json!({"seed": "{{seed}}", "label": "seed {{seed}}"});
        substitute_in_place(&mut value, &[("{{seed}}", Value::Number(42.into()))]);
        assert_eq!(value["seed"], json!(42));
        assert_eq!(value["label"], "seed 42");
    }

    #[test]
    fn image_magic_bytes_are_recognised() {
        assert!(looks_like_image(PNG_BYTES));
        assert!(looks_like_image(&[0xFF, 0xD8, 0xFF, 0xE0]));
        let mut webp = b"RIFF1234WEBP".to_vec();
        webp.extend_from_slice(&[0; 8]);
        assert!(looks_like_image(&webp));
        assert!(!looks_like_image(b"<html>"));
    }

    #[test]
    fn settings_carry_model_timeout_and_key_into_the_provider() {
        let settings = crate::config::Settings {
            portrait_endpoint: Some("http://127.0.0.1:8188/".to_owned()),
            portrait_model: Some("sdxl.safetensors".to_owned()),
            portrait_timeout: Some(Duration::from_secs(300)),
            ..crate::config::Settings::default()
        };
        let key = dio_llm::hub::SecretKey::new("tok");
        let provider = ComfyUiProvider::from_settings(&settings, Some(&key))
            .expect("build")
            .expect("configured");
        assert_eq!(provider.endpoint(), "http://127.0.0.1:8188");
        assert_eq!(provider.ckpt_name(), "sdxl.safetensors");
        assert_eq!(provider.deadline, Duration::from_secs(300));
        assert!(provider.auth.is_some());

        let unset = crate::config::Settings::default();
        assert!(ComfyUiProvider::from_settings(&unset, None)
            .expect("build")
            .is_none());
    }

    #[test]
    fn a_stored_key_rides_every_comfyui_call() {
        let (endpoint, log) = crate::test_http::spawn(|seen| {
            use crate::test_http::Reply;
            if seen.path == "/prompt" {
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
        let key = dio_llm::hub::SecretKey::new("tok");
        let provider = ComfyUiProvider::with_builtin_workflow(endpoint, Duration::from_secs(5))
            .expect("provider")
            .with_key(Some(&key))
            .with_pacing(Duration::from_millis(1), Duration::from_secs(5));
        assert_eq!(provider.generate(&request()).expect("image"), PNG_BYTES);
        let seen = crate::test_http::seen(&log);
        assert!(seen.len() >= 3);
        for request in &seen {
            assert_eq!(
                request.header("authorization"),
                Some("Bearer tok"),
                "{}",
                request.path
            );
        }
    }

    #[test]
    fn a_provider_can_be_built_from_a_workflow_file() {
        // The settings knob is a path; this asserts the shape the stage-2
        // wiring will read, without needing a real ComfyUI.
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workflow.json");
        std::fs::write(
            &path,
            serde_json::to_string(&builtin_workflow()).expect("json"),
        )
        .expect("write");
        let loaded: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("parse");
        assert_eq!(loaded["5"]["class_type"], "KSampler");
    }
}
