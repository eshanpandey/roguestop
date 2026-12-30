//! Tamper-evident audit log. Port of `audit.py`: same records, same hash chain, so one log can be
//! written by either version. `verify`, `tail` and `records` come with the commands port (W10).

use crate::models::{ToolCall, Verdict};
use crate::{home, pyjson, re};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";
const MASK: &str = "***REDACTED***";
const MAX_FIELD: usize = 4000;
const MAX_ARGS: usize = 24_000;
const MAX_TAIL: u64 = 4 << 20;

/// Hide passwords, tokens and keys in `text`.
pub fn mask(text: &str) -> String {
    let secrets = re!(concat!(
        r"((?:AKIA|ASIA)[0-9A-Z]{16}|gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{40,}|glpat-[A-Za-z0-9_-]{20,}",
        r"|sk-(?:ant|proj|svcacct|admin|or)-[A-Za-z0-9_-]{20,}|sk-[A-Za-z0-9]{32,}|(?:sk|rk)_live_[A-Za-z0-9]{16,}|whsec_[A-Za-z0-9+/]{24,}",
        r"|xox[abeoprs]-[A-Za-z0-9-]{10,}|xapp-[A-Za-z0-9-]{20,}|npm_[A-Za-z0-9]{36}|pypi-[A-Za-z0-9_-]{50,}|hf_[A-Za-z0-9]{30,}",
        r"|AIza[A-Za-z0-9_-]{35}|SG\.[A-Za-z0-9_-]{16,}\.[A-Za-z0-9_-]{16,}|dop_v1_[a-f0-9]{64}",
        r"|-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|\z))"
    ));
    let jwt = re!(r"\beyJ[A-Za-z0-9_-]{8,4000}\.[A-Za-z0-9_-]{2,}\.[A-Za-z0-9_-]*");
    let assigned = re!(concat!(
        r#"(?i)(\b[a-z0-9_-]{0,40}(?:pass(?:word|wd|phrase)?|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|credentials?)(?:[_-]key)?["']?\s{0,3}[=:]\s{0,3}["']?"#,
        r#"|--[a-z-]{0,30}(?:pass(?:word|wd|phrase)?|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|credentials?)\s{1,3}["']?)(?![$<{*\s])([^\s"'&;|,)}]{4,})"#
    ));
    let auth = re!(r"(?i)\b((?:bearer|basic|authorization:\s*token)\s+)(?!\$)[A-Za-z0-9._~+/=-]{8,}");
    let url_login = re!(r"(?i)(\b[a-z][a-z0-9+.-]{1,20}://[^\s:/@]{0,100}:)(?!\$)[^\s@/]{1,200}(?=@)");
    let curl_login = re!(r#"(\bcurl\b[^\n|;]{0,300}?\s(?:-u|--user)[\s=]?\s?["']?[^\s:"'$]{1,100}:)(?!\$)[^\s"']{1,200}"#);
    let after = |m: &re::Captures<'_, str>| format!("{}{MASK}", &m[1]);
    let text = secrets.replace_all(text, |m: &re::Captures<'_, str>| format!("{}{MASK}", m[0].chars().take(6).collect::<String>()));
    let text = jwt.replace_all(&text, MASK);
    let text = auth.replace_all(&text, after);
    let text = url_login.replace_all(&text, after);
    let text = curl_login.replace_all(&text, after);
    assigned
        .replace_all(&text, |m: &re::Captures<'_, str>| if m[2].contains(MASK) { m[0].to_string() } else { after(m) })
        .into_owned()
}

fn head(s: &str, chars: usize) -> (&str, bool) {
    match s.char_indices().nth(chars) {
        Some((i, _)) => (&s[..i], true),
        None => (s, false),
    }
}

pub fn redact(value: &Value) -> Value {
    let secret_field = re!(concat!(
        r"(?i)(?:^|[_-])(?:pass(?:word|wd|phrase)?|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|credentials?)(?=\n?\z)",
        r"|^(?:authorization|x-api-key|apikey|accesstoken|clientsecret)(?=\n?\z)"
    ));
    match value {
        Value::String(s) => {
            // Mask before cutting, so that a secret on the edge of the cut is not left half readable.
            let (start, cut) = head(s, MAX_FIELD * 4);
            let masked = mask(start);
            let (short, long) = head(&masked, MAX_FIELD);
            Value::String(if cut || long { format!("{short}...[truncated]") } else { masked.clone() })
        }
        Value::Object(map) => Value::Object(map.iter().map(|(k, v)| {
            let hidden = v.as_str().is_some_and(|s| !s.is_empty()) && re::is_match(secret_field, k);
            (k.clone(), if hidden { MASK.into() } else { redact(v) })
        }).collect()),
        Value::Array(items) => Value::Array(items.iter().map(redact).collect()),
        other => other.clone(),
    }
}

/// Keep one huge call (a spreadsheet, a bulk insert) from filling the log.
fn shorten(args: Value) -> Value {
    let text = pyjson::dumps(&args);
    if text.len() <= MAX_ARGS {
        return args;
    }
    json!({"preview": format!("{}...[truncated]", &text[..MAX_FIELD]), "original_size": text.len()})
}

pub fn record_hash(prev: &str, body: &Map<String, Value>) -> String {
    let canonical = pyjson::dumps_with(&Value::Object(body.clone()), pyjson::Style { sort_keys: true, compact: true });
    Sha256::digest(format!("{prev}{canonical}").as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// `time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(seconds))`
pub fn utc(seconds: f64) -> String {
    let s = seconds.floor() as i64;
    let (days, rest) = (s.div_euclid(86_400), s.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest / 60 % 60, rest % 60)
}

pub struct AuditLog {
    pub path: PathBuf,
}

impl Default for AuditLog {
    fn default() -> Self {
        AuditLog { path: home::home().join("audit.jsonl") }
    }
}

impl AuditLog {
    /// (hash of the last readable record, does the file end in a finished line).
    fn tail(&self) -> std::io::Result<(String, bool)> {
        let Ok(meta) = std::fs::metadata(&self.path) else { return Ok((GENESIS.into(), true)) };
        if meta.len() == 0 {
            return Ok((GENESIS.into(), true));
        }
        let mut file = std::fs::File::open(&self.path)?;
        let mut pos = meta.len();
        let mut held: Vec<u8> = vec![];
        let mut ended = None;
        while pos > 0 && meta.len() - pos < MAX_TAIL {
            let step = pos.min(64 * 1024);
            pos -= step;
            file.seek(SeekFrom::Start(pos))?;
            let mut chunk = vec![0; step as usize];
            file.read_exact(&mut chunk)?;
            ended.get_or_insert(chunk.ends_with(b"\n"));
            chunk.extend_from_slice(&held);
            let mut lines: Vec<&[u8]> = chunk.split(|b| *b == b'\n').collect();
            held = if pos > 0 { lines.remove(0).to_vec() } else { vec![] };
            for line in lines.iter().rev() {
                if line.trim_ascii_start().starts_with(b"{") {
                    if let Some(hash) = serde_json::from_slice::<Value>(line).ok().and_then(|r| r["hash"].as_str().map(String::from)) {
                        return Ok((hash, ended.unwrap_or(true)));
                    }
                }
            }
        }
        Ok((GENESIS.into(), ended.unwrap_or(true)))
    }

    pub fn append(&self, event: &str, call: &ToolCall, verdict: &Verdict) -> std::io::Result<()> {
        let mut body = Map::from_iter([
            ("ts".into(), Value::from(utc(call.timestamp))),
            ("event".into(), event.into()),
            ("session".into(), call.session_id.clone().into()),
            ("agent".into(), call.agent.clone().into()),
            ("tool".into(), call.tool.clone().into()),
            ("args".into(), shorten(redact(&Value::Object(call.args.clone())))),
        ]);
        if let Value::Object(rest) = redact(&verdict.to_value()) {
            body.extend(rest);
        }
        if let Some(parent) = self.path.parent() {
            home::ensure_home(parent)?;
        }
        let _lock = home::lock(&self.path);
        let (prev, ended) = self.tail()?;
        let hash = record_hash(&prev, &body);
        body.insert("prev".into(), prev.into());
        body.insert("hash".into(), hash.into());
        let line = format!("{}{}\n", if ended { "" } else { "\n" }, pyjson::dumps(&Value::Object(body)));
        home::private(&self.path, std::fs::OpenOptions::new().append(true))?.write_all(line.as_bytes())
    }
}
