//! Does this tool call delete something that matters? Port of `big_deletes.py`.
//!
//! For MCP and other tools that are not a shell, a file write or SQL, all there is to go on is the tool's
//! name, its annotations and its arguments. A whole database, repository, bucket or account, or many records
//! at once, is worth a question. One comment, label or row is not.

use crate::models::ToolCall;
use crate::re::is_match;
use serde_json::{Map, Value};

const MANY_IDS: usize = 10;
/// Claude Code's own tools for its own to-do lists and schedules.
const AGENTS_OWN: [&str; 4] = ["delete", "teamdelete", "crondelete", "taskdelete"];
const VERBS: [&str; 13] = ["delete", "remove", "drop", "destroy", "purge", "wipe", "truncate", "erase", "terminate", "nuke", "teardown",
                           "deprovision", "decommission"];
const ALWAYS_BULK: [&str; 4] = ["purge", "wipe", "truncate", "nuke"];
/// A tool that starts this way looks at deletions, stops them or undoes them.
const NOT_DOING: [&str; 26] = ["list", "get", "search", "find", "describe", "show", "read", "check", "count", "preview", "view", "explain",
                               "estimate", "validate", "cancel", "restore", "undo", "undelete", "recover", "prevent", "protect", "enable",
                               "disable", "can", "is", "has"];
const PREPOSITIONS: [&str; 9] = ["from", "in", "of", "for", "on", "by", "with", "at", "to"];
const TRAILING: [&str; 9] = ["id", "ids", "permanently", "forever", "tool", "action", "v1", "v2", "request"];
const BIG: &[&str] = &["database", "db", "schema", "table", "column", "collection", "repository", "repo", "bucket", "project", "cluster",
    "namespace", "volume", "organization", "organisation", "org", "account", "workspace", "tenant", "server", "instance",
    "vm", "droplet", "environment", "index", "dataset", "keyspace", "warehouse", "stack", "app", "application", "service",
    "site", "domain", "zone", "disk", "drive", "backup", "snapshot", "user", "team", "guild", "channel", "vault",
    "queue", "topic", "resourcegroup", "machine"];
/// Deleting every one of these loses little that can't be put back.
const SMALL: &[&str] = &["label", "tag", "reaction", "comment", "cache", "filter", "assignee", "reviewer", "watcher", "star", "cookie",
    "selection", "highlight", "annotation", "draft", "notification", "alias", "log", "lock", "session"];
/// Plural of one of these, with no particular one picked out, means "whatever matches".
const DATA: &[&str] = &["record", "row", "document", "item", "entry", "message", "email", "event", "contact", "customer", "order",
    "file", "object", "point", "vector", "node", "page", "issue", "task", "data"];
const BULK_WORDS: [&str; 8] = ["all", "many", "bulk", "batch", "every", "multiple", "mass", "where"];
const GENERIC: [&str; 6] = ["", "resource", "entity", "thing", "object", "item"];
const TYPE_KEYS: [&str; 9] = ["type", "kind", "resource_type", "resourceType", "resource", "entity", "entity_type", "object_type", "target_type"];
const FILTER_KEYS: [&str; 9] = ["filter", "filters", "where", "query", "condition", "criteria", "selector", "match", "prefix"];
const EVERYTHING: [&str; 9] = ["", "*", "%", "{}", "[]", "1=1", "true", "all", "/"];

fn words(name: &str) -> Vec<String> {
    let name = re!(r"([a-z0-9])([A-Z])").replace_all(name, "$1 $2");
    let name = re!(r"([A-Z]+)([A-Z][a-z])").replace_all(&name, "$1 $2").to_lowercase();
    name.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect()
}

fn has(list: &[&str], word: &str) -> bool {
    list.contains(&word)
}

/// The singular, for the words this module knows.
fn one(word: &str) -> String {
    for (plural, single) in [("ies", "y"), ("ses", "s"), ("xes", "x"), ("s", "")] {
        if let Some(stem) = word.strip_suffix(plural) {
            let guess = format!("{stem}{single}");
            if has(BIG, &guess) || has(SMALL, &guess) || has(DATA, &guess) || guess == "branch" || guess == "resource" {
                return guess;
            }
        }
    }
    match word {
        "indices" => "index".into(),
        "branches" => "branch".into(),
        _ => word.into(),
    }
}

/// What the verb applies to (`delete_label_from_repository` is about a label), and whether it followed the verb.
fn object(words: &[String], verb_at: usize) -> (Vec<String>, bool) {
    let after = &words[verb_at + 1..];
    let after = &after[..after.iter().position(|w| has(&PREPOSITIONS, w)).unwrap_or(after.len())];
    // `bucket_delete`, or `kubectl_delete` with the kind in the arguments
    let mut what = if after.is_empty() { words[..verb_at].to_vec() } else { after.to_vec() };
    while what.last().is_some_and(|w| has(&TRAILING, w)) {
        what.pop();
    }
    if let [.., resource, group] = what.as_slice() {
        if resource == "resource" && (group == "group" || group == "groups") {
            what.truncate(what.len() - 2);
            what.push("resourcegroup".into());
        }
    }
    (what, !after.is_empty())
}

