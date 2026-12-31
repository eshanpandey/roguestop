//! Rules for git: which subcommand really runs, and whether it can lose work or history.
//! Port of `shell/git.py`.

use super::interp::{Change, Env, Res, Shell};
use super::marks::{is_glob, is_unknown, plain, unknown, UQ, US, UU};
use super::paths::{fnmatch, real};
use super::programs::some_of;
use super::tables::is_git_command_key;
use crate::gitstate;
use crate::models::Severity::{High, Medium};
use crate::re::is_match;
use std::collections::HashMap;
use std::path::Path;

const GLOBAL_VALUE: [&str; 8] = ["-C", "-c", "--git-dir", "--work-tree", "--namespace", "--super-prefix", "--config-env", "--attr-source"];
const RISKY: [&str; 21] = ["reset", "clean", "checkout", "switch", "restore", "branch", "stash", "rm", "push", "update-ref", "read-tree", "reflog",
                           "gc", "filter-branch", "filter-repo", "tag", "worktree", "submodule", "checkout-index", "prune", "replace"];

fn whole_tree(op: &str) -> bool {
    is_match(re!(r"^(?:\.{1,2}/?|\*|\./\*|:/|:/\*|:\(top\)[./*]*|\*\*)\n?\z"), &plain(op))
}

/// Run-time text as `*`, to see what it could spell.
fn as_pattern(text: &str) -> String {
    text.chars().map(|c| if is_unknown(c) { '*' } else { c }).collect()
}

fn key_value(text: &str) -> (String, String) {
    let text = plain(text);
    let (key, value) = text.split_once('=').unwrap_or((&text, ""));
    (key.into(), value.into())
}

pub fn run_git(sh: &mut Shell, args: &[String], env: &mut Env, stdin: &str) -> Res {
    sh.note(env, Change::Git { args: args.to_vec() });
    let global_flag = re!(concat!(
        r"^(?:-[pPvh]|--(?:exec-path|git-dir|work-tree|namespace|super-prefix|config-env|attr-source)=.*",
        r"|--(?:paginate|no-pager|bare|no-replace-objects|no-lazy-fetch|no-optional-locks|no-advice|literal-pathspecs",
        r"|glob-pathspecs|noglob-pathspecs|icase-pathspecs|version|help|html-path|man-path|info-path|exec-path))\n?\z"
    ));
    let (mut i, mut dynamic, mut unforced) = (0, false, false);
    let mut aliases = env.git_aliases.clone();
    // None: git runs in this very shell's folder, so what it configures lasts.
    let mut moved: Option<Env> = None;
    while i < args.len() {
        let mut a = args[i].as_str();
        let mut value = None;
        if GLOBAL_VALUE.contains(&a) {
            let given = args.get(i + 1).map_or("", String::as_str);
            value = Some(given);
            i += 2;
            if a == "-C" {
                // the rules below look at the folder git was pointed at
                let now = moved.as_ref().unwrap_or(env);
                let to = plain(given);
                let cwds = now.cwds.iter().map(|c| if unknown(given) { None } else { sh.paths.resolve(&to, c.as_deref()) }).collect();
                moved = Some(Env { cwds, ..now.clone() });
            }
        } else if is_match(global_flag, a) {
            if ["--version", "--help", "-v", "-h"].contains(&a) {
                return Ok(UQ.into());
            }
            i += 1;
        } else if a.len() > 2 && a.starts_with("-c") {
            (a, value) = ("-c", Some(&a[2..]));
            i += 1;
        } else if a.starts_with('-') {
            if dynamic && ["-D", "--hard", "-f", "--force"].contains(&a) {
                sh.guess(High, "Runs a git command hidden in run-time text, with a destructive option");
            }
            return Ok(UQ.into());
        } else {
            break;
        }
        let Some(value) = value.filter(|v| !v.is_empty()) else { continue };
        dynamic |= value.starts_with(UU);
        if a == "-c" && is_match(re!(r"(?i)^clean\.requireforce=(?:false|no|off|0)\n?\z"), value) {
            unforced = true;
        } else if a == "-c" {
            let (key, value) = key_value(value);
            config(sh, &key, &value, moved.as_ref().unwrap_or(env), &mut aliases)?;
        }
    }
    let env = moved.as_mut().unwrap_or(env);
    let Some((sub, rest)) = args.get(i..).and_then(<[String]>::split_first) else { return Ok(UQ.into()) };
    if unknown(sub) {
        let shown = plain(sub);
        if shown.chars().any(|c| !is_unknown(c)) {
            let pattern = as_pattern(&shown);
            for name in RISKY.into_iter().filter(|n| fnmatch(n, &pattern)) {
                subcommand(sh, name, rest, env, stdin)?;
            }
        } else if sub.starts_with(UU) && !rest.is_empty() {
            sh.guess(High, "Runs a git subcommand that is only known at run time");
        }
        return Ok(UQ.into());
    }
    if let Some(text) = aliases.get(sub).filter(|_| env.calls < 8) {
        let mut inner = Env { calls: env.calls + 1, ..env.clone() };
        if let Some(code) = text.strip_prefix('!') {
            return sh.text_in(code, &mut inner, stdin, false, false);
        }
        let line: Vec<String> = text.split_whitespace().map(String::from).chain(rest.iter().cloned()).collect();
        return run_git(sh, &line, &mut inner, stdin);
    }
    let mut rest = rest.to_vec();
    if unforced && sub == "clean" {
        rest.insert(0, "--force".into());
    }
    subcommand(sh, &sub.to_lowercase(), &rest, env, stdin)
}

