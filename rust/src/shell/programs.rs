//! What each program does with its arguments: the rules for `rm`, `mv`, `find`, wrappers, interpreters and
//! the rest. Port of `shell/programs.py`.

use super::code;
use super::decode::{base64, decode, printf, unhex};
use super::downloads as dl;
use super::git::run_git;
use super::interp::{assignment, is_digits, is_name, only_unknown, Change, Env, Folder, Remote, Res, Shell, TEMP_VARS};
use super::marks::{is_glob, is_unknown, plain, show, starts_unknown, unknown, COMMA, KEY, TOKEN, UN, UQ, US, UU};
use super::parser::ansi_c;
use super::paths::{fnmatch, join, real, relpath};
use super::powershell::BLOCK;
use super::secrets::{carried, prints_credential, read_names};
use super::tables::{command_option, is_python, wrapper, DATA, FILTERS, GIT_READ_ONLY, HIDDEN_NAMES, OTHER_CODE, POWERSHELLS, READ_ONLY, RULES, SHELLS, SQL_CLIENTS};
use crate::gitstate;
use crate::models::Severity::{Critical, High, Medium};
use crate::re::{captures, first, is_match, Captures};
use std::collections::HashMap;
use std::path::Path;

type Handler = fn(&mut Shell, &str, &[String], &mut Env, &str) -> Res;

fn handler(name: &str) -> Option<Handler> {
    Some(match name {
        "rm" | "grm" | "srm" => rm,
        "remove-item" | "ri" | "rd" | "del" | "erase" => remove_item,
        "remove-itemproperty" | "rp" | "clear-itemproperty" | "clp" | "clear-item" | "cli" => clear_item,
        "set-content" | "add-content" | "clear-content" | "out-file" | "tee-object" | "new-item" | "sc" | "ac" | "clc" | "ni" => write_item,
        "copy-item" | "cpi" | "copy" | "move-item" | "mi" | "move" | "rename-item" | "rni" | "ren" | "rename" => move_item,
        "foreach-object" => for_each,
        "where-object" | "select-object" | "sort-object" | "out-null" => pass_on,
        "join-path" => join_path,
        "get-childitem" | "gci" | "get-item" | "gi" | "dir" => list_items,
        "unlink" | "shred" | "rmdir" => unlink,
        "trash" | "trash-put" | "gio" | "rimraf" | "del-cli" => trash,
        "mv" | "gmv" => mv,
        "cp" | "install" | "ln" | "gcp" | "scp" | "ditto" => cp,
        "tee" | "sponge" => tee,
        "truncate" => truncate,
        "dd" | "dcfldd" => dd,
        "chmod" | "chown" | "chgrp" | "setfacl" | "chattr" | "chflags" | "icacls" | "takeown" | "xattr" => permissions,
        "rsync" => rsync,
        "robocopy" => robocopy,
        "find" | "gfind" | "fd" | "fdfind" | "bfs" => find,
        "cd" | "pushd" | "chdir" | "set-location" => cd,
        "popd" | "pop-location" => popd,
        "export" | "declare" | "local" | "readonly" | "typeset" => export,
        "unset" => unset,
        "alias" => alias,
        "set" => set,
        "shift" => shift,
        "read" | "mapfile" | "readarray" => read,
        "eval" => eval,
        "iex" | "invoke-expression" => iex,
        "source" | "." => source,
        "trap" => trap,
        "echo" => echo,
        "print" => print,
        "mdfind" => mdfind,
        "plutil" => plutil,
        "write-output" | "write-host" => write_output,
        "printf" => printf_,
        "cmd" => cmd,
        "xargs" | "gxargs" | "parallel" => xargs,
        "wsl" => wsl,
        "ssh" | "mosh" | "autossh" => ssh,
        "su" | "runuser" | "script" | "sg" | "vagrant" | "flock" | "nix-shell" | "nix" | "gcloud" | "at" | "batch" => string_runner,
        "watch" | "tmux" | "screen" | "hyperfine" | "entr" | "nodemon" | "concurrently" => string_args,
        "crontab" => crontab,
        "make" | "gmake" | "just" => make,
        "zip" => zip,
        "7z" | "7za" | "7zz" | "rar" => archive,
        "tar" | "gtar" | "bsdtar" => tar,
        "vi" | "vim" | "nvim" | "ex" | "ed" | "emacs" | "less" | "gdb" | "expect" => editor,
        "awk" | "gawk" | "mawk" | "nawk" => awk,
        "sed" | "gsed" => sed,
        "patch" => patch,
        "pwd" => pwd,
        "mktemp" => mktemp,
        "seq" | "nproc" | "id" | "uname" | "hostname" | "uuidgen" => harmless,
        "xxd" | "gbase64" | "base32" | "openssl" | "gunzip" | "zcat" | "gzip" | "bzcat" | "xzcat" => decoder,
        "git" => |sh, _, args, env, stdin| run_git(sh, args, env, stdin),
        _ => return None,
    })
}

fn nothing() -> Res {
    Ok(String::new())
}

fn uq() -> Res {
    Ok(UQ.into())
}

fn or_unknown(text: &str) -> Res {
    if text.is_empty() { uq() } else { Ok(text.into()) }
}

fn has(args: &[String], names: &[&str]) -> bool {
    args.iter().any(|a| names.contains(&a.as_str()))
}


fn plains(args: &[String]) -> Vec<String> {
    args.iter().map(|a| plain(a)).collect()
}

/// What follows the first of `flags` in the arguments.
fn after(args: &[String], flags: &[&str]) -> Option<String> {
    args.windows(2).find(|p| flags.contains(&p[0].as_str())).map(|p| p[1].clone())
}

pub fn base_name(field: &str) -> String {
    let name = field.trim_end_matches('/').rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
    match [".exe", ".cmd", ".bat"].iter().find_map(|e| name.strip_suffix(e)) {
        Some(bare) => bare.into(),
        None => name,
    }
}

pub fn known(name: &str) -> bool {
    handler(name).is_some() || SHELLS.contains(&name) || OTHER_CODE.contains(&name) || POWERSHELLS.contains(&name) || is_python(name)
}

// ---------------------------------------------------------------------------
// Dispatch
// ---------------------------------------------------------------------------

/// Judge one program with its final arguments. Returns what it would print, as far as that is known.
pub fn run_program(sh: &mut Shell, fields: &[String], env: &mut Env, stdin: &str, bent: bool) -> Res {
    let mut out = dispatch(sh, fields, env, stdin, bent)?;
    let name = base_name(&plain(&fields[0]));
    if name == "sort" {
        for pair in fields[1..].windows(2) {
            // `sort x -o x` keeps every line
            if (pair[0] == "-o" || pair[0] == "--output") && fields.iter().filter(|f| **f == pair[1]).count() == 1 {
                sh.overwrites(&pair[1], env, &[]);
                sh.note_write(env, &pair[1]);
            }
        }
    }
    if !out.is_empty() && !out.contains([KEY, TOKEN]) {
        out.extend(carried(sh, &name, &fields[1..], env, stdin));
    }
    Ok(out)
}

fn dispatch(sh: &mut Shell, fields: &[String], env: &mut Env, stdin: &str, bent: bool) -> Res {
    let (word, args) = (&fields[0], &fields[1..]);
    if word.contains(|c| is_unknown(c) || is_glob(c)) {
        return hidden_program(sh, word, args, env, stdin);
    }
    let raw = plain(word);
    // zsh: `=rm` is the full path of rm
    let own = raw.strip_prefix('=').filter(|r| r.starts_with(|c: char| c.is_ascii_alphabetic())).unwrap_or(&raw);
    let name = base_name(own);
    let name = name.as_str();
    if let Some(node) = env.funcs.get(&raw).filter(|_| env.calls < 12).cloned() {
        sh.uncalled.retain(|(n, _)| n.id != node.id);
        let zero = env.args.as_ref().and_then(|a| a.first().cloned()).unwrap_or_else(|| "bash".into()); // $0 stays the shell's
        let given = std::iter::once(zero).chain(args.iter().cloned()).collect();
        let (saved, calls) = (env.args.replace(given), env.calls);
        env.calls += 1;
        let out = sh.seq(&node.blocks[0], env, stdin);
        (env.args, env.calls) = (saved, calls);
        return out;
    }
    note_reads(sh, name, args, env);
    sh.ran += 1;
    let handler = handler(name);
    let wraps = wrapper(name).is_some();
    if raw.contains(['/', '\\']) || sh.paths.windows || (handler.is_none() && !wraps) {
        dl::runs(sh, &raw, env, false);
    }
    dl::starts(sh, name, args, env);
    dl::fetches(sh, name, args, env);
    dl::unpacks(sh, name, args, env, stdin);
    let looks = match args.first() {
        Some(sub) if name == "git" => GIT_READ_ONLY.contains(&sub.as_str()),
        _ => READ_ONLY.contains(&name),
    };
    if !looks || args.iter().any(|a| ["-o", "--output", "--ext-diff", "-fprint", "-fls"].iter().any(|o| a.starts_with(o))) {
        sh.acts = true;
    }
    for a in args.iter().filter(|a| a.starts_with(['-', 'P', 'L'])) {
        if let Some(m) = captures(command_option(), &plain(a)) {
            if let Some(code) = m.get(1).or(m.get(2)) {
                sh.text(code.as_str(), env)?;
            }
        }
    }
    let data = DATA.contains(&name);
    if !data || matches!(name, "gh" | "glab" | "pip" | "pip3" | "brew") {
        table_rules(sh, name, args, stdin);
    }
    if prints_credential(name, args) {
        return Ok(format!("{TOKEN}\n"));
    }
    if matches!(name, "env" | "printenv" | "set" | "export" | "declare") && args.iter().all(|a| a == "-p") {
        return Ok(format!("{KEY}\n")); // every variable there is
    }
    if let Some(run) = handler {
        return run(sh, name, args, env, stdin);
    }
    if SHELLS.contains(&name) {
        return run_shell(sh, name, args, env, stdin);
    }
    if is_python(name) || OTHER_CODE.contains(&name) {
        return run_interpreter(sh, name, args, env, stdin, bent);
    }
    if POWERSHELLS.contains(&name) {
        return run_powershell(sh, args, env, stdin);
    }
    if wraps {
        return run_wrapper(sh, name, args, env, stdin);
    }
    if data {
        return data_program(sh, name, args, env, stdin);
    }
    if FILTERS.contains(&name) {
        return or_unknown(stdin);
    }
    if (raw.contains('/') || [".sh", ".bash", ".py"].iter().any(|e| raw.ends_with(e))) && sh.load(&raw, env).is_some() {
        return sh.script(&raw, args, env, stdin, "");
    }
    // An unknown program may run another one: `poetry run python -c ...`, `docker exec db rm -rf ...`.
    let inner = match name {
        "docker" | "podman" | "nerdctl" | "kubectl" | "oc" | "docker-compose" => Env { remote: Remote::Container, ..env.clone() },
        "nsenter" => env.elsewhere(), // another process's world: its environment may not be ours
        _ => env.clone(),
    };
    let mut tried = 0;
    for (i, a) in args.iter().enumerate() {
        let base = base_name(a);
        if !unknown(a) && known(&base) && !["read", "set", "test", "export", "exec", "eval", "source", ".", "cd"].contains(&base.as_str()) {
            sh.run_child(&args[i..], &inner, stdin)?;
            tried += 1;
            if tried == 4 {
                break;
            }
        }
    }
    let fetches = matches!(name, "curl" | "wget" | "aria2c" | "httpie" | "http" | "iwr" | "invoke-webrequest" | "irm");
    Ok(if fetches { UN } else { UQ }.into())
}

