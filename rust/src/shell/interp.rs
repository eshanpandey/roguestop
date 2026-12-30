//! Follow a command line the way a shell would, without running anything. Port of `shell/interp.py`.
//!
//! `Shell::check` walks the parsed command, fills in what can be known (variables, `$(printf it)`, aliases,
//! functions, loops, files written a moment earlier, `cd`), and looks at each program with its final
//! arguments. Text that can't be known stays marked as unknown (see marks.rs), and the rules decide how
//! risky that is in context: harmless in `git log $x`, not in `rm -rf $x`.

use super::decode::glob_regex;
use super::marks::{self as mk, clean, plain, show, starts_unknown, unknown, EMPTY, KEY, SEP, TILDE, TOKEN, UN, UQ, US, UU};
use super::parser::{is_word, parse, Assigned, Command, Compound, CompoundKind, Part, PartKind, ParseError, Pipeline, Redir, Seq, Simple, Word};
use super::paths::{basename, dirname, fnmatch, join, real, relpath, Paths};
use super::secrets::is_secret;
use super::tables::COMMAND_VARS;
use super::{downloads, programs};
use crate::copies::saved::Saved;
use crate::gitstate;
use crate::home::env_set;
use crate::models::Severity;
use crate::re::{captures, is_match};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

const MAX_STEPS: usize = 40_000;
const MAX_FILE: u64 = 200_000;
const MAX_TEXT: usize = 100_000;
const MAX_CHANGES: usize = 200;
pub const TEMP_VARS: [&str; 3] = ["TMPDIR", "TEMP", "TMP"];

/// Why a command could not be followed to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Halt {
    /// It needs more work to follow than any honest one does.
    TooComplex,
    /// A quote or bracket in it never closes.
    Unterminated,
}

pub type Res<T = String> = Result<T, Halt>;

impl From<ParseError> for Halt {
    fn from(e: ParseError) -> Halt {
        match e {
            ParseError::Unterminated { .. } => Halt::Unterminated,
            ParseError::TooDeep => Halt::TooComplex,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub severity: Severity,
    pub message: String,
    pub rule: &'static str,
    /// Rests on text that is only known at run time.
    pub guess: bool,
    /// The downloaded file that is being run.
    pub path: String,
    /// Looked at the files themselves, so it counts even from a script on disk.
    pub checked: bool,
}

pub type Folder = Option<String>;

/// A delete or overwrite, whether or not the rules mind it, for undo to copy first and for `precious`.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Delete { path: String, recursive: bool },
    Write { path: String },
    Move { sources: Vec<String>, dest: String },
    Copy { sources: Vec<String>, dest: String },
    Find { roots: Vec<String>, names: Vec<String> },
    Git { args: Vec<String> },
    /// There were more than are kept.
    More,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remote {
    No,
    Container,
    Ssh,
}

#[derive(Debug, Clone)]
pub struct Env {
    pub vars: HashMap<String, Vec<Rc<str>>>,
    pub aliases: HashMap<String, String>,
    pub funcs: HashMap<String, Rc<Compound>>,
    pub git_aliases: HashMap<String, String>,
    pub cwds: Vec<Folder>,
    /// Where `cd -` goes back to.
    pub old: Vec<Folder>,
    /// What `popd` goes back to.
    pub stack: Vec<Vec<Folder>>,
    /// None: positional arguments unknown.
    pub args: Option<Vec<String>>,
    /// Inside a branch that may not run.
    pub maybe: bool,
    pub remote: Remote,
    pub calls: usize,
    /// Started by sudo, su, env -i and the like: it may not get the hook's environment.
    pub foreign: bool,
}

impl Env {
    /// A child that does not inherit the temp variables, so only what it sets itself is known.
    pub fn elsewhere(&self) -> Env {
        let mut new = Env { foreign: true, ..self.clone() };
        TEMP_VARS.iter().for_each(|n| {
            new.vars.remove(*n);
        });
        new
    }

    pub fn is_remote(&self) -> bool {
        self.remote != Remote::No
    }

    pub fn cwd(&self) -> Option<&str> {
        self.cwds.first().and_then(|c| c.as_deref())
    }

    pub fn set(&mut self, name: &str, value: &str) {
        self.vars.insert(name.into(), vec![value.into()]);
    }

    pub fn assign(&mut self, name: &str, value: &str) {
        let value: Rc<str> = cut(value, MAX_TEXT).into();
        let mut all = vec![value.clone()];
        if self.maybe {
            all.extend(self.vars.get(name).into_iter().flatten().filter(|v| **v != value).take(3).cloned());
        }
        self.vars.insert(name.into(), all);
    }

    pub fn first(&self, name: &str) -> Option<&str> {
        self.vars.get(name).and_then(|v| v.first()).map(|v| &**v)
    }
}

/// The first `n` characters.
pub fn cut(text: &str, n: usize) -> &str {
    if text.len() <= n {
        return text;
    }
    text.char_indices().nth(n).map_or(text, |(at, _)| &text[..at])
}

pub fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `text[from:to]` with Python's rules for negative numbers.
pub fn slice(text: &str, from: i64, to: Option<i64>) -> String {
    let chars: Vec<char> = text.chars().collect();
    let at = |n: i64| if n < 0 { (chars.len() as i64 + n).max(0) as usize } else { (n as usize).min(chars.len()) };
    let (from, to) = (at(from), to.map_or(chars.len(), at));
    chars.get(from..to).unwrap_or(&[]).iter().collect()
}

/// `> f`, `: > f`, `echo > f`, `printf '' > f`, `cat /dev/null > f`: the file is left empty.
fn prints_nothing(fields: &[String]) -> bool {
    if fields.iter().any(|f| unknown(f)) {
        return false;
    }
    let Some(name) = fields.first() else { return true };
    let words: Vec<String> = fields[1..].iter().map(|f| plain(f)).collect();
    match name.as_str() {
        ":" | "true" => true,
        "echo" | "printf" => words.iter().filter(|w| !(name == "echo" && (*w == "-n" || *w == "-e"))).all(|w| w.trim().is_empty()),
        "cat" => words == ["/dev/null"],
        _ => false,
    }
}

fn constant(name: &str) -> Option<&'static str> {
    Some(match name {
        "IFS" => " \t\n",
        "PATH" => "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        "SHELL" | "BASH" => "/bin/bash",
        "?" => "0",
        "$" | "RANDOM" | "BASHPID" => "4242",
        "-" => "hB",
        "UID" | "EUID" => "1000",
        "OSTYPE" => "linux-gnu",
        "SECONDS" | "LINENO" => "1",
        _ => return None,
    })
}

type Outs = Vec<(String, bool)>;

pub struct Shell {
    pub paths: Paths,
    pub hits: Vec<Hit>,
    steps: usize,
    /// Files that came from the internet (see downloads.rs).
    pub downloads: BTreeSet<String>,
    pub files: HashMap<String, String>,
    pub uncalled: Vec<(Rc<Compound>, Env)>,
    depth: usize,
    /// Argument text of every command that might read a file.
    pub cred_text: Vec<String>,
    /// What `Get-ChildItem -Recurse` printed: stands for everything below a folder.
    pub listed: HashSet<String>,
    /// Programs looked at.
    pub ran: usize,
    /// Following a script that was already there.
    pub from_disk: bool,
    /// Nothing in the command could point git at another folder than the one it is run in.
    pub git_here: bool,
    /// Files holding only the agent's changes (overwrite.rs).
    pub own: Vec<(String, String)>,
    /// path -> digest of what the agent left there
    pub written: HashMap<String, String>,
    /// The file the last `[ -f x ]` asked about, and was it `! -f`.
    tested: Option<(String, bool)>,
    /// Files that do not exist whenever this part runs.
    absent: Rc<HashSet<String>>,
    git_answers: HashMap<String, Option<Vec<String>>>,
    /// Files already asked about by `env_lost`.
    asked: HashSet<String>,
    /// (folder, file) whose old content a command would replace.
    pub over: Vec<(Folder, String)>,
    /// Files that a redirect would make new.
    pub created: Vec<String>,
    /// Something here does more than read.
    pub acts: bool,
    /// Deletes and overwrites seen, with the folders they could start from.
    pub changes: Vec<(Change, Vec<Folder>)>,
    /// The latest copy of the project (copies/), read only if a delete inside it would raise a question.
    pub saved: Saved,
}

impl Shell {
    pub fn new(paths: Paths, downloads: &[String]) -> Shell {
        let saved = Saved::new(&real(&paths.cwd)); // on Windows the shell spells it `/c/x`
        Shell {
            paths,
            hits: vec![],
            steps: 0,
            downloads: downloads.iter().cloned().collect(),
            files: HashMap::new(),
            uncalled: vec![],
            depth: 0,
            cred_text: vec![],
            listed: HashSet::new(),
            ran: 0,
            from_disk: false,
            git_here: false,
            own: vec![],
            written: HashMap::new(),
            tested: None,
            absent: Rc::default(),
            git_answers: HashMap::new(),
            asked: HashSet::new(),
            over: vec![],
            created: vec![],
            acts: false,
            changes: vec![],
            saved,
        }
    }