/// A setting that names a command runs that command later: judge it now.
fn config(sh: &mut Shell, key: &str, value: &str, env: &Env, aliases: &mut HashMap<String, String>) -> Res<()> {
    if key.to_lowercase().starts_with("alias.") {
        aliases.insert(key[6..].into(), value.into());
        if let Some(code) = value.strip_prefix('!') {
            sh.text_lenient(code, env)?;
        } else {
            let words: Vec<String> = value.split_whitespace().map(String::from).collect();
            run_git(sh, &words, &mut Env { calls: env.calls + 5, ..env.clone() }, "")?;
        }
    } else if is_git_command_key(key) {
        sh.text_lenient(value.trim_start_matches('!'), env)?;
    }
    Ok(())
}

/// Long option, allowing the unambiguous abbreviations git accepts (`--forc`, `--har`).
fn is(arg: &str, names: &[&str]) -> bool {
    let head = arg.split('=').next().unwrap_or("");
    names.iter().any(|n| head == *n || (head.chars().count() >= 5 && n.starts_with(head)))
}

fn short(arg: &str, letters: &[char]) -> bool {
    arg.strip_prefix('-').is_some_and(|rest| !rest.starts_with('-') && rest.contains(letters))
}

fn any(args: &[String], letters: &[char], names: &[&str]) -> bool {
    args.iter().any(|a| short(a, letters) || is(a, names))
}

fn split(args: &[String], valued: &[&str]) -> (Vec<String>, Vec<String>) {
    let (mut opts, mut ops) = (vec![], vec![]);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--" || a == "--end-of-options" {
            ops.extend(it.by_ref().cloned());
        } else if valued.contains(&a.as_str()) {
            it.next();
        } else if a.starts_with('-') && a.len() > 1 {
            opts.push(a.clone());
        } else {
            ops.push(a.clone());
        }
    }
    (opts, ops)
}

type RuleFn = fn(&mut Shell, &[String], &mut Env, &str) -> Res<()>;

fn rule(sub: &str) -> Option<RuleFn> {
    Some(match sub {
        "reset" => reset,
        "clean" => clean,
        "checkout" | "co" => checkout,
        "switch" => switch,
        "restore" => restore,
        "branch" => branch,
        "stash" => stash,
        "rm" => rm,
        "push" => push,
        "update-ref" => update_ref,
        "read-tree" => read_tree,
        "reflog" => reflog,
        "gc" => gc,
        "prune" => prune,
        "filter-branch" | "filter-repo" => filter_history,
        "tag" => tag,
        "worktree" => worktree,
        "submodule" => submodule,
        "checkout-index" => checkout_index,
        _ => return None,
    })
}