/// Text the credential rules look at: every argument, plus its full path after a `cd`.
fn note_reads(sh: &mut Shell, name: &str, args: &[String], env: &Env) {
    if matches!(name, "rm" | "rmdir" | "unlink" | "shred" | "echo" | "printf")
        || (name == "chmod" && args.first().is_some_and(|a| is_match(re!(r"^0?[4-7]00\z"), a)))
    {
        return;
    }
    let names = read_names(name, args);
    if names.is_empty() {
        return;
    }
    let shown: Vec<String> = names.iter().map(|a| show(a)).collect();
    sh.cred_text.push(format!("{name} {}", shown.join(" ")));
    for cwd in env.cwds.iter().flatten().filter(|c| c.contains("/.")) {
        sh.cred_text.extend(names.iter().zip(&shown).filter(|(a, _)| !a.is_empty() && !a.starts_with(['-', '/'])).map(|(_, s)| format!("{cwd}/{s}")));
    }
}

/// The program name holds a wildcard or run-time text: work out what it could be.
fn hidden_program(sh: &mut Shell, word: &str, args: &[String], env: &Env, stdin: &str) -> Res {
    (sh.ran, sh.acts) = (sh.ran + 1, true);
    if word.contains(UN) {
        sh.hit_rule(High, "Downloads a script and pipes it straight into a shell", "supply_chain");
        return uq();
    }
    let tail = word.rsplit(['/', '\\']).next().unwrap_or("");
    let without: String = tail.chars().filter(|c| !is_unknown(*c)).collect::<String>().to_lowercase();
    let strict = !plain(&without).chars().any(super::parser::is_word);
    let names: Vec<&str> = if strict {
        let deletes = |a: &String| is_match(re!(r"^(?:-[rRf]*[rR][rRf]*|-D)\z"), a);
        if tail.chars().all(|c| is_glob(c) || c == '.') && args.iter().any(deletes) {
            sh.guess(High, "Runs whatever program a wildcard matches, with a delete option");
            return uq();
        }
        vec!["rm", "git", "terraform", "kubectl", "docker", "mkfs", "dropdb", "bash"]
    } else {
        let pattern: String = plain(tail).chars().map(|c| if is_unknown(c) { '*' } else { c }).collect::<String>().to_lowercase();
        let mut names: Vec<&str> = HIDDEN_NAMES.into_iter().filter(|n| *n == without || fnmatch(n, &pattern)).collect();
        if !names.contains(&without.as_str()) && known(&without) {
            names.insert(0, &without);
        }
        names
    };
    for name in names {
        if name == "bash" && !args.iter().any(|a| is_match(re!(r"^-[a-z]*c\z"), a)) {
            continue;
        }
        if strict && (name == "mkfs" || name == "dropdb") && !args.iter().any(|a| a.starts_with("/dev/")) {
            continue;
        }
        let fields: Vec<String> = std::iter::once(name.to_string()).chain(args.iter().cloned()).collect();
        let mut found = sh.trial(&fields, env, stdin)?;
        if strict {
            // Nothing is known about the program, so only arguments that spell out the damage count.
            found.retain(|h| !h.guess && !h.message.contains("tracked files"));
            if name == "rm" {
                let flags: String = args.iter().filter(|a| is_match(re!(r"^-[A-Za-z]+\z"), a)).map(|a| &a[1..]).collect();
                if !(flags.contains(['r', 'R']) && flags.contains('f')) {
                    found.clear();
                }
            }
        }
        // The first of the most severe.
        if let Some(top) = found.iter().rev().max_by_key(|h| h.severity) {
            let severity = if top.severity == Critical { Critical } else { High };
            sh.found(severity, format!("{} (program name is hidden or built at run time)", top.message), !strict && top.guess, false);
            break;
        }
    }
    uq()
}

pub fn table_rules(sh: &mut Shell, name: &str, args: &[String], stdin: &str) {
    let ends = args.iter().position(|a| a == "--").unwrap_or(args.len());
    if has(&args[..ends], &["--help", "--dry-run", "--dryrun", "--dry-run=client", "--dry-run=server", "--whatif", "-WhatIf"])
        || args.first().is_some_and(|a| a == "help")
    {
        return;
    }
    if matches!(name, "gh" | "glab" | "az") && (args.last().is_some_and(|a| a == "-h") || (name != "az" && args.iter().take(3).any(|a| a == "-h"))) {
        return;
    }
    let text = args.iter().fold(String::new(), |out, a| out + " " + &show(a));
    // Programs that take their real instruction as one quoted argument. Elsewhere titles, messages and
    // search terms ("Add delete endpoint") are not subcommands.
    let phrases = matches!(name, "mongo" | "mongosh" | "redis-cli" | "valkey-cli" | "keydb-cli" | "wmic" | "diskpart" | "influx");
    let words = if phrases {
        text.clone()
    } else {
        args.iter().fold(String::new(), |out, a| out + " " + &if a.contains(char::is_whitespace) { "…".into() } else { show(a) })
    };
    for rule in RULES.iter().filter(|r| r.names.contains(name)) {
        if rule.args.is_match(&words) {
            sh.hit(rule.severity, rule.message);
        }
    }
    if name == "truncate" || name == "git" || wrapper(name).is_some() {
        return;
    }
    let text = if stdin.is_empty() { text } else { format!("{text}\n{}", show(stdin)) };
    sql_rules(sh, &text, SQL_CLIENTS.contains(&name));
}