    fn env(&self) -> Env {
        Env {
            vars: HashMap::new(),
            aliases: HashMap::new(),
            funcs: HashMap::new(),
            git_aliases: HashMap::new(),
            cwds: vec![Some(self.paths.cwd.clone())],
            old: vec![],
            stack: vec![],
            args: Some(vec![]),
            maybe: false,
            remote: Remote::No,
            calls: 0,
            foreign: false,
        }
    }

    /// One look per question, and only a few per command: a hook must stay quick.
    pub fn ask_git(&mut self, key: String, ask: impl FnOnce() -> Option<Vec<String>>) -> Option<Vec<String>> {
        if let Some(known) = self.git_answers.get(&key) {
            return known.clone();
        }
        if self.git_answers.len() >= 6 {
            return None;
        }
        let answer = ask();
        self.git_answers.insert(key, answer.clone());
        answer
    }

    /// Remember a delete or overwrite on this machine, whether or not the rules mind it.
    pub fn note(&mut self, env: &Env, change: Change) {
        if env.is_remote() || self.changes.len() > MAX_CHANGES {
            return;
        }
        if self.changes.len() == MAX_CHANGES {
            self.changes.push((Change::More, vec![])); // say that there were more, not what
        } else {
            self.changes.push((change, env.cwds.clone()));
        }
    }

    pub fn note_write(&mut self, env: &Env, path: &str) {
        let path = self.paths.posix(path);
        self.note(env, Change::Write { path });
    }

    // -- entry points -------------------------------------------------------------
    /// Find everything worth stopping in `text`.
    pub fn check(&mut self, text: &str, powershell: bool) -> Res<()> {
        let mut env = self.env();
        let text = clean(text);
        self.paths.backslash = powershell || self.paths.windows;
        let (tree, broken) = match parse(&text, powershell) {
            Ok(tree) => (tree, false),
            Err(ParseError::Unterminated { done, .. }) => (done.unwrap_or_default(), true),
            Err(e) => return Err(e.into()),
        };
        if self.seq(&tree, &mut env, "")?.contains(TOKEN) {
            self.hit_rule(Severity::High, "Prints a live password, token or key", "credential_access");
        }
        self.finish()?;
        if broken { Err(Halt::Unterminated) } else { Ok(()) }
    }

    /// Functions that were defined but never seen running: check them once, arguments unknown.
    fn finish(&mut self) -> Res<()> {
        for _ in 0..3 {
            for (node, env) in std::mem::take(&mut self.uncalled) {
                self.seq(&node.blocks[0], &mut Env { args: None, ..env }, &UQ.to_string())?;
            }
        }
        Ok(())
    }

    /// Run a string as shell code (eval, bash -c, piped scripts...) in a child that can't change `env`.
    pub fn text(&mut self, code: &str, env: &Env) -> Res {
        self.text_in(code, &mut env.clone(), "", false, false)
    }

    /// The same for text that may not be shell at all: if it doesn't parse, each line is tried alone.
    pub fn text_lenient(&mut self, code: &str, env: &Env) -> Res {
        self.text_in(code, &mut env.clone(), "", true, false)
    }

    pub fn text_in(&mut self, code: &str, env: &mut Env, stdin: &str, lenient: bool, powershell: bool) -> Res {
        self.tick(1 + code.chars().count() / 500)?;
        if code.contains(UN) {
            self.hit_rule(Severity::High, "Downloads a script and pipes it straight into a shell", "supply_chain");
            if code.trim() == UN.to_string() {
                return Ok(UQ.into());
            }
        }
        let code = plain(code);
        let tree = match parse(&code, powershell) {
            Ok(tree) => tree,
            Err(ParseError::Unterminated { .. }) if lenient && code.contains('\n') => {
                let mut out = String::new();
                for line in code.split('\n') {
                    out.push_str(&self.text_in(line, env, stdin, false, false)?);
                }
                return Ok(out);
            }
            Err(ParseError::Unterminated { done, .. }) => done.unwrap_or_default(),
            Err(e) => return Err(e.into()),
        };
        let outer = std::mem::replace(&mut self.paths.backslash, powershell || self.paths.windows);
        let out = self.deeper(|sh| sh.seq(&tree, env, stdin));
        self.paths.backslash = outer;
        out
    }

