//! Diorama 引擎的 C ABI。
//!
//! # 形状
//!
//! 整个 ABI 只有七个函数，参数和返回值只有不透明句柄、整数和 UTF-8 的 JSON
//! 字符串。角色、记忆、事件这些结构**不进** C 接口：它们都在 JSON 里，
//! 加字段不破坏旧调用方，ABI 本身几乎永远不用动。协议本体（命令、事件、
//! 字段）见 `docs/design/ENGINE_PROTOCOL.md`，版本号是 [`PROTOCOL_VERSION`]。
//!
//! ```c
//! const char *dio_version(void);                       // 静态字符串，别释放
//! DioEngine  *dio_engine_start(const char *request_json, char **error_out);
//! char       *dio_engine_send(DioEngine *e, const char *command_json);
//! char       *dio_engine_poll(DioEngine *e, uint32_t timeout_ms);
//! void        dio_engine_free(DioEngine *e);
//! void        dio_string_free(char *s);
//! int32_t     dio_protocol_version(void);
//! ```
//!
//! # 内存
//!
//! 库返回的每个 `char *`（除 `dio_version`）都由调用方用 `dio_string_free`
//! 释放，不能用宿主语言自己的 `free`：两边的分配器不一定是同一个。
//!
//! # 线程
//!
//! 一个句柄可以在一个线程上 `poll`、另一个线程上 `send`：引擎自己在后台线程
//! 跑，`send` 只是把一行放进它的收件箱。`dio_engine_free` 之后句柄作废，
//! 调用方要保证没有别的线程还在用它。
//!
//! # 不会 panic 过边界
//!
//! 每个入口都包在 `catch_unwind` 里：Rust 的 panic 穿过 C 栈是未定义行为，
//! 宁可回一个错误 JSON。