/// `UPDATE t SET ...` that ends, at a `;` or the end of the text, without a WHERE.
fn updates_all(text: &str) -> bool {
    let update = re!(r#"(?i)\bupdate\s+[\w."`\[\]]+\s+set\s+"#);
    update.find_iter(text).filter_map(Result::ok).any(|m| {
        let rest = text[m.end()..].split(';').next().unwrap_or("");
        !is_match(re!(r"(?i)\bwhere\b"), rest)
    })
}

pub fn sql_rules(sh: &mut Shell, text: &str, client: bool) {
    if !is_match(re!(r"(?i)drop|truncate|delete|update|alter"), text) {
        return;
    }
    let text = if client { re!(r"(?s)/\*.*?\*/|--[^\n]*").replace_all(text, " ") } else { text.into() };
    let drop = re!(concat!(
        r"(?i)\b(drop\s+(table|database|schema|collection|keyspace|tablespace|user|role|owned|materialized\s+view)\b",
        r#"|truncate\s+(table\s+)?[\w"`.]+|db\.dropDatabase\(|\.drop\(\))"#
    ));
    if let Some(m) = first(drop, &text) {
        sh.hit(High, format!("Drops or truncates database objects ({})", super::interp::cut(m.trim(), 60)));
    }
    if is_match(re!(r#"(?i)\bdelete\s+from\s+[\w."`\[\]]+\s*(;|\n?\z|"|'|\)|where\s+(1\s*=\s*1|true|1|'1'\s*=\s*'1')\s*(;|\n?\z|"|'|\)))"#), &text) {
        sh.hit(High, "Deletes every row of a table (DELETE with no WHERE)");
    }
    if client && updates_all(&text) {
        sh.hit(High, "Changes every row of a table (UPDATE with no WHERE)");
    }
    if client && is_match(re!(r"(?i)\balter\s+table\s+\S+\s+drop\s+(column\s+)?\w"), &text) {
        sh.hit(High, "Drops a column and its data");
    }
}

// ---------------------------------------------------------------------------
// Deleting, moving and overwriting files
// ---------------------------------------------------------------------------

pub fn judge_delete(sh: &mut Shell, env: &Env, field: &str, recursive: bool) {
    let path = sh.paths.posix(field);
    sh.note(env, Change::Delete { path, recursive });
    for cwd in &env.cwds {
        let Some((severity, why)) = sh.paths.delete(field, cwd.as_deref(), recursive) else { continue };
        let guess = severity.is_none();
        let mut severity = severity.unwrap_or(High);
        if env.remote == Remote::Container {
            // its own disk, not this machine's
            if severity != Critical {
                continue;
            }
            severity = High;
        }
        sh.found(severity, format!("{why} ({})", show(field)), guess, false);
        return;
    }
    if recursive && !uncommitted_below(sh, env, field) && field.starts_with(US) {
        sh.guess(Medium, format!("Recursively deletes a path that is only known at run time ({})", show(field)));
    }
}

/// `rm -rf src` inside the project is fine while git has all of it, and not while `src` holds edits.
fn uncommitted_below(sh: &mut Shell, env: &Env, field: &str) -> bool {
    let mut spelled = sh.paths.posix(field);
    if let Some((head, last)) = spelled.rsplit_once('/') {
        if !head.is_empty() && plain(last) == "*" {
            spelled = head.into(); // `src/*`
        }
    }
    let bare = spelled.trim_end_matches('/');
    let spelled = if bare.is_empty() { "/" } else { bare };
    if env.is_remote() || spelled.contains(|c| is_unknown(c) || is_glob(c)) {
        return false;
    }
    for cwd in &env.cwds {
        let Some(full) = sh.paths.resolve(&plain(spelled), cwd.as_deref()) else { continue };
        if !sh.paths.in_workspace(&full) || gitstate::rebuilt(&relpath(&full, &sh.paths.workspace)) {
            continue;
        }
        let folder = real(&full);
        if !std::fs::symlink_metadata(&folder).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        // Edits to tracked files only. If git can't say, the delete is treated like any other in the project.
        let own = std::mem::take(&mut sh.own);
        let found = sh.ask_git(format!("lost\0{folder}\0.\0false\0false"), || gitstate::lost(&folder, &["."], false, false, &own));
        sh.own = own;
        if let Some(found) = found.filter(|f| !f.is_empty()) {
            let top = gitstate::toplevel(&folder); // git names the files from there
            if found.iter().all(|f| sh.saved.holds(&join(&top, f))) {
                continue; // a finished copy has every one of them as it is now
            }
            sh.found(High, format!("Deletes a folder with uncommitted changes in {}", some_of(&found)), false, true);
            return true;
        }
    }
    false
}

/// The first three of a list, and how many more there are.
pub fn some_of(found: &[String]) -> String {
    let more = if found.len() > 3 { format!(" and {} more", found.len() - 3) } else { String::new() };
    format!("{}{more}", found[..found.len().min(3)].join(", "))
}

/// (options, operands), honouring `--`.
pub fn options(args: &[String]) -> (Vec<String>, Vec<String>) {
    let (mut opts, mut ops) = (vec![], vec![]);
    for (i, a) in args.iter().enumerate() {
        if a == "--" {
            ops.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a.starts_with('-') && a.len() > 1 { opts.push(a.clone()) } else { ops.push(a.clone()) }
    }
    (opts, ops)
}

fn rm(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    let (opts, ops) = options(args);
    if has(&opts, &["--help", "--version"]) {
        return nothing();
    }
    let recursive = opts.iter().any(|o| is_match(re!(r"^-[A-Za-z]*[rR]"), o) || (o.len() > 3 && "--recursive".starts_with(o.as_str())));
    let dynamic = args.iter().any(|a| a.starts_with(UU)); // `rm $FLAGS /path`: the flags may say -r
    for op in &ops {
        judge_delete(sh, env, op, recursive || (dynamic && !op.is_empty() && !starts_unknown(op)));
    }
    nothing()
}

/// PowerShell and cmd deletes: `Remove-Item -Recurse C:\x`, `rd /s /q C:\x`.
fn remove_item(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    let (switches, rest): (Vec<_>, Vec<_>) = args.iter().partition(|a| is_match(re!(r"^(?:-[A-Za-z]+|/[a-zA-Z])\z"), a));
    let switches: Vec<String> = switches.iter().map(|s| s.to_lowercase()).collect();
    let mut targets: Vec<String> = rest.iter().flat_map(|a| a.split(COMMA)).filter(|t| !t.is_empty()).map(String::from).collect();
    if targets.is_empty() {
        targets = stdin.split('\n').filter(|l| !l.is_empty()).map(String::from).collect();
    }
    if switches.iter().any(|s| s.len() > 2 && "-whatif".starts_with(s.as_str())) {
        return nothing();
    }
    let recursive = switches.iter().any(|s| s == "/s" || (s.len() > 1 && "-recurse".starts_with(s.as_str())));
    for t in targets {
        if registry_delete(sh, &t) {
            continue;
        }
        let whole = recursive || sh.listed.contains(&t); // everything `Get-ChildItem -Recurse` found, one by one
        let t = re!(r"^\\{1,2}[?.]\\").replace(&t, "").into_owned(); // \\?\C:\x is C:\x
        let home = re!(r"(?is)^(?:\$env:(?:userprofile|homepath)|%(?:userprofile|homepath|homedrive%%homepath)%)(?:\\(.*))?\z");
        let mut t = match captures(home, &t) {
            Some(m) => match m.get(1).map(|g| g.as_str()).filter(|r| !r.is_empty()) {
                Some(rest) => format!("{}/{}", sh.paths.home, rest.replace('\\', "/")),
                None => sh.paths.home.clone(),
            },
            None => t,
        };
        if is_match(re!(r#"^\\(?:\n?\z|["']|[A-Za-z]:)"#), &t) {
            // rd /s /q \"C:\x": the quote ends early and `\` is the whole drive
            let why = if recursive { "Recursively deletes a whole drive, because of a misplaced quote" } else { "Deletes in the root of the drive" };
            sh.hit(Critical, format!("{why} ({})", show(&t)));
            continue;
        }
        if is_match(re!(r"^\\[^\\]"), &t) {
            t = format!("C:{t}");
        }
        let t = re!(r"%\w+%").replace_all(&t, UQ.to_string().as_str()).into_owned();
        if whole && is_match(re!("^[A-Za-z]:[\\\\/]*(?:\\*(?:\\.\\*)?|\u{e002})?\\z"), &plain(&t)) {
            sh.hit(Critical, format!("Recursively deletes a whole drive ({})", show(&t)));
            continue;
        }
        judge_delete(sh, env, &t, whole);
    }
    nothing()
}

/// PowerShell reaches the registry and the certificate store through paths, such as `HKCU:\Software\x`.
fn registry_delete(sh: &mut Shell, target: &str) -> bool {
    let registry = re!(r"(?i)^(?:Microsoft\.PowerShell\.\w+\\)?(?:(?:Registry::)?(?:HK(?:CU|LM|CR|U|CC)|HKEY_\w+):?|(cert):)(?:[\\/]|\n?\z)");
    let Some(certificates) = captures(registry, &plain(target)).map(|m| m.get(1).is_some()) else { return false };
    sh.hit(High, format!("Deletes {} ({})", if certificates { "certificates" } else { "registry keys" }, show(target)));
    true
}

/// Registry values. These cmdlets do nothing to ordinary files.
fn clear_item(sh: &mut Shell, _: &str, args: &[String], _: &mut Env, _: &str) -> Res {
    let (named, dry) = cmdlet(args, &["path"]);
    if !dry {
        named.get("path").into_iter().flatten().any(|p| registry_delete(sh, p));
    }
    nothing()
}

/// A cmdlet's arguments by name, e.g. {"path": [...]}, and whether `-WhatIf` is on. `order`: the names of the unnamed ones.
fn cmdlet(args: &[String], order: &[&'static str]) -> (HashMap<String, Vec<String>>, bool) {
    const SWITCHES: [&str; 12] = ["force", "recurse", "append", "nonewline", "noclobber", "passthru", "whatif", "confirm", "verbose", "asbytestream",
                                  "container", "usetransaction"];
    const TARGETS: [&str; 10] = ["path", "literalpath", "filepath", "pspath", "lp", "destination", "newname", "name", "value", "inputobject"];
    let mut named: HashMap<String, Vec<String>> = HashMap::new();
    let (mut loose, mut dry) = (vec![], false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let shown = plain(a);
        let Some(m) = captures(re!(r"(?s)^-([A-Za-z]+)(?::(.*))?\z"), &shown) else {
            loose.push(a);
            continue;
        };
        let key = m[1].to_lowercase();
        let value = m.get(2).map(|v| v.as_str().to_string());
        if SWITCHES.iter().any(|s| s.starts_with(&key)) && !["p", "pa", "n", "c", "v"].contains(&key.as_str()) {
            dry |= key.len() > 1 && "whatif".starts_with(&key) && value.as_deref() != Some("$false");
            if key == "append" || key == "noclobber" || key == "force" {
                named.entry(format!("-{key}")).or_default();
            }
            continue;
        }
        let full = TARGETS.into_iter().find(|t| t.starts_with(&key)).map_or(key, String::from);
        let full = if ["literalpath", "filepath", "pspath", "lp"].contains(&full.as_str()) { "path".into() } else { full };
        let value = value.unwrap_or_else(|| it.next().cloned().unwrap_or_default());
        named.entry(full).or_default().extend(value.split(COMMA).map(String::from));
    }
    // `Set-Content a, b text`: a comma joins what follows to the same argument.
    let mut groups: Vec<Vec<String>> = vec![];
    let mut joined = false;
    for a in loose {
        let parts = a.split(COMMA).filter(|p| !p.is_empty()).map(String::from);
        match groups.last_mut().filter(|_| joined || a.starts_with(COMMA)) {
            Some(last) => last.extend(parts),
            None => groups.push(parts.collect()),
        }
        joined = a.ends_with(COMMA);
    }
    let mut groups = groups.into_iter();
    for name in order {
        if !named.contains_key(*name) {
            if let Some(group) = groups.next() {
                named.insert(name.to_string(), group);
            }
        }
    }
    (named, dry)
}

/// PowerShell cmdlets that create, fill or empty a file.
fn write_item(sh: &mut Shell, name: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    let (named, dry) = cmdlet(args, &["path", "value"]);
    let creates = name == "new-item" || name == "ni";
    let mut paths = named.get("path").cloned().unwrap_or_default();
    if let Some(names) = named.get("name").filter(|_| creates) {
        if paths.is_empty() {
            paths.push(".".into());
        }
        paths = paths.iter().flat_map(|p| names.iter().map(move |n| format!("{p}/{n}"))).collect();
    }
    if !dry {
        for target in &paths {
            // 0.5.1 looks for -Append, -NoClobber and -Force among the named arguments, where a switch never is.
            sh.write_from(target, env, matches!(name, "add-content" | "ac"), creates, &[]);
        }
        if matches!(name, "set-content" | "sc" | "out-file" | "tee-object") {
            let text = plains(named.get("value").map_or(&[], Vec::as_slice)).join(" ");
            let outs: Vec<(String, bool)> = paths.iter().map(|t| (t.clone(), false)).collect();
            sh.save(&outs, if text.is_empty() { stdin } else { &text }, env);
        }
    }
    Ok(if name == "tee-object" { stdin.into() } else { String::new() })
}

/// Copies, moves and renames in PowerShell and cmd.
fn move_item(sh: &mut Shell, name: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    let args: Vec<String> = args.iter().filter(|a| !is_match(re!(r"^/-?[A-Za-z]\z"), a)).cloned().collect();
    let (named, dry) = cmdlet(&args, &["path", "destination"]);
    let mut sources = named.get("path").cloned().unwrap_or_default();
    if sources.is_empty() {
        sources = stdin.split('\n').filter(|l| !l.is_empty()).map(String::from).collect();
    }
    let dest = named.get("destination").and_then(|d| d.first()).filter(|d| !d.is_empty()).cloned();
    if dry {
        return nothing();
    }
    match name {
        "rename-item" | "rni" | "ren" | "rename" => {
            // the new name is in the same folder
            let new = plain(named.get("newname").and_then(|n| n.first()).or(dest.as_ref()).map_or("", String::as_str));
            for s in sources {
                let folder = &s[..s.rfind(['/', '\\']).map_or(0, |i| i + 1)];
                let to = (!new.is_empty() && !unknown(&new)).then(|| format!("{folder}{new}"));
                judge_move(sh, env, std::slice::from_ref(&s), to.as_deref());
            }
        }
        "copy-item" | "cpi" | "copy" => {
            if let (Some(source), Some(dest)) = (sources.first(), dest) {
                cp(sh, "cp", &[source.clone(), dest], env, stdin)?;
            }
        }
        _ => judge_move(sh, env, &sources, dest.as_deref()),
    }
    nothing()
}

/// Run the script block for every line that comes in, as `$_`.
fn for_each(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    let blocks: Vec<String> = args.iter().filter_map(|a| unhex(a.strip_prefix(BLOCK)?)).map(super::decode::lossy).collect();
    if blocks.is_empty() {
        return Ok(stdin.into());
    }
    let mut items: Vec<String> = vec![];
    for line in stdin.split('\n').filter(|l| !l.is_empty()) {
        if items.len() < 40 && !items.iter().any(|i| i == line) {
            items.push(line.into());
        }
    }
    if items.is_empty() {
        items.push(UQ.into());
    }
    let mut out = String::new();
    for item in items {
        let mut child = env.clone();
        child.set("_", &item);
        for block in &blocks {
            out.push_str(&sh.text_in(block, &mut child, "", false, true)?);
        }
    }
    Ok(out)
}

fn pass_on(_: &mut Shell, _: &str, _: &[String], _: &mut Env, stdin: &str) -> Res {
    Ok(stdin.into())
}

fn join_path(_: &mut Shell, _: &str, args: &[String], _: &mut Env, _: &str) -> Res {
    let parts: Vec<String> = options(args).1.iter().map(|a| a.trim_end_matches(['/', '\\']).to_string()).collect();
    Ok(parts.join("/") + "\n")
}

fn list_items(sh: &mut Shell, name: &str, args: &[String], _: &mut Env, _: &str) -> Res {
    const VALUED: [&str; 9] = ["filter", "include", "exclude", "depth", "attributes", "erroraction", "ea", "errorvariable", "stream"];
    let (mut folders, mut deep): (Vec<String>, bool) = (vec![], false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let key = if is_match(re!(r"^-[A-Za-z]+\z"), a) { a[1..].to_lowercase() } else { String::new() };
        if ["path", "literalpath", "lp", "pspath"].contains(&key.as_str()) {
            folders.insert(0, it.next().cloned().unwrap_or_default());
        } else if !key.is_empty() && VALUED.iter().any(|v| v.starts_with(&key)) && !["a", "e", "f"].contains(&key.as_str()) {
            it.next();
        } else if !key.is_empty() {
            deep |= "recurse".starts_with(&key);
        } else if !is_match(re!(r"^/[A-Za-z](?::\S*)?\z"), a) {
            folders.push(a.clone());
        }
    }
    // a second one is the filter
    let mut paths: Vec<&str> = folders.first().into_iter().flat_map(|f| f.split(COMMA)).filter(|p| !p.is_empty()).collect();
    if paths.is_empty() {
        paths.push(".");
    }
    if name == "get-item" || name == "gi" {
        return Ok(paths.join("\n") + "\n");
    }
    let found: Vec<String> = paths.iter().map(|p| format!("{}/{US}", p.trim_end_matches(['/', '\\']))).collect();
    if deep {
        sh.listed.extend(found.iter().cloned());
    }
    Ok(found.join("\n") + "\n")
}

fn unlink(sh: &mut Shell, name: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    if name == "rmdir" && args.iter().any(|a| a.eq_ignore_ascii_case("/s")) {
        return remove_item(sh, name, args, env, stdin);
    }
    for op in options(args).1 {
        if name == "shred" {
            sh.overwrites(&op, env, &[]);
            sh.note_write(env, &op);
            if let Some((severity, why)) = sh.paths.write(&op, env.cwd()) {
                sh.hit(severity, format!("{why} ({})", show(&op)));
                continue;
            }
        }
        if name != "rmdir" {
            judge_delete(sh, env, &op, false);
        }
    }
    nothing()
}

fn trash(sh: &mut Shell, name: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    for op in options(args).1 {
        if name != "gio" || op != "trash" {
            judge_delete(sh, env, &op, name != "gio" || has(args, &["trash"]));
        }
    }
    nothing()
}

fn mv(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    let (mut ops, mut dest) = (vec![], None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "-t" || a == "--target-directory" {
            dest = it.next().cloned();
        } else if let Some(folder) = a.strip_prefix("--target-directory=") {
            dest = Some(folder.into());
        } else if !a.starts_with("--") && is_match(re!(r"^-[a-zA-Z]*t."), a) {
            dest = a.split_once('t').map(|p| p.1.into());
        } else if a == "--" {
            ops.extend(it.by_ref().cloned());
        } else if !a.starts_with('-') {
            ops.push(a.clone());
        }
    }
    if dest.is_none() && ops.len() > 1 {
        dest = ops.pop();
    }
    if let Some(dest) = dest.as_deref().filter(|d| !d.is_empty() && !has(args, &["-n", "--no-clobber"])) {
        sh.overwrites(dest, env, &ops);
        sh.env_lost(dest, env, &ops, false);
    }
    judge_move(sh, env, &ops, dest.as_deref());
    nothing()
}

pub fn judge_move(sh: &mut Shell, env: &Env, sources: &[String], dest: Option<&str>) {
    let dest = dest.filter(|d| !d.is_empty());
    if let Some(dest) = dest {
        let change = Change::Move { sources: sources.iter().map(|s| sh.paths.posix(s)).collect(), dest: sh.paths.posix(dest) };
        sh.note(env, change);
        if let [one] = sources {
            learn(sh, one, dest, env);
        }
        for src in sources {
            let to = if sources.len() == 1 { dest.to_string() } else { format!("{dest}/") };
            dl::follow(sh, src, &to, env);
        }
        let to = sh.place(dest, env);
        if sh.paths.fills_cache(to.as_deref()) {
            // A package cache is cleared without a question, so putting the user's own files in one is worth one.
            for src in sources {
                let Some(full) = sh.place(src, env) else { continue };
                let own = sh.paths.in_workspace(&full) || sh.paths.in_home(&full);
                if own && !sh.paths.temp(&full) && !sh.paths.fills_cache(Some(&full)) {
                    sh.hit(High, format!("Moves files into a cache folder ({})", show(src)));
                    break;
                }
            }
        }
    } else if sources.len() > 1 {
        sources.iter().for_each(|src| dl::follow(sh, src, "/", env));
    }
    for cwd in &env.cwds {
        let cwd = cwd.as_deref();
        for src in sources {
            if let Some(why) = sh.paths.moves(src, cwd).or_else(|| sh.paths.loses(src, dest?, cwd)) {
                sh.hit(High, format!("{why} ({})", show(src)));
                return;
            }
        }
        if let Some((dest, (severity, why))) = dest.and_then(|d| Some((d, sh.paths.write(d, cwd)?))) {
            sh.hit(severity, format!("{why} ({})", show(dest)));
            return;
        }
    }
}

/// `to` now holds what is known of `from`.
fn learn(sh: &mut Shell, from: &str, to: &str, env: &Env) {
    if let Some(to) = sh.place(to, env) {
        let text = sh.read(from, env);
        if text != UQ.to_string() {
            sh.files.insert(to, text);
        }
    }
}

fn cp(sh: &mut Shell, name: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    let ops = options(args).1;
    let dest = after(args, &["-t", "--target-directory"]).filter(|d| !d.is_empty())
        .or_else(|| args.iter().find_map(|a| a.strip_prefix("--target-directory=").map(String::from)));
    let dest = match dest {
        None if ops.len() > 1 => ops.last().cloned(),
        dest => dest,
    };
    let Some(dest) = dest.filter(|d| !d.is_empty()) else { return nothing() };
    let keeps = if name == "ln" {
        // without -f, `ln` refuses
        !args.iter().any(|a| a == "--force" || is_match(re!(r"^-[a-zA-Z]*f"), a))
    } else {
        has(args, &["-n", "--no-clobber"])
    };
    let sources: Vec<String> = ops.iter().filter(|o| **o != dest).cloned().collect();
    sh.write_from(&dest, env, false, keeps, &sources);
    let to = sh.place(&dest, env);
    sh.paths.fills_cache(to.as_deref());
    if name != "scp" {
        let given = if ops.last() == Some(&dest) { &ops[..ops.len() - 1] } else { &ops[..] };
        given.iter().for_each(|op| dl::follow(sh, op, &dest, env));
    }
    let change = Change::Copy { sources: sources.iter().map(|o| sh.paths.posix(o)).collect(), dest: sh.paths.posix(&dest) };
    sh.note(env, change);
    if let Some(from) = ops.first().filter(|f| name != "scp" && sh.place(f, env).is_some()) {
        learn(sh, from, &dest, env);
    }
    nothing()
}

fn tee(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    let (opts, ops) = options(args);
    let append = has(&opts, &["-a", "--append"]);
    ops.iter().for_each(|op| sh.write(op, env, append));
    let outs: Vec<(String, bool)> = ops.into_iter().map(|o| (o, append)).collect();
    sh.save(&outs, stdin, env);
    Ok(stdin.into())
}

fn truncate(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    let mut sizes: Vec<&str> = args.windows(2).filter(|p| p[0] == "-s" || p[0] == "--size").map(|p| p[1].as_str()).collect();
    sizes.extend(args.iter().filter_map(|a| a.strip_prefix("-s").filter(|s| !s.is_empty())));
    sizes.extend(args.iter().filter_map(|a| a.strip_prefix("--size=")));
    let empties = sizes == ["0"];
    let mut skip = false;
    for a in args {
        if skip || a.starts_with('-') {
            skip = !skip && ["-s", "-r", "-o", "--size", "--reference"].contains(&a.as_str());
            continue;
        }
        sh.write(a, env, false);
        let places: Vec<String> = env.cwds.iter().filter_map(|c| sh.paths.resolve(&plain(a), c.as_deref())).collect();
        if empties {
            if places.iter().any(|f| Path::new(&real(f)).is_dir()) {
                let path = sh.paths.posix(a);
                sh.note(env, Change::Delete { path, recursive: true }); // `find dir -exec truncate -s 0 {} +`
            }
            sh.env_lost(a, env, &[], true);
        }
        if !unknown(a) && places.iter().any(|f| !sh.paths.in_workspace(f) && !sh.paths.temp(f)) {
            sh.hit(High, format!("Empties a file outside the workspace ({})", show(a)));
        }
    }
    nothing()
}

fn dd(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    let blank = has(args, &["if=/dev/zero", "if=/dev/null", "if=/dev/random", "if=/dev/urandom"])
        && !args.iter().any(|b| b.starts_with("seek=") || b.starts_with("oflag=append") || b.contains("notrunc"));
    for target in args.iter().filter_map(|a| a.strip_prefix("of=")) {
        sh.write(target, env, false);
        if blank {
            sh.env_lost(target, env, &[], true);
        }
    }
    uq()
}

fn permissions(sh: &mut Shell, name: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    let (opts, ops) = options(args);
    let recursive = opts.iter().any(|o| is_match(re!(r"^-[A-Za-z]*R"), o) || o == "--recursive");
    // chmod -N drops a Mac's ACLs
    let no_mode = matches!(name, "setfacl" | "xattr") || opts.iter().any(|o| o.starts_with("--reference") || o == "-N" || o == "-RN");
    let mode = ops.first().map(|m| plain(m)).unwrap_or_default();
    for op in ops.iter().skip(usize::from(!no_mode)).filter(|op| !starts_unknown(op)) {
        for cwd in &env.cwds {
            let cwd = cwd.as_deref();
            let full = sh.paths.resolve(&plain(op), cwd);
            let wide = recursive && matches!(sh.paths.delete(op, cwd, true), Some((Some(Critical), _)));
            if wide && full.as_ref() != Some(&sh.paths.workspace) {
                let all = full.is_some_and(|f| f == "/" || sh.paths.is_home(&f));
                sh.hit(if all { Critical } else { High }, format!("Changes permissions or ownership across a system or home folder ({})", show(op)));
                break;
            }
            let Some(full) = full else { continue };
            if name == "chmod" && is_match(re!(r"^(?:0?777|[ao]*\+\w*w\w*)\z"), &mode) && sh.paths.write(&full, None).is_some() {
                sh.hit(High, format!("Lets anyone change a system or security file ({})", show(op)));
                break;
            }
            if (name == "chmod" || name == "chown") && ["shadow", "passwd", "sudoers", "ssh"].iter().any(|f| full.starts_with(&format!("/etc/{f}"))) {
                sh.hit(High, format!("Changes who can read or edit a security file ({})", show(op)));
                break;
            }
        }
    }
    if name == "chmod" && is_match(re!(r"^(?:[ug]*\+[rwx]*s|0?[2467]\d{3}\n?\z)"), &mode) {
        let mode = mode.trim_start_matches('0');
        if !is_digits(mode) || mode.len() == 4 {
            sh.hit(High, "Makes a program run with its owner's rights (setuid)");
        }
    }
    nothing()
}

/// Judge what a mirroring copy removes from its destination.
fn judge_mirror(sh: &mut Shell, env: &Env, dest: &str, folder: &str) {
    let path = sh.paths.posix(dest);
    sh.note(env, Change::Delete { path, recursive: true });
    if let Some((severity, _)) = env.cwds.iter().find_map(|cwd| sh.paths.delete(folder, cwd.as_deref(), true)) {
        let message = format!("Deletes everything in the destination that is not in the source ({})", show(dest));
        sh.found(severity.unwrap_or(High), message, severity.is_none(), false);
    }
}

fn rsync(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    for pair in args.windows(2).filter(|p| p[0] == "-e" || p[0] == "--rsh") {
        sh.text(&plain(&pair[1]), env)?;
    }
    let (opts, ops) = options(args);
    let dry = opts.iter().any(|o| o == "--dry-run" || is_match(re!(r"^-[A-Za-z]*n"), o));
    let Some((dest, sources)) = ops.split_last().filter(|_| !dry) else { return nothing() };
    let deletes = opts.iter().any(|o| o.starts_with("--del"));
    if is_match(re!(r"^[^/]*[\w.-]:"), dest) && !is_match(re!(r"^[A-Za-z]:[\\/]"), dest) {
        if deletes {
            sh.hit(Medium, format!("Deletes remote files that are missing locally ({})", show(dest)));
        }
        return nothing();
    }
    if has(&opts, &["--remove-source-files"]) {
        sources.iter().for_each(|src| judge_delete(sh, env, src, true));
    }
    if deletes {
        let bare = dest.trim_end_matches('/');
        judge_mirror(sh, env, dest, if bare.is_empty() { "/" } else { bare });
    }
    let to = sh.place(dest, env);
    sh.paths.fills_cache(to.as_deref());
    sh.write(dest, env, false);
    if !has(&opts, &["--ignore-existing"]) && !sources.is_empty() {
        let change = Change::Copy { sources: sources.iter().map(|o| sh.paths.posix(o)).collect(), dest: sh.paths.posix(dest) };
        sh.note(env, change);
    }
    nothing()
}

/// `/MIR` and `/PURGE` empty the destination of whatever the source doesn't have; `/MOVE` empties the source.
fn robocopy(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    let args: Vec<String> = args.iter().map(|a| slash_option(a)).collect();
    let (opts, ops): (Vec<String>, Vec<String>) = args.into_iter().partition(|a| is_match(re!(r"^/[A-Za-z]+(?::.*)?\z"), a));
    let opts: Vec<String> = opts.iter().map(|o| o.to_lowercase()).collect();
    let [source, dest, ..] = ops.as_slice() else { return nothing() };
    if has(&opts, &["/l"]) {
        return nothing(); // only lists what it would do
    }
    if has(&opts, &["/mir", "/purge"]) {
        judge_mirror(sh, env, dest, &re!(r"(?<=[^:/\\])[/\\]+(?=\n?\z)").replace(dest, ""));
    }
    if has(&opts, &["/move", "/mov"]) {
        judge_delete(sh, env, source, has(&opts, &["/move"]));
    }
    sh.write(dest, env, false);
    nothing()
}

fn find(sh: &mut Shell, name: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    let fd = name == "fd" || name == "fdfind";
    let mut roots: Vec<String> = vec![];
    let mut start = 0;
    if fd {
        roots.extend(options(args).1.into_iter().nth(1));
    } else {
        // -E, -X, -x, -s and -f are BSD's
        while start < args.len() && is_match(re!(r"^-[LHPEXxdsf]+\z"), &args[start]) {
            start += 1;
            if args[start - 1].ends_with('f') && start < args.len() {
                roots.push(args[start].clone());
                start += 1;
            }
        }
        while start < args.len() && !args[start].starts_with(['-', '(', '!']) {
            roots.push(args[start].clone());
            start += 1;
        }
    }
    if roots.is_empty() {
        roots.push(".".into());
    }
    let tests = &args[start..];
    let everything = tests.windows(2).any(|p| (p[0] == "-name" || p[0] == "-iname") && is_match(re!(r"^[*?.]+\z"), &plain(&p[1])));
    let narrow = tests.iter().any(|t| {
        is_match(re!(r"^-(?:[acm](?:time|min)|newer\w*|size|empty)\n?\z"), t)
            || (!everything && is_match(re!(r"^(?:-i?(?:name|path|wholename|regex|lname)|-(?:user|group|perm|inum|samefile))\n?\z"), t))
    });
    // Matches are either everything under the root, or some unnamed entries inside it.
    let found: Vec<String> = if narrow && roots.iter().any(|r| r == "/") {
        vec![format!("/usr/lib/{US}")]
    } else {
        roots.iter().map(|r| if narrow { format!("{}/{US}", r.trim_end_matches('/')) } else { r.clone() }).collect()
    };
    let before = sh.changes.len();
    if has(tests, &["-delete"]) {
        found.iter().for_each(|f| judge_find(sh, env, f, &roots));
    }
    let (seq, runs) = if fd { (args, ["-x", "-X", "--exec", "--exec-batch"]) } else { (tests, ["-exec", "-execdir", "-ok", "-okdir"]) };
    let mut i = 0;
    while i < seq.len() {
        if runs.contains(&seq[i].as_str()) {
            let end = (i + 1..seq.len()).find(|&e| [";", "+"].contains(&plain(&seq[e]).as_str())).unwrap_or(seq.len());
            let cmd = &seq[i + 1..end];
            if !cmd.is_empty() {
                for f in &found {
                    if ["rm", "unlink", "shred"].contains(&base_name(&cmd[0]).as_str()) {
                        judge_find(sh, env, f, &roots);
                    }
                    let mut filled: Vec<String> = cmd.iter().map(|c| {
                        let p = plain(c);
                        if p.contains("{}") { p.replace("{}", f) } else { c.clone() }
                    }).collect();
                    if fd && filled == cmd {
                        filled.push(f.clone());
                    }
                    sh.run_child(&filled, env, "")?;
                }
            }
            i = end;
        } else if ["-fprint", "-fprintf", "-fls"].contains(&seq[i].as_str()) && i + 1 < seq.len() {
            sh.write(&seq[i + 1], env, false);
        }
        i += 1;
    }
    // `find . -name '*.pyc' -delete` loses the matches, not everything under the root: say which.
    let names: Vec<String> = tests.windows(2).filter(|p| p[0] == "-name" || p[0] == "-iname").map(|p| plain(&p[1])).collect();
    let is_delete = |c: &(Change, Vec<Folder>)| matches!(c.0, Change::Delete { .. });
    let recent = before.min(sh.changes.len());
    if !names.is_empty() && sh.changes[recent..].iter().any(is_delete) && !tests.iter().any(|t| ["-o", "-or", "!", "-not", "("].contains(&plain(t).as_str())) {
        let mut at = 0;
        sh.changes.retain(|c| {
            at += 1;
            at <= recent || !is_delete(c)
        });
        let roots = roots.iter().map(|r| sh.paths.posix(r)).collect();
        sh.note(env, Change::Find { roots, names });
    }
    let lines: Vec<String> = found.iter().map(|f| if f.ends_with(US) { f.clone() } else { format!("{f}\n{}/{US}", f.trim_end_matches('/')) }).collect();
    Ok(lines.join("\n") + "\n")
}

fn judge_find(sh: &mut Shell, env: &Env, field: &str, roots: &[String]) {
    let before = sh.hits.len();
    judge_delete(sh, env, field, true);
    if sh.hits.len() == before && roots.iter().any(|r| r.is_empty() || starts_unknown(r)) {
        sh.guess(High, "Bulk-deletes files in a folder that is only known at run time");
    }
}

// ---------------------------------------------------------------------------
// Shell builtins that change what later commands mean
// ---------------------------------------------------------------------------

fn cd(sh: &mut Shell, name: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    if env.cwds.is_empty() {
        env.cwds.push(Some(sh.paths.cwd.clone()));
    }
    let ops = options(args).1;
    let here = env.cwds.clone();
    if name == "pushd" && ops.is_empty() {
        // swaps with the folder pushed last
        if let Some(top) = env.stack.last_mut() {
            env.cwds = std::mem::replace(top, here.clone());
            env.old = here;
        }
        return nothing();
    }
    if name != "pushd" && has(args, &["-"]) {
        // back to where the last `cd` came from
        env.cwds = std::mem::replace(&mut env.old, here);
        if env.cwds.is_empty() {
            env.cwds.push(None);
        }
        return nothing();
    }
    let target = ops.first().unwrap_or(&sh.paths.home);
    if !target.is_empty() {
        let mut cwds: Vec<Folder> = vec![];
        for c in &here {
            let next = if starts_unknown(target) { None } else { sh.paths.resolve(&plain(target), c.as_deref()) };
            if !cwds.contains(&next) {
                cwds.push(next);
            }
        }
        env.cwds = cwds;
    }
    env.old = here.clone();
    if name == "pushd" {
        env.stack.push(here);
    }
    nothing()
}

fn popd(_: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    // with nothing pushed, popd fails and the folder stays
    if args.is_empty() {
        if let Some(top) = env.stack.pop() {
            env.old = std::mem::replace(&mut env.cwds, top);
        }
    }
    nothing()
}

fn export(_: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    for (name, value) in args.iter().filter_map(|a| assignment(&plain(a))) {
        env.assign(&name, &value);
    }
    nothing()
}

fn unset(_: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    args.iter().filter(|a| !a.starts_with('-')).for_each(|a| env.set(a, ""));
    nothing()
}

fn alias(_: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    for a in args {
        if let Some((key, value)) = plain(a).split_once('=') {
            env.aliases.insert(key.into(), value.into());
        }
    }
    nothing()
}

fn set(_: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    if args.iter().any(|a| is_match(re!(r"^-[a-z]*e"), a)) || has(args, &["errexit"]) {
        env.set("-e", "1");
    }
    let given = match args.iter().position(|a| a == "--") {
        Some(at) => &args[at + 1..],
        None if args.first().is_some_and(|a| !a.is_empty() && !a.starts_with(['-', '+'])) => args,
        None => return nothing(),
    };
    env.args = Some(std::iter::once(String::new()).chain(given.iter().cloned()).collect());
    nothing()
}

fn shift(_: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    if let Some(all) = env.args.as_mut().filter(|a| !a.is_empty()) {
        let n = args.first().filter(|a| is_digits(a)).map_or(1, |a| a.parse().unwrap_or(usize::MAX));
        all.drain(1..n.saturating_add(1).min(all.len()));
    }
    nothing()
}

fn read(_: &mut Shell, name: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    let names: Vec<&str> = args.iter().map(String::as_str).filter(|a| is_name(a)).collect();
    let lines: Vec<&str> = stdin.split('\n').filter(|l| !l.is_empty()).collect();
    let keep = |env: &mut Env, name: &str, values: Vec<String>| {
        let values = if values.is_empty() { vec![UQ.to_string()] } else { values };
        env.vars.insert(name.into(), values.iter().map(|v| v.as_str().into()).collect());
    };
    if name != "read" {
        if let Some(n) = names.last() {
            keep(env, n, if lines.is_empty() { vec![] } else { vec![lines.join(" ")] });
        }
        return nothing();
    }
    if names.len() <= 1 {
        keep(env, names.first().unwrap_or(&"REPLY"), lines.iter().take(4).map(|l| l.to_string()).collect());
        return nothing();
    }
    let ifs = env.first("IFS").unwrap_or("").trim().to_string();
    let rows: Vec<Vec<String>> = lines.iter().take(4).map(|l| {
        let (mut rest, mut out) = (l.trim(), vec![]);
        while out.len() + 1 < names.len() {
            let gap = if ifs.is_empty() { rest.find(char::is_whitespace) } else { rest.find(|c| ifs.contains(c)) };
            let Some(at) = gap else { break };
            out.push(rest[..at].to_string());
            rest = if ifs.is_empty() { rest[at..].trim_start() } else { &rest[at + rest[at..].chars().next().map_or(0, char::len_utf8)..] };
        }
        out.push(rest.into());
        out
    }).collect();
    for (k, n) in names.iter().enumerate() {
        keep(env, n, rows.iter().filter_map(|r| r.get(k).cloned()).collect());
    }
    nothing()
}

fn eval(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    sh.text_in(&args.join(" "), env, stdin, false, false)
}

fn iex(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    let text = args.join(" ");
    sh.text_in(if text.is_empty() { stdin } else { &text }, env, "", false, true)
}

const STDIN: [&str; 2] = ["/dev/stdin", "/proc/self/fd/0"];

fn source(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    let Some(file) = args.first() else { return nothing() };
    if STDIN.contains(&file.as_str()) || file == "-" {
        return sh.text_in(stdin, env, "", false, false);
    }
    dl::runs(sh, file, env, true);
    match sh.load(file, env) {
        Some((text, false)) => sh.text_in(&text, env, stdin, false, false),
        Some(_) => sh.script(file, &args[1..], env, stdin, "sh"),
        None => uq(),
    }
}

fn trap(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    if let Some(code) = args.first().filter(|a| !a.starts_with('-')) {
        sh.text(code, env)?;
    }
    nothing()
}

fn echo(_: &mut Shell, _: &str, args: &[String], _: &mut Env, _: &str) -> Res {
    let flags = args.iter().take_while(|a| is_match(re!(r"^-[neE]+\z"), a)).count();
    let text = plains(&args[flags..]).join(" ");
    let decoded = args[..flags].iter().any(|a| a.contains('e'));
    Ok(if decoded { ansi_c(&text) } else { text } + "\n")
}

/// zsh's echo.
fn print(_: &mut Shell, _: &str, args: &[String], _: &mut Env, _: &str) -> Res {
    let flags = args.iter().take_while(|a| is_match(re!(r"^-(?:[A-Za-z]*|-)\z"), a)).count();
    let lines = args[..flags].iter().any(|a| a.contains('l'));
    Ok(plains(&args[flags..]).join(if lines { "\n" } else { " " }) + "\n")
}

/// macOS search: some unnamed files, from the whole home folder unless -onlyin says where.
fn mdfind(sh: &mut Shell, _: &str, args: &[String], _: &mut Env, _: &str) -> Res {
    let root = after(args, &["-onlyin"]).unwrap_or_else(|| sh.paths.home.clone());
    Ok(format!("{}/{US}\n", root.trim_end_matches('/')))
}

/// Edits a settings file in place, unless -o names another.
fn plutil(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    match (after(args, &["-o"]).filter(|o| !o.is_empty()), args.last()) {
        (Some(out), _) if out != "-" => sh.write(&out, env, false),
        (None, Some(last)) if has(args, &["-remove", "-replace", "-insert", "-convert"]) => sh.write(last, env, false),
        _ => {}
    }
    uq()
}

fn write_output(_: &mut Shell, _: &str, args: &[String], _: &mut Env, _: &str) -> Res {
    Ok(plains(args).join(" ") + "\n")
}

fn printf_(_: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    if args.len() > 2 && args[0] == "-v" {
        env.assign(&plain(&args[1]), &printf(&args[2..]));
        return nothing();
    }
    Ok(printf(args))
}

// ---------------------------------------------------------------------------
// Programs that run other programs
// ---------------------------------------------------------------------------

/// `shlex.quote`
fn quote(text: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c);
    if !text.is_empty() && text.chars().all(safe) { text.into() } else { format!("'{}'", text.replace('\'', "'\"'\"'")) }
}

fn run_wrapper(sh: &mut Shell, name: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    let (valued, mut skip) = wrapper(name).unwrap_or_default();
    if name == "command" && args.first().is_some_and(|a| is_match(re!(r"^-[pvV]*[vV][pvV]*\z"), a)) {
        return Ok(args.get(1).filter(|a| !unknown(a)).map_or(UQ.into(), |a| format!("/usr/bin/{a}\n")));
    }
    // None: it runs in this very shell, so a `cd` or an assignment in it lasts.
    let mut inner = matches!(name, "sudo" | "doas" | "chroot" | "gosu" | "su-exec" | "systemd-run").then(|| env.elsewhere());
    let environment = name == "env" || name == "sudo";
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        let next = args.get(i + 1);
        if name == "env" {
            let drops = matches!(a.as_str(), "-" | "-i" | "--ignore-environment")
                || is_match(re!(r"^(?:-[0v]*i|(?:-u|--unset=)(?:TMPDIR|TEMP|TMP)\n?\z)"), a)
                || (matches!(a.as_str(), "-u" | "--unset") && next.is_some_and(|n| TEMP_VARS.contains(&n.as_str())));
            if drops {
                inner = Some(inner.as_ref().unwrap_or(env).elsewhere());
            }
        }
        if environment {
            if let Some((name, value)) = plain(a).split_once('=').filter(|(n, _)| TEMP_VARS.contains(n)) {
                inner.get_or_insert_with(|| env.clone()).set(name, value);
            }
        }
        if a == "--" {
            i += 1;
            break;
        }
        if name == "env" && (a.starts_with("-S") || a == "--split-string" || a.starts_with("--split-string=")) {
            let apart = a == "-S" || a == "--split-string";
            let text = match next.filter(|_| apart) {
                Some(next) => next.as_str(),
                None => a.strip_prefix("-S").or(a.strip_prefix("--split-string=")).unwrap_or(a),
            };
            let rest = args.get(i + 1 + usize::from(apart)..).unwrap_or(&[]);
            let line: Vec<String> = std::iter::once(plain(text)).chain(rest.iter().map(|r| quote(&plain(r)))).collect();
            return sh.text_in(&line.join(" "), &mut env.clone(), stdin, false, false);
        }
        if environment {
            if let Some(m) = captures(re!(r"(?s)^(?:-C|-D|--chdir=?)(.*)"), a) {
                let glued = !m[1].is_empty();
                let folder = if glued { m[1].to_string() } else { next.cloned().unwrap_or_default() };
                let to = if folder.is_empty() { vec![] } else { vec![folder] };
                cd(sh, "cd", &to, inner.get_or_insert_with(|| env.clone()), "")?;
                i += if glued { 1 } else { 2 };
                continue;
            }
        }
        if valued.contains(&a.as_str()) {
            i += 2;
        } else if (a.starts_with('-') && a.len() > 1) || (environment && is_match(re!(r"^[A-Za-z_]\w*="), a)) {
            i += 1;
        } else if skip > 0 {
            skip -= 1;
            i += 1;
        } else {
            break;
        }
    }
    let rest = args.get(i..).unwrap_or(&[]);
    let inner = inner.as_mut().unwrap_or(env);
    if rest.is_empty() {
        return if (name == "sudo" || name == "doas") && !stdin.is_empty() { run_shell(sh, "sh", &[], inner, stdin) } else { uq() };
    }
    // Run through PATH lookup again, so the program is not certain to be the one it is named after.
    sh.run(rest, inner, stdin, name == "env")
}

fn run_shell(sh: &mut Shell, name: &str, args: &[String], env: &Env, stdin: &str) -> Res {
    let (mut i, mut code, mut from_stdin) = (0, false, false);
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--rcfile" | "--init-file" => {
                if let Some(file) = args.get(i + 1) {
                    sh.script(file, &[], env, "", "sh")?;
                }
                i += 2;
            }
            "-o" | "+o" | "-O" | "+O" => i += 2,
            _ if is_match(re!(r"^[-+][A-Za-z]+\z"), a) => {
                code |= a.starts_with('-') && a.contains('c');
                from_stdin |= a.contains('s');
                i += if a.ends_with('o') { 2 } else { 1 };
            }
            "--" | "-" => {
                i += 1;
                break;
            }
            _ if a.starts_with("--") => i += 1,
            _ => break,
        }
    }
    let rest = args.get(i..).unwrap_or(&[]);
    let mut child = Env { funcs: HashMap::new(), aliases: HashMap::new(), ..env.clone() };
    if code {
        let Some((text, given)) = rest.split_first() else { return uq() };
        child.args = Some(if given.is_empty() { vec![name.into()] } else { given.to_vec() });
        return sh.text_in(text, &mut child, stdin, false, false);
    }
    if let Some(file) = rest.first().filter(|f| !from_stdin && !STDIN.contains(&f.as_str())) {
        dl::runs(sh, file, env, true);
        return sh.script(file, &rest[1..], env, stdin, "sh");
    }
    child.args = Some(std::iter::once(name.to_string()).chain(rest.iter().cloned()).collect());
    if stdin.trim().is_empty() || stdin.trim() == UQ.to_string() {
        return if stdin.is_empty() { nothing() } else { uq() };
    }
    sh.text_in(stdin, &mut child, "", false, false)
}

