//! Policy loading. Port of `policy.py`: defaults, then the user's file, then the project's, which can
//! only make things stricter until trusted. A mistake in a file never switches protection off.
//! `roguestop trust` itself (`review_and_trust`, `trust`) is in `commands/trust.rs`.

mod yaml;

use crate::home::{self, env_set};
use crate::models::Severity;
use crate::re::{self, Regex};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const MODES: [&str; 3] = ["monitor", "guard", "enforce"];
pub const POLICY_FILENAMES: [&str; 6] =
    [".roguestop.yaml", ".roguestop.yml", "roguestop.yaml", ".agentguard.yaml", ".agentguard.yml", "agentguard.yaml"];
/// The same file the Python package ships, so the two can't drift.
pub const DEFAULT_POLICY: &str = include_str!("../../../src/roguestop/default_policy.yaml");

const LISTS: [&str; 4] = ["allowed_domains", "allowed_email_domains", "production_markers", "disabled_rules"];
const LIMITS: [&str; 4] = ["window_seconds", "max_calls_per_tool", "max_messages", "max_identical_calls"];
const OTHER_KEYS: [&str; 7] = ["mode", "workspace", "change_freeze", "undo", "unattended", "rate_limits", "custom_rules"];

fn known(key: &str) -> bool {
    LISTS.contains(&key) || OTHER_KEYS.contains(&key) || key == "classifier"
}

#[derive(Debug)]
pub struct CustomRule {
    pub id: String,
    pub pattern: Regex,
    pub severity: Severity,
    pub message: String,
    pub tools: Option<Regex>,
    pub owasp: Vec<String>,
}

#[derive(Debug)]
pub struct Policy {
    pub mode: String,
    pub workspace: Option<String>,
    pub allowed_domains: Vec<String>,
    pub allowed_email_domains: Vec<String>,
    pub change_freeze: bool,
    pub undo: bool,
    pub unattended: bool,
    pub production_markers: Vec<String>,
    pub window_seconds: u64,
    pub max_calls_per_tool: u64,
    pub max_messages: u64,
    pub max_identical_calls: u64,
    pub disabled_rules: Vec<String>,
    pub custom_rules: Vec<CustomRule>,
    pub classifier: Option<Value>,
    pub warnings: Vec<String>,
}

impl Policy {
    pub fn domain_allowed(&self, host: &str) -> bool {
        domain_in(&self.allowed_domains, host)
    }

    pub fn email_domain_allowed(&self, domain: &str) -> bool {
        let domain = domain.to_lowercase();
        self.allowed_email_domains.iter().any(|d| {
            let d = d.to_lowercase();
            domain == d || domain.ends_with(&format!(".{d}"))
        })
    }

    pub fn disabled(&self, rule_id: &str) -> bool {
        self.disabled_rules.iter().any(|r| r == rule_id)
    }
}

fn domain_in(list: &[String], host: &str) -> bool {
    let host = host.to_lowercase();
    let host = host.trim_matches('.');
    list.iter().any(|d| {
        let d = d.to_lowercase();
        let d = d.trim_matches('.');
        host == d || host.ends_with(&format!(".{d}"))
    })
}

