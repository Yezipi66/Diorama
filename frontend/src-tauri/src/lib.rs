use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

// --- Types ---

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatConfig {
    pub store: String,
    pub session: String,
    pub user: String,
    pub characters: Vec<String>,
    pub cards_dir: String,
    pub window: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LLMStatus {
    pub name: String,
    pub status: String,
    pub queue_depth: u32,
    pub last_call: Option<String>,
    pub error_count: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingMapChange {
    pub id: i64,
    pub layer: i64,
    pub action: String,
    pub parent_id: String,
    pub name: String,
    pub reason: String,
    pub proposed_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorldState {
    pub scene: String,
    pub chapter: String,
    pub characters: Vec<WorldCharacter>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorldCharacter {
    pub name: String,
    pub location: String,
    pub health: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChatOutput {
    pub text: String,
    pub character_name: Option<String>,
}

// --- Settings passed to/from frontend ---

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    // API keys
    pub chat_api_key: String,
    pub write_api_key: String,
    pub director_api_key: String,
    pub state_api_key: String,
    // Endpoints & models
    pub chat_endpoint: String,
    pub chat_model: String,
    pub write_endpoint: String,
    pub write_model: String,
    pub director_endpoint: String,
    pub director_model: String,
    pub state_endpoint: String,
    pub state_model: String,
    // Timeouts (seconds, None = default)
    pub chat_timeout_secs: Option<u64>,
    pub write_timeout_secs: Option<u64>,
    pub director_timeout_secs: Option<u64>,
    pub state_timeout_secs: Option<u64>,
    // Retries
    pub director_max_retries: u32,
    pub state_max_retries: u32,
    pub director_retry_delay_ms: u64,
    pub state_retry_delay_ms: u64,
    // Thinking
    pub chat_thinking: bool,
    // Tool budget
    pub max_tool_iterations: u32,
    pub max_tool_calls_per_iteration: u32,
    // Multi-char
    pub hard_cap: u32,
    pub decay_factor: f64,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            chat_api_key: String::new(),
            write_api_key: String::new(),
            director_api_key: String::new(),
            state_api_key: String::new(),
            chat_endpoint: String::new(),
            chat_model: String::new(),
            write_endpoint: String::new(),
            write_model: String::new(),
            director_endpoint: String::new(),
            director_model: String::new(),
            state_endpoint: String::new(),
            state_model: String::new(),
            chat_timeout_secs: Some(120),
            write_timeout_secs: None,
            director_timeout_secs: None,
            state_timeout_secs: None,
            director_max_retries: 3,
            state_max_retries: 3,
            director_retry_delay_ms: 500,
            state_retry_delay_ms: 500,
            chat_thinking: false,
            max_tool_iterations: 3,
            max_tool_calls_per_iteration: 4,
            hard_cap: 8,
            decay_factor: 0.7,
        }
    }
}

// --- State ---

pub struct AppState {
    pub chat_process: Arc<Mutex<Option<Child>>>,
    pub config: Arc<Mutex<Option<ChatConfig>>>,
    pub llm_statuses: Arc<Mutex<Vec<LLMStatus>>>,
    pub world_state: Arc<Mutex<Option<WorldState>>>,
    pub output_buffer: Arc<Mutex<Vec<ChatOutput>>>,
}

// --- Settings (keys.toml) ---

#[derive(Debug, Deserialize, Default)]
struct KeysToml {
    chat: Option<String>,
    write: Option<String>,
    director: Option<String>,
    state: Option<String>,
}

fn load_keys() -> KeysToml {
    let path =
        PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config/diorama/keys.toml");
    match fs::read_to_string(&path) {
        Ok(toml_str) => toml::from_str(&toml_str).unwrap_or_default(),
        Err(_) => KeysToml::default(),
    }
}

fn save_keys(keys: &KeysToml) -> Result<(), String> {
    let path =
        PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config/diorama/keys.toml");
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create config dir: {}", e))?;
    }
    let mut content = String::new();
    if let Some(ref chat) = keys.chat {
        content.push_str(&format!("chat = {:?}\n", chat));
    }
    if let Some(ref write) = keys.write {
        content.push_str(&format!("write = {:?}\n", write));
    }
    if let Some(ref director) = keys.director {
        content.push_str(&format!("director = {:?}\n", director));
    }
    if let Some(ref state) = keys.state {
        content.push_str(&format!("state = {:?}\n", state));
    }
    fs::write(&path, content).map_err(|e| format!("Failed to write keys.toml: {}", e))?;
    Ok(())
}

/// Read ~/.config/diorama/env.conf into key-value pairs.
fn read_env_conf() -> Vec<(String, String)> {
    let path =
        PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config/diorama/env.conf");
    let mut result = Vec::new();
    if let Ok(content) = fs::read_to_string(&path) {
        for line in content.lines() {
            let line = line.trim();
            if let Some(line) = line.strip_prefix("export ") {
                if let Some(eq_pos) = line.find('=') {
                    let key = line[..eq_pos].trim().to_string();
                    let value = line[eq_pos + 1..]
                        .trim()
                        .trim_matches('"')
                        .trim_matches('\'')
                        .to_string();
                    if !key.is_empty() {
                        result.push((key, value));
                    }
                }
            }
        }
    }
    result
}

fn build_env() -> Vec<(String, String)> {
    let mut envs = Vec::new();
    let keys = load_keys();
    let env_vars = read_env_conf();

    let get_env = |name: &str| -> Option<String> {
        env_vars
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
            .filter(|v| !v.is_empty())
    };

    // API keys from keys.toml
    if let Some(key) = keys.chat {
        envs.push(("DIORAMA_KEY_CHAT".to_string(), key));
    }
    if let Some(key) = keys.write {
        envs.push(("DIORAMA_KEY_WRITE".to_string(), key));
    }
    if let Some(key) = keys.director {
        envs.push(("DIORAMA_KEY_DIRECTOR".to_string(), key));
    }
    if let Some(key) = keys.state {
        envs.push(("DIORAMA_KEY_STATE".to_string(), key));
    }

    // Endpoints/models (env vars first, then env.conf fallback)
    for (env_key, prefix) in [
        ("DIORAMA_CHAT_ENDPOINT", "chat"),
        ("DIORAMA_CHAT_MODEL", "chat"),
        ("DIORAMA_WRITE_ENDPOINT", "write"),
        ("DIORAMA_WRITE_MODEL", "write"),
        ("DIORAMA_DIRECTOR_ENDPOINT", "director"),
        ("DIORAMA_DIRECTOR_MODEL", "director"),
        ("DIORAMA_STATE_ENDPOINT", "state"),
        ("DIORAMA_STATE_MODEL", "state"),
    ] {
        if let Ok(v) = std::env::var(env_key) {
            if !v.is_empty() {
                envs.push((env_key.to_string(), v));
            }
        } else if let Some(v) = get_env(env_key) {
            envs.push((env_key.to_string(), v));
        }
        let _ = prefix;
    }

    // Timeouts
    for env_key in [
        "DIORAMA_CHAT_TIMEOUT_SECS",
        "DIORAMA_WRITE_TIMEOUT_SECS",
        "DIORAMA_DIRECTOR_TIMEOUT_SECS",
        "DIORAMA_STATE_TIMEOUT_SECS",
    ] {
        if let Ok(v) = std::env::var(env_key) {
            if !v.is_empty() {
                envs.push((env_key.to_string(), v));
            }
        } else if let Some(v) = get_env(env_key) {
            envs.push((env_key.to_string(), v));
        }
    }

    // Retries
    for env_key in [
        "DIORAMA_DIRECTOR_MAX_RETRIES",
        "DIORAMA_STATE_MAX_RETRIES",
        "DIORAMA_DIRECTOR_RETRY_DELAY_MS",
        "DIORAMA_STATE_RETRY_DELAY_MS",
    ] {
        if let Ok(v) = std::env::var(env_key) {
            if !v.is_empty() {
                envs.push((env_key.to_string(), v));
            }
        } else if let Some(v) = get_env(env_key) {
            envs.push((env_key.to_string(), v));
        }
    }

    // Thinking
    if let Ok(v) = std::env::var("DIORAMA_CHAT_THINKING") {
        if !v.is_empty() {
            envs.push(("DIORAMA_CHAT_THINKING".to_string(), v));
        }
    } else if let Some(v) = get_env("DIORAMA_CHAT_THINKING") {
        envs.push(("DIORAMA_CHAT_THINKING".to_string(), v));
    }

    // Tool budget
    for env_key in [
        "DIORAMA_MAX_TOOL_ITERATIONS",
        "DIORAMA_MAX_TOOL_CALLS",
        "DIORAMA_HARD_CAP",
        "DIORAMA_DECAY_FACTOR",
    ] {
        if let Ok(v) = std::env::var(env_key) {
            if !v.is_empty() {
                envs.push((env_key.to_string(), v));
            }
        } else if let Some(v) = get_env(env_key) {
            envs.push((env_key.to_string(), v));
        }
    }

    envs
}

// --- Output Parser ---

fn parse_llm_status(line: &str) -> Option<LLMStatus> {
    let line = line.trim();
    if !line.starts_with('●') && !line.starts_with('○') {
        return None;
    }
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 3 {
        return None;
    }
    let name = parts[1..parts.len() - 1].join(" ");
    let status = match parts.last().copied().unwrap_or("空闲") {
        "空闲" => "idle",
        "工作中" => "working",
        "错误" => "error",
        "降级" => "degraded",
        "未激活" => "inactive",
        _ => "idle",
    };
    Some(LLMStatus {
        name,
        status: status.to_string(),
        queue_depth: 0,
        last_call: None,
        error_count: 0,
    })
}

fn parse_world_state(output: &str) -> Option<WorldState> {
    // Find the LAST occurrence of the marker to avoid stale entries
    let marker_pos = output.rfind("=== 角色状态 ===")?;
    let after_marker = &output[marker_pos..];
    let mut characters = Vec::new();
    let mut scene = String::new();

    for line in after_marker.lines() {
        let line = line.trim();
        if line.contains("位置:") && line.contains("状态:") && line.contains("|") {
            let parts: Vec<&str> = line.split('|').collect();
            if parts.len() >= 3 {
                let id = parts[0].trim().to_string();
                let pos_part = parts[1].trim();
                let health_part = parts[2].trim();
                let location = pos_part.replace("位置:", "").trim().to_string();
                let health = health_part.replace("状态:", "").trim().to_string();

                // Infer scene from first character's position (format: realm:zone:scene:detail)
                if scene.is_empty() && !location.is_empty() {
                    let loc_parts: Vec<&str> = location.split(':').collect();
                    if loc_parts.len() >= 3 {
                        scene = loc_parts[2].to_string();
                    } else {
                        scene = location.clone();
                    }
                }

                characters.push(WorldCharacter {
                    name: id,
                    location,
                    health,
                });
            }
        }
    }

    if characters.is_empty() {
        return None;
    }

    Some(WorldState {
        scene,
        chapter: String::new(),
        characters,
    })
}

// --- Commands ---

#[tauri::command]
fn start_chat(state: tauri::State<'_, AppState>, config: ChatConfig) -> Result<String, String> {
    let mut process_guard = state.chat_process.lock().unwrap();

    // Kill existing process if any
    if let Some(ref mut child) = *process_guard {
        let _ = child.kill();
        let _ = child.wait();
    }

    // Build command
    let mut cmd = Command::new("diorama");
    cmd.arg("chat")
        .arg("--cards")
        .arg(&config.cards_dir)
        .arg("--user")
        .arg(&config.user)
        .arg("--store")
        .arg(&config.store)
        .arg("--session")
        .arg(&config.session)
        .arg("--characters")
        .arg(config.characters.join(","))
        .arg("--dump-chat")
        .arg("/tmp/diorama_ui_dump.txt");

    if let Some(w) = config.window {
        cmd.arg("--window").arg(w.to_string());
    }

    // Set environment variables from keys.toml + env vars
    for (key, value) in build_env() {
        cmd.env(key, value);
    }

    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| format!("Failed to start diorama: {}", e))?;

    // Spawn stdout reader thread
    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        let llm_statuses = state.llm_statuses.clone();
        let world_state = state.world_state.clone();
        let output_buffer = state.output_buffer.clone();

        std::thread::spawn(move || {
            let mut accumulated = String::new();
            for line in reader.lines() {
                if let Ok(line) = line {
                    accumulated.push_str(&line);
                    accumulated.push('\n');

                    if let Some(status) = parse_llm_status(&line) {
                        let mut statuses = llm_statuses.lock().unwrap();
                        if let Some(existing) = statuses.iter_mut().find(|s| s.name == status.name) {
                            *existing = status;
                        } else {
                            statuses.push(status);
                        }
                    }

                    if let Some(world) = parse_world_state(&accumulated) {
                        *world_state.lock().unwrap() = Some(world);
                    }

                    if line.starts_with('[') && line.contains(']') {
                        if let Some(end) = line.find(']') {
                            let name = line[1..end].to_string();
                            let text = line[end + 1..].trim().to_string();
                            output_buffer.lock().unwrap().push(ChatOutput {
                                text,
                                character_name: Some(name),
                            });
                        }
                    }
                }
            }
        });
    }

    *process_guard = Some(child);
    *state.config.lock().unwrap() = Some(config);

    Ok("Chat started".to_string())
}