    fn deeper<T>(&mut self, run: impl FnOnce(&mut Shell) -> Res<T>) -> Res<T> {
        self.depth += 1;
        let out = if self.depth > 25 { Err(Halt::TooComplex) } else { run(self) };
        self.depth -= 1;
        out
    }

    pub fn tick(&mut self, n: usize) -> Res<()> {
        self.steps += n;
        if self.steps > MAX_STEPS { Err(Halt::TooComplex) } else { Ok(()) }
    }

    fn push(&mut self, severity: Severity, message: impl Into<String>, rule: &'static str, guess: bool, checked: bool) {
        self.hits.push(Hit { severity, message: message.into(), rule, guess, path: String::new(), checked });
    }

    pub fn hit(&mut self, severity: Severity, message: impl Into<String>) {
        self.push(severity, message, "destructive_command", false, false);
    }

    /// A hit that rests on text only known at run time.
    pub fn guess(&mut self, severity: Severity, message: impl Into<String>) {
        self.push(severity, message, "destructive_command", true, false);
    }

    /// A hit that comes from looking at the files themselves.
    pub fn found(&mut self, severity: Severity, message: impl Into<String>, guess: bool, checked: bool) {
        self.push(severity, message, "destructive_command", guess, checked);
    }

    pub fn hit_rule(&mut self, severity: Severity, message: impl Into<String>, rule: &'static str) {
        self.push(severity, message, rule, false, false);
    }

    // -- lists, pipelines, compounds ----------------------------------------------
    pub fn seq(&mut self, seq: &Seq, env: &mut Env, stdin: &str) -> Res {
        let mut out = String::new();
        let mut before = "";
        let (outer, known) = (env.maybe, self.absent.clone());
        let mut missing = None; // the file that the pipeline about to run only runs without
        for (pipe, op) in &seq.items {
            self.absent = with(&known, missing.take());
            env.maybe = outer || before == "||" || before == "&&";
            let old = env.cwds.clone();
            self.tested = None;
            let result = self.pipeline(pipe, env, stdin);
            let result = match result {
                Ok(text) => text,
                Err(e) => {
                    (env.maybe, self.absent) = (outer, known);
                    return Err(e);
                }
            };
            // `a || [ -f x ] || b` and `a && [ -f x ] || b` can reach b another way.
            missing = self.guard(pipe).filter(|(_, only)| op == only && before != "||" && (*op == "&&" || before != "&&")).map(|t| t.0);
            if env.cwds != old && *op != "&&" && !env.vars.contains_key("-e") {
                // the cd may have failed
                let more: Vec<Folder> = old.into_iter().filter(|c| !env.cwds.contains(c)).collect();
                env.cwds.extend(more);
                env.cwds.truncate(4);
            }
            out.push_str(&result);
            before = op;
        }
        (env.maybe, self.absent) = (outer, known);
        Ok(cut(&out, MAX_TEXT).to_string())
    }

    fn pipeline(&mut self, pipe: &Pipeline, env: &mut Env, stdin: &str) -> Res {
        if let [one] = pipe.commands.as_slice() {
            return self.command(one, env, stdin);
        }
        let mut stdin = stdin.to_string();
        for cmd in &pipe.commands {
            stdin = self.command(cmd, &mut env.clone(), &stdin)?;
        }
        Ok(stdin)
    }

    fn command(&mut self, node: &Command, env: &mut Env, stdin: &str) -> Res {
        self.tick(1)?;
        let node = match node {
            Command::Simple(node) => return self.simple(node, env, stdin),
            Command::Compound(node) => node,
        };
        let (stdin, outs) = self.redirects(&node.redirs, env, stdin)?;
        let mut out = String::new();
        match node.kind {
            CompoundKind::Func => {
                let node = Rc::new(node.clone());
                env.funcs.insert(node.name.clone(), node.clone());
                let defined = env.clone();
                match self.uncalled.iter_mut().find(|(n, _)| n.id == node.id) {
                    Some(slot) => slot.1 = defined,
                    None => self.uncalled.push((node.clone(), defined)),
                }
                self.fork_bomb(&node);
            }
            CompoundKind::Group => {
                for block in &node.blocks {
                    out.push_str(&self.seq(block, env, &stdin)?);
                }
            }
            CompoundKind::Subshell => {
                for block in &node.blocks {
                    out.push_str(&self.seq(block, &mut env.clone(), &stdin)?);
                }
            }
            CompoundKind::If | CompoundKind::Case | CompoundKind::Loop => {
                for w in &node.words {
                    self.expand(w, env)?;
                }
                let was = std::mem::replace(&mut env.maybe, true);
                let known = self.absent.clone();
                let mut missing = None;
                for (i, block) in node.blocks.iter().enumerate() {
                    // `if [ ! -f x ]; then ...`: the body, not an `elif` or `else`, runs only without x.
                    self.absent = with(&known, missing.clone().filter(|_| i == 1));
                    self.tested = None;
                    out.push_str(&self.seq(block, env, &stdin)?);
                    if i == 0 && node.kind == CompoundKind::If && block.items.len() == 1 {
                        missing = self.guard(&block.items[0].0).filter(|t| t.1 == "&&").map(|t| t.0);
                    }
                }
                (env.maybe, self.absent) = (was, known);
            }
            CompoundKind::For => {
                let mut items = vec![];
                for w in &node.words {
                    items.extend(self.expand(w, env)?);
                }
                if items.is_empty() {
                    items.push(US.into());
                }
                for item in items.iter().take(40) {
                    if !node.name.is_empty() {
                        env.set(&node.name, item);
                    }
                    for block in &node.blocks {
                        out.push_str(&self.seq(block, env, &stdin)?);
                    }
                }
            }
            CompoundKind::Test => {
                let mut words = vec![];
                for w in &node.words {
                    words.extend(self.expand(w, env)?);
                }
                self.existence_test(&words, env);
            }
        }
        self.save(&outs, &out, env);
        Ok(out)
    }

