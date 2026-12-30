//! `roguestop check`: say what RogueStop would do with a call, without running it.

use crate::engine::Engine;
use crate::models::{Decision, ToolCall};
use crate::{policy, pyjson};
use serde_json::{json, Map, Value};

fn usage(message: &str) -> i32 {
    eprintln!("Usage: roguestop check [OPTIONS] COMMAND | TOOL INPUT\nTry 'roguestop check --help' for help.\n\nError: {message}");
    2
}

pub fn run(args: &[String]) -> i32 {
    let (mut words, mut args_json, mut command, mut policy_path, mut as_json) = (vec![], None, None, None, false);
    let mut it = args.iter();
    let mut options = true;
    while let Some(arg) = it.next() {
        let (name, inline) = arg.split_once('=').filter(|_| options && arg.starts_with("--")).map_or((arg.as_str(), None), |(n, v)| (n, Some(v.to_string())));
        match name {
            "--" if options => options = false,
            "--json" if options => as_json = true,
            "--args" | "--command" | "-c" | "--policy" if options => {
                let Some(value) = inline.or_else(|| it.next().cloned()) else { return usage(&format!("Option '{name}' requires an argument.")) };
                match name {
                    "--args" => args_json = Some(value),
                    "--policy" => policy_path = Some(value),
                    _ => command = Some(value),
                }
            }
            other if options && other.starts_with('-') && other.len() > 1 => return usage(&format!("No such option: {other}")),
            _ => words.push(arg.clone()),
        }
    }
    let (tool, input) = match target(&words, args_json, command) {
        Ok(found) => found,
        Err(why) => return usage(&why),
    };
    let cwd = std::env::current_dir().ok().map(|p| p.to_string_lossy().into_owned());
    let engine = Engine { policy: policy::load(policy_path.as_deref(), cwd.as_deref(), &mut || {}), store: None, audit: None };
    let verdict = engine.evaluate(&ToolCall::new(&tool, Value::Object(input), "default", "cli", cwd));
    if as_json {
        println!("{}", pretty(&verdict.to_value(), 0));
    } else {
        println!("{}", verdict.decision.name().to_uppercase());
        for f in &verdict.findings {
            let ids: Vec<&str> = f.owasp.iter().chain(&f.atlas).map(String::as_str).collect();
            println!("  [{}] {}: {}  ({})", f.severity.name(), f.rule_id, f.message, ids.join(", "));
        }
    }
    if verdict.decision == Decision::Block { 2 } else { 0 }
}

fn target(words: &[String], mut args_json: Option<String>, command: Option<String>) -> Result<(String, Map<String, Value>), String> {
    let quote = || "Put the command in quotes: roguestop check \"rm -rf build\"".to_string();
    if words.len() > 2 {
        return Err(quote());
    }
    if args_json.is_none() && command.is_none() {
        match words {
            [] => return Err("Say what to check, e.g. roguestop check \"rm -rf build\"".into()),
            [one] if ["bash", "shell", "powershell"].contains(&one.to_lowercase().as_str()) => {
                return Err(format!("Add the command: roguestop check {one} \"rm -rf build\""));
            }
            [one] => return Ok(("Bash".into(), Map::from_iter([("command".into(), one.clone().into())]))),
            _ => {}
        }
    } else if words.len() > 1 {
        return Err("Give the tool's input once: as the second word, with -c, or with --args.".into());
    }
    let tool = words.first().cloned().unwrap_or_else(|| "Bash".into());
    let mut given = words.get(1).cloned();
    if given.as_ref().is_some_and(|g| g.trim_start().starts_with('{')) {
        args_json = given.take();
    }
    let parsed: Value = serde_json::from_str(args_json.as_deref().filter(|s| !s.is_empty()).unwrap_or("{}"))
        .map_err(|e| format!("The tool's input is not valid JSON: {e}"))?;
    let Value::Object(mut input) = parsed else {
        return Err("The tool's input must be a JSON object, e.g. '{\"file_path\": \"a.txt\"}'".into());
    };
    if let Some(c) = given.or(command) {
        input.insert("command".into(), c.into());
    }
    Ok((tool, input))
}

/// `json.dumps(value, indent=2)`
fn pretty(value: &Value, depth: usize) -> String {
    let pad = "  ".repeat(depth + 1);
    let close = "  ".repeat(depth);
    match value {
        Value::Array(a) if !a.is_empty() => {
            let items: Vec<String> = a.iter().map(|v| format!("{pad}{}", pretty(v, depth + 1))).collect();
            format!("[\n{}\n{close}]", items.join(",\n"))
        }
        Value::Object(o) if !o.is_empty() => {
            let items: Vec<String> = o.iter()
                .map(|(k, v)| format!("{pad}{}: {}", pyjson::dumps(&json!(k)), pretty(v, depth + 1)))
                .collect();
            format!("{{\n{}\n{close}}}", items.join(",\n"))
        }
        other => pyjson::dumps(other),
    }
}