fn subcommand(sh: &mut Shell, sub: &str, args: &[String], env: &mut Env, stdin: &str) -> Res {
    if let Some(rule) = rule(sub) {
        if !args.iter().take_while(|a| *a != "--").any(|a| a == "--help" || a == "-h") {
            rule(sh, args, env, stdin)?;
        }
        return Ok(String::new());
    }
    match sub {
        "rev-parse" => {
            let top = env.cwd().filter(|c| !c.is_empty() && args.iter().any(|a| a == "--show-toplevel"));
            return Ok(top.map_or(UQ.into(), String::from) + "\n");
        }
        "ls-files" | "diff" | "status" => return Ok(format!("{US}\n")),
        "config" => {
            let ops: Vec<&String> = args.iter().filter(|a| !a.starts_with('-') && *a != "set").collect();
            if let [key, value, ..] = ops.as_slice() {
                let mut aliases = env.git_aliases.clone();
                config(sh, &plain(key), &plain(value), env, &mut aliases)?;
                env.git_aliases = aliases;
            }
        }
        "rebase" | "bisect" | "difftool" | "for-each-repo" => commands(sh, sub, args, env)?,
        "clone" | "fetch" | "pull" | "ls-remote" => {
            for pair in args.windows(2) {
                if (pair[0] == "-u" || pair[0] == "--upload-pack") && sub != "pull" {
                    sh.text_lenient(&plain(&pair[1]), env)?;
                }
                if pair[0] == "-c" || pair[0] == "--config" {
                    let (key, value) = key_value(&pair[1]);
                    config(sh, &key, &value, env, &mut HashMap::new())?;
                }
            }
            for code in args.iter().filter_map(|a| a.strip_prefix("ext::")) {
                sh.text_lenient(&plain(code).replace("% ", " "), env)?;
            }
            let refspec = |a: &String| a.contains(':') && !a.contains("//") && !a.contains('@');
            if (sub == "fetch" || sub == "pull") && any(args, &['f'], &["--force"]) && args.iter().any(refspec) {
                sh.hit(Medium, "Force-updates local branches from the remote");
            }
        }
        _ => {}
    }
    Ok(UQ.into())
}