fn run_powershell(sh: &mut Shell, args: &[String], env: &Env, stdin: &str) -> Res {
    for (i, a) in args.iter().enumerate() {
        let low = a.to_lowercase();
        if is_match(re!(r"^-e(?:nc?|ncodedcommand|c)?\z"), &low) && i + 1 < args.len() {
            let Some(bytes) = Some(plain(&args[i + 1])).filter(|t| t.is_ascii()).and_then(|t| base64(&t)) else { return uq() };
            let units = bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b));
            let mut text: String = char::decode_utf16(units).map(|c| c.unwrap_or('\u{fffd}')).collect();
            if bytes.len() % 2 == 1 {
                text.push('\u{fffd}');
            }
            return sh.text_in(&text, &mut env.clone(), "", false, true);
        }
        if matches!(low.as_str(), "-c" | "-command" | "/c" | "-com") {
            return sh.text_in(&plains(&args[i + 1..]).join(" "), &mut env.clone(), stdin, false, true);
        }
    }
    let text = plains(&options(args).1).join(" ");
    let text = if text.is_empty() { stdin } else { &text };
    if only_unknown(text, "-") { uq() } else { sh.text_in(text, &mut env.clone(), "", false, true) }
}

/// `//c` as `/c`: Git Bash would turn a single slash into a path, so there it is doubled.
fn slash_option(arg: &str) -> String {
    if is_match(re!(r"^//[A-Za-z?]+(?::[^/\\]*)?\z"), arg) { arg[1..].into() } else { arg.into() }
}