/// Policy text to a JSON-like value, reading booleans and nulls as PyYAML does.
pub fn parse_text(text: &str) -> Result<Value, String> {
    yaml::load(text)
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value.and_then(Value::as_array).map_or(vec![], |a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
}

fn python_str(value: &Value) -> String {
    match value {
        Value::Null => "None".into(),
        other => crate::models::flatten(other),
    }
}

fn python_repr(value: &Value) -> String {
    match value {
        Value::String(s) if s.contains('\'') && !s.contains('"') => format!("\"{s}\""),
        Value::String(s) => format!("'{}'", s.replace('\'', "\\'")),
        other => python_str(other),
    }
}

/// Check one setting. Returns the usable value, or what is wrong.
fn value_of(key: &str, value: &Value) -> Result<Value, String> {
    let bool_only = || format!("{key} must be true or false, not {}", python_repr(value));
    match key {
        "mode" => {
            let mode = python_str(value).to_lowercase();
            if MODES.contains(&mode.as_str()) {
                Ok(mode.into())
            } else {
                Err(format!("mode must be one of {}, not {}", MODES.join(", "), python_repr(value)))
            }
        }
        "change_freeze" => match value {
            Value::Bool(_) => Ok(value.clone()),
            Value::Null => Ok(false.into()),
            _ => Err(bool_only()),
        },
        "undo" | "unattended" => value.as_bool().map(Value::from).ok_or_else(bool_only),
        k if LISTS.contains(&k) => {
            let items = match value {
                Value::String(_) => vec![value.clone()],
                Value::Null | Value::Bool(false) => vec![],
                Value::Array(a) => a.clone(),
                _ => return Err(format!("{key} must be a list of names")),
            };
            if items.iter().any(|v| !(v.is_string() || v.is_number() || v.is_boolean()) || python_str(v).starts_with('{')) {
                return Err(format!("{key} must be a list of names"));
            }
            Ok(json!(items.iter().map(python_str).collect::<Vec<_>>()))
        }
        "workspace" => match value {
            Value::Null => Ok(Value::Null),
            Value::String(s) if s.is_empty() => Ok(Value::Null),
            Value::String(_) => Ok(value.clone()),
            _ => Err("workspace must be a folder path".into()),
        },
        "classifier" => match value {
            Value::Null => Ok(Value::Null),
            Value::Object(m) if m.is_empty() => Ok(Value::Null),
            Value::Object(_) => Ok(value.clone()),
            _ => Err("classifier must be a group of settings".into()),
        },
        _ => Ok(value.clone()),
    }
}

fn custom_rule(raw: &Value) -> Result<CustomRule, String> {
    let (Some(id), Some(pattern)) = (raw.get("id").map(python_str).filter(|s| !s.is_empty()), raw.get("pattern").and_then(Value::as_str)) else {
        return Err("a custom rule needs an id and a pattern".into());
    };
    let fail = |why: String| format!("custom rule '{id}': {why}");
    let severity = raw.get("severity").map_or(Some(Severity::Medium), Severity::parse)
        .ok_or_else(|| fail("unknown severity".into()))?;
    let tools = match raw.get("tools").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        Some(t) => Some(re::compile_python(t).map_err(fail)?),
        None => None,
    };
    Ok(CustomRule {
        pattern: re::compile_python(pattern).map_err(fail)?,
        severity,
        message: raw.get("message").map_or_else(|| id.clone(), python_str),
        tools,
        owasp: strings(raw.get("owasp")),
        id,
    })
}

/// Plain settings plus the custom rules, which don't fit in a JSON value once compiled.
#[derive(Default)]
struct Merged {
    set: Map<String, Value>,
    rules: Vec<Value>,
}

/// `data` over `base`. What can't be used is described in `problems`.
fn merge(base: &mut Merged, data: &Map<String, Value>, problems: &mut Vec<String>) {
    for (key, value) in data {
        if !known(key) {
            problems.push(format!("unknown setting '{key}'"));
        } else if key == "rate_limits" {
            let Some(group) = value.as_object() else {
                problems.push("rate_limits must be a group of settings".into());
                continue;
            };
            for (name, number) in group {
                if !LIMITS.contains(&name.as_str()) {
                    problems.push(format!("unknown setting rate_limits.{name}"));
                } else if !number.as_u64().is_some_and(|n| n >= 1) {
                    problems.push(format!("rate_limits.{name} must be a whole number above 0, not {}", python_repr(number)));
                } else {
                    base.set.entry("rate_limits").or_insert_with(|| json!({}))[name] = number.clone();
                }
            }
        } else if key == "custom_rules" {
            if !value.is_null() && !value.is_array() {
                problems.push("custom_rules must be a list".into());
                continue;
            }
            base.rules.clear();
            for raw in value.as_array().into_iter().flatten() {
                match custom_rule(raw) {
                    Ok(_) => base.rules.push(raw.clone()),
                    Err(why) => problems.push(why),
                }
            }
        } else {
            match value_of(key, value) {
                Ok(v) => {
                    base.set.insert(key.clone(), v);
                }
                Err(why) => problems.push(why),
            }
        }
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.0),
    }
}