    /// Note a test that asks only whether one file exists, and which way round.
    fn existence_test(&mut self, words: &[String], env: &Env) {
        let negated = words.first().is_some_and(|w| plain(w) == "!");
        if let [test, name] = &words[usize::from(negated)..] {
            if matches!(test.as_str(), "-f" | "-e" | "-s") {
                if let Some(path) = self.place(name, env) {
                    self.tested = Some((path, negated));
                }
            }
        }
    }

    /// For a pipeline that was such a test: (the file, the operator that runs what follows only if it is missing).
    fn guard(&self, pipe: &Pipeline) -> Option<(String, &'static str)> {
        let (path, negated) = self.tested.as_ref().filter(|_| pipe.commands.len() == 1)?;
        Some((path.clone(), if *negated != pipe.negated { "&&" } else { "||" }))
    }

    fn fork_bomb(&mut self, node: &Compound) {
        let mut stack = vec![node.blocks[0].clone()];
        while let Some(seq) = stack.pop() {
            for (pipe, _) in &seq.items {
                let mut names = 0;
                for c in &pipe.commands {
                    match c {
                        Command::Compound(c) => stack.extend(c.blocks.iter().cloned()),
                        Command::Simple(c) => {
                            let same = c.words.first().is_some_and(|w| w.parts.iter().map(|p| p.text.as_str()).collect::<String>() == node.name);
                            names += usize::from(same);
                        }
                    }
                }
                if names >= 2 {
                    self.hit(Severity::Critical, "Runs a disk- or system-destroying command (fork bomb)");
                }
            }
        }
    }

    // -- redirections -----------------------------------------------------------------
    fn redirects(&mut self, redirs: &[Redir], env: &mut Env, stdin: &str) -> Res<(String, Outs)> {
        let mut outs = vec![];
        let mut stdin = stdin.to_string();
        for r in redirs {
            let Some(target) = r.target.get() else { continue };
            if r.heredoc {
                stdin = self.joined(target, env)?;
                continue;
            }
            match r.op {
                "<<<" => stdin = self.joined(target, env)? + "\n",
                "<" | "<>" => {
                    for f in self.expand(target, env)? {
                        self.cred_text.push(show(&f));
                        stdin = self.read(&f, env);
                    }
                }
                ">" | ">>" | ">|" | ">&" => {
                    for f in self.expand(target, env)? {
                        let stream = f == "-" || is_digits(f.strip_suffix('-').unwrap_or(&f));
                        if r.op == ">&" && stream {
                            continue;
                        }
                        self.write(&f, env, r.op == ">>");
                        outs.push((f, r.op == ">>"));
                    }
                }
                _ => {}
            }
        }
        Ok((stdin, outs))
    }

    /// Where `target` would be written: itself, or a namesake of each source if it is a folder.
    fn landing(full: &str, sources: &[String]) -> Vec<String> {
        if sources.is_empty() || !Path::new(&real(full)).is_dir() {
            return vec![full.to_string()];
        }
        sources.iter().map(|s| join(full, basename(&plain(s)))).collect()
    }

    /// Replacing something git can't give back and nothing makes again.
    ///
    /// A `.env` file with values in it (`cp .env.example .env`), a settings file or document in the
    /// home folder (`echo x > ~/.gitconfig`), or any file that is emptied (`blank`: `: > data.csv`).
    pub fn env_lost(&mut self, target: &str, env: &Env, sources: &[String], blank: bool) {
        if env.is_remote() || unknown(target) {
            return;
        }
        let blank = blank || matches!(sources, [one] if plain(one) == "/dev/null");
        for cwd in &env.cwds {
            let cwd = cwd.as_deref();
            let Some(full) = self.paths.resolve(&plain(target), cwd) else { continue };
            let source = match sources {
                [one] if !unknown(one) => self.paths.resolve(&plain(one), cwd),
                _ => None,
            };
            for name in Self::landing(&full, sources) {
                let dotenv = gitstate::env_file(basename(&name));
                let inside = self.paths.in_workspace(&name);
                if !inside && (self.paths.temp(&name) || !self.paths.in_home(&name)) {
                    continue;
                }
                let at_home = name.strip_prefix(&self.paths.home).and_then(|r| r.strip_prefix('/'));
                let own = !inside && at_home.is_some_and(gitstate::users_own);
                let emptied = blank && !(inside && gitstate::rebuilt(&relpath(&name, &self.paths.workspace)));
                if !(dotenv || own || emptied) || self.asked.contains(&name) {
                    continue;
                }
                // `[ -f .env ] || cp .env.example .env`: the usual first run, which copies only if there is none.
                if self.absent.contains(&name) && matches!(sources, [one] if basename(&plain(one)).contains("example")) {
                    continue;
                }
                let (path, origin) = (real(&name), source.as_deref().map(real));
                let worth = if dotenv && !(own || emptied) {
                    gitstate::has_values(&path, origin.as_deref())
                } else {
                    gitstate::has_content(&path, origin.as_deref())
                };
                if !worth || gitstate::holds(&path, self.written.get(&path).map(String::as_str)) {
                    continue;
                }
                // An empty list is "yes", so that only a clear answer counts as one.
                let safe = self.ask_git(format!("recoverable\0{path}"), || match gitstate::recoverable(&path)? {
                    true => Some(vec![]),
                    false => None,
                });
                if safe.is_none() {
                    let what = if dotenv { "the values in it" } else { "what is in it" };
                    let how = if blank { "Empties" } else { "Replaces" };
                    let message = format!("{how} {}, and git can't bring back {what}", basename(&name));
                    self.asked.insert(name); // one question about one file
                    self.found(Severity::High, message, false, true);
                    return;
                }
            }
        }
    }

    /// Remember that the old content of `target` would be replaced (see precious.rs).
    pub fn overwrites(&mut self, target: &str, env: &Env, sources: &[String]) {
        if env.is_remote() || unknown(target) {
            return;
        }
        for cwd in &env.cwds {
            let Some(full) = self.paths.resolve(&plain(target), cwd.as_deref()) else { continue };
            if self.absent.contains(&full) || self.over.len() >= 200 {
                continue; // `[ -f x ] || cp y x`
            }
            self.over.extend(Self::landing(&full, sources).into_iter().map(|name| (cwd.clone(), name)));
        }
    }

    pub fn write(&mut self, target: &str, env: &Env, append: bool) {
        self.write_from(target, env, append, false, &[]);
    }