#[tauri::command]
fn send_message(state: tauri::State<'_, AppState>, message: String) -> Result<String, String> {
    let mut process_guard = state.chat_process.lock().unwrap();

    if let Some(ref mut child) = *process_guard {
        if let Some(ref mut stdin) = child.stdin {
            writeln!(stdin, "{}", message).map_err(|e| format!("Failed to write: {}", e))?;
            stdin.flush().map_err(|e| format!("Failed to flush: {}", e))?;
        }
        Ok("Message sent".to_string())
    } else {
        Err("No active chat session".to_string())
    }
}

#[tauri::command]
fn get_llm_status(state: tauri::State<'_, AppState>) -> Result<Vec<LLMStatus>, String> {
    Ok(state.llm_statuses.lock().unwrap().clone())
}

#[tauri::command]
fn get_world_state(state: tauri::State<'_, AppState>) -> Result<WorldState, String> {
    Ok(state
        .world_state
        .lock()
        .unwrap()
        .clone()
        .unwrap_or(WorldState {
            scene: String::new(),
            chapter: String::new(),
            characters: vec![],
        }))
}

#[tauri::command]
fn stop_chat(state: tauri::State<'_, AppState>) -> Result<String, String> {
    let mut process_guard = state.chat_process.lock().unwrap();
    if let Some(ref mut child) = *process_guard {
        let _ = child.kill();
        let _ = child.wait();
        *process_guard = None;
        Ok("Chat stopped".to_string())
    } else {
        Ok("No active chat session".to_string())
    }
}