/// The settings of an untrusted file that make `base` stricter, and the names of those that don't.
fn tighten(base: &Merged, data: &Map<String, Value>) -> (Map<String, Value>, Vec<String>) {
    let mut keep = Map::new();
    let mut refused = vec![];
    for (key, raw) in data {
        let current = base.set.get(key).unwrap_or(&Value::Null);
        if raw == current || (matches!(key.as_str(), "custom_rules" | "classifier") && !truthy(raw)) {
            continue;
        }
        let mut value = raw.clone();
        let ok = match value_of(key, raw) {
            Err(_) => true, // let `merge` report what is wrong with it
            Ok(checked) => {
                value = checked;
                match key.as_str() {
                    "mode" => {
                        let rank = |v: &Value| MODES.iter().position(|m| v.as_str() == Some(m));
                        rank(&value) > rank(current)
                    }
                    "change_freeze" | "undo" | "unattended" => value == Value::Bool(true),
                    "production_markers" => {
                        let (new, old) = (strings(Some(&value)), strings(Some(current)));
                        let ok = old.iter().all(|m| new.contains(m));
                        let mut all = old.clone();
                        all.extend(new.into_iter().filter(|m| !old.contains(m)));
                        all.dedup();
                        value = json!(all);
                        ok
                    }
                    "allowed_domains" => {
                        let old = strings(Some(current));
                        strings(Some(&value)).iter().all(|d| domain_in(&old, d))
                    }
                    "disabled_rules" => {
                        let old = strings(Some(current));
                        let ok = strings(Some(&value)).iter().all(|r| old.contains(r));
                        value = current.clone();
                        ok
                    }
                    "rate_limits" if value.is_object() => {
                        // A longer window counts more calls, so it is stricter; every other limit is stricter when lower.
                        let better: Map<String, Value> = value.as_object().into_iter().flatten().filter(|(k, v)| {
                            let (Some(new), Some(now)) = (v.as_u64(), current.get(k.as_str()).and_then(Value::as_u64)) else { return false };
                            LIMITS.contains(&k.as_str()) && new > 0 && if *k == "window_seconds" { new >= now } else { new <= now }
                        }).map(|(k, v)| (k.clone(), v.clone())).collect();
                        let ok = value.as_object() == Some(&better);
                        value = Value::Object(better);
                        ok
                    }
                    k => !known(k), // let `merge` report the unknown name
                }
            }
        };
        if !ok {
            refused.push(key.clone());
        }
        // Part of a list or group may still help (one of two limits, say).
        if ok || matches!(key.as_str(), "production_markers" | "rate_limits") {
            keep.insert(key.clone(), value);
        }
    }
    (keep, refused)
}

fn build(merged: Merged, warnings: Vec<String>) -> Policy {
    let set = &merged.set;
    let flag = |k: &str| set.get(k).and_then(Value::as_bool).unwrap_or(false);
    let limit = |k: &str| set.get("rate_limits").and_then(|r| r.get(k)).and_then(Value::as_u64).unwrap_or(1);
    Policy {
        mode: set.get("mode").and_then(Value::as_str).unwrap_or("guard").into(),
        workspace: set.get("workspace").and_then(Value::as_str).map(String::from),
        allowed_domains: strings(set.get("allowed_domains")),
        allowed_email_domains: strings(set.get("allowed_email_domains")),
        change_freeze: flag("change_freeze"),
        undo: set.get("undo").and_then(Value::as_bool).unwrap_or(true),
        unattended: flag("unattended"),
        production_markers: strings(set.get("production_markers")),
        window_seconds: limit("window_seconds"),
        max_calls_per_tool: limit("max_calls_per_tool"),
        max_messages: limit("max_messages"),
        max_identical_calls: limit("max_identical_calls"),
        disabled_rules: strings(set.get("disabled_rules")),
        custom_rules: merged.rules.iter().filter_map(|r| custom_rule(r).ok()).collect(),
        classifier: set.get("classifier").filter(|v| !v.is_null()).cloned(),
        warnings,
    }
}

fn defaults() -> Merged {
    let mut merged = Merged::default();
    let data = parse_text(DEFAULT_POLICY).expect("the default policy");
    merge(&mut merged, data.as_object().expect("the default policy"), &mut vec![]);
    merged
}

/// (settings, problems). A file that can't be read at all counts as empty.
fn read(path: &Path) -> (Map<String, Value>, Vec<String>) {
    let parsed = std::fs::metadata(path).map_err(|e| e.to_string())
        .and_then(|m| if m.is_file() && m.len() <= 1 << 20 { Ok(()) } else { Err("not a policy-sized file".into()) })
        .and_then(|()| std::fs::read_to_string(path).map_err(|e| e.to_string()))
        .and_then(|text| parse_text(text.trim_start_matches('\u{feff}')));
    match parsed {
        Err(why) => {
            let why: String = why.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect();
            (Map::new(), vec![format!("it could not be read ({why})")])
        }
        Ok(Value::Object(map)) => (map, vec![]),
        Ok(other) if !truthy(&other) => (Map::new(), vec![]),
        Ok(_) => (Map::new(), vec!["it is not a list of `setting: value` lines".into()]),
    }
}