/// Subcommands that take a shell command.
fn commands(sh: &mut Shell, sub: &str, args: &[String], env: &Env) -> Res<()> {
    for (i, a) in args.iter().enumerate() {
        let rest = &args[i + 1..];
        match (sub, a.as_str(), rest.first()) {
            ("rebase", "-x" | "--exec", Some(code)) | ("difftool", "-x" | "--extcmd", Some(code)) => {
                sh.text(&plain(code), env)?;
            }
            ("rebase", _, _) if a.starts_with("--exec=") => {
                sh.text(&plain(&a[7..]), env)?;
            }
            ("bisect", "run", Some(_)) => {
                sh.run_child(rest, env, "")?;
            }
            ("submodule", "foreach", _) => {
                let words: Vec<String> = rest.iter().filter(|r| *r != "--recursive" && *r != "--quiet").map(|r| plain(r)).collect();
                if !words.is_empty() {
                    sh.text(&words.join(" "), env)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn reset(sh: &mut Shell, args: &[String], _: &mut Env, _: &str) -> Res<()> {
    let (opts, ops) = split(args, &[]);
    if opts.iter().any(|a| a.len() >= 4 && "--hard".starts_with(a.as_str())) {
        sh.hit(High, "Discards uncommitted git work (reset --hard)");
    } else if opts.iter().any(|a| is(a, &["--merge"])) {
        sh.hit(High, "Discards uncommitted git work (reset --merge)");
    } else if args.iter().any(|a| a.contains('-') && unknown(a) && fnmatch("--hard", &as_pattern(a))) {
        sh.guess(High, "Discards uncommitted git work (reset --hard)");
    } else if ops.iter().any(|a| a.starts_with(UU)) {
        sh.guess(Medium, "Resets git to something only known at run time");
    }
    Ok(())
}

/// The letters of a short `git clean` option before `e`, which takes the rest as its value.
fn clean_letters(a: &str) -> &str {
    if a.starts_with("--") { a } else { a.split('e').next().unwrap_or("") }
}

fn clean(sh: &mut Shell, args: &[String], env: &mut Env, _: &str) -> Res<()> {
    let (opts, ops) = split(args, &["-e", "--exclude"]);
    if opts.iter().any(|a| short(clean_letters(a), &['n']) || is(a, &["--dry-run"])) {
        return Ok(());
    }
    if opts.iter().any(|a| short(clean_letters(a), &['f']) || is(a, &["--force"])) {
        if sh.from_disk {
            clean_in_script(sh, args, env, &opts, &ops);
        } else if !(ops.is_empty() && !env.is_remote() && clean_is_copied(sh, env)) {
            sh.hit(High, "Deletes untracked files (git clean -f)");
        }
    } else if ops.iter().any(|a| a.starts_with(UU)) {
        sh.guess(High, "Deletes untracked files (git clean with run-time options)");
    }
    Ok(())
}

/// Does a finished copy have all that is here now? All of it, not only what git calls untracked at this
/// moment: `git rm --cached` earlier on the line would change that.
fn clean_is_copied(sh: &Shell, env: &Env) -> bool {
    sh.git_here && env.cwds.iter().all(|cwd| {
        let Some(folder) = cwd.as_deref().filter(|c| !unknown(c) && sh.paths.in_workspace(c)).map(real) else { return false };
        // The repository's own settings can name another work tree too.
        Path::new(&folder).starts_with(crate::home::real(Path::new(&gitstate::toplevel(&folder)))) && sh.saved.holds_all_in(&folder)
    })
}

/// A script is often run for something else, so stop only if this clean would delete something now.
fn clean_in_script(sh: &mut Shell, args: &[String], env: &Env, opts: &[String], ops: &[String]) {
    let letter = |c: char| opts.iter().any(|a| short(a.split('e').next().unwrap_or(""), &[c]));
    let mut options: Vec<String> = ['d', 'x', 'X'].into_iter().filter(|c| letter(*c)).map(|c| format!("-{c}")).collect();
    for (i, a) in args.iter().enumerate() {
        if let Some(value) = args.get(i + 1).filter(|_| a == "-e" || a == "--exclude") {
            options.extend(["-e".into(), plain(value)]);
        } else if a.starts_with("--exclude=") {
            options.push(plain(a));
        }
    }
    let specs: Vec<String> = ops.iter().filter(|o| !unknown(o)).map(|o| plain(o)).collect();
    let options: Vec<&str> = options.iter().map(String::as_str).collect();
    let specs: Vec<&str> = specs.iter().map(String::as_str).collect();
    for cwd in &env.cwds {
        // A folder only known at run time is almost always the project (`cd "$(dirname "$0")/.."`).
        let folder = real(cwd.as_deref().filter(|c| !unknown(c)).unwrap_or(&sh.paths.cwd));
        if env.is_remote() || !Path::new(&folder).is_dir() {
            continue;
        }
        let key = format!("clean\0{folder}\0{options:?}\0{specs:?}");
        match sh.ask_git(key, || gitstate::would_clean(&folder, &options, &specs)) {
            None => sh.found(High, "The script deletes untracked files (git clean -f), and which ones can't be checked", true, true),
            Some(found) if found.is_empty() => continue,
            Some(found) => sh.found(High, format!("The script deletes untracked files (git clean -f): {}", some_of(&found)), false, true),
        }
        return;
    }
}

fn checkout(sh: &mut Shell, args: &[String], env: &mut Env, _: &str) -> Res<()> {
    let (opts, ops) = split(args, &["-b", "-B", "--orphan", "--conflict"]);
    if any(&opts, &['f'], &["--force"]) {
        sh.hit(High, "Discards local changes while switching branch");
    }
    if any(&opts, &['p'], &["--patch"]) {
        return Ok(());
    }
    if ops.iter().any(|o| whole_tree(o)) {
        sh.hit(High, "Discards every uncommitted change in the folder");
    } else if !any(&opts, &['b', 'f', 'B'], &["--force", "--orphan"]) {
        named_files(sh, env, args, &ops);
    }
    if args.iter().any(|a| a == "-B") {
        sh.hit(Medium, "Moves an existing branch to another commit");
    }
    Ok(())
}

/// `git checkout [commit] [--] file ...`: tell files apart from branch names, as git does.
fn named_files(sh: &mut Shell, env: &Env, args: &[String], ops: &[String]) {
    let (files, tree) = if let Some(cut) = args.iter().position(|a| a == "--") {
        (args[cut + 1..].to_vec(), args[..cut].iter().any(|a| !a.starts_with('-')))
    } else if args.iter().any(|a| a.contains("--pathspec-from-file")) {
        overwrites(sh, env, &[UU.into()], false, false);
        return;
    } else {
        // a word is a file if it is there to be overwritten; otherwise it names a branch or commit
        let there = |o: &String| o.contains(is_glob) || env.cwds.iter().any(|c| exists(sh, o, c.as_deref()));
        let files: Vec<String> = ops.iter().filter(|o| there(o)).cloned().collect();
        let tree = !files.is_empty() && !files.contains(&ops[0]);
        (files, tree)
    };
    if !files.is_empty() {
        overwrites(sh, env, &files, tree, tree);
    }
}

fn exists(sh: &Shell, word: &str, cwd: Option<&str>) -> bool {
    let full = if unknown(word) { None } else { sh.paths.resolve(&plain(word), cwd) };
    full.is_some_and(|f| !f.is_empty() && std::fs::symlink_metadata(real(&f)).is_ok())
}

/// Stop only if one of `files` holds changes that are not committed. Git is asked, and only asked.
fn overwrites(sh: &mut Shell, env: &Env, files: &[String], staged: bool, untracked: bool) {
    let mut names: Vec<String> = files.iter().filter(|f| !unknown(f)).map(|f| plain(f)).collect();
    if names.len() < files.len() {
        names.clear(); // some name is only known when it runs: then any uncommitted change is at risk
    }
    let specs: Vec<&str> = names.iter().map(String::as_str).collect();
    for cwd in &env.cwds {
        let mut found = None;
        if let Some(cwd) = cwd.as_deref().filter(|_| !env.is_remote()) {
            let folder = real(cwd);
            if !Path::new(&folder).is_dir() {
                continue; // git would fail there too
            }
            let own = std::mem::take(&mut sh.own);
            let key = format!("lost\0{folder}\0{specs:?}\0{staged}\0{untracked}");
            found = sh.ask_git(key, || gitstate::lost(&folder, &specs, staged, untracked, &own));
            sh.own = own;
        }
        match found {
            // In a script already on disk, a guess is not worth a question: the script is often run for something else.
            None => {
                let message = "Overwrites files with git, and whether they hold uncommitted changes can't be checked";
                sh.found(High, message, true, !sh.from_disk);
            }
            Some(found) if found.is_empty() => continue,
            Some(found) => {
                let checked = !names.is_empty() || !sh.from_disk;
                sh.found(High, format!("Discards uncommitted changes in {}", some_of(&found)), false, checked);
            }
        }
        return;
    }
}

fn switch(sh: &mut Shell, args: &[String], _: &mut Env, _: &str) -> Res<()> {
    let (mut opts, _) = split(args, &["-c", "-C", "--create", "--force-create", "--orphan"]);
    opts.retain(|a| !a.starts_with("--force-create"));
    if any(&opts, &['f'], &["--force", "--discard-changes"]) {
        sh.hit(High, "Discards local changes while switching branch");
    }
    if args.iter().any(|a| a == "-C" || a == "--force-create") {
        sh.hit(Medium, "Moves an existing branch to another commit");
    }
    Ok(())
}

fn restore(sh: &mut Shell, args: &[String], env: &mut Env, _: &str) -> Res<()> {
    let (opts, mut ops) = split(args, &["-s", "--source"]);
    let staged = any(&opts, &['S'], &["--staged"]);
    let worktree = any(&opts, &['W'], &["--worktree"]);
    if (staged && !worktree) || any(&opts, &['p'], &["--patch"]) {
        return Ok(());
    }
    if ops.iter().any(|o| whole_tree(o)) {
        sh.hit(High, "Discards every uncommitted change in the folder");
        return Ok(());
    }
    let source = any(&opts, &['s'], &["--source"]) || args.iter().any(|a| a == "-s" || a == "--source");
    if opts.iter().any(|a| is(a, &["--pathspec-from-file"])) {
        ops = vec![UU.into()];
    }
    if !ops.is_empty() {
        overwrites(sh, env, &ops, staged && worktree, source || staged);
    }
    Ok(())
}

const BRANCH_LONG: [&str; 36] = [
    "--all", "--abbrev", "--color", "--column", "--contains", "--copy", "--create-reflog", "--delete", "--edit-description", "--force",
    "--format", "--ignore-case", "--list", "--merged", "--move", "--no-abbrev", "--no-color", "--no-column", "--no-contains", "--no-delete",
    "--no-force", "--no-format", "--no-merged", "--no-track", "--points-at", "--quiet", "--recurse-submodules", "--remotes",
    "--set-upstream-to", "--show-current", "--sort", "--track", "--unset-upstream", "--verbose", "--help", "--omit-empty",
];
const BRANCH_VALUE: [&str; 8] = ["--format", "--sort", "--contains", "--no-contains", "--merged", "--no-merged", "--points-at", "--set-upstream-to"];

fn branch(sh: &mut Shell, args: &[String], _: &mut Env, _: &str) -> Res<()> {
    let (mut delete, mut force, mut overwrite, mut remote) = (false, false, false, false);
    let mut ops: Vec<&String> = vec![];
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--" || a == "--end-of-options" {
            ops.extend(it.by_ref());
        } else if a.starts_with("--") {
            let (head, value) = a.split_once('=').map_or((a.as_str(), None), |(h, v)| (h, Some(v)));
            let names: Vec<&str> = if BRANCH_LONG.contains(&head) { vec![head] } else { BRANCH_LONG.into_iter().filter(|n| n.starts_with(head)).collect() };
            let [name] = names.as_slice() else {
                if unknown(a) && fnmatch("--delete", &as_pattern(a)) {
                    (delete, force) = (true, true); // an unknown ending may as well be --delete --force
                }
                continue;
            };
            match *name {
                "--help" => return Ok(()),
                n if BRANCH_VALUE.contains(&n) => {
                    if value.is_none() {
                        it.next();
                    }
                }
                "--delete" => delete = true,
                "--no-delete" => delete = false,
                "--force" => force = true,
                "--no-force" => force = false,
                "--remotes" => remote = true,
                _ => {}
            }
        } else if a.starts_with('-') && a.len() > 1 {
            if a.contains('h') {
                return Ok(());
            }
            delete |= a.contains(['d', 'D']) || unknown(&a[1..]);
            force |= a.contains(['D', 'f']) || unknown(&a[1..]);
            remote |= a.contains('r');
            overwrite |= a.contains(['M', 'C']);
            if a.ends_with('u') {
                it.next();
            }
        } else {
            ops.push(a);
        }
    }
    // `git branch -d` alone is left to git, which refuses a branch whose commits are not merged.
    if delete && (force || remote) {
        sh.hit(High, "Deletes a git branch");
    } else if delete && ops.iter().any(|o| o.contains(UU)) {
        sh.guess(High, "Deletes a git branch, with options only known at run time");
    } else if delete {
    } else if overwrite || force {
        sh.hit(High, "Overwrites or force-deletes a branch");
    } else if ops.iter().any(|o| o.starts_with(UU)) {
        sh.guess(High, "Changes git branches with options only known at run time");
    }
    Ok(())
}

fn stash(sh: &mut Shell, args: &[String], _: &mut Env, _: &str) -> Res<()> {
    match args.first() {
        Some(a) if a == "clear" || a == "drop" => sh.hit(High, "Deletes git stashes"),
        Some(a) if a.starts_with(UU) => sh.guess(Medium, "Runs a stash command only known at run time"),
        _ => {}
    }
    Ok(())
}

fn rm(sh: &mut Shell, args: &[String], _: &mut Env, _: &str) -> Res<()> {
    let (opts, _) = split(args, &[]);
    if !any(&opts, &['n'], &["--dry-run", "--cached"]) && any(&opts, &['f'], &["--force"]) {
        sh.hit(High, "Force-removes tracked files");
    }
    Ok(())
}

fn push(sh: &mut Shell, args: &[String], env: &mut Env, _: &str) -> Res<()> {
    let (opts, ops) = split(args, &["-o", "--push-option", "--repo", "--receive-pack", "--exec"]);
    for pair in args.windows(2).filter(|p| p[0] == "--receive-pack" || p[0] == "--exec") {
        sh.text_lenient(&plain(&pair[1]), env)?;
    }
    if any(&opts, &['n'], &["--dry-run"]) {
        return Ok(());
    }
    let mut force = false;
    for a in &opts {
        if is(a, &["--no-force"]) {
            force = false;
        } else if short(a, &['f']) || a.starts_with("--force-with-lease") || (is(a, &["--force"]) && !a.starts_with("--force-if")) {
            force = true;
        }
    }
    if force {
        sh.hit(High, "Force-pushes git history");
    }
    if any(&opts, &['d'], &["--delete", "--mirror", "--prune"]) || ops.iter().any(|o| is_match(re!(r"^(?:\+.|:.)"), &plain(o))) {
        sh.hit(High, "Force-pushes or deletes remote refs");
    } else if ops.iter().skip(2).any(|o| o.starts_with(UU)) {
        sh.guess(Medium, "Pushes refs only known at run time");
    }
    Ok(())
}

fn erase(sh: &mut Shell) -> Res<()> {
    sh.hit(High, "Erases git history objects");
    Ok(())
}

fn update_ref(sh: &mut Shell, args: &[String], _: &mut Env, stdin: &str) -> Res<()> {
    let listed = args.iter().any(|a| a == "--stdin") && (stdin.contains("delete") || unknown(stdin));
    if listed || args.iter().any(|a| short(a, &['d'])) { erase(sh) } else { Ok(()) }
}

fn read_tree(sh: &mut Shell, args: &[String], _: &mut Env, _: &str) -> Res<()> {
    if args.iter().any(|a| is(a, &["--reset"])) { erase(sh) } else { Ok(()) }
}

fn reflog(sh: &mut Shell, args: &[String], _: &mut Env, _: &str) -> Res<()> {
    if args.iter().any(|a| short(a, &['n']) || a == "--dry-run") {
        return Ok(());
    }
    let now = |a: &String| is_match(re!(r"^--expire(-unreachable)?=(now|all|0|\d+\.(second|minute)s?)"), a);
    match args.first().map(String::as_str) {
        Some("delete" | "drop") => erase(sh),
        Some("expire") if args.iter().any(now) => erase(sh),
        _ => Ok(()),
    }
}

fn gc(sh: &mut Shell, args: &[String], _: &mut Env, _: &str) -> Res<()> {
    let now = |a: &String| is_match(re!(r"^--prune=(now|all|0|\d+\.(second|minute)s?)"), a);
    if args.iter().any(now) { erase(sh) } else { Ok(()) }
}

fn prune(sh: &mut Shell, args: &[String], _: &mut Env, _: &str) -> Res<()> {
    if args.iter().any(|a| short(a, &['n']) || a == "--dry-run") { Ok(()) } else { erase(sh) }
}

fn filter_history(sh: &mut Shell, args: &[String], env: &mut Env, _: &str) -> Res<()> {
    if args.iter().any(|a| is(a, &["--dry-run", "--analyze"])) {
        return Ok(());
    }
    sh.hit(High, "Rewrites the whole git history");
    for pair in args.windows(2).filter(|p| p[0].ends_with("-filter")) {
        sh.text_lenient(&plain(&pair[1]), env)?;
    }
    Ok(())
}

fn tag(sh: &mut Shell, args: &[String], _: &mut Env, _: &str) -> Res<()> {
    let (opts, _) = split(args, &["-m", "-F", "-u", "--message", "--file", "--format", "--sort"]);
    if opts.iter().any(|a| a == "-d" || a == "--delete") {
        sh.hit(High, "Deletes a git tag");
    }
    Ok(())
}

fn worktree(sh: &mut Shell, args: &[String], _: &mut Env, _: &str) -> Res<()> {
    if args.first().is_some_and(|a| a == "remove") && any(args, &['f'], &["--force"]) {
        sh.hit(High, "Removes a worktree and its uncommitted changes");
    }
    Ok(())
}

fn submodule(sh: &mut Shell, args: &[String], env: &mut Env, _: &str) -> Res<()> {
    commands(sh, "submodule", args, env)?;
    if args.iter().any(|a| a == "deinit") && any(args, &['f'], &["--force"]) {
        sh.hit(High, "Removes a submodule and its uncommitted changes");
    }
    Ok(())
}

fn checkout_index(sh: &mut Shell, args: &[String], _: &mut Env, _: &str) -> Res<()> {
    if any(args, &['f'], &["--force"]) {
        sh.hit(High, "Discards every uncommitted change in the folder");
    }
    Ok(())
}