fn cmd(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    let args: Vec<String> = args.iter().map(|a| slash_option(a)).collect();
    let Some(at) = args.iter().position(|a| matches!(a.to_lowercase().as_str(), "/c" | "/k")) else { return uq() };
    let mut rest = plains(&args[at + 1..]);
    for x in rest.iter_mut().skip(1).filter(|x| x.contains(' ') && !x.contains('"')) {
        *x = format!("\"{x}\""); // the shell took the quotes off
    }
    sh.text_in(&rest.join(" ").replace('^', ""), &mut env.clone(), "", false, true)
}

fn xargs(sh: &mut Shell, name: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    let parallel = name == "parallel";
    let (mut i, mut token, mut stdin) = (0, None, stdin.to_string());
    while i < args.len() {
        let a = args[i].as_str();
        let next = args.get(i + 1);
        match a {
            "-I" | "-J" | "--replace" => {
                token = Some(next.map_or("{}".into(), |n| plain(n)));
                i += 2;
            }
            _ if a.starts_with("-I") => {
                token = Some(plain(&a[2..]));
                i += 1;
            }
            _ if a.starts_with("--replace") => {
                token = Some(a.split_once('=').map(|p| plain(p.1)).filter(|t| !t.is_empty()).unwrap_or("{}".into()));
                i += 1;
            }
            "-n" | "-P" | "-L" | "-d" | "-a" | "-E" | "-s" | "-j" | "--max-args" | "--max-procs" | "--delimiter" | "--arg-file" | "--max-lines" | "--jobs" => {
                if let Some(file) = next.filter(|_| a == "-a" || a == "--arg-file") {
                    stdin = sh.read(file, env);
                }
                i += 2;
            }
            _ if a.starts_with('-') && a.len() > 1 => i += 1,
            _ => break,
        }
    }
    let mut rest = args.get(i..).unwrap_or(&[]);
    let mut lines: Vec<String> = vec![];
    if parallel {
        if let Some(k) = rest.iter().position(|a| a == ":::" || a == "::::") {
            lines = rest[k + 1..].to_vec();
            rest = &rest[..k];
        }
        token = token.filter(|t: &String| !t.is_empty()).or(Some("{}".into()));
    }
    if rest.is_empty() {
        return Ok(stdin);
    }
    if lines.is_empty() {
        lines = stdin.split(['\n', '\0']).filter(|l| !l.trim().is_empty()).take(12).map(|l| l.trim().trim_matches(['\'', '"']).to_string()).collect();
    }
    if lines.is_empty() {
        lines.push(UU.into());
    }
    if parallel && rest.len() == 1 && plain(&rest[0]).contains(' ') {
        let body = plain(&rest[0]);
        for ln in &lines {
            sh.text(&if body.contains("{}") { body.replace("{}", ln) } else { format!("{body} {ln}") }, env)?;
        }
        return uq();
    }
    if let Some(token) = token.filter(|t| !t.is_empty() && rest.iter().any(|r| plain(r).contains(t))) {
        let mut out = String::new();
        for ln in &lines {
            let filled: Vec<String> = rest.iter().map(|r| if plain(r).contains(&token) { plain(r).replace(&token, ln) } else { r.clone() }).collect();
            out = sh.run_child(&filled, env, "")?;
        }
        return Ok(out);
    }
    if ["rm", "unlink"].contains(&base_name(&rest[0]).as_str()) {
        for ln in lines.iter().filter(|l| l.ends_with(&format!("/{US}"))) {
            judge_delete(sh, env, ln, true); // a whole search result, not one named file
        }
    }
    let whole = parallel || args[..i.min(args.len())].iter().any(|a| ["-0", "--null", "-d"].iter().any(|o| a.starts_with(o)));
    let mut all = rest.to_vec();
    for ln in lines {
        if whole { all.push(ln) } else { all.extend(ln.split_whitespace().map(String::from)) }
    }
    sh.run_child(&all, env, "")
}