#[tauri::command]
fn get_settings() -> Result<AppSettings, String> {
    let keys = load_keys();
    let env_vars = read_env_conf();

    let get_env = |name: &str| -> String {
        env_vars
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };

    let parse_u64 = |s: &str| -> Option<u64> {
        if s.is_empty() {
            None
        } else {
            s.parse::<u64>().ok()
        }
    };

    let parse_u32 = |s: &str| -> u32 {
        s.parse::<u32>().unwrap_or_default()
    };

    let parse_f64 = |s: &str| -> f64 {
        s.parse::<f64>().unwrap_or_default()
    };

    let chat_timeout_str = get_env("DIORAMA_CHAT_TIMEOUT_SECS");
    let write_timeout_str = get_env("DIORAMA_WRITE_TIMEOUT_SECS");
    let director_timeout_str = get_env("DIORAMA_DIRECTOR_TIMEOUT_SECS");
    let state_timeout_str = get_env("DIORAMA_STATE_TIMEOUT_SECS");

    Ok(AppSettings {
        chat_api_key: keys.chat.unwrap_or_default(),
        write_api_key: keys.write.unwrap_or_default(),
        director_api_key: keys.director.unwrap_or_default(),
        state_api_key: keys.state.unwrap_or_default(),

        chat_endpoint: get_env("DIORAMA_CHAT_ENDPOINT"),
        chat_model: get_env("DIORAMA_CHAT_MODEL"),
        write_endpoint: get_env("DIORAMA_WRITE_ENDPOINT"),
        write_model: get_env("DIORAMA_WRITE_MODEL"),
        director_endpoint: get_env("DIORAMA_DIRECTOR_ENDPOINT"),
        director_model: get_env("DIORAMA_DIRECTOR_MODEL"),
        state_endpoint: get_env("DIORAMA_STATE_ENDPOINT"),
        state_model: get_env("DIORAMA_STATE_MODEL"),

        chat_timeout_secs: parse_u64(&chat_timeout_str),
        write_timeout_secs: parse_u64(&write_timeout_str),
        director_timeout_secs: parse_u64(&director_timeout_str),
        state_timeout_secs: parse_u64(&state_timeout_str),

        director_max_retries: parse_u32(&get_env("DIORAMA_DIRECTOR_MAX_RETRIES")),
        state_max_retries: parse_u32(&get_env("DIORAMA_STATE_MAX_RETRIES")),
        director_retry_delay_ms: parse_u64(&get_env("DIORAMA_DIRECTOR_RETRY_DELAY_MS")).unwrap_or(500),
        state_retry_delay_ms: parse_u64(&get_env("DIORAMA_STATE_RETRY_DELAY_MS")).unwrap_or(500),

        chat_thinking: get_env("DIORAMA_CHAT_THINKING").eq_ignore_ascii_case("on"),

        max_tool_iterations: parse_u32(&get_env("DIORAMA_MAX_TOOL_ITERATIONS")),
        max_tool_calls_per_iteration: parse_u32(&get_env("DIORAMA_MAX_TOOL_CALLS")),
        hard_cap: parse_u32(&get_env("DIORAMA_HARD_CAP")),
        decay_factor: parse_f64(&get_env("DIORAMA_DECAY_FACTOR")),
    })
}