    /// `edits`: the program changes the file in place. `sources`: what `cp` puts there.
    pub fn write_from(&mut self, target: &str, env: &Env, append: bool, edits: bool, sources: &[String]) {
        if !append && !edits {
            self.overwrites(target, env, sources);
            self.env_lost(target, env, sources, false);
        }
        if !append {
            self.note_write(env, target); // appending loses nothing
        }
        self.acts |= !["/dev/null", "/dev/stdout", "/dev/stderr"].contains(&plain(target).as_str());
        self.cred_text.push(show(target));
        if !env.is_remote() && !unknown(target) && self.created.len() < 50 {
            for cwd in &env.cwds {
                if let Some(full) = self.paths.resolve(&plain(target), cwd.as_deref()).map(|f| real(&f)) {
                    if std::fs::symlink_metadata(&full).is_err() {
                        self.created.push(full);
                    }
                }
            }
        }
        if let Some((severity, why)) = env.cwds.iter().find_map(|cwd| self.paths.write(target, cwd.as_deref())) {
            self.hit(severity, format!("{why} ({})", show(target)));
        }
    }

    pub fn save(&mut self, outs: &[(String, bool)], text: &str, env: &Env) {
        for (name, append) in outs {
            let Some(path) = self.place(name, env) else { continue };
            if text.contains(UN) {
                self.downloads.insert(path.clone());
            } else if !append && !env.maybe {
                self.downloads.remove(&path); // written over with something else
            }
            let file = self.files.entry(path).or_default();
            if !append {
                file.clear();
            }
            file.push_str(text);
        }
    }

    /// The full path of a file, if it is known.
    pub fn place(&self, name: &str, env: &Env) -> Option<String> {
        if unknown(name) || env.cwds.is_empty() { None } else { self.paths.resolve(&plain(name), env.cwd()) }
    }

    pub fn read(&self, name: &str, env: &Env) -> String {
        let Some(path) = self.place(name, env) else {
            return if is_secret(name) { KEY } else { UQ }.into();
        };
        match self.files.get(&path) {
            Some(text) => text.clone(),
            None if is_secret(&path) => KEY.into(),
            None if downloads::holds(self, Some(&path)) => UN.into(),
            None => UQ.into(),
        }
    }

    // -- expansion ----------------------------------------------------------------------
    /// A variable's text; None if it isn't known.
    pub fn value(&self, name: &str, env: &Env) -> Option<String> {
        if let Some(v) = env.first(name) {
            return Some(v.into());
        }
        match name {
            "HOME" => return Some(self.paths.home.clone()),
            "OLDPWD" if matches!(env.old.first(), Some(Some(_))) => return env.old[0].clone(),
            "PWD" | "OLDPWD" if env.cwd().is_some() => return env.cwd().map(String::from),
            "CLAUDE_PROJECT_DIR" => return Some(self.paths.workspace.clone()),
            "TMPDIR" | "TEMP" | "TMP" => {
                if env.foreign || env.is_remote() {
                    return None; // empty there, more likely than not: `"$TMPDIR/"*` would be `/*`
                }
                // macOS sets TMPDIR for everyone, and the hook sees the same one. Only a real temp folder is taken at its word.
                let folder = self.paths.posix(&env_set(name).unwrap_or_default());
                let inside = self.paths.temp_place(&format!("{}/x", folder.trim_end_matches('/'))) == Some(true);
                return inside.then_some(folder);
            }
            _ => {}
        }
        if is_digits(name) || matches!(name, "@" | "*" | "#") {
            let args = env.args.as_ref()?;
            return Some(match name {
                "#" => args.len().saturating_sub(1).to_string(),
                "@" | "*" => args.get(1..).unwrap_or(&[]).join(" "),
                _ => match name.parse::<usize>().ok().and_then(|n| args.get(n)) {
                    Some(arg) => arg.clone(),
                    None => if name == "0" { "bash" } else { "" }.into(),
                },
            });
        }
        constant(name).map(String::from)
    }

    fn var(&mut self, part: &Part, env: &mut Env) -> Res {
        let (name, op) = (part.text.as_str(), part.op.as_str());
        let uq = || Ok(UQ.to_string());
        if op == "?unknown" {
            return uq();
        }
        if op.starts_with('!') {
            let target = self.value(name, env).filter(|r| !r.is_empty() && r.chars().all(is_word));
            return Ok(target.and_then(|r| self.value(&r, env)).unwrap_or(UQ.into()));
        }
        let val = self.value(name, env);
        if op.starts_with('#') && part.arg.is_none() {
            return Ok(val.filter(|v| !unknown(v)).map_or(UQ.into(), |v| v.chars().count().to_string()));
        }
        let arg = match &part.arg {
            Some(arg) => self.join_marked(arg, env)?,
            None => String::new(),
        };
        let mut val = val;
        match op {
            ":-" | "-" | ":=" | "=" => {
                let set = env.vars.contains_key(name) || val.as_ref().is_some_and(|v| !v.is_empty() || is_digits(name));
                if set {
                    val = val.filter(|v| !v.is_empty()).or(Some(arg));
                } else if TEMP_VARS.contains(&name) && env_set(name).is_none() && !(env.foreign || env.is_remote()) {
                    val = Some(arg);
                } else {
                    val = None;
                }
                if let (":=" | "=", Some(v)) = (op, &val) {
                    env.assign(name, &plain(v));
                }
                return Ok(match val {
                    Some(v) if v.contains(KEY) => KEY.into(),
                    Some(v) if v.contains(TOKEN) => TOKEN.into(),
                    Some(v) if starts_unknown(&v) => UQ.into(),
                    Some(v) => v,
                    None => UQ.into(),
                });
            }
            ":+" | "+" => return Ok(val.map_or(UQ.into(), |v| if v.is_empty() { String::new() } else { arg })),
            ":?" | "?" => return Ok(val.unwrap_or(US.into())),
            _ => {}
        }
        let Some(val) = val else { return uq() };
        if op.is_empty() || op.starts_with('[') {
            return Ok(val);
        }
        for mark in [KEY, TOKEN] {
            if val.contains(mark) {
                return Ok(mark.into());
            }
        }
        if unknown(&val) {
            return if starts_unknown(&val) { uq() } else { Ok(val) };
        }
        let glob = plain(&arg);
        // Trying every length of a long text against a pattern takes too long.
        if val.len() > 300 && (glob.matches('*').count() > 1 || val.len() > 4000) && matches!(op, "#" | "##" | "%" | "%%" | "/" | "//") {
            return uq();
        }
        Ok(match op {
            ":" => {
                let mut nums = glob.split(':').map(str::trim);
                let start = nums.next().unwrap_or("");
                let start = if start.is_empty() { Ok(0) } else { start.parse::<i64>() };
                let end = nums.next().map(str::parse::<i64>).transpose();
                let (Ok(start), Ok(end)) = (start, end) else { return uq() };
                let val = slice(&val, start, None);
                if end.is_some() { slice(&val, 0, end) } else { val }
            }
            "#" | "##" | "%" | "%%" => trim(&val, &glob, op),
            "/" | "//" => {
                let (old, new) = glob.split_once('/').unwrap_or((&glob, ""));
                if old.is_empty() {
                    return Ok(val);
                }
                let Ok(re) = fancy_regex::Regex::new(&glob_regex(old)) else { return uq() };
                re.replacen(&val, usize::from(op == "/"), fancy_regex::NoExpand(new)).into_owned()
            }
            "^^" => val.to_uppercase(),
            ",," => val.to_lowercase(),
            "^" | "," => {
                let first = val.chars().next().map_or(0, char::len_utf8);
                let (a, b) = val.split_at(first);
                format!("{}{b}", if op == "^" { a.to_uppercase() } else { a.to_lowercase() })
            }
            _ => val,
        })
    }

