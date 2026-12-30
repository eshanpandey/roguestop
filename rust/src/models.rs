//! Core data types. Port of `models.py`.

use crate::pyjson;
use serde_json::{json, Map, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Low,
    Medium,
    High,
    Critical,
}

impl Severity {
    pub const ALL: [Severity; 5] = [Severity::Info, Severity::Low, Severity::Medium, Severity::High, Severity::Critical];

    pub fn name(self) -> &'static str {
        ["info", "low", "medium", "high", "critical"][self as usize]
    }

    pub fn parse(value: &Value) -> Option<Severity> {
        match value {
            Value::Number(n) => Self::ALL.get(usize::try_from(n.as_i64()?).ok()?).copied(),
            Value::String(s) => Self::ALL.into_iter().find(|v| v.name() == s.trim().to_lowercase()),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Flag,
    Ask,
    Block,
}

impl Decision {
    pub fn name(self) -> &'static str {
        ["allow", "flag", "ask", "block"][self as usize]
    }
}

/// A normalised tool invocation, whatever agent framework produced it.
#[derive(Clone, Debug)]
pub struct ToolCall {
    pub tool: String,
    pub args: Map<String, Value>,
    pub session_id: String,
    pub agent: String,
    pub cwd: Option<String>,
    pub timestamp: f64,
    pub meta: Option<Map<String, Value>>,
}

impl ToolCall {
    pub fn new(tool: &str, args: Value, session_id: &str, agent: &str, cwd: Option<String>) -> ToolCall {
        let args = match shallow(args, 0) {
            Value::Object(map) => map,
            Value::Null => Map::new(),
            other => Map::from_iter([("input".to_string(), other)]),
        };
        let timestamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
        ToolCall {
            tool: tool.into(),
            args,
            session_id: session_id.into(),
            agent: agent.into(),
            cwd: cwd.filter(|c| usable_folder(c)),
            timestamp,
            meta: None,
        }
    }

    /// The argument `key`, if it is text.
    pub fn str_arg(&self, key: &str) -> Option<&str> {
        self.args.get(key).and_then(Value::as_str)
    }

    /// All argument values flattened into one string, for pattern matching.
    pub fn text(&self) -> String {
        self.args.values().map(flatten).collect::<Vec<_>>().join("\n")
    }
}

/// `_flatten`
pub fn flatten(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::Number(n) => pyjson::number(&n.to_string()),
        Value::Array(items) => items.iter().map(flatten).collect::<Vec<_>>().join("\n"),
        Value::Object(map) => map.values().map(flatten).collect::<Vec<_>>().join("\n"),
    }
}

const MAX_DEPTH: usize = 40;

/// `value`, with anything nested absurdly deep replaced by its text.
fn shallow(value: Value, depth: usize) -> Value {
    if !matches!(value, Value::Object(_) | Value::Array(_)) {
        return value;
    }
    if depth >= MAX_DEPTH {
        let mut found = Vec::new();
        leaves(&value, &mut found);
        return Value::String(found.join("\n"));
    }
    match value {
        Value::Object(map) => Value::Object(map.into_iter().map(|(k, v)| (k, shallow(v, depth + 1))).collect()),
        Value::Array(items) => Value::Array(items.into_iter().map(|v| shallow(v, depth + 1)).collect()),
        other => other,
    }
}

fn leaves(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::Object(map) => map.values().for_each(|v| leaves(v, found)),
        Value::Array(items) => items.iter().for_each(|v| leaves(v, found)),
        Value::Null => {}
        other => found.push(flatten(other)),
    }
}

fn usable_folder(cwd: &str) -> bool {
    use std::io::ErrorKind::{NotADirectory, NotFound, PermissionDenied};
    !cwd.is_empty()
        && match std::fs::metadata(cwd) {
            Ok(_) => true,
            Err(e) => matches!(e.kind(), NotFound | NotADirectory | PermissionDenied),
        }
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub rule_id: String,
    pub severity: Severity,
    pub message: String,
    pub owasp: Vec<String>,
    pub atlas: Vec<String>,
    pub evidence: String,
}

impl Finding {
    /// `_f` in detectors.py.
    pub fn new(rule_id: &str, severity: Severity, message: impl Into<String>, owasp: &[&str], atlas: &[&str], evidence: &str) -> Finding {
        Finding {
            rule_id: rule_id.into(),
            severity,
            message: message.into(),
            owasp: owasp.iter().map(|s| s.to_string()).collect(),
            atlas: atlas.iter().map(|s| s.to_string()).collect(),
            evidence: evidence.chars().take(300).collect(),
        }
    }

    pub fn to_value(&self) -> Value {
        json!({"rule_id": self.rule_id, "severity": self.severity.name(), "message": self.message,
               "owasp": self.owasp, "atlas": self.atlas, "evidence": self.evidence})
    }
}

#[derive(Clone, Debug)]
pub struct Verdict {
    pub decision: Decision,
    pub findings: Vec<Finding>,
    /// What RogueStop itself could not do; for the user, not the log.
    pub problems: Vec<String>,
    pub allow_code: Option<String>,
    pub allowed_by_user: bool,
    /// What was copied before the call, see undo/.
    pub undo: Option<Value>,
    pub unattended: bool,
    pub unanswered: bool,
}

impl Verdict {
    pub fn new(decision: Decision, findings: Vec<Finding>) -> Verdict {
        Verdict { decision, findings, problems: vec![], allow_code: None, allowed_by_user: false, undo: None, unattended: false, unanswered: false }
    }

    pub fn max_severity(&self) -> Option<Severity> {
        self.findings.iter().map(|f| f.severity).max()
    }

    /// Most severe first, otherwise in the order found.
    pub fn top(&self) -> Vec<&Finding> {
        let mut top: Vec<&Finding> = self.findings.iter().collect();
        top.sort_by_key(|f| std::cmp::Reverse(f.severity));
        top
    }

    pub fn to_value(&self) -> Value {
        let mut out = json!({
            "decision": self.decision.name(),
            "max_severity": self.max_severity().map(Severity::name),
            "findings": self.findings.iter().map(Finding::to_value).collect::<Vec<_>>(),
        });
        let map = out.as_object_mut().expect("object");
        if self.allowed_by_user {
            map.insert("allowed_by_user".into(), true.into());
        }
        if let Some(undo) = &self.undo {
            map.insert("undo".into(), undo.clone());
        }
        if self.unattended {
            map.insert("unattended".into(), true.into());
        }
        out
    }
}
