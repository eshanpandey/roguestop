//! Per-session memory on disk. Port of `state.py`; the files are interchangeable with 0.5.1's.
//! `user_pointed` and `instruction_entities` come with the provenance port (W7).

use crate::{home, models::ToolCall, pyjson};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::io::Write;
use std::path::PathBuf;

const MAX_TIMES: usize = 500;
const MAX_CALLS: usize = 50;

#[derive(Clone, Debug, PartialEq)]
pub struct SessionState {
    pub taint: String,
    pub taint_source: String,
    pub secret_touched: bool,
    pub tool_times: Map<String, Value>,
    pub message_times: Vec<f64>,
    pub last_calls: Vec<String>,
    pub data_instructions: Vec<Value>,
    pub user_entities: Vec<String>,
    pub user_tokens: Vec<String>,
    pub user_identifiers: Vec<String>,
    pub user_text: String,
    pub downloads: Vec<String>,
    pub clean_entities: Vec<String>,
    pub written: Map<String, Value>,
    pub pending: Vec<String>,
    pub clean: Vec<String>,
}

impl Default for SessionState {
    fn default() -> Self {
        SessionState {
            taint: "none".into(),
            taint_source: String::new(),
            secret_touched: false,
            tool_times: Map::new(),
            message_times: vec![],
            last_calls: vec![],
            data_instructions: vec![],
            user_entities: vec![],
            user_tokens: vec![],
            user_identifiers: vec![],
            user_text: String::new(),
            downloads: vec![],
            clean_entities: vec![],
            written: Map::new(),
            pending: vec![],
            clean: vec![],
        }
    }
}

fn keep_last<T>(mut v: Vec<T>, n: usize) -> Vec<T> {
    v.drain(..v.len().saturating_sub(n));
    v
}

impl SessionState {
    pub fn signature(call: &ToolCall) -> String {
        let args = pyjson::dumps_with(&Value::Object(call.args.clone()), pyjson::Style { sort_keys: true, compact: false });
        let digest = Sha256::digest(format!("{}\0{args}", call.tool).as_bytes());
        digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
    }

    pub fn record(&mut self, call: &ToolCall, is_message: bool, window: f64) {
        let now = call.timestamp;
        let recent = |times: Vec<f64>| times.into_iter().filter(|t| now - t <= window).collect::<Vec<_>>();
        let mut times = recent(numbers(self.tool_times.get(&call.tool)));
        times.push(now);
        self.tool_times.insert(call.tool.clone(), json!(keep_last(times, MAX_TIMES)));
        if is_message {
            self.message_times = keep_last(recent(std::mem::take(&mut self.message_times)), MAX_TIMES);
            self.message_times.push(now);
        }
        self.last_calls.push(Self::signature(call));
        self.last_calls = keep_last(std::mem::take(&mut self.last_calls), MAX_CALLS);
    }

    pub fn taint_with(&mut self, level: &str, source: &str) {
        let order = |l: &str| ["none", "untrusted", "injected"].iter().position(|x| *x == l).unwrap_or(0);
        if order(level) > order(&self.taint) {
            self.taint = level.into();
            self.taint_source = source.into();
        }
    }

    pub fn add_instruction(&mut self, strength: &str, source: &str, entities: &BTreeSet<String>, tokens: &BTreeSet<String>,
                           source_ref: Vec<String>, doc_entities: usize) {
        self.data_instructions.push(json!({"strength": strength, "source": source, "entities": entities, "tokens": tokens,
                                           "source_ref": source_ref, "doc_entities": doc_entities}));
        self.data_instructions = keep_last(std::mem::take(&mut self.data_instructions), MAX_CALLS);
    }