#[tauri::command]
fn save_settings(settings: AppSettings) -> Result<(), String> {
    // Save API keys to keys.toml
    let keys = KeysToml {
        chat: if settings.chat_api_key.is_empty() { None } else { Some(settings.chat_api_key) },
        write: if settings.write_api_key.is_empty() { None } else { Some(settings.write_api_key) },
        director: if settings.director_api_key.is_empty() { None } else { Some(settings.director_api_key) },
        state: if settings.state_api_key.is_empty() { None } else { Some(settings.state_api_key) },
    };
    save_keys(&keys)?;

    // Save everything else to env.conf
    let env_path = PathBuf::from(std::env::var("HOME").unwrap_or_default())
        .join(".config/diorama/env.conf");
    if let Some(parent) = env_path.parent() {
        let _ = fs::create_dir_all(parent);
    }

    let mut lines: Vec<String> = Vec::new();

    let push = |lines: &mut Vec<String>, key: &str, value: &str| {
        if !value.is_empty() {
            lines.push(format!("export {}=\"{}\"", key, value));
        }
    };

    // Endpoints & models
    push(&mut lines, "DIORAMA_CHAT_ENDPOINT", &settings.chat_endpoint);
    push(&mut lines, "DIORAMA_CHAT_MODEL", &settings.chat_model);
    push(&mut lines, "DIORAMA_WRITE_ENDPOINT", &settings.write_endpoint);
    push(&mut lines, "DIORAMA_WRITE_MODEL", &settings.write_model);
    push(&mut lines, "DIORAMA_DIRECTOR_ENDPOINT", &settings.director_endpoint);
    push(&mut lines, "DIORAMA_DIRECTOR_MODEL", &settings.director_model);
    push(&mut lines, "DIORAMA_STATE_ENDPOINT", &settings.state_endpoint);
    push(&mut lines, "DIORAMA_STATE_MODEL", &settings.state_model);

    // Timeouts
    if let Some(v) = settings.chat_timeout_secs {
        push(&mut lines, "DIORAMA_CHAT_TIMEOUT_SECS", &v.to_string());
    }
    if let Some(v) = settings.write_timeout_secs {
        push(&mut lines, "DIORAMA_WRITE_TIMEOUT_SECS", &v.to_string());
    }
    if let Some(v) = settings.director_timeout_secs {
        push(&mut lines, "DIORAMA_DIRECTOR_TIMEOUT_SECS", &v.to_string());
    }
    if let Some(v) = settings.state_timeout_secs {
        push(&mut lines, "DIORAMA_STATE_TIMEOUT_SECS", &v.to_string());
    }

    // Retries
    push(&mut lines, "DIORAMA_DIRECTOR_MAX_RETRIES", &settings.director_max_retries.to_string());
    push(&mut lines, "DIORAMA_STATE_MAX_RETRIES", &settings.state_max_retries.to_string());
    push(&mut lines, "DIORAMA_DIRECTOR_RETRY_DELAY_MS", &settings.director_retry_delay_ms.to_string());
    push(&mut lines, "DIORAMA_STATE_RETRY_DELAY_MS", &settings.state_retry_delay_ms.to_string());

    // Thinking
    if settings.chat_thinking {
        push(&mut lines, "DIORAMA_CHAT_THINKING", "on");
    }

    // Tool budget
    push(&mut lines, "DIORAMA_MAX_TOOL_ITERATIONS", &settings.max_tool_iterations.to_string());
    push(&mut lines, "DIORAMA_MAX_TOOL_CALLS", &settings.max_tool_calls_per_iteration.to_string());
    push(&mut lines, "DIORAMA_HARD_CAP", &settings.hard_cap.to_string());
    push(&mut lines, "DIORAMA_DECAY_FACTOR", &settings.decay_factor.to_string());

    fs::write(&env_path, lines.join("\n") + "\n")
        .map_err(|e| format!("Failed to write env.conf: {}", e))?;

    Ok(())
}