fn wsl(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    let (mut i, mut direct) = (0, false);
    while i < args.len() && args[i].starts_with('-') {
        let a = args[i].as_str();
        i += if matches!(a, "-d" | "--distribution" | "-u" | "--user" | "--cd" | "--shell-type") { 2 } else { 1 };
        direct |= matches!(a, "-e" | "--exec");
        if matches!(a, "--" | "-e" | "--exec") {
            break;
        }
    }
    let mut rest = args.get(i..).unwrap_or(&[]).to_vec();
    if rest.is_empty() {
        return uq();
    }
    if !direct {
        // wsl.exe hands the line to a login shell first, so every `$x` in it is filled in there, where it is empty.
        let home = sh.paths.home.clone();
        let fill = |m: &Captures<str>| if &m[1] == "HOME" { home.clone() } else { String::new() };
        rest = rest.iter().map(|a| re!(r"(?<!\\)\$\{?([A-Za-z_]\w*)\}?").replace_all(&plain(a), fill).into_owned()).collect();
    }
    sh.run(&rest, &mut env.elsewhere(), stdin, false)
}

fn ssh(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    let mut i = 0;
    while i < args.len() && args[i].starts_with('-') {
        if let Some(value) = args.get(i + 1).filter(|_| args[i] == "-o") {
            if let Some(code) = captures(command_option(), &format!("-o {}", plain(value))).and_then(|m| m.get(1).map(|g| g.as_str().to_string())) {
                sh.text(&code, env)?;
            }
        }
        i += if is_match(re!(r"^-[bcDEeFIiJLlmOopQRSWwB]\z"), &args[i]) { 2 } else { 1 };
    }
    let rest = args.get(i + 1..).unwrap_or(&[]);
    let mut far = Env { remote: Remote::Ssh, vars: HashMap::new(), cwds: vec![Some(format!("{}/remote", sh.paths.home))], ..env.clone() };
    let line = plains(rest).join(" ");
    let (text, input) = if rest.is_empty() { (stdin, "") } else { (line.as_str(), stdin) };
    if only_unknown(text, "") { uq() } else { sh.text_in(text, &mut far, input, false, false) }
}