    /// The word as one string, with marks for wildcards, unknown text and word boundaries.
    fn marked(&mut self, word: &Word, env: &mut Env) -> Res {
        let mut out = String::new();
        for p in &word.parts {
            let text = match p.kind {
                PartKind::Lit => {
                    if p.quoted {
                        out.push(EMPTY);
                    }
                    out.push_str(&p.text);
                    continue;
                }
                PartKind::PSub => {
                    let text = self.body(p, env)?;
                    // Hand the output over as a readable "file".
                    let name = format!("/dev/fd/psub{}", self.files.len());
                    out.push_str(&name);
                    self.files.insert(name, text);
                    continue;
                }
                PartKind::Arith => {
                    if let Some(arg) = &p.arg {
                        self.joined(arg, env)?;
                        let known = arg.parts.iter().all(|q| q.kind == PartKind::Lit);
                        let expr: String = if known { arg.parts.iter().map(|q| plain(&q.text)).collect() } else { String::new() };
                        out.push_str(if is_digits(expr.trim()) { expr.trim() } else { "4242" });
                    }
                    continue;
                }
                PartKind::Var => {
                    if let Some(args) = env.args.as_ref().filter(|a| p.text == "@" && p.quoted && p.op.is_empty() && !a.is_empty()) {
                        let args: Vec<String> = args[1..].iter().map(|a| format!("{EMPTY}{a}")).collect();
                        out.push_str(&args.join(&SEP.to_string()));
                        continue;
                    }
                    self.var(p, env)?
                }
                PartKind::Sub => self.body(p, env)?.trim_end_matches('\n').to_string(),
            };
            if p.quoted {
                out.push(EMPTY);
                out.push_str(&text);
            } else {
                split(&text, env.first("IFS").unwrap_or(""), &mut out);
            }
        }
        let len = out.chars().count();
        self.tick(len / 200)?; // every later step reads all of it again
        if len > MAX_TEXT * 4 && word.parts.iter().any(|p| p.kind != PartKind::Lit) {
            return Err(Halt::TooComplex);
        }
        Ok(out)
    }

    /// What the command inside `$(...)` or `<(...)` prints.
    fn body(&mut self, part: &Part, env: &Env) -> Res {
        match &part.body {
            Some(body) => self.seq(body, &mut env.clone(), ""),
            None => Ok(String::new()),
        }
    }

    /// The word as a single string, no splitting (assignments, heredocs, here-strings).
    fn joined(&mut self, word: &Word, env: &mut Env) -> Res {
        Ok(plain(&self.join_marked(word, env)?))
    }

    /// The same, with its wildcards still marked.
    fn join_marked(&mut self, word: &Word, env: &mut Env) -> Res {
        let text = self.marked(word, env)?;
        let text = self.tilde(text, env);
        Ok(text.chars().filter(|c| *c != EMPTY).map(|c| match c {
            SEP => ' ',
            UU => UQ,
            c => c,
        }).collect())
    }

    fn tilde(&self, text: String, env: &Env) -> String {
        let Some(after) = text.strip_prefix(TILDE) else { return text };
        let len = after.find(|c| !(is_word(c) || ".+-".contains(c))).unwrap_or(after.len());
        let (who, rest) = after.split_at(len);
        if !(rest.is_empty() || rest == "\n" || rest.starts_with(['/', '\\'])) {
            return text;
        }
        let home = match who {
            "+" | "-" => env.cwd().map_or(UQ.into(), String::from),
            "" => self.paths.home.clone(),
            "root" => "/root".into(),
            who if self.paths.home.starts_with("/Users/") => format!("{}/{who}", dirname(&self.paths.home)),
            who => format!("/home/{who}"),
        };
        home + rest
    }

    fn expand(&mut self, word: &Word, env: &mut Env) -> Res<Vec<String>> {
        self.tick(1)?;
        let mut fields = vec![];
        let marked = self.marked(word, env)?;
        for text in self.braces(marked)? {
            for piece in text.split(SEP).filter(|p| !p.is_empty()) {
                fields.push(self.tilde(piece.replace(EMPTY, ""), env));
            }
        }
        Ok(fields)
    }

    /// {a,b} and {1..3}.
    fn braces(&mut self, text: String) -> Res<Vec<String>> {
        let mut from = text.find(mk::LBRACE);
        while let Some(start) = from {
            let width = mk::LBRACE.len_utf8();
            let (mut level, mut cuts, mut end) = (0, vec![], None);
            for (i, c) in text[start..].char_indices() {
                match c {
                    mk::LBRACE => level += 1,
                    mk::RBRACE => {
                        level -= 1;
                        if level == 0 {
                            end = Some(start + i);
                            break;
                        }
                    }
                    mk::COMMA if level == 1 => cuts.push(start + i),
                    _ => {}
                }
            }
            let Some(end) = end else { break };
            let inside = &text[start + width..end];
            let mut options: Vec<String> = vec![];
            if !cuts.is_empty() {
                let mut a = start;
                for b in cuts.into_iter().chain([end]) {
                    options.push(text[a + width..b].to_string());
                    a = b;
                }
            } else if let Some((a, b)) = inside.split_once("..") {
                options = range(a, b);
            }
            if !options.is_empty() {
                self.tick(options.len())?;
                let (head, tail) = (&text[..start], &text[end + width..]);
                let mut out = vec![];
                for o in options {
                    out.extend(self.braces(format!("{head}{o}{tail}"))?);
                }
                return Ok(out);
            }
            from = text[start + width..].find(mk::LBRACE).map(|at| at + start + width);
        }
        Ok(vec![text])
    }

