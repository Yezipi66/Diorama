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

pub fn save_keys(keys: &KeysToml) -> Result<(), String> {
    let path =
        PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config/diorama/keys.toml");
    // Ensure parent directory exists
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create config dir: {}", e))?;
    }
    // Build TOML content manually to preserve order and format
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

/// Read ~/.config/diorama/env.conf (shell export statements) into key-value pairs.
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

    // Chat
    if let Some(key) = keys.chat {
        envs.push(("DIORAMA_KEY_CHAT".to_string(), key));
    }
    if let Ok(ep) = std::env::var("DIORAMA_CHAT_ENDPOINT") {
        envs.push(("DIORAMA_CHAT_ENDPOINT".to_string(), ep));
    }
    if let Ok(m) = std::env::var("DIORAMA_CHAT_MODEL") {
        envs.push(("DIORAMA_CHAT_MODEL".to_string(), m));
    }

    // Write
    if let Some(key) = keys.write {
        envs.push(("DIORAMA_KEY_WRITE".to_string(), key));
    }
    if let Ok(ep) = std::env::var("DIORAMA_WRITE_ENDPOINT") {
        envs.push(("DIORAMA_WRITE_ENDPOINT".to_string(), ep));
    }
    if let Ok(m) = std::env::var("DIORAMA_WRITE_MODEL") {
        envs.push(("DIORAMA_WRITE_MODEL".to_string(), m));
    }

    // Director
    if let Some(key) = keys.director {
        envs.push(("DIORAMA_KEY_DIRECTOR".to_string(), key));
    }
    if let Ok(ep) = std::env::var("DIORAMA_DIRECTOR_ENDPOINT") {
        envs.push(("DIORAMA_DIRECTOR_ENDPOINT".to_string(), ep));
    }
    if let Ok(m) = std::env::var("DIORAMA_DIRECTOR_MODEL") {
        envs.push(("DIORAMA_DIRECTOR_MODEL".to_string(), m));
    }

    // State
    if let Some(key) = keys.state {
        envs.push(("DIORAMA_KEY_STATE".to_string(), key));
    }
    if let Ok(ep) = std::env::var("DIORAMA_STATE_ENDPOINT") {
        envs.push(("DIORAMA_STATE_ENDPOINT".to_string(), ep));
    }
    if let Ok(m) = std::env::var("DIORAMA_STATE_MODEL") {
        envs.push(("DIORAMA_STATE_MODEL".to_string(), m));
    }

    // Fallback: read from env.conf for any env vars not set in actual environment
    for (key, value) in read_env_conf() {
        let actual_key = key.as_str();
        let already_set = envs.iter().any(|(k, _)| k == actual_key);
        if !already_set && !value.is_empty() {
            envs.push((key, value));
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
    // Find the LAST occurrence of the marker to avoid accumulating stale entries
    let Some(marker_pos) = output.rfind("=== 角色状态 ===") else {
        return None;
    };
    let after_marker = &output[marker_pos..];
    let mut characters = Vec::new();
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
        scene: "未知".to_string(),
        chapter: "未知".to_string(),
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

                    // Parse LLM status
                    if let Some(status) = parse_llm_status(&line) {
                        let mut statuses = llm_statuses.lock().unwrap();
                        if let Some(existing) = statuses.iter_mut().find(|s| s.name == status.name) {
                            *existing = status;
                        } else {
                            statuses.push(status);
                        }
                    }

                    // Parse world state
                    if let Some(world) = parse_world_state(&accumulated) {
                        *world_state.lock().unwrap() = Some(world);
                    }

                    // Parse character output (lines starting with [角色名])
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
    Ok(state.world_state.lock().unwrap().clone().unwrap_or(WorldState {
        scene: "未知".to_string(),
        chapter: "未知".to_string(),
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
fn get_settings() -> Result<serde_json::Value, String> {
    let keys = load_keys();
    let env_vars = read_env_conf();
    let get_env = |name: &str| -> String {
        env_vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()).unwrap_or_default()
    };
    Ok(serde_json::json!({
        "chat_api_key": keys.chat.unwrap_or_default(),
        "write_api_key": keys.write.unwrap_or_default(),
        "director_api_key": keys.director.unwrap_or_default(),
        "state_api_key": keys.state.unwrap_or_default(),
        "chat_endpoint": get_env("DIORAMA_CHAT_ENDPOINT"),
        "chat_model": get_env("DIORAMA_CHAT_MODEL"),
        "write_endpoint": get_env("DIORAMA_WRITE_ENDPOINT"),
        "write_model": get_env("DIORAMA_WRITE_MODEL"),
        "director_endpoint": get_env("DIORAMA_DIRECTOR_ENDPOINT"),
        "director_model": get_env("DIORAMA_DIRECTOR_MODEL"),
        "state_endpoint": get_env("DIORAMA_STATE_ENDPOINT"),
        "state_model": get_env("DIORAMA_STATE_MODEL"),
    }))
}

#[tauri::command]
fn save_settings(
    chat_api_key: Option<String>,
    write_api_key: Option<String>,
    director_api_key: Option<String>,
    state_api_key: Option<String>,
    chat_endpoint: Option<String>,
    chat_model: Option<String>,
    write_endpoint: Option<String>,
    write_model: Option<String>,
    director_endpoint: Option<String>,
    director_model: Option<String>,
    state_endpoint: Option<String>,
    state_model: Option<String>,
) -> Result<(), String> {
    // Save API keys to keys.toml
    let keys = KeysToml {
        chat: chat_api_key,
        write: write_api_key,
        director: director_api_key,
        state: state_api_key,
    };
    save_keys(&keys)?;

    // Save endpoints/models to env.conf
    let env_path = PathBuf::from(std::env::var("HOME").unwrap_or_default())
        .join(".config/diorama/env.conf");
    if let Some(parent) = env_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut env_content = String::new();
    if let Some(v) = chat_endpoint {
        if !v.is_empty() {
            env_content.push_str(&format!("export DIORAMA_CHAT_ENDPOINT=\"{}\"\n", v));
        }
    }
    if let Some(v) = chat_model {
        if !v.is_empty() {
            env_content.push_str(&format!("export DIORAMA_CHAT_MODEL=\"{}\"\n", v));
        }
    }
    if let Some(v) = write_endpoint {
        if !v.is_empty() {
            env_content.push_str(&format!("export DIORAMA_WRITE_ENDPOINT=\"{}\"\n", v));
        }
    }
    if let Some(v) = write_model {
        if !v.is_empty() {
            env_content.push_str(&format!("export DIORAMA_WRITE_MODEL=\"{}\"\n", v));
        }
    }
    if let Some(v) = director_endpoint {
        if !v.is_empty() {
            env_content.push_str(&format!("export DIORAMA_DIRECTOR_ENDPOINT=\"{}\"\n", v));
        }
    }
    if let Some(v) = director_model {
        if !v.is_empty() {
            env_content.push_str(&format!("export DIORAMA_DIRECTOR_MODEL=\"{}\"\n", v));
        }
    }
    if let Some(v) = state_endpoint {
        if !v.is_empty() {
            env_content.push_str(&format!("export DIORAMA_STATE_ENDPOINT=\"{}\"\n", v));
        }
    }
    if let Some(v) = state_model {
        if !v.is_empty() {
            env_content.push_str(&format!("export DIORAMA_STATE_MODEL=\"{}\"\n", v));
        }
    }
    fs::write(&env_path, env_content).map_err(|e| format!("Failed to write env.conf: {}", e))?;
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
            changes.into_iter().map(|c| PendingMapChange {
                id: c.id,
                layer: c.layer,
                action: c.action,
                parent_id: c.parent_id,
                name: c.name,
                reason: c.reason,
                proposed_at: c.proposed_at,
            }).collect()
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
            let cmd = format!("/move {} {}:{}:{}", character_id, target_realm, target_zone, target_scene);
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
    let card: serde_json::Value = serde_json::from_str(&content)
        .map_err(|e| format!("Failed to parse card JSON: {}", e))?;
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
    let _card: serde_json::Value = serde_json::from_str(&content)
        .map_err(|e| format!("Invalid card JSON: {}", e))?;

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
    let state = AppState {
        chat_process: Arc::new(Mutex::new(None)),
        config: Arc::new(Mutex::new(None)),
        llm_statuses: Arc::new(Mutex::new(vec![
            LLMStatus { name: "Chat LLM".into(), status: "idle".into(), queue_depth: 0, last_call: None, error_count: 0 },
            LLMStatus { name: "Director".into(), status: "inactive".into(), queue_depth: 0, last_call: None, error_count: 0 },
            LLMStatus { name: "State".into(), status: "idle".into(), queue_depth: 0, last_call: None, error_count: 0 },
            LLMStatus { name: "Memory".into(), status: "idle".into(), queue_depth: 0, last_call: None, error_count: 0 },
        ])),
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