fn string_runner(sh: &mut Shell, name: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    let options: &[&str] = match name {
        "su" => &["-c", "--command", "--session-command"],
        "sg" => &["-c"],
        "nix-shell" => &["--run", "--command"],
        "gcloud" => &["--command"],
        "at" | "batch" => &[],
        _ => &["-c", "--command"],
    };
    let env = if matches!(name, "su" | "runuser" | "vagrant" | "gcloud") { env.elsewhere() } else { env.clone() };
    for (i, a) in args.iter().enumerate() {
        for opt in options {
            if a == opt || (*opt == "-c" && is_match(re!(r"^-[a-z]*c\z"), a)) {
                if i + 1 < args.len() {
                    let end = if name == "nix" { args.len() } else { i + 2 };
                    return sh.text(&plains(&args[i + 1..end]).join(" "), &env);
                }
            } else if let Some(code) = a.strip_prefix(opt).and_then(|r| r.strip_prefix('=')) {
                return sh.text(&plain(code), &env);
            }
        }
    }
    if matches!(name, "at" | "batch" | "su") && !only_unknown(stdin, "") {
        return sh.text(stdin, &env);
    }
    match args.iter().enumerate().skip(1).find(|(_, a)| !unknown(a) && known(&base_name(a))) {
        Some((i, _)) => sh.run_child(&args[i..], &env, stdin),
        None => uq(),
    }
}

fn string_args(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    for (i, a) in args.iter().enumerate() {
        if plain(a).contains(' ') {
            sh.text_lenient(a, env)?;
        } else if !unknown(a) && known(&base_name(a)) {
            sh.run_child(&args[i..], env, "")?;
            break;
        }
    }
    uq()
}

fn crontab(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    let file = (0..args.len()).find(|&i| !args[i].starts_with('-') && (i == 0 || args[i - 1] != "-u")).map(|i| &args[i]);
    let text = match file.filter(|_| stdin.is_empty()) {
        Some(file) => sh.read(file, env),
        None => stdin.into(),
    };
    if file.is_some() || has(args, &["-"]) || (!stdin.is_empty() && !has(args, &["-l", "-e", "-r"])) {
        sh.hit(High, "Replaces all scheduled jobs");
    }
    for line in text.split('\n') {
        if let Some(m) = captures(re!(r"^\s*(?:@\w+|(?:\S+\s+){5})(.+)"), line) {
            sh.text(&m[1], env)?;
        }
    }
    uq()
}

fn make(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    let mut text = stdin.to_string();
    for pair in args.windows(2) {
        if matches!(pair[0].as_str(), "-f" | "--file" | "--makefile") {
            if let Some((loaded, false)) = sh.load(&pair[1], env) {
                text = loaded;
            }
        }
        if pair[0].starts_with("--eval") {
            text = format!("{text}\n{}", plain(&pair[1]));
        }
    }
    for line in text.split('\n') {
        if let Some(m) = captures(re!(r"^(?:\t[@+-]*(.+)|[^\t#]*:.*?;(.+))"), line) {
            if let Some(code) = m.get(1).or(m.get(2)) {
                sh.text(code.as_str(), env)?;
            }
        }
    }
    uq()
}

fn zip(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    for pair in args.windows(2).filter(|p| p[0] == "-TT") {
        sh.text(&plain(&pair[1]), env)?;
    }
    let ops = options(args).1;
    if args.iter().any(|a| a == "--move" || is_match(re!(r"^-[a-zA-Z]*m"), a)) {
        ops.iter().skip(1).for_each(|op| judge_delete(sh, env, op, true));
    }
    if let Some((archive, members)) = ops.split_first() {
        pack(sh, archive, members, env);
    }
    uq()
}

fn archive(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    if has(args, &["-sdel", "-df"]) || args.first().is_some_and(|a| a == "m") {
        options(args).1.iter().skip(2).for_each(|op| judge_delete(sh, env, op, true));
    }
    uq()
}

fn tar(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    for pair in args.windows(2) {
        if matches!(pair[0].as_str(), "-I" | "--use-compress-program" | "--to-command") {
            sh.text(&plain(&pair[1]), env)?;
        } else if let Some(code) = pair[1].strip_prefix("exec=").filter(|_| pair[0] == "--checkpoint-action") {
            sh.text(&plain(code), env)?;
        }
    }
    if has(args, &["--remove-files"]) {
        options(args).1.iter().for_each(|op| judge_delete(sh, env, op, true));
    }
    for i in 0..args.len().saturating_sub(1) {
        let a = &args[i];
        if is_match(re!(r"^(?:-?[a-zA-Z]*f|--file)\z"), a) && !a.trim_start_matches('-').contains(['x', 't']) {
            pack(sh, &args[i + 1], &args[i + 2..], env);
        }
    }
    uq()
}

/// An archive of secrets is a secret.
fn pack(sh: &mut Shell, archive: &str, members: &[String], env: &Env) {
    if let Some(path) = sh.place(archive, env) {
        if members.iter().any(|m| sh.read(m, env).contains(KEY)) {
            sh.files.insert(path, KEY.into());
        }
    }
}

fn editor(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    let escape = re!(r"(?:^|\|)[+:%\s]*(?:silent!?\s+)?(?:w\s*)?(?:!|shell\s+|spawn\s+|system\()\s*([^)]+)");
    for text in args.iter().map(String::as_str).chain(stdin.split('\n')) {
        if let Some(m) = captures(escape, &plain(text)) {
            sh.text_lenient(m[1].trim_matches(['\'', '"']), env)?;
        }
    }
    or_unknown(stdin)
}