    // -- simple commands -----------------------------------------------------------------
    fn simple(&mut self, node: &Simple, env: &mut Env, stdin: &str) -> Res {
        let mut names = BTreeSet::new();
        node.words.iter().for_each(|w| var_names(w, &mut names));
        names.retain(|n| env.vars.get(*n).is_some_and(|v| v.len() > 1));
        if !names.is_empty() {
            // a variable that could hold one of several values: try each
            let options: Vec<(&str, Vec<Rc<str>>)> = names.into_iter().map(|n| (n, env.vars[n].clone())).collect();
            let total = options.iter().fold(1usize, |n, (_, v)| n.saturating_mul(v.len()));
            let mut out = String::new();
            for k in 0..total.min(8) {
                let mut trial = env.clone();
                let mut left = k;
                for (name, values) in options.iter().rev() {
                    trial.vars.insert(name.to_string(), vec![values[left % values.len()].clone()]);
                    left /= values.len();
                }
                out = self.simple(node, &mut trial, stdin)?;
            }
            return Ok(out);
        }
        for (name, append, value) in &node.assigns {
            let mut text = match value {
                Assigned::List(words) => {
                    let mut all = vec![];
                    for w in words {
                        all.extend(self.expand(w, env)?.iter().map(|f| plain(f)));
                    }
                    all.join(" ")
                }
                Assigned::One(word) => self.joined(word, env)?,
            };
            if let Some(old) = env.first(name).filter(|_| *append) {
                text = format!("{old}{}{text}", if matches!(value, Assigned::List(_)) { " " } else { "" });
            }
            if COMMAND_VARS.contains(&name.as_str()) && !unknown(&text) {
                self.text(&text, env)?;
            }
            if node.words.is_empty() {
                env.assign(name, &text);
            }
        }
        let mut fields = vec![];
        for w in &node.words {
            fields.extend(self.expand(w, env)?);
        }
        let mut kept: Vec<(&str, Option<Vec<Rc<str>>>)> = vec![];
        if !fields.is_empty() {
            // `TMPDIR=/ sh -c ...`: the child sees this one
            let mut given = vec![];
            for (name, _, value) in &node.assigns {
                if let Assigned::One(word) = value {
                    if TEMP_VARS.contains(&name.as_str()) {
                        given.push((name.as_str(), self.joined(word, env)?));
                    }
                }
            }
            for (name, value) in given {
                if !kept.iter().any(|k| k.0 == name) {
                    kept.push((name, env.vars.get(name).cloned()));
                }
                env.set(name, &value);
            }
        }
        let (stdin, outs) = self.redirects(&node.redirs, env, stdin)?;
        let mut out = String::new();
        if !fields.is_empty() {
            let bare = matches!(node.words[0].parts.as_slice(), [p] if p.kind == PartKind::Lit && !p.quoted);
            let alias = env.aliases.get(&fields[0]).filter(|_| bare && env.calls < 10).cloned();
            if let Some(value) = alias {
                out = self.alias(&value, &fields, env, &stdin)?;
            } else {
                let mut ifs = None;
                for (name, _, value) in &node.assigns {
                    if let (None, "IFS", Assigned::One(word)) = (&ifs, name.as_str(), value) {
                        ifs = Some(self.joined(word, env)?);
                    }
                }
                let old = env.vars.get("IFS").cloned();
                if let Some(ifs) = &ifs {
                    env.set("IFS", ifs);
                }
                out = self.run(&fields, env, &stdin, false)?;
                if ifs.is_some() {
                    restore(env, "IFS", old);
                }
            }
        } else if !node.redirs.is_empty() && (outs.is_empty() || node.redirs.iter().any(|r| r.heredoc || r.op == "<" || r.op == "<<<")) {
            out = stdin.clone(); // $(<file)
        }
        for (name, old) in kept {
            restore(env, name, old);
        }
        self.save(&outs, &out, env);
        if !outs.is_empty() && prints_nothing(&fields) {
            for (name, append) in &outs {
                if !append {
                    self.env_lost(name, env, &[], true);
                }
            }
        }
        Ok(if outs.is_empty() { out } else { String::new() })
    }

    fn alias(&mut self, value: &str, fields: &[String], env: &mut Env, stdin: &str) -> Res {
        let mut inner = Env { calls: env.calls + 1, ..env.clone() };
        inner.aliases.remove(&fields[0]);
        let tree = parse(value, false)?;
        if let [(pipe, _)] = tree.items.as_slice() {
            if let [Command::Simple(one)] = pipe.commands.as_slice() {
                let mut all = vec![];
                for w in &one.words {
                    all.extend(self.expand(w, env)?);
                }
                all.extend_from_slice(&fields[1..]);
                return self.run(&all, &mut inner, stdin, true);
            }
        }
        self.seq(&tree, &mut inner, stdin)
    }

    /// Look at one program and its final arguments. Returns what it would print, as far as that is known.
    pub fn run(&mut self, fields: &[String], env: &mut Env, stdin: &str, bent: bool) -> Res {
        let Some(first) = fields.first() else { return Ok(UQ.into()) };
        match plain(first).as_str() {
            "[" => self.existence_test(&fields[1..fields.len().max(2) - 1], env),
            "test" => self.existence_test(&fields[1..], env),
            _ => {}
        }
        self.tick(1)?;
        self.deeper(|sh| programs::run_program(sh, fields, env, stdin, bent))
    }

    /// `run` in a child that can't change `env`.
    pub fn run_child(&mut self, fields: &[String], env: &Env, stdin: &str) -> Res {
        self.run(fields, &mut env.clone(), stdin, false)
    }

    /// What running this would report, without reporting it.
    pub fn trial(&mut self, fields: &[String], env: &Env, stdin: &str) -> Res<Vec<Hit>> {
        let kept = std::mem::take(&mut self.hits);
        let (asked, changes, over) = (self.asked.clone(), self.changes.len(), self.over.len());
        let result = self.run_child(fields, env, stdin);
        self.asked = asked;
        self.changes.truncate(changes);
        self.over.truncate(over);
        let found = std::mem::replace(&mut self.hits, kept);
        result.map(|_| found)
    }

