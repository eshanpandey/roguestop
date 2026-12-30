//! Ask git what a command would really lose. Port of `gitstate.py`. Only commands that read are run here.
//!
//! `None` means "could not tell": git is missing, too slow or failed. A folder that is not in a
//! repository is an answer, not a failure.

use crate::re::is_match;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_millis(1500);
const NOWHERE: &str = if cfg!(windows) { "nul" } else { "/dev/null" };
/// Folders and files that a build or a tool makes again. Losing them costs time, not work.
const REBUILT: [&str; 18] = ["node_modules", "__pycache__", "dist", "build", "target", ".venv", "venv", ".pytest_cache", ".mypy_cache", ".ruff_cache",
                             ".tox", ".next", ".nuxt", ".turbo", ".cache", ".gradle", "coverage", "htmlcov"];
const REBUILT_SUFFIX: [&str; 11] = [".pyc", ".pyo", ".o", ".obj", ".class", ".egg-info", ".log", ".tmp", ".tsbuildinfo", ".coverage", ".DS_Store"];

pub fn digest(text: &str) -> String {
    let sum = Sha256::digest(text.replace("\r\n", "\n").as_bytes());
    sum.iter().take(10).map(|b| format!("{b:02x}")).collect()
}

/// `.env`, `.env.local`, `prod.env`; not the examples that projects commit.
pub fn env_file(name: &str) -> bool {
    is_match(re!(r"(?i)^(?!.*\b(?:example|sample|template|dist)\b)(?:\.env(?:\.[\w.-]+)?|[\w.-]+\.env)\z"), name)
}

/// Is this path, taken from the home folder, something a person wrote or keeps: a settings file, a document, a picture?
pub fn users_own(relative: &str) -> bool {
    let slashed = relative.replace('\\', "/");
    let (top, rest) = slashed.split_once('/').unwrap_or((&slashed, ""));
    if rest.is_empty() {
        return top.starts_with('.') && !["history", "hst", ".DS_Store", ".log", ".tmp"].iter().any(|s| top.ends_with(s));
    }
    [".config", "Documents", "Desktop", "Pictures"].contains(&top) && !rebuilt(relative)
}

fn size(path: &str) -> Option<u64> {
    std::fs::metadata(path).ok().filter(|m| m.is_file()).map(|m| m.len())
}

fn head(path: &str, most: u64) -> Option<Vec<u8>> {
    size(path)?;
    let mut out = vec![];
    std::fs::File::open(path).ok()?.take(most).read_to_end(&mut out).ok()?;
    Some(out)
}

/// Is there a file here, with something in it that writing over it would lose?
pub fn has_content(path: &str, unless_same_as: Option<&str>) -> bool {
    let Some(len) = size(path).filter(|n| *n > 0) else { return false };
    if let Some(other) = unless_same_as.filter(|o| len <= 2_000_000 && size(o) == Some(len)) {
        return match (std::fs::read(path), std::fs::read(other)) {
            (Ok(a), Ok(b)) => a != b,
            _ => false,
        };
    }
    true
}

/// Does this `.env` file set anything that writing over it would lose?
pub fn has_values(path: &str, unless_same_as: Option<&str>) -> bool {
    let Some(text) = head(path, 200_000) else { return false };
    if unless_same_as.and_then(|o| head(o, 200_000)).is_some_and(|other| other == text) {
        return false;
    }
    text.split(|b| *b == b'\n' || *b == b'\r').any(|line| line.contains(&b'=') && !line.trim_ascii_start().starts_with(b"#"))
}

/// Is `path` still exactly what was noted there?
pub fn holds(path: &str, expected: Option<&str>) -> bool {
    let Some(expected) = expected.filter(|e| !e.is_empty()) else { return false };
    size(path).is_some_and(|n| n <= 2_000_000) && std::fs::read(path).is_ok_and(|b| digest(&String::from_utf8_lossy(&b)) == expected)
}

pub fn rebuilt(path: &str) -> bool {
    let path = path.replace('\\', "/");
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    parts.iter().any(|p| REBUILT.contains(p)) || parts.last().is_some_and(|p| REBUILT_SUFFIX.iter().any(|s| p.ends_with(s)))
}

/// The git on PATH. Never one from `folder`, which may have come with the project.
fn program(folder: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    let exe = std::env::split_paths(&path).map(|p| p.join(name)).find(|p| p.is_file())?;
    let same = |a: &Path| std::path::absolute(a).ok();
    (exe.is_absolute() && same(exe.parent()?) != same(Path::new(folder))).then_some(exe)
}