#[tauri::command]
fn get_output(state: tauri::State<'_, AppState>) -> Result<Vec<ChatOutput>, String> {
    Ok(state.output_buffer.lock().unwrap().clone())
}

// --- Map Approval Commands ---

#[tauri::command]
fn list_pending_changes(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<PendingMapChange>, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or("No active chat session")?;
    let repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&config.store)
        .map_err(|e| format!("Failed to open store: {}", e))?;
    repo.list_pending_map_changes()
        .map_err(|e| format!("Failed to list pending changes: {}", e))
        .map(|changes| {
            changes
                .into_iter()
                .map(|c| PendingMapChange {
                    id: c.id,
                    layer: c.layer,
                    action: c.action,
                    parent_id: c.parent_id,
                    name: c.name,
                    reason: c.reason,
                    proposed_at: c.proposed_at,
                })
                .collect()
        })
}

#[tauri::command]
fn approve_map_change(
    state: tauri::State<'_, AppState>,
    change_id: i64,
) -> Result<String, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or("No active chat session")?;
    let repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&config.store)
        .map_err(|e| format!("Failed to open store: {}", e))?;
    repo.approve_pending_change(change_id)
        .map_err(|e| format!("Failed to approve change: {}", e))?;
    Ok(format!("Approved change #{}", change_id))
}