    // -- files that hold code -------------------------------------------------------------
    /// (content, is it from disk) of a script about to be run.
    pub fn load(&self, name: &str, env: &Env) -> Option<(String, bool)> {
        let path = self.place(name, env)?;
        if let Some(text) = self.files.get(&path) {
            return Some((text.clone(), false));
        }
        if env.is_remote() {
            return None;
        }
        let path = real(&path);
        std::fs::metadata(&path).ok().filter(|m| m.is_file() && m.len() <= MAX_FILE)?;
        let bytes = std::fs::read(&path).ok().filter(|b| !b.contains(&0))?;
        // Python reads text with universal newlines.
        Some((clean(&String::from_utf8_lossy(&bytes).replace("\r\n", "\n").replace('\r', "\n")), true))
    }

    /// Run a script file. One that was already on disk is reported only if it would do critical damage.
    pub fn script(&mut self, name: &str, args: &[String], env: &Env, stdin: &str, kind: &str) -> Res {
        let Some((text, disk)) = self.load(name, env) else { return Ok(UQ.into()) };
        if env.calls > 6 {
            return Ok(UQ.into());
        }
        let shebang = if text.starts_with("#!") { text.lines().next().unwrap_or("") } else { "" };
        let named = ["python", "node", "ruby", "perl", "php"].into_iter().find(|k| shebang.contains(k)).unwrap_or("sh");
        let kind = if kind.is_empty() { named } else { kind };
        let kept = std::mem::take(&mut self.hits);
        let (steps, uncalled) = (self.steps, self.uncalled.clone());
        let outer = self.from_disk;
        self.from_disk |= disk;
        let argv = std::iter::once(name.to_string()).chain(args.iter().cloned()).collect();
        let mut inner = Env { args: Some(argv), calls: env.calls + 1, vars: HashMap::new(), ..env.clone() };
        let result = if kind == "sh" {
            self.text_in(&text, &mut inner, stdin, false, false)
        } else {
            programs::run_code(self, kind, &text, &inner, stdin, args, false)
        };
        let found = std::mem::replace(&mut self.hits, kept);
        self.from_disk = outer;
        let out = match result {
            Err(Halt::TooComplex) if disk => UQ.into(),
            other => other?,
        };
        if disk {
            // a long but ordinary script must not use up the budget for the command itself
            (self.steps, self.uncalled) = (steps, uncalled);
        }
        self.hits.extend(found.into_iter().filter(|h| !disk || h.checked || (h.severity == Severity::Critical && !h.guess)));
        Ok(out)
    }
}

fn with(known: &Rc<HashSet<String>>, more: Option<String>) -> Rc<HashSet<String>> {
    match more {
        Some(path) => Rc::new(known.iter().cloned().chain([path]).collect()),
        None => known.clone(),
    }
}

fn restore(env: &mut Env, name: &str, old: Option<Vec<Rc<str>>>) {
    match old {
        Some(old) if !old.is_empty() => env.vars.insert(name.into(), old),
        _ => env.vars.remove(name),
    };
}

fn var_names<'a>(word: &'a Word, into: &mut BTreeSet<&'a str>) {
    for p in &word.parts {
        if p.kind == PartKind::Var {
            into.insert(&p.text);
        }
        if let Some(arg) = &p.arg {
            var_names(arg, into);
        }
    }
}

/// What an unquoted expansion turns into: words are split and wildcards come alive.
fn split(text: &str, ifs: &str, out: &mut String) {
    let own = !ifs.is_empty() && !unknown(ifs);
    let mut gap = false;
    for c in text.chars() {
        let c = if c == UQ { UU } else { c };
        if if own { ifs.contains(c) } else { c.is_whitespace() } {
            if !gap {
                out.push(SEP);
            }
            gap = true;
            continue;
        }
        gap = false;
        out.push(if "*?[".contains(c) { mk::active(c) } else { c });
    }
}

/// `${x#glob}`, `${x##glob}`, `${x%glob}` and `${x%%glob}`.
fn trim(val: &str, glob: &str, op: &str) -> String {
    let front = op.starts_with('#');
    let mut cuts: Vec<usize> = val.char_indices().map(|(i, _)| i).chain([val.len()]).collect();
    // From the shortest piece to the longest, or the other way round for a doubled sign.
    if front == (op.len() == 2) {
        cuts.reverse();
    }
    let fits = cuts.into_iter().find(|n| fnmatch(if front { &val[..*n] } else { &val[*n..] }, glob));
    match fits {
        Some(n) => if front { &val[n..] } else { &val[..n] }.to_string(),
        None => val.to_string(),
    }
}

/// `{1..3}` and `{a..e}`.
fn range(a: &str, b: &str) -> Vec<String> {
    let number = |s: &str| {
        let digits = s.strip_prefix('-').unwrap_or(s);
        (is_digits(digits) && digits.len() <= 6).then(|| s.parse::<i64>().ok()).flatten()
    };
    let letter = |s: &str| {
        let mut chars = s.chars();
        chars.next().filter(|c| is_word(*c) && chars.next().is_none()).map(|c| c as i64)
    };
    let steps = |lo: i64, hi: i64, most: usize| -> Vec<i64> {
        if hi >= lo { (lo..=hi).take(most).collect() } else { (hi..=lo).rev().take(most).collect() }
    };
    if let (Some(lo), Some(hi)) = (number(a), number(b)) {
        return steps(lo, hi, 50).iter().map(i64::to_string).collect();
    }
    match (letter(a), letter(b)) {
        (Some(lo), Some(hi)) => steps(lo, hi, 60).iter().filter_map(|n| char::from_u32(*n as u32)).map(String::from).collect(),
        _ => vec![],
    }
}

/// Is there nothing here but text from a quoted unknown, blanks and what is in `also`?
pub fn only_unknown(text: &str, also: &str) -> bool {
    text.chars().all(|c| c == UQ || c == ' ' || c == '\n' || also.contains(c))
}

/// The first line that a pattern written for whole words matches, for handlers that read `NAME=value`.
pub fn assignment(text: &str) -> Option<(String, String)> {
    let m = captures(re!(r"(?s)^([A-Za-z_]\w*)\+?=(.*)"), text)?;
    Some((m[1].to_string(), m[2].to_string()))
}

/// `[A-Za-z_]\w*`, whole.
pub fn is_name(text: &str) -> bool {
    is_match(re!(r"^[A-Za-z_]\w*\z"), text)
}