    /// Rebuild a saved state, dropping any field that is not the type it should be.
    pub fn restore(raw: &Value) -> SessionState {
        let mut s = SessionState::default();
        let text = |k: &str, to: &mut String| {
            if let Some(v) = raw.get(k).and_then(Value::as_str) {
                *to = v.into();
            }
        };
        let list = |k: &str| -> Vec<String> {
            raw.get(k).and_then(Value::as_array).map_or(vec![], |a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
        };
        text("taint", &mut s.taint);
        text("taint_source", &mut s.taint_source);
        text("user_text", &mut s.user_text);
        if !["none", "untrusted", "injected"].contains(&s.taint.as_str()) {
            s.taint = "none".into();
        }
        s.secret_touched = raw.get("secret_touched").and_then(Value::as_bool).unwrap_or(false);
        if let Some(map) = raw.get("tool_times").and_then(Value::as_object) {
            s.tool_times = map.iter().filter(|(_, v)| is_numbers(v)).map(|(k, v)| (k.clone(), v.clone())).collect();
        }
        if raw.get("message_times").is_some_and(is_numbers) {
            s.message_times = numbers(raw.get("message_times"));
        }
        if let Some(a) = raw.get("data_instructions").and_then(Value::as_array) {
            s.data_instructions = a.iter().filter(|i| {
                i["strength"].is_string() && i["source"].is_string() && i["entities"].is_array() && i["tokens"].is_array()
            }).cloned().collect();
        }
        if let Some(map) = raw.get("written").and_then(Value::as_object) {
            s.written = map.iter().filter(|(_, v)| v.is_string()).map(|(k, v)| (k.clone(), v.clone())).collect();
        }
        s.last_calls = list("last_calls");
        s.user_entities = list("user_entities");
        s.user_tokens = list("user_tokens");
        s.user_identifiers = list("user_identifiers");
        s.clean_entities = list("clean_entities");
        s.downloads = list("downloads");
        s.pending = list("pending");
        s.clean = list("clean");
        s
    }

    /// Fields in the order Python's dataclass writes them.
    pub fn to_value(&self) -> Value {
        json!({
            "taint": self.taint, "taint_source": self.taint_source, "secret_touched": self.secret_touched,
            "tool_times": self.tool_times, "message_times": self.message_times, "last_calls": self.last_calls,
            "data_instructions": self.data_instructions, "user_entities": self.user_entities,
            "user_tokens": self.user_tokens, "user_identifiers": self.user_identifiers, "user_text": self.user_text,
            "downloads": self.downloads, "clean_entities": self.clean_entities, "written": self.written,
            "pending": self.pending, "clean": self.clean,
        })
    }
}

fn is_numbers(v: &Value) -> bool {
    v.as_array().is_some_and(|a| a.iter().all(Value::is_number))
}

fn numbers(v: Option<&Value>) -> Vec<f64> {
    v.and_then(Value::as_array).map_or(vec![], |a| a.iter().filter_map(Value::as_f64).collect())
}

pub struct FileStateStore {
    pub folder: PathBuf,
}

impl FileStateStore {
    pub fn path(&self, session_id: &str) -> PathBuf {
        let safe: String = session_id.chars()
            .map(|c| if c.is_ascii_alphanumeric() || "_.-".contains(c) { c } else { '_' })
            .take(120).collect();
        self.folder.join(format!("{}.json", if safe.is_empty() { "default" } else { &safe }))
    }

    /// Hold this while loading, changing and saving: parallel tool calls run parallel hooks.
    pub fn lock(&self, session_id: &str) -> Option<std::fs::File> {
        let _ = home::ensure_home(&self.folder); // `save` reports it
        home::lock(&self.path(session_id))
    }

    pub fn load(&self, session_id: &str) -> SessionState {
        let path = self.path(session_id);
        if !std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= 32 << 20) {
            return SessionState::default();
        }
        std::fs::read_to_string(path).ok()
            .and_then(|t| serde_json::from_str::<Value>(&pyjson::repair_surrogates(&t)).ok())
            .map_or_else(SessionState::default, |v| SessionState::restore(&v))
    }

    pub fn save(&self, session_id: &str, state: &SessionState) -> std::io::Result<()> {
        home::ensure_home(&self.folder)?;
        let path = self.path(session_id);
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        home::private(&tmp, std::fs::OpenOptions::new().write(true).truncate(true))?
            .write_all(pyjson::dumps(&state.to_value()).as_bytes())?;
        std::fs::rename(tmp, path)
    }
}