use std::ffi::{c_char, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;
use std::sync::Mutex;
use std::time::Duration;

use dio_app::chat_session::{
    CancelReport, ChatEvent, ChatEventStream, ChatSession, ChatSessionRequest, InputError,
    SessionChoice,
};
use dio_app::config::Settings;
use dio_app::host_protocol::ChatProtocol;
use serde::Deserialize;
use serde_json::{json, Value};

pub mod event;

/// 协议版本。命令或事件有**不兼容**改动时加一；只加字段不加。
pub const PROTOCOL_VERSION: i32 = 0;

const VERSION_CSTR: &str = concat!(env!("CARGO_PKG_VERSION"), "\0");

/// 一个正在跑的引擎实例：一场对话。
pub struct DioEngine {
    session: ChatSession,
    reader: Mutex<Reader>,
}

struct Reader {
    stream: ChatEventStream,
    protocol: ChatProtocol,
    /// 解析一行可能得到好几个事件，`poll` 一次只交一个，剩下的排在这里。
    backlog: std::collections::VecDeque<Value>,
    /// `ended` 已经交出去了：之后的 `poll` 一律回 NULL。
    ended: bool,
}

// ---------------------------------------------------------------------------
// 开局请求
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StartRequest {
    /// 调用方按哪一版协议写的。和本库不一致就拒绝，免得半懂不懂地跑起来。
    protocol: i32,
    cards_dir: String,
    user: String,
    #[serde(default)]
    character: Option<String>,
    #[serde(default)]
    characters: Vec<String>,
    #[serde(default)]
    store: Option<String>,
    /// `"new"` 或已有世界的 id。
    #[serde(default = "default_session")]
    session: String,
    #[serde(default)]
    window: Option<usize>,
    /// `DIORAMA_*` 键值对，和 `env.conf` 同一套键。没给的走内置默认值；
    /// 库不读进程环境变量，也不读磁盘上的 `env.conf`。
    #[serde(default)]
    settings: std::collections::BTreeMap<String, String>,
}

fn default_session() -> String {
    "new".to_owned()
}

impl StartRequest {
    fn into_request(self) -> Result<ChatSessionRequest, String> {
        if self.protocol != PROTOCOL_VERSION {
            return Err(format!(
                "protocol {} requested, this library speaks {}",
                self.protocol, PROTOCOL_VERSION
            ));
        }
        let settings_map = self.settings;
        let settings = Settings::from_lookup(&|name| settings_map.get(name).cloned());
        let session = match self.session.trim() {
            "" | "new" => SessionChoice::New,
            id => SessionChoice::Existing(id.to_owned()),
        };
        Ok(ChatSessionRequest {
            cards_dir: self.cards_dir,
            user: self.user,
            character: self.character,
            characters: self.characters,
            store: self.store,
            session,
            window: self.window,
            dump: None,
            dump_chat: None,
            settings,
        })
    }
}

/// 解析开局请求并起引擎。拆出来是为了让测试能注入离线引擎。
pub fn start_from_json(request_json: &str) -> Result<DioEngine, String> {
    let parsed: StartRequest =
        serde_json::from_str(request_json).map_err(|e| format!("bad request: {e}"))?;
    let request = parsed.into_request()?;
    let (session, stream) = ChatSession::start(request).map_err(|e| e.to_string())?;
    Ok(DioEngine::new(session, stream))
}

impl DioEngine {
    /// 用一场已经起好的对话包一个句柄。测试用离线引擎走这里。
    pub fn new(session: ChatSession, stream: ChatEventStream) -> Self {
        Self {
            session,
            reader: Mutex::new(Reader {
                stream,
                protocol: ChatProtocol::new(),
                backlog: Default::default(),
                ended: false,
            }),
        }
    }

    /// 执行一条命令，回结果 JSON。
    pub fn send(&self, command_json: &str) -> Value {
        let command: Value = match serde_json::from_str(command_json) {
            Ok(v) => v,
            Err(e) => return error_value("bad_command", &format!("not JSON: {e}")),
        };
        let kind = command.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            // 玩家说一句话，或者一条斜杠命令（`/move` `/as` …），原样进引擎。
            "say" => {
                let Some(text) = command.get("text").and_then(Value::as_str) else {
                    return error_value("bad_command", "say needs a text field");
                };
                // 引擎按行读：一句话里的换行会被当成好几回合。宿主要多行就
                // 自己拆成几次 say；这里不替它猜。
                if text.contains('\n') {
                    return error_value("bad_command", "text must be one line");
                }
                match self.session.send_line(text) {
                    Ok(()) => json!({ "ok": true }),
                    Err(e) => input_error(e),
                }
            }
            // 打断正在生成的这一回合，整场对话随之结束（`ended` 事件随后到）。
            "cancel" => match self.session.cancel() {
                CancelReport::Joined { .. } => json!({ "ok": true, "joined": true }),
                _ => json!({ "ok": true, "joined": false }),
            },
            // 不再有输入：引擎答完手上这一回合后正常收尾。
            "end_input" => match self.session.end_input() {
                Ok(()) => json!({ "ok": true }),
                Err(e) => input_error(e),
            },
            "" => error_value("bad_command", "missing type"),
            other => error_value("unknown_command", other),
        }
    }

    /// 取下一个事件；`timeout` 内没有就回 `None`。`ended` 交出后永远 `None`。
    pub fn poll(&self, timeout: Duration) -> Option<Value> {
        let mut reader = self.reader.lock().unwrap_or_else(|p| p.into_inner());
        reader.next(timeout)
    }
}

impl Reader {
    fn next(&mut self, timeout: Duration) -> Option<Value> {
        loop {
            if let Some(v) = self.backlog.pop_front() {
                return Some(v);
            }
            if self.ended {
                return None;
            }
            let event = self.stream.next_event_within(timeout)?;
            match event {
                ChatEvent::Line(line) => {
                    // 名字校验交给宿主：库手上没有角色卡索引，查不到就保留 id，
                    // 和桌面端「无法证伪不等于证伪」同一条规则。
                    for effect in self.protocol.push_line(&line, &|_| None) {
                        if let Some(v) = event::effect_to_json(effect) {
                            self.backlog.push_back(v);
                        }
                    }
                    if self.backlog.is_empty() {
                        // 这一行只改变了解析状态（`@turn` `@scene` 或续行）。
                        // 不能直接回 None：那会被读成超时。接着读下一行。
                        continue;
                    }
                }
                ChatEvent::Ended(outcome) => {
                    for effect in self.protocol.finish() {
                        if let Some(v) = event::effect_to_json(effect) {
                            self.backlog.push_back(v);
                        }
                    }
                    self.backlog.push_back(event::ended_json(&outcome));
                    self.ended = true;
                }
            }
        }
    }
}

fn input_error(e: InputError) -> Value {
    let code = match e {
        InputError::Closed => "closed",
        InputError::Full => "busy",
        InputError::Partial { .. } => "busy",
    };
    error_value(code, &e.to_string())
}