/// The first of these arguments that is text.
fn text_of<'a>(args: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| args.get(*k).and_then(Value::as_str))
}

fn is_true(value: &Value) -> bool {
    *value == Value::Bool(true) || value.as_str().is_some_and(|s| s.to_lowercase() == "true")
}

/// What the call would delete, if that is worth asking about.
pub fn big_delete(call: &ToolCall) -> Option<String> {
    let name = call.tool.rsplit("__").next().unwrap_or("");
    if has(&AGENTS_OWN, &call.tool.to_lowercase()) {
        return None;
    }
    let hint = |key: &str| {
        let meta = call.meta.as_ref()?;
        meta.get("annotations").and_then(Value::as_object).filter(|a| !a.is_empty()).unwrap_or(meta).get(key)?.as_bool()
    };
    if hint("readOnlyHint") == Some(true) || hint("destructiveHint") == Some(false) {
        return None;
    }
    let args = &call.args;
    if ["dry_run", "dryRun", "dryrun", "preview"].iter().any(|k| args.get(*k).is_some_and(is_true)) {
        return None;
    }

    let verb = |words: &[String]| words.iter().position(|w| has(&VERBS, w));
    let mut words_ = words(name);
    if verb(&words_).is_none() {
        let action = words(&text_of(args, &["action", "operation", "op", "method"]).unwrap_or("").to_lowercase());
        if !action.first().is_some_and(|w| has(&VERBS, w)) {
            let resets = words_.iter().any(|w| w == "reset")
                && words_.iter().any(|w| ["database", "db", "project", "branch", "environment"].contains(&one(w).as_str()));
            return resets.then(|| "a whole database, project or branch".into());
        }
        words_ = action; // `manage_resource(action=delete)`: the tool's own name says nothing
    }
    let words_ = words_;
    let verb_at = verb(&words_)?;
    if words_[..verb_at].iter().any(|w| has(&NOT_DOING, w)) {
        return None;
    }

    let (what, after_verb) = object(&words_, verb_at);
    let head = what.last().map(|w| one(w)).unwrap_or_default();
    let plural = what.last().is_some_and(|w| *w != head);
    let bulk = words_.iter().any(|w| has(&BULK_WORDS, w)) || has(&ALWAYS_BULK, &words_[verb_at]);

    // A generic tool says what it deletes in its arguments.
    let typed = TYPE_KEYS.iter().filter_map(|k| args.get(*k)?.as_str()).filter(|t| t.chars().count() < 60)
        .find_map(|t| words(t).iter().rev().map(|w| one(w)).find(|w| has(BIG, w)));
    if let Some(typed) = typed.filter(|_| has(&GENERIC, &head) || (!after_verb && !has(BIG, &head))) {
        return Some(format!("a whole {typed}"));
    }
    if has(SMALL, &head) {
        return None;
    }
    if head == "branch" {
        let branch = text_of(args, &["branch", "branch_name", "branchName", "ref", "name"]).unwrap_or("");
        let main = is_match(re!(r"(?i)^(?:refs/heads/)?(main|master|prod|production|release)\n?\z"), branch);
        return main.then(|| format!("the {branch} branch"));
    }
    if has(BIG, &head) {
        return Some(if plural || bulk { format!("several {head}s") } else { format!("a whole {head}") });
    }

    let noun = if head.is_empty() || has(&BULK_WORDS, &head) { "record" } else { &head };
    for (key, value) in args {
        if let Some(n) = value.as_array().map(Vec::len).filter(|n| *n >= MANY_IDS) {
            return Some(format!("{n} items at once"));
        }
        if ["recursive", "cascade"].contains(&key.to_lowercase().as_str()) && is_true(value) {
            return Some(format!("a {noun} and everything under it"));
        }
    }
    let filters: Vec<&Value> = FILTER_KEYS.iter().filter_map(|k| args.get(*k)).collect();
    let matches_all = |v: &&Value| match v {
        Value::Null | Value::Bool(true) => true,
        Value::Object(map) => map.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::String(s) => has(&EVERYTHING, &s.trim().to_lowercase()),
        _ => false,
    };
    if filters.iter().any(matches_all) {
        return Some(format!("every {noun} there is (the filter matches everything)"));
    }
    let listed = args.values().any(|v| v.as_array().is_some_and(|a| !a.is_empty()));
    if bulk && !listed {
        return Some(format!("many {noun}s at once"));
    }
    let id_key = re!(r"(?i)(^|_)(id|ids|key|keys|uuid|number|name|sha|path|url|slug)\n?\z|[a-z](Id|Ids|Key|Keys|Name|Number)\n?\z");
    if plural && has(DATA, &head) && !listed && (!filters.is_empty() || !args.keys().any(|k| is_match(id_key, k))) {
        return Some(format!("every {noun} that matches"));
    }
    None
}
