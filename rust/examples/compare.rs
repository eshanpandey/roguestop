//! Answers questions from `bench/answers/`: one JSON request a line in, one JSON answer a line out.
//! A development tool; it is not part of the program.

use roguestop::models::ToolCall;
use roguestop::policy::Policy;
use roguestop::rules::{Context, REGISTRY};
use roguestop::shell::{analyse, Known};
use roguestop::state::SessionState;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").into()
}

fn answer(q: &Value) -> Value {
    for (name, value) in q["env"].as_object().into_iter().flatten() {
        match value.as_str() {
            Some(value) => std::env::set_var(name, value),
            None => std::env::remove_var(name),
        }
    }
    let _ = q["here"].as_str().map(std::env::set_current_dir);
    let state = SessionState::restore(&q["state"]);
    if q["kind"] == "rule" {
        let mut call = ToolCall::new(q["tool"].as_str().unwrap_or(""), q["args"].clone(), "s", "a", q["cwd"].as_str().map(String::from));
        call.meta = q["meta"].as_object().cloned();
        let mut policy: Policy = roguestop::policy::load(None, Some("/"), &mut || {});
        policy.workspace = q["workspace"].as_str().map(String::from);
        let ctx = Context::new(&call, &policy, &state);
        let name = q["rule"].as_str().unwrap_or("destructive_command");
        let rule = REGISTRY.iter().find(|r| r.0 == name).expect("the rule").1;
        let found: Vec<Value> = rule(&ctx).iter().map(|f| json!([f.severity.name(), f.message])).collect();
        if q["notes"] != true {
            return json!({ "findings": found });
        }
        // What the session would remember of the call, before it runs and after.
        let mut after = state.clone();
        roguestop::overwrite::before(&ctx, &mut after);
        let before = json!([after.written, after.clean, after.pending]);
        let changed = roguestop::overwrite::after(&mut after, &call);
        return json!({"findings": found, "notes": [before, changed, [after.written, after.clean, after.pending]]});
    }
    let digest = |p: &String| state.written.get(p).map(text);
    let known = Known {
        downloads: state.downloads.clone(),
        own: state.clean.iter().filter_map(|p| Some((p.clone(), digest(p)?))).collect(),
        written: state.written.iter().map(|(p, d)| (p.clone(), text(d))).collect(),
    };
    let start = std::time::Instant::now();
    let a = analyse(&text(&q["command"]), &text(&q["workspace"]), &text(&q["cwd"]), q["powershell"] == true, &known);
    let hits: Vec<Value> = a.hits.iter().map(|h| json!([h.severity.name(), h.message, h.rule, h.guess])).collect();
    json!({"hits": hits, "complete": a.complete, "failed": a.failed, "read_only": a.read_only, "downloads": a.downloads,
           "ran": a.ran_downloads, "created": a.created, "changes": a.changes.len(), "over": a.over.len(), "ms": start.elapsed().as_secs_f64() * 1000.0})
}

fn main() {
    let work = || {
        let mut out = std::io::stdout().lock();
        for line in std::io::stdin().lock().lines() {
            let q: Value = serde_json::from_str(&roguestop::pyjson::repair_surrogates(&line.expect("a line"))).expect("JSON");
            let a = std::panic::catch_unwind(|| answer(&q)).unwrap_or_else(|_| json!({"crashed": true}));
            writeln!(out, "{a}").and_then(|()| out.flush()).expect("written");
        }
    };
    std::thread::Builder::new().stack_size(64 << 20).spawn(work).expect("a thread").join().expect("finished");
}