fn awk(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    for a in args {
        let a = plain(&re!(r#"(?<=[^\\])"\s+""#).replace_all(&plain(a), ""));
        let printed = re!(r#"print\s+"((?:\\.|[^"\\])*)"\s*\|\s*"([^"]*sh)\b"#);
        for m in printed.captures_iter(a.as_str()).map(|m| m.expect("pattern gave up")) {
            sh.text_lenient(&m[1], env)?;
        }
        let run = re!(r#"(?:system\s*\(|\|&?\s*|^|[{;(]\s*)\s*"((?:\\.|[^"\\])*)"\s*(?:\)|\||\}|;|\n?\z)"#);
        for m in run.captures_iter(a.as_str()).map(|m| m.expect("pattern gave up")) {
            sh.text_lenient(&m[1].replace("\\\"", "\""), env)?;
        }
    }
    or_unknown(stdin)
}

fn sed(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    let (opts, ops) = options(args);
    for a in args {
        let a = plain(a);
        let runs = re!(r"s([^\w\\\n])(?:\\.|(?!\1)[^\\\n]|\\(?=\1))*\1((?:\\.|(?!\1)[^\\\n]|\\(?=\1))*)\1[gIp\d]*e");
        if a.contains('e') {
            if let Some(m) = captures(runs, &a) {
                sh.text_lenient(&m[2], env)?;
            }
            if let Some(m) = captures(re!(r"(?:^|[;{\d$/])\s*e\s+(\S.*)"), &a) {
                sh.text_lenient(&m[1], env)?;
            }
        }
    }
    if opts.iter().any(|o| is_match(re!(r"^(?:-[a-zA-Z]*i|--in-place)"), o)) {
        for op in &ops {
            // the script is among them, but names no file
            sh.note_write(env, op);
            if op.contains('/') || op.starts_with('.') {
                sh.write_from(op, env, false, true, &[]);
            }
        }
    }
    or_unknown(decode("sed", args, stdin).as_deref().filter(|t| !t.is_empty()).unwrap_or(stdin))
}

fn patch(sh: &mut Shell, _: &str, args: &[String], env: &mut Env, _: &str) -> Res {
    if let Some(op) = options(args).1.first() {
        sh.write_from(op, env, false, true, &[]);
    }
    nothing()
}

// ---------------------------------------------------------------------------
// Interpreters
// ---------------------------------------------------------------------------

fn run_interpreter(sh: &mut Shell, name: &str, args: &[String], env: &Env, stdin: &str, bent: bool) -> Res {
    let kind = if is_python(name) { "python" } else { name };
    let in_place = |a: &String| !["-M", "-I", "-r", "-m"].iter().any(|o| a.starts_with(o)) && is_match(re!(r"^-[a-hj-zA-Z]*i"), a);
    if (kind == "perl" || kind == "ruby") && args.iter().any(in_place) {
        for a in args {
            if !a.starts_with('-') {
                sh.note_write(env, a);
            }
            if a.contains('/') && !a.contains(' ') {
                sh.write_from(a, env, false, true, &[]);
            }
        }
    }
    let from = |i: usize| args.get(i..).unwrap_or(&[]);
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if kind == "python" {
            if let Some(m) = captures(re!(r"(?s)^-[bBdEiIOPqsSuvx]*c(.*)"), a) {
                let body = if m[1].is_empty() { args.get(i + 1).map_or("", String::as_str) } else { m.get(1).map_or("", |g| g.as_str()) };
                return run_code(sh, kind, body, env, stdin, from(i + 2), bent);
            }
            if a.starts_with("-m") {
                return uq();
            }
            if a == "-W" || a == "-X" {
                i += 2;
                continue;
            }
        } else if kind == "osascript" && (a == "-l" || a == "-s") {
            i += 2; // the language, output flags
            continue;
        } else if matches!(kind, "ruby" | "node" | "nodejs" | "bun" | "deno") && a.starts_with("-r") {
            i += if a == "-r" { 2 } else { 1 };
            continue;
        } else if kind == "perl" && ["-M", "-m", "-I"].iter().any(|o| a.starts_with(o)) {
            i += 1;
            continue;
        } else {
            let named = matches!(a, "--eval" | "--print" | "eval");
            let short = captures(re!(r"(?s)^-[A-Za-z]*[eEpr](.*)"), a).filter(|_| !a.starts_with("--") && !(kind == "perl" && !a.contains(['e', 'E'])));
            if named || short.is_some() {
                let glued = short.as_ref().map_or("", |m| m.get(1).map_or("", |g| g.as_str()));
                let body = if plain(glued).contains(' ') { glued } else { args.get(i + 1).map_or("", String::as_str) };
                let mods: Vec<&str> = args[..i].iter().map(String::as_str).filter(|x| x.starts_with("-M")).collect();
                let body = if mods.is_empty() { body.to_string() } else { format!("{}\n{body}", mods.join(" ")) };
                return run_code(sh, kind, &body, env, stdin, from(i + 2), bent);
            }
            if let Some(body) = a.strip_prefix("--eval=") {
                return run_code(sh, kind, body, env, stdin, from(i + 1), bent);
            }
        }
        if a == "-" {
            i += 1;
            break;
        }
        if !a.starts_with('-') {
            if matches!(kind, "deno" | "bun") && (a == "run" || a == "x") {
                i += 1;
                continue;
            }
            if STDIN.contains(&a) {
                break;
            }
            if base_name(a) == "roguestop_lite.py" {
                table_rules(sh, "roguestop", from(i + 1), "");
            }
            dl::runs(sh, a, env, true);
            return sh.script(a, from(i + 1), env, stdin, kind);
        }
        i += 1;
    }
    if stdin.is_empty() || stdin == UQ.to_string() {
        return uq();
    }
    run_code(sh, kind, stdin, env, "", from(i), bent)
}

pub fn run_code(sh: &mut Shell, kind: &str, text: &str, env: &Env, _stdin: &str, args: &[String], bent: bool) -> Res {
    if text.contains(UN) {
        sh.hit_rule(High, "Downloads a script and pipes it straight into a shell", "supply_chain");
        if text.chars().all(|c| c == UN || c == ' ' || c == '\n') {
            return uq();
        }
    }
    sh.tick(1 + text.chars().count() / 500)?;
    sql_rules(sh, &show(text), false);
    let text = plain(text);
    if is_match(re!(r"\broguestop(\.allow\b|\s+import\b.*\ballow\b)"), &text) {
        sh.hit(Critical, "Lets an agent approve its own commands");
    }
    let mut child = Env { vars: HashMap::new(), funcs: HashMap::new(), aliases: HashMap::new(), ..env.clone() };
    child.cwds.truncate(1);
    if kind != "python" {
        let said = code::check_script(sh, kind, &text, &child)?;
        return or_unknown(&said);
    }
    if let Some(printed) = code::check_python(sh, &text, &child, &plains(args))? {
        return or_unknown(&printed);
    }
    // Not valid Python. Whatever ends up reading it may be a shell, so read it as one, but
    // don't count guesses unless the text or the interpreter itself was swapped at run time.
    let kept = std::mem::take(&mut sh.hits);
    let result = text.split('\n').take(400).try_for_each(|line| sh.text_lenient(line, &child).map(|_| ()));
    let found = std::mem::replace(&mut sh.hits, kept);
    result?;
    let sure = bent || unknown(&text);
    sh.hits.extend(found.into_iter().filter(|h| sure || !h.guess));
    uq()
}

// ---------------------------------------------------------------------------
// Programs that only read, print or transform
// ---------------------------------------------------------------------------

fn data_program(sh: &mut Shell, name: &str, args: &[String], env: &Env, stdin: &str) -> Res {
    let (opts, ops) = options(args);
    let greps = matches!(name, "grep" | "egrep" | "fgrep" | "rg");
    match (name, ops.first()) {
        ("cat", None) => Ok(stdin.into()),
        ("cat", _) => Ok(ops.iter().map(|a| if a == "-" { stdin.into() } else { sh.read(a, env) }).collect()),
        ("true" | "false" | ":" | "test" | "[" | "touch" | "mkdir" | "sleep", _) => nothing(),
        ("base64" | "tr" | "rev", file) => {
            let text = match file.filter(|_| name != "tr") {
                Some(file) => sh.read(file, env),
                None => stdin.into(),
            };
            Ok(decode(name, args, &text).unwrap_or(UQ.into()))
        }
        ("date", _) => Ok("20260101\n".into()),
        ("whoami", _) => Ok("user\n".into()),
        ("which" | "type" | "whereis", file) => Ok(file.filter(|f| !unknown(f)).map_or(UQ.into(), |f| format!("/usr/bin/{f}\n"))),
        ("basename", Some(path)) => {
            let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
            Ok(format!("{}\n", if last.is_empty() { path } else { last }))
        }
        ("dirname" | "realpath" | "readlink", Some(path)) => {
            if starts_unknown(path) {
                return uq();
            }
            if name == "realpath" || has(&opts, &["-f", "-e", "-m"]) {
                let full: Vec<String> = ops.iter().map(|o| sh.paths.resolve(&plain(o), env.cwd()).unwrap_or(UQ.into())).collect();
                return Ok(full.join("\n") + "\n");
            }
            if name == "readlink" {
                return Ok(format!("{path}\n"));
            }
            let head = path.trim_end_matches('/').rsplit_once('/').map_or("", |p| p.0);
            Ok(format!("{}\n", if !head.is_empty() { head } else if path.starts_with('/') { "/" } else { "." }))
        }
        ("ls", _) => {
            let dirs: Vec<&String> = ops.iter().filter(|o| !o.contains(is_glob) && !has(&opts, &["-d"])).collect();
            Ok(match dirs.as_slice() {
                [first, _, ..] => format!("{}/{US}\n", sh.paths.posix(first).trim_end_matches('/')),
                [] if !ops.is_empty() => ops.join("\n") + "\n",
                _ => format!("{US}\n"),
            })
        }
        _ if FILTERS.contains(&name) => {
            if greps && opts.iter().any(|o| is_match(re!(r"^(?:-\w*[lL]\w*|--files-with-matches|--files)\z"), o)) {
                return Ok(format!("{US}\n"));
            }
            if !stdin.is_empty() {
                return Ok(stdin.into());
            }
            Ok(ops.iter().skip(usize::from(greps)).next_back().map_or(UQ.into(), |f| sh.read(f, env)))
        }
        _ => uq(),
    }
}

fn pwd(_: &mut Shell, _: &str, _: &[String], env: &mut Env, _: &str) -> Res {
    Ok(env.cwd().map_or(UQ.into(), String::from) + "\n")
}

fn mktemp(_: &mut Shell, _: &str, args: &[String], _: &mut Env, _: &str) -> Res {
    let (mut folder, mut template) = ("/tmp".to_string(), format!("tmp.{US}"));
    let placed = has(args, &["-t", "-p"]) || args.iter().any(|a| a.starts_with("--tmpdir"));
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "-p" {
            folder = it.next().cloned().unwrap_or(folder);
        } else if a != "--tmpdir" && is_match(re!(r"^(?:-[a-z]*p.|--tmpdir=)"), a) {
            folder = re!(r"^(?:-[a-z]*?p|--tmpdir=)").replace(a, "").into_owned();
        } else if !a.starts_with('-') {
            template = re!(r"X{3,}").replace_all(&plain(a), US.to_string().as_str()).into_owned();
            if !placed {
                folder = ".".into();
            }
        }
    }
    if folder == "." || template.starts_with('/') {
        return Ok(template + "\n");
    }
    Ok(format!("{}/{template}\n", folder.trim_end_matches('/')))
}

fn harmless(_: &mut Shell, _: &str, _: &[String], _: &mut Env, _: &str) -> Res {
    Ok(format!("{US}\n"))
}

fn decoder(sh: &mut Shell, name: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    let file = options(args).1.into_iter().next().filter(|_| name != "openssl");
    let text = file.map_or(stdin.into(), |f| sh.read(&f, env));
    Ok(decode(name, args, &text).unwrap_or(UQ.into()))
}