fn git(folder: &str, args: &[&str]) -> Option<(i32, String)> {
    let mut command = Command::new(program(folder)?);
    // A repository's own config must not get to run a program just because we looked at it.
    command.args(["-c", "core.fsmonitor=false", "-c", &format!("core.hooksPath={NOWHERE}"), "--no-optional-locks", "-C", folder]).args(args);
    command.env_remove("GIT_DIR").env_remove("GIT_WORK_TREE").env_remove("GIT_INDEX_FILE");
    command.env("GIT_OPTIONAL_LOCKS", "0").env("GIT_TERMINAL_PROMPT", "0").env("LC_ALL", "C");
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // no console window
    let mut child = command.spawn().ok()?;
    let until = Instant::now() + LIMIT;
    let collect = |mut from: Box<dyn Read + Send>| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut out = vec![];
            let _ = from.read_to_end(&mut out);
            let _ = tx.send(out);
        });
        rx
    };
    let out = collect(Box::new(child.stdout.take()?));
    let err = collect(Box::new(child.stderr.take()?));
    let left = || until.saturating_duration_since(Instant::now());
    let done = out.recv_timeout(left()).ok().zip(err.recv_timeout(left()).ok());
    let Some((out, err)) = done else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let code = child.wait().ok()?.code().unwrap_or(-1);
    if code != 0 && String::from_utf8_lossy(&err).contains("not a git repository") {
        return Some((128, String::new()));
    }
    Some((code, String::from_utf8_lossy(&out).into_owned()))
}

/// (XY, path from the top of the repository) for each entry; empty outside a repository.
fn status(folder: &str, args: &[&str]) -> Option<Vec<(char, char, String)>> {
    let (code, text) = git(folder, &[&["status", "--porcelain=v1", "-z"], args].concat())?;
    if code != 0 && code != 128 {
        return None;
    }
    let mut out = vec![];
    let mut fields = text.split('\0');
    while let Some(item) = fields.next() {
        let mut chars = item.chars();
        if let (Some(x), Some(y), Some(_)) = (chars.next(), chars.next(), chars.next()) {
            if !chars.as_str().is_empty() {
                out.push((x, y, chars.as_str().to_string()));
                if x == 'R' || x == 'C' {
                    fields.next(); // the old name of a rename
                }
            }
        }
    }
    Some(out)
}

/// The files whose uncommitted changes `git restore` or `git checkout` of `specs` would overwrite.
///
/// `staged`: the index is overwritten too. `untracked`: files are taken from another commit,
/// which may write over one that git does not track. No specs: anywhere in the repository.
/// `own`: (path, digest) of files whose only uncommitted change is the agent's; those don't count.
pub fn lost(folder: &str, specs: &[&str], staged: bool, untracked: bool, own: &[(String, String)]) -> Option<Vec<String>> {
    let mut args = vec![if untracked { "--untracked-files=all" } else { "--untracked-files=no" }, "--"];
    args.extend(if specs.is_empty() { &[":/"] } else { specs });
    let mut top = None;
    let mut out = vec![];
    for (x, y, path) in status(folder, &args)? {
        let conflict = x == 'U' || y == 'U' || (x == 'A' && y == 'A') || (x == 'D' && y == 'D');
        let mine = !own.is_empty() && x == ' ' && y == 'M';
        let full = if mine || conflict {
            let top = top.get_or_insert_with(|| toplevel(folder));
            crate::home::real(&Path::new(top.as_str()).join(&path)).to_string_lossy().into_owned()
        } else {
            String::new()
        };
        if mine && own.iter().any(|(p, d)| *p == full && holds(&full, Some(d))) {
            continue;
        }
        if conflict {
            if !conflicted(&full) {
                out.push(path); // otherwise nobody has resolved it yet: both sides are still in git
            }
        } else if "MT?".contains(y) || (staged && "MARCT".contains(x)) {
            out.push(path);
        }
    }
    Some(out)
}

pub fn toplevel(folder: &str) -> String {
    match git(folder, &["rev-parse", "--show-toplevel"]) {
        Some((0, out)) => out.trim().to_string(),
        _ => folder.to_string(),
    }
}

fn conflicted(path: &str) -> bool {
    head(path, 2_000_000).is_some_and(|text| text.split(|b| *b == b'\n').any(|line| line.starts_with(b"<<<<<<< ")))
}

/// Could git give back exactly what this file holds now?
pub fn recoverable(path: &str) -> Option<bool> {
    let file = Path::new(path);
    let (folder, name) = (file.parent()?.to_string_lossy(), file.file_name()?.to_string_lossy());
    let (code, _) = git(&folder, &["--literal-pathspecs", "ls-files", "--error-unmatch", "--", &name])?;
    if code != 0 {
        return Some(false); // not tracked, ignored or not in a repository
    }
    let entries = status(&folder, &["--untracked-files=no", "--", &format!(":(literal){name}")])?;
    Some(entries.iter().all(|(_, y, _)| *y == ' ')) // clean, or exactly what is staged
}

/// What `git clean` with these options would delete that a build can't make again.
pub fn would_clean(folder: &str, options: &[&str], specs: &[&str]) -> Option<Vec<String>> {
    let (code, text) = git(folder, &[&["clean", "--dry-run"], options, &["--"], specs].concat())?;
    if code != 0 && code != 128 {
        return None;
    }
    Some(text.lines().filter_map(|l| l.split_once(" remove ")).map(|l| l.1).filter(|n| !n.is_empty() && !rebuilt(n)).map(String::from).collect())
}