#[tauri::command]
fn reject_map_change(
    state: tauri::State<'_, AppState>,
    change_id: i64,
) -> Result<String, String> {
    let config_guard = state.config.lock().unwrap();
    let config = config_guard.as_ref().ok_or("No active chat session")?;
    let repo = dio_store::sqlite::SqliteCharacterMemoryRepository::open(&config.store)
        .map_err(|e| format!("Failed to open store: {}", e))?;
    repo.reject_pending_change(change_id)
        .map_err(|e| format!("Failed to reject change: {}", e))?;
    Ok(format!("Rejected change #{}", change_id))
}

#[tauri::command]
fn summon_character(
    state: tauri::State<'_, AppState>,
    character_id: String,
    target_realm: String,
    target_zone: String,
    target_scene: String,
) -> Result<String, String> {
    let mut process_guard = state.chat_process.lock().unwrap();

    if let Some(ref mut child) = *process_guard {
        if let Some(ref mut stdin) = child.stdin {
            let cmd = format!(
                "/move {} {}:{}:{}",
                character_id, target_realm, target_zone, target_scene
            );
            writeln!(stdin, "{}", cmd).map_err(|e| format!("Failed to write: {}", e))?;
            stdin.flush().map_err(|e| format!("Failed to flush: {}", e))?;
            Ok(format!(" summon command sent: {}", cmd))
        } else {
            Err("No stdin available".to_string())
        }
    } else {
        Err("No active chat session".to_string())
    }
}

#[tauri::command]
fn get_character_card(
    cards_dir: String,
    character_id: String,
) -> Result<serde_json::Value, String> {
    let path = PathBuf::from(&cards_dir).join(format!("{}.json", character_id));
    let content = fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read card file {}: {}", path.display(), e))?;
    let card: serde_json::Value =
        serde_json::from_str(&content).map_err(|e| format!("Failed to parse card JSON: {}", e))?;
    Ok(card)
}

