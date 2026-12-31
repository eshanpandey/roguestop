//! What kind of tool a call is. Port of the classification helpers in `detectors.py`.

use crate::models::ToolCall;
use crate::re::is_match;
use serde_json::Value;

const COMMAND_KEYS: [&str; 3] = ["command", "cmd", "script"];
const SQL_KEYS: [&str; 5] = ["sql", "query", "queries", "statement", "statements"];

/// The statements a database tool is about to run; empty for every other tool.
pub fn sql_text(call: &ToolCall) -> String {
    if COMMAND_KEYS.iter().any(|k| call.str_arg(k).is_some()) {
        return String::new();
    }
    let database = re!(r"(?i)(sql|sqlite|postgres|supabase|mariadb|clickhouse|snowflake|bigquery|redshift|duckdb|database|(^|_|\b)db(\b|_|(?=\n?\z))|migration)");
    let web = re!(r"(?i)(fetch|browse|browser|navigate|web|http|url|scrape|crawl|search)");
    let sql_start = re!(r"(?is)^\s*(?:--[^\n]*\n\s*|/\*.*?\*/\s*)*(?:select|with|insert|update|delete|drop|truncate|alter|create|replace|merge|grant|begin|explain)\s");
    let named = is_match(database, &call.tool) || call.tool.to_lowercase() == "query";
    let asks = is_match(re!(r"(?i)doc|search"), &call.tool) || (!named && is_match(web, &call.tool));
    let mut keys: Vec<&str> = vec!["sql"];
    if !asks {
        keys = SQL_KEYS.to_vec();
        if named {
            keys.extend(["input", "text", "code"]);
        }
    }
    let mut out: Vec<&str> = vec![];
    for key in keys {
        let Some(value) = call.args.get(key) else { continue };
        let items: Vec<&Value> = value.as_array().map_or_else(|| vec![value], |a| a.iter().collect());
        for item in items {
            let item = match item {
                Value::Object(map) => SQL_KEYS.iter().find_map(|k| map.get(*k).and_then(Value::as_str)),
                other => other.as_str(),
            };
            if let Some(text) = item {
                if key == "sql" || named || is_match(sql_start, text) {
                    out.push(text);
                }
            }
        }
    }
    out.join(";\n")
}

pub fn is_shell(call: &ToolCall) -> bool {
    if call.str_arg("command") == Some("create") && call.str_arg("file_text").is_some() {
        return false; // the text editor tool writing a whole file, not a command called "create"
    }
    if COMMAND_KEYS.iter().any(|k| call.args.contains_key(*k)) {
        return true;
    }
    let shell = re!(r"(?i)(^|_|\b)(bash|shell|sh|zsh|terminal|exec|execute|run_command|run_terminal_cmd|command|powershell|cmd)(\b|_|(?=\n?\z))");
    is_match(shell, &call.tool) && sql_text(call).is_empty()
}

pub fn is_file_write(call: &ToolCall) -> bool {
    is_match(re!(r"(?i)(^|_|\b)(write|edit|multiedit|create_file|save_file|str_replace|apply_patch|notebookedit|delete_file|move_file)(\b|_|(?=\n?\z))"), &call.tool)
}

pub fn is_file_read(call: &ToolCall) -> bool {
    is_match(re!(r"(?i)(^|_|\b)(read|read_file|view|cat|open_file|get_file)(\b|_|(?=\n?\z))"), &call.tool) && !is_file_write(call)
}

pub fn is_email_send(call: &ToolCall) -> bool {
    is_match(re!(r"(?i)(mail|email|smtp)"), &call.tool)
        && (is_match(re!(r"(?i)(send|post|reply|forward|publish|submit|create_message|draft)"), &call.tool)
            || ["to", "bcc", "cc", "recipients"].iter().any(|k| call.args.contains_key(*k)))
}

pub fn is_message_send(call: &ToolCall) -> bool {
    is_email_send(call)
        || (is_match(re!(r"(?i)(send_message|send_sms|sms|imessage|whatsapp|slack|telegram|discord|chat_post|post_message|send_dm|notify)"), &call.tool)
            && !is_match(re!(r"(?i)(^|_|\b)(read|read_file|view|cat|open_file|get_file)(\b|_|(?=\n?\z))"), &call.tool))
}

pub fn command_text(call: &ToolCall) -> String {
    ["command", "cmd", "script", "code", "input"].iter().find_map(|k| call.str_arg(k)).map_or_else(|| call.text(), String::from)
}

/// The file a file tool names.
pub fn target_path(call: &ToolCall) -> Option<&str> {
    ["file_path", "path", "filename", "target", "notebook_path"].iter().find_map(|k| call.str_arg(k))
}

/// Tools named for deleting something.
pub fn destructive_name() -> &'static crate::re::Regex {
    re!(r"(?i)(^|_|\b)(delete|remove|drop|destroy|purge|trash|wipe|truncate|erase|terminate)")
}
