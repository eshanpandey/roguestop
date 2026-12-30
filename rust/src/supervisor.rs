//! The hook runs the check in a child process and answers for it if it fails.
//!
//! Claude Code lets a call through when its hook crashes or takes longer than 10 seconds. A panic can
//! be caught in-process, but a stack overflow, running out of memory, or a pattern that never ends
//! cannot. So the parent only reads the event, starts the child and watches the clock.
//!
//! Protocol on the child's stdout: `@known <monitor> <unattended>` lines as the policy is read, then one
//! `@reply <exit code> <stdout JSON or nothing>` line.

use crate::hooks::{self, Adapter, Known, Reply, NOT_CHECKED};
use serde_json::Value;
use std::io::{BufRead, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const CHILD: &str = "__check";
const LONGEST: f64 = 8.0;
const SECONDS: f64 = 6.0;
const MAX_EVENT: u64 = 64 << 20;
const FAILED: &str = "RogueStop failed while checking this call, so it has not been checked";

fn limit() -> Duration {
    let set = std::env::var("ROGUESTOP_DEADLINE").ok().and_then(|v| v.trim().parse::<f64>().ok()).filter(|s| *s > 0.0);
    Duration::from_secs_f64(set.map_or(SECONDS, |s| s.min(LONGEST)))
}

fn parse(input: &[u8]) -> Result<Value, serde_json::Error> {
    let text = String::from_utf8_lossy(input);
    serde_json::from_str(&crate::pyjson::repair_surrogates(text.trim_start_matches('\u{feff}')))
}

fn emit(reply: Reply) -> i32 {
    if !reply.stderr.is_empty() {
        eprintln!("{}", reply.stderr);
    }
    if let Some(out) = reply.stdout {
        let mut stdout = std::io::stdout();
        let _ = stdout.write_all(out.as_bytes()).and_then(|()| stdout.flush());
    }
    reply.code
}

/// `roguestop hook <agent>`
pub fn run(agent: &str, adapter: &'static dyn Adapter) -> i32 {
    let started = Instant::now();
    crate::copies::hook::keep_pipes_private();
    let limit = limit();
    // Read on a thread: an agent that never closes stdin must not outlast the deadline.
    let (input_tx, input_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut input = Vec::new();
        let ok = std::io::stdin().take(MAX_EVENT).read_to_end(&mut input).is_ok();
        let _ = input_tx.send(ok.then_some(input));
    });
    let Ok(Some(input)) = input_rx.recv_timeout(limit) else {
        return emit(adapter.unchecked(&Value::Null, Known::default(), NOT_CHECKED));
    };
    let mut known = Known::default();
    match supervise(agent, &input, limit.saturating_sub(started.elapsed()), &mut known) {
        Ok((code, stdout)) => emit(Reply { stdout, code, stderr: String::new() }),
        Err(why) => {
            let event = parse(&input).unwrap_or_default();
            let mut reply = adapter.unchecked(&event, known, why);
            reply.stderr = format!("roguestop: {why}");
            emit(reply)
        }
    }
}

fn supervise(agent: &str, input: &[u8], left: Duration, known: &mut Known) -> Result<(i32, Option<String>), &'static str> {
    let exe = std::env::current_exe().map_err(|_| FAILED)?;
    let mut child = Command::new(exe).args([CHILD, agent]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit())
        .spawn().map_err(|_| FAILED)?;
    let mut stdin = child.stdin.take().ok_or(FAILED)?;
    let owned = input.to_vec();
    std::thread::spawn(move || {
        let _ = stdin.write_all(&owned);
    });
    let stdout = child.stdout.take().ok_or(FAILED)?;
    let (lines_tx, lines_rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
            if lines_tx.send(line).is_err() {
                break;
            }
        }
    });
    let until = Instant::now() + left;
    let outcome = loop {
        match lines_rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(line) => {
                if let Some(flags) = line.strip_prefix("@known ") {
                    let mut flags = flags.split(' ').map(|f| f == "1");
                    known.monitor = flags.next().unwrap_or(false);
                    known.unattended |= flags.next().unwrap_or(false);
                } else if let Some((code, out)) = line.strip_prefix("@reply ").and_then(|r| r.split_once(' ')) {
                    let code = code.parse().map_err(|_| FAILED)?;
                    break Ok((code, (!out.is_empty()).then(|| out.to_string())));
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => break Err(NOT_CHECKED),
            Err(mpsc::RecvTimeoutError::Disconnected) => break Err(FAILED),
        }
    };
    // Don't wait for a child that has answered to finish exiting; do stop one that is stuck.
    if outcome.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    outcome
}

/// `roguestop __check <agent>`, the child.
pub fn child(agent: &str) -> i32 {
    let Some(adapter) = hooks::get(agent) else { return 70 };
    // Room for deep recursion in the shell walker; past this the process dies and the parent asks.
    let worker = std::thread::Builder::new().stack_size(64 << 20).spawn(move || {
        let mut input = Vec::new();
        std::io::stdin().take(MAX_EVENT).read_to_end(&mut input).expect("stdin");
        #[cfg(debug_assertions)]
        fault();
        let event = parse(&input).expect("the event is not valid JSON");
        let reply = adapter.handle(&event, &mut |k: Known| {
            println!("@known {} {}", u8::from(k.monitor), u8::from(k.unattended));
        });
        if !reply.stderr.is_empty() {
            eprintln!("{}", reply.stderr);
        }
        println!("@reply {} {}", reply.code, reply.stdout.unwrap_or_default());
    });
    match worker.map(std::thread::JoinHandle::join) {
        Ok(Ok(())) => 0,
        _ => 1,
    }
}

/// Test builds only: make the check fail the ways a real one could.
#[cfg(debug_assertions)]
fn fault() {
    match std::env::var("ROGUESTOP_TEST_FAULT").as_deref() {
        Ok("panic") => panic!("test fault"),
        Ok("abort") => std::process::abort(),
        Ok("hang") => std::thread::sleep(Duration::from_secs(60)),
        _ => {}
    }
}