#[tauri::command]
fn add_character_to_session(
    state: tauri::State<'_, AppState>,
    cards_dir: String,
    character_id: String,
) -> Result<String, String> {
    // Validate the card exists
    let path = PathBuf::from(&cards_dir).join(format!("{}.json", character_id));
    if !path.exists() {
        return Err(format!("Card file not found: {}", path.display()));
    }
    let content = fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read card file: {}", e))?;
    let _card: serde_json::Value =
        serde_json::from_str(&content).map_err(|e| format!("Invalid card JSON: {}", e))?;

    // Get current config and add character
    let mut config_guard = state.config.lock().unwrap();
    if let Some(ref mut config) = *config_guard {
        if config.characters.contains(&character_id) {
            return Ok("Character already in session".to_string());
        }
        config.characters.push(character_id.clone());

        // Restart chat with updated character list
        if let Some(ref mut child) = *state.chat_process.lock().unwrap() {
            let _ = child.kill();
            let _ = child.wait();
        }

        let mut cmd = Command::new("diorama");
        cmd.arg("chat")
            .arg("--cards")
            .arg(&config.cards_dir)
            .arg("--user")
            .arg(&config.user)
            .arg("--store")
            .arg(&config.store)
            .arg("--session")
            .arg(&config.session)
            .arg("--characters")
            .arg(config.characters.join(","))
            .arg("--dump-chat")
            .arg("/tmp/diorama_ui_dump.txt");

        if let Some(w) = config.window {
            cmd.arg("--window").arg(w.to_string());
        }

        for (key, value) in build_env() {
            cmd.env(key, value);
        }

        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().map_err(|e| format!("Failed to restart diorama: {}", e))?;

        // Spawn stdout reader thread
        if let Some(stdout) = child.stdout.take() {
            let reader = BufReader::new(stdout);
            let llm_statuses = state.llm_statuses.clone();
            let world_state = state.world_state.clone();
            let output_buffer = state.output_buffer.clone();

            std::thread::spawn(move || {
                let mut accumulated = String::new();
                for line in reader.lines() {
                    match line {
                        Ok(line) => {
                            accumulated.push_str(&line);
                            accumulated.push('\n');

                            if let Some(status) = parse_llm_status(&line) {
                                let mut statuses = llm_statuses.lock().unwrap();
                                if let Some(existing) =
                                    statuses.iter_mut().find(|s| s.name == status.name)
                                {
                                    *existing = status;
                                } else {
                                    statuses.push(status);
                                }
                            }

                            if let Some(world) = parse_world_state(&accumulated) {
                                *world_state.lock().unwrap() = Some(world);
                            }

                            if line.starts_with('[') && line.contains(']') {
                                if let Some(end) = line.find(']') {
                                    let name = line[1..end].to_string();
                                    let text = line[end + 1..].trim().to_string();
                                    output_buffer.lock().unwrap().push(ChatOutput {
                                        text,
                                        character_name: Some(name),
                                    });
                                }
                            }
                        }
                        Err(_) => break,
                    }
                }
            });
        }

        *state.chat_process.lock().unwrap() = Some(child);
        Ok(format!("Character {} added, session restarted", character_id))
    } else {
        Err("No active chat session".to_string())
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Initial LLM statuses: 3 real LLMs (Chat always, Director/State conditional)
    let initial_statuses = vec![
        LLMStatus {
            name: "Chat LLM".into(),
            status: "idle".into(),
            queue_depth: 0,
            last_call: None,
            error_count: 0,
        },
        LLMStatus {
            name: "Director".into(),
            status: "inactive".into(),
            queue_depth: 0,
            last_call: None,
            error_count: 0,
        },
        LLMStatus {
            name: "State".into(),
            status: "idle".into(),
            queue_depth: 0,
            last_call: None,
            error_count: 0,
        },
    ];

    let state = AppState {
        chat_process: Arc::new(Mutex::new(None)),
        config: Arc::new(Mutex::new(None)),
        llm_statuses: Arc::new(Mutex::new(initial_statuses)),
        world_state: Arc::new(Mutex::new(None)),
        output_buffer: Arc::new(Mutex::new(Vec::new())),
    };

    tauri::Builder::default()
        .manage(state)
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            start_chat,
            send_message,
            get_llm_status,
            get_world_state,
            stop_chat,
            get_settings,
            save_settings,
            get_output,
            list_pending_changes,
            approve_map_change,
            reject_map_change,
            summon_character,
            get_character_card,
            add_character_to_session,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