fn error_value(code: &str, message: &str) -> Value {
    json!({ "ok": false, "error": { "code": code, "message": message } })
}

// ---------------------------------------------------------------------------
// C 边界
// ---------------------------------------------------------------------------

fn to_c(value: &Value) -> *mut c_char {
    // serde_json 的输出不含 NUL（字符串里的 \u0000 会被转义），unwrap 不会触发；
    // 万一触发也只是回 NULL。
    CString::new(value.to_string())
        .map(CString::into_raw)
        .unwrap_or(ptr::null_mut())
}

unsafe fn from_c<'a>(s: *const c_char) -> Result<&'a str, &'static str> {
    if s.is_null() {
        return Err("null string");
    }
    CStr::from_ptr(s)
        .to_str()
        .map_err(|_| "string is not UTF-8")
}

/// 库版本（crate 版本），静态字符串，不要释放。
#[no_mangle]
pub extern "C" fn dio_version() -> *const c_char {
    VERSION_CSTR.as_ptr().cast()
}

/// 本库说的协议版本。
#[no_mangle]
pub extern "C" fn dio_protocol_version() -> i32 {
    PROTOCOL_VERSION
}

/// 起一场对话。失败回 NULL，并在 `error_out` 非空时写入一段错误 JSON
/// （由调用方 `dio_string_free`）。
///
/// # Safety
/// `request_json` 是以 NUL 结尾的 UTF-8；`error_out` 为 NULL 或可写。
#[no_mangle]
pub unsafe extern "C" fn dio_engine_start(
    request_json: *const c_char,
    error_out: *mut *mut c_char,
) -> *mut DioEngine {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let text = from_c(request_json).map_err(str::to_owned)?;
        start_from_json(text)
    }));
    let err = match result {
        Ok(Ok(engine)) => {
            if !error_out.is_null() {
                *error_out = ptr::null_mut();
            }
            return Box::into_raw(Box::new(engine));
        }
        Ok(Err(e)) => e,
        Err(_) => "engine panicked while starting".to_owned(),
    };
    if !error_out.is_null() {
        *error_out = to_c(&error_value("start_failed", &err));
    }
    ptr::null_mut()
}

/// 发一条命令，回结果 JSON（总是非 NULL，除非内存耗尽）。
///
/// # Safety
/// `engine` 来自 `dio_engine_start` 且未释放；`command_json` 为 NUL 结尾 UTF-8。
#[no_mangle]
pub unsafe extern "C" fn dio_engine_send(
    engine: *mut DioEngine,
    command_json: *const c_char,
) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let Some(engine) = engine.as_ref() else {
            return error_value("bad_handle", "null engine");
        };
        match from_c(command_json) {
            Ok(text) => engine.send(text),
            Err(e) => error_value("bad_command", e),
        }
    }));
    to_c(&result.unwrap_or_else(|_| error_value("panic", "engine panicked")))
}

/// 等最多 `timeout_ms` 毫秒取下一个事件 JSON；没有事件回 NULL。
/// `ended` 事件之后永远回 NULL。
///
/// # Safety
/// `engine` 来自 `dio_engine_start` 且未释放。
#[no_mangle]
pub unsafe extern "C" fn dio_engine_poll(engine: *mut DioEngine, timeout_ms: u32) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let engine = engine.as_ref()?;
        engine.poll(Duration::from_millis(u64::from(timeout_ms)))
    }));
    match result {
        Ok(Some(v)) => to_c(&v),
        Ok(None) => ptr::null_mut(),
        Err(_) => to_c(&json!({ "type": "error", "code": "panic", "message": "engine panicked" })),
    }
}

/// 结束并释放引擎。还在生成就先打断（最多等两秒）。
///
/// # Safety
/// `engine` 来自 `dio_engine_start`，且之后不再使用；NULL 无操作。
#[no_mangle]
pub unsafe extern "C" fn dio_engine_free(engine: *mut DioEngine) {
    if engine.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let engine = Box::from_raw(engine);
        if engine.session.is_live() {
            engine.session.cancel();
        }
        drop(engine);
    }));
}

/// 释放本库返回的字符串。NULL 无操作。
///
/// # Safety
/// `s` 来自本库（`dio_version` 除外），且只释放一次。
#[no_mangle]
pub unsafe extern "C" fn dio_string_free(s: *mut c_char) {
    if !s.is_null() {
        drop(CString::from_raw(s));
    }
}