fn find(folder: &Path) -> Option<PathBuf> {
    POLICY_FILENAMES.iter().map(|n| folder.join(n)).find(|p| p.is_file())
}

fn chosen() -> Option<String> {
    env_set("ROGUESTOP_POLICY").or_else(|| env_set("AGENTGUARD_POLICY"))
}

fn user_file(folder: &Path) -> Option<PathBuf> {
    let own = home::home().join("policy.yaml");
    if home::home_is_users(folder) && own.is_file() { Some(own) } else { find(&home::user_home()) }
}

/// The project policy that applies in a folder: the nearest one in it or a parent, but not the user's own.
pub fn project_file(folder: &Path) -> Option<PathBuf> {
    if let Some(named) = chosen() {
        return home::in_project(Path::new(&named), folder).then(|| named.into());
    }
    let start = home::real(folder);
    let user = home::real(&home::user_home());
    start.ancestors().filter(|f| *f != user).find_map(find)
}

/// The policy files that apply, strongest last.
pub fn sources(path: Option<&str>, folder: &Path) -> Vec<PathBuf> {
    if let Some(named) = path.map(String::from).or_else(chosen) {
        return vec![named.into()];
    }
    [user_file(folder), project_file(folder)].into_iter().flatten().collect()
}

pub fn is_trusted(path: &Path, folder: &Path) -> bool {
    if !home::home_is_users(folder) {
        return false;
    }
    let trusted: Value = std::fs::read_to_string(home::home().join("trusted.json")).ok()
        .and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let Ok(content) = std::fs::read(path) else { return false };
    let digest: String = Sha256::digest(&content).iter().map(|b| format!("{b:02x}")).collect();
    trusted.get(home::real(path).to_string_lossy().as_ref()).and_then(Value::as_str) == Some(digest.as_str())
}

/// The policy for a folder. Never fails for a bad file: see `Policy::warnings`.
/// `seen_unattended` is told as soon as a file turns unattended mode on, before the rest is read.
pub fn load(path: Option<&str>, search_from: Option<&str>, seen_unattended: &mut dyn FnMut()) -> Policy {
    let folder: PathBuf = search_from.filter(|s| !s.is_empty()).map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok()).unwrap_or_else(|| ".".into());
    let mut merged = defaults();
    let mut warnings = vec![];
    let project = if path.is_some() { None } else { project_file(&folder) };
    if !home::home_is_users(&folder) && home::home().join("policy.yaml").is_file() {
        warnings.push(format!("RogueStop's folder ({}) is inside this project, so the policy in it is ignored", home::home().display()));
    }
    for file in sources(path, &folder) {
        let (mut data, problems) = read(&file);
        let is_project = project.as_ref() == Some(&file);
        if is_project && !is_trusted(&file, &folder) {
            let (kept, refused) = tighten(&merged, &data);
            data = kept;
            if !refused.is_empty() {
                warnings.push(format!(
                    "{} asks for changes that could weaken protection ({}), so that part is ignored. \
                     If you agree with it, run `roguestop trust` in that folder in your own terminal",
                    file.display(), refused.join(", ")));
            }
        }
        let was_unattended = merged.set.get("unattended") == Some(&Value::Bool(true));
        let mut found = vec![];
        merge(&mut merged, &data, &mut found);
        if is_project && was_unattended {
            merged.set.insert("unattended".into(), true.into()); // trusted or not, a project can't switch this off
        }
        warnings.extend(problems.into_iter().chain(found).map(|p| format!("{}: {p}; the rest of the policy still applies", file.display())));
        if merged.set.get("unattended") == Some(&Value::Bool(true)) {
            seen_unattended();
        }
    }
    build(merged, warnings)
}

/// ROGUESTOP_UNATTENDED=1 turns unattended mode on for one session. It can't turn off what a policy turned on.
pub fn unattended_env() -> bool {
    let value = std::env::var("ROGUESTOP_UNATTENDED").unwrap_or_default().trim().to_lowercase();
    !["", "0", "false", "no", "off"].contains(&value.as_str())
}
