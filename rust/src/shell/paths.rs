//! What a path means to a delete, move or overwrite: the system, the home folder, the project or scratch
//! space. Port of `shell/paths.py`.

use super::marks::{is_glob, is_unknown, plain, starts_unknown, unknown};
use crate::home;
use crate::models::Severity;
use crate::re::{self, is_match};
use std::path::Path;

// -- posixpath -----------------------------------------------------------------

pub fn normpath(path: &str) -> String {
    let lead = match path.len() - path.trim_start_matches('/').len() {
        0 => "",
        2 => "//",
        _ => "/",
    };
    let mut parts: Vec<&str> = vec![];
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|p| *p != "..") => {
                parts.pop();
            }
            ".." if !lead.is_empty() => {}
            part => parts.push(part),
        }
    }
    let out = format!("{lead}{}", parts.join("/"));
    if out.is_empty() { ".".into() } else { out }
}

pub fn basename(path: &str) -> &str {
    &path[path.rfind('/').map_or(0, |i| i + 1)..]
}

pub fn dirname(path: &str) -> &str {
    let head = &path[..path.rfind('/').map_or(0, |i| i + 1)];
    let bare = head.trim_end_matches('/');
    if bare.is_empty() { head } else { bare }
}

pub fn join(folder: &str, name: &str) -> String {
    if name.starts_with('/') {
        name.into()
    } else if folder.is_empty() || folder.ends_with('/') {
        format!("{folder}{name}")
    } else {
        format!("{folder}/{name}")
    }
}

/// `posixpath.relpath` for two absolute paths.
pub fn relpath(path: &str, start: &str) -> String {
    let (path, start) = (normpath(path), normpath(start));
    let split = |p: &str| p.split('/').filter(|s| !s.is_empty()).map(String::from).collect::<Vec<_>>();
    let (path, start) = (split(&path), split(&start));
    let shared = path.iter().zip(&start).take_while(|(a, b)| a == b).count();
    let mut out = vec!["..".to_string(); start.len() - shared];
    out.extend_from_slice(&path[shared..]);
    if out.is_empty() { ".".into() } else { out.join("/") }
}

/// `fnmatch.fnmatchcase`: `*`, `?` and `[...]` over the whole name.
pub fn fnmatch(name: &str, pattern: &str) -> bool {
    let (n, p): (Vec<char>, Vec<char>) = (name.chars().collect(), pattern.chars().collect());
    let (mut i, mut j) = (0, 0);
    let mut star = None; // (pattern after the last `*`, where its match ends)
    while i < n.len() {
        if p.get(j) == Some(&'*') {
            j += 1;
            star = Some((j, i));
            continue;
        }
        if let Some(next) = p.get(j).and_then(|_| one(n[i], &p, j)) {
            i += 1;
            j = next;
            continue;
        }
        let Some((after, end)) = star else { return false };
        star = Some((after, end + 1));
        (i, j) = (end + 1, after);
    }
    p[j..].iter().all(|c| *c == '*')
}

/// Does the single-character pattern at `j` accept `c`? Returns where the pattern goes on.
fn one(c: char, p: &[char], j: usize) -> Option<usize> {
    match p[j] {
        '?' => Some(j + 1),
        '[' => {
            let negated = p.get(j + 1) == Some(&'!');
            let from = j + 1 + usize::from(negated);
            // A `]` right at the start is a member. Without a closing one, `[` is an ordinary character.
            let Some(end) = p.get(from + 1..).and_then(|r| r.iter().position(|c| *c == ']')).map(|at| from + 1 + at) else {
                return (c == '[').then_some(j + 1);
            };
            let (set, mut k, mut found) = (&p[from..end], 0, false);
            while k < set.len() {
                if k + 2 < set.len() && set[k + 1] == '-' {
                    found |= (set[k]..=set[k + 2]).contains(&c);
                    k += 3;
                } else {
                    found |= set[k] == c;
                    k += 1;
                }
            }
            (found != negated).then_some(end + 1)
        }
        literal => (literal == c).then_some(j + 1),
    }
}

// -- spelling ------------------------------------------------------------------

/// Is this `C:`, `C:\x` or `C:/x`?
fn has_drive(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b.get(2), None | Some(b'/' | b'\\'))
}

/// `C:\x` and `C:/x` as `/c/x`, the way Git Bash writes them, and macOS's `/private/etc` as `/etc`.
pub fn posix(path: &str) -> String {
    if has_drive(path) {
        return format!("/{}{}", path[..1].to_ascii_lowercase(), &path[2..]).replace('\\', "/");
    }
    if path.starts_with("/private/") && is_match(re!(r"(?i)^/private/(?:etc|var|tmp)(?:/|\n?\z)"), path) {
        return path["/private".len()..].into(); // where macOS really keeps these three
    }
    path.into()
}

/// Are `Code/App` and `code/app` one folder here? Usually so on a Mac.
fn ignores_case(folder: &str) -> bool {
    let other: String = folder.chars()
        .flat_map(|c| if c.is_uppercase() { c.to_lowercase().collect::<Vec<_>>() } else { c.to_uppercase().collect() }).collect();
    if other == folder {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::metadata(folder), std::fs::metadata(&other)) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    matches!((std::fs::canonicalize(folder), std::fs::canonicalize(&other)), (Ok(a), Ok(b)) if a == b)
}

/// `path` with links resolved, and Windows short names written out. Never fails.
pub fn real(path: &str) -> String {
    let mut path = path.to_string();
    if cfg!(windows) {
        let slashed = path.replace('\\', "/");
        let b = slashed.as_bytes();
        if b.len() >= 2 && b[0] == b'/' && b[1].is_ascii_alphabetic() && matches!(b.get(2), None | Some(b'/')) {
            let rest = &slashed[2..]; // Git Bash's /c/x
            path = format!("{}:{}", &slashed[1..2], if rest.is_empty() { "/" } else { rest });
        } else if slashed.starts_with('/') && !slashed.starts_with("//") {
            return normpath(&slashed); // a path inside WSL or a container: nothing here to resolve
        }
    }
    home::real(Path::new(&path)).to_string_lossy().into_owned()
}

/// An absolute path as written and with links resolved, both with `/`.
fn spellings(path: &str) -> Vec<String> {
    [path.to_string(), real(path)].iter().map(|p| {
        let p = posix(p).replace('\\', "/");
        // Windows ignores trailing dots and spaces, and `x::$DATA` is x itself.
        let p = match p.as_bytes().last() {
            Some(b'.' | b' ' | b'a' | b'A' | b'\n') => re!(r"(?i)(?:::\$DATA|[ .])+(?=\n?\z)").replace_all(&p, "").into_owned(),
            _ => p,
        };
        if cfg!(windows) { p.to_lowercase() } else { p }
    }).collect()
}

/// Is this absolute path one of the files that keep RogueStop running?
pub fn guarded(path: &str) -> bool {
    let guard: &re::Regex = re!(concat!(
        r"(?i)/(?:\.(?:roguestop|agentguard)(?:/|\n?\z)|\.?(?:roguestop|agentguard)\.ya?ml\n?\z|\.claude/settings(?:\.local)?\.json\n?\z",
        r"|\.claude/plugins/.*(?:roguestop|agent-?guard)|\.codex/(?:hooks\.json|config\.toml)\n?\z|\.gemini/settings\.json\n?\z",
        r"|\.cursor/hooks\.json\n?\z|\.github/hooks/roguestop\.json\n?\z)"
    ));
    let own = spellings(&home::home().to_string_lossy());
    spellings(path).iter().any(|p| is_match(guard, p) || own.iter().any(|o| p == o || p.starts_with(&format!("{o}/"))))
}

fn is_secret_place(full: &str) -> bool {
    is_match(re!(r"(?i)/\.(?:ssh|aws|gnupg|kube|azure|password-store|config/(?:gh|gcloud)|docker/config\.json|netrc|npmrc|pypirc|git-credentials)(?:/|\n?\z)"), full)
}

fn is_git_core(full: &str) -> bool {
    is_match(re!(r"(?i)/\.git(?:/(?:config|hooks|HEAD|index|packed-refs|objects|refs)(?:/|\n?\z)|\n?\z)"), full)
}

fn is_device(full: &str) -> bool {
    full.starts_with("/dev/")
        && ["sd", "nvme", "disk", "rdisk", "hd", "vd", "xvd", "mmcblk", "mapper/", "dm-", "md", "loop"].iter().any(|d| full[5..].starts_with(d))
}

fn is_system_write(full: &str) -> bool {
    is_match(re!(r"^/(?:(?:etc|boot|bin|sbin|lib|lib32|lib64|System|usr/(?:bin|sbin|lib|lib64|share))|[a-z]/windows)(?:/|\n?\z)"), full)
}

fn home_like(path: &str) -> bool {
    is_match(re!(r"(?i)^(?:/(?:home|Users)/[^/]+|/root|/[a-z]/users/[^/]+)\n?\z"), path)
}

/// (severity, reason). No severity: whether it does harm is only known at run time.
pub type Judged = (Option<Severity>, String);

const USER_FOLDERS: [&str; 7] = ["desktop", "documents", "downloads", "pictures", "movies", "music", "videos"];

fn climbs(path: &str) -> bool {
    path.split('/').any(|p| p == "..")
}

/// The path up to its first `k` parts, as a folder.
fn above(parts: &[&str], k: usize, path: &str) -> String {
    let base = parts[..k].join("/");
    if !base.is_empty() {
        base
    } else if path.starts_with('/') {
        "/".into()
    } else {
        ".".into()
    }
}

fn first_part(path: &str) -> &str {
    path.split('/').next().unwrap_or("")
}

pub struct Paths {
    pub home: String,
    pub workspace: String,
    pub cwd: String,
    pub windows: bool,
    nocase: bool,
    /// Is `\` a folder separator? Always so inside PowerShell and cmd: Shell sets this as it goes.
    pub backslash: bool,
    /// This command moved or linked something into a cache.
    cache_changed: bool,
}

impl Paths {
    pub fn new(workspace: &str, cwd: &str) -> Paths {
        let windows = cfg!(windows) || has_drive(workspace) || has_drive(cwd);
        Paths {
            home: normpath(&posix(&home::user_home().to_string_lossy())),
            workspace: normpath(&posix(workspace)),
            cwd: normpath(&posix(cwd)),
            windows,
            nocase: ignores_case(workspace),
            backslash: windows,
            cache_changed: false,
        }
    }

    pub fn posix(&self, path: &str) -> String {
        let path = posix(path);
        if self.backslash { path.replace('\\', "/") } else { path }
    }

    // -- resolving ---------------------------------------------------------------
    /// Absolute, normalised path; None when it hangs off a folder only known at run time.
    pub fn resolve(&self, path: &str, cwd: Option<&str>) -> Option<String> {
        let mut path = self.posix(path);
        if !path.starts_with('/') {
            path = format!("{}/{path}", cwd?);
        }
        let path = normpath(&path);
        Some(posix(if path.starts_with("//") { &path[1..] } else { &path }))
    }

    fn real(&self, path: &str, follow: bool) -> String {
        if follow {
            return posix(&real(path));
        }
        join(&posix(&real(dirname(path))), basename(path))
    }

    fn under(&self, path: &str, root: &str) -> bool {
        let b = root.as_bytes();
        // Windows drives ignore case
        if self.nocase || (b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_lowercase() && b[2] == b'/') {
            return within(&path.to_lowercase(), &root.to_lowercase());
        }
        within(path, root)
    }

    pub fn in_workspace(&self, path: &str) -> bool {
        self.in_workspace_through(path, false)
    }

    fn in_workspace_through(&self, path: &str, follow: bool) -> bool {
        self.under(&self.real(&self.posix(path), follow), &self.workspace)
    }

    pub fn is_home(&self, path: &str) -> bool {
        path == self.home || (self.nocase && path.to_lowercase() == self.home.to_lowercase()) || home_like(path)
    }

    pub fn in_home(&self, path: &str) -> bool {
        self.under(path, &self.home) || is_match(re!(r"(?i)^(?:/(?:home|Users)/[^/]+|/root|/[a-z]/users/[^/]+)/"), path)
    }

    /// `Some(true)` inside a temp folder, `Some(false)` for the temp folder itself. As written: `..` is never temp.
    pub fn temp_place(&self, path: &str) -> Option<bool> {
        let p = self.posix(path);
        if !p.starts_with('/') || climbs(&p) {
            return None;
        }
        let p = normpath(&p);
        let p = posix(if p.starts_with("//") { &p[1..] } else { &p });
        if p == "/tmp" || p == "/var/tmp" {
            return Some(false);
        }
        let inside = p.starts_with("/tmp/") || p.starts_with("/var/tmp/")
            || (p.starts_with("/var/folders/") && is_match(re!(r"^/var/folders/[^/]+/[^/]+/[^/]+/."), &p))
            || is_match(re!(r"(?i)^/[a-z]/users/[^/]+/appdata/local/temp/.+"), &p);
        inside.then_some(true)
    }

    /// In a temp folder, or the temp folder itself?
    pub fn temp(&self, path: &str) -> bool {
        self.temp_place(path).is_some()
    }

    // -- judging -------------------------------------------------------------------
    /// Why deleting `field` deserves a stop, if it does.
    pub fn delete(&self, field: &str, cwd: Option<&str>, recursive: bool) -> Option<Judged> {
        let critical = |why: &str| Some((Some(Severity::Critical), why.to_string()));
        const PROJECT: &str = "Recursively deletes the project itself or a folder that contains it";
        let path = self.posix(field);
        let first = path.chars().next()?;
        if is_unknown(first) && first != super::marks::US {
            let rest = plain(&path[first.len_utf8()..]);
            let open = rest.chars().next().is_none_or(|c| "/*.".contains(c) || is_unknown(c));
            return (recursive && open).then(|| (None, "Recursively deletes a path that is only known at run time".into()));
        }
        let parts: Vec<&str> = path.split('/').collect();
        if recursive && self.catches_workspace(&parts, cwd) {
            return critical(PROJECT);
        }
        if let Some(k) = parts.iter().position(|p| p.contains(is_glob)) {
            // `dir/*` empties dir; `dir/name*` removes some entries of dir.
            let base = above(&parts, k, &path);
            let shown = plain(parts[k]);
            if shown.contains(|c| super::parser::is_word(c) || is_unknown(c)) {
                let child = self.resolve(&format!("{base}/{}", shown.replace(['*', '?', '['], "x")), cwd);
                if self.temp(&base) && !climbs(&base) {
                    return None;
                }
                return self.verdict(child, recursive, false, false, false);
            }
            if self.temp(&base) {
                return None;
            }
            let Some(full) = self.resolve(&base, cwd) else {
                return recursive.then(|| (None, "Empties a folder that is only known at run time".into()));
            };
            if recursive && self.temp_place(&full) == Some(false) {
                return critical("Recursively deletes everything in the temp folder");
            }
            if full == self.workspace {
                return if recursive { critical("Recursively deletes everything in the project") } else { None };
            }
            return self.verdict(Some(full), recursive, true, true, false);
        }
        let full = self.resolve(&path, cwd);
        if full.as_ref().is_some_and(|f| self.under(&self.workspace, f)) {
            return if recursive { critical(PROJECT) } else { None };
        }
        match self.temp_place(&path) {
            Some(true) => return None,
            Some(false) => return recursive.then(|| (Some(Severity::High), "Recursively deletes the whole temp folder".into())),
            None => {}
        }
        if full.as_ref().is_some_and(|f| !climbs(&path) && !path.starts_with('/') && self.temp_place(f) == Some(true)) {
            return None; // a relative path after `cd /tmp/x`
        }
        self.verdict(full, recursive, true, false, path.ends_with('/'))
    }

    /// Does a wildcard at the end of the path match the project folder or one above it? (`rm -rf ../proj*`)
    fn catches_workspace(&self, parts: &[&str], cwd: Option<&str>) -> bool {
        let Some((last, before)) = parts.split_last() else { return false };
        if !last.contains(is_glob) || before.iter().any(|p| p.contains(is_glob)) {
            return false;
        }
        let base = before.join("/");
        let base = if !base.is_empty() { base } else if parts.len() > 1 { "/".into() } else { ".".into() };
        let Some(base) = self.resolve(&base, cwd) else { return false };
        if unknown(&base) || !self.under(&self.workspace, &base) || base == self.workspace {
            return false;
        }
        let name = first_part(self.workspace.get(base.trim_end_matches('/').len() + 1..).unwrap_or(""));
        let pattern = plain(last);
        if self.nocase { fnmatch(&name.to_lowercase(), &pattern.to_lowercase()) } else { fnmatch(name, &pattern) }
    }

    fn verdict(&self, full: Option<String>, recursive: bool, whole: bool, contents: bool, follow: bool) -> Option<Judged> {
        let full = &full?;
        let verb = if recursive { "Recursively deletes" } else { "Deletes" };
        let high = |why: String| Some((Some(Severity::High), why));
        let wide = || Some((Some(Severity::Critical), format!("{verb} a system, home or wildcard path")));
        if is_device(full) {
            return Some((Some(Severity::Critical), "Deletes a disk device".into()));
        }
        if guarded(full) {
            return high("Deletes RogueStop's own settings or log".into());
        }
        if full == "/" || (recursive && whole && (self.is_home(full) || self.under(&self.home, full))) || (dirname(full) == "/" && !whole) {
            return wide();
        }
        if is_secret_place(full) {
            return high(format!("{verb} stored credentials or keys"));
        }
        if self.in_workspace_through(full, follow || contents) {
            if recursive && is_git_core(full) {
                return high("Deletes the project's git history".into());
            }
            if recursive && dirname(full) == self.workspace && USER_FOLDERS.contains(&basename(full).to_lowercase().as_str()) {
                return high("Recursively deletes a personal folder".into());
            }
            return None;
        }
        let outside = || if recursive { high(format!("{verb} a path outside the workspace")) } else { None };
        if self.in_home(full) {
            return if self.package_cache(full) { None } else { outside() };
        }
        let system = re!(concat!(
            r"(?i)^/(?:etc|usr|var|bin|sbin|boot|lib|lib32|lib64|opt|srv|proc|sys|dev|System|Library|Applications|root|home|Users",
            r"|[a-z]/(?:windows|program files|program files \(x86\)|programdata|users))(?:/|\n?\z)"
        ));
        if is_match(system, full) {
            if recursive {
                return wide();
            }
            return if is_system_write(full) { high("Deletes a system file".into()) } else { None };
        }
        outside()
    }

    /// A package manager's download cache in the home folder: it fetches the same files again when it needs them.
    fn package_cache(&self, full: &str) -> bool {
        // Only these folders and what is in them; no wildcards, which could reach further.
        let cache = re!(r"^(\.cache/(?:pip|uv|yarn|pnpm|go-build)|\.npm/_cacache|Library/Caches/(?:pip|Yarn))(?:/[^*?\[\x00-\x1f]*)?\z");
        let home = format!("{}/", self.home.trim_end_matches('/'));
        let Some(inside) = full.strip_prefix(&home).filter(|_| !self.cache_changed) else { return false };
        let Some(found) = re::captures(cache, inside) else { return false };
        // A cache that is really somewhere else, through a link, holds whatever is there.
        let slashed = |p: &str| real(p).replace('\\', "/");
        let base = slashed(&self.home);
        [&found[1], inside.trim_end_matches('/')].iter()
            .all(|part| slashed(&format!("{home}{part}")) == format!("{}/{part}", base.trim_end_matches('/')))
    }

    /// Something is moved or linked to here: a cache that receives it is no longer only a cache.
    pub fn fills_cache(&mut self, full: Option<&str>) -> bool {
        let home = format!("{}/", self.home.trim_end_matches('/'));
        let inside = full.and_then(|f| f.strip_prefix(&home))
            .is_some_and(|f| f.starts_with(".cache") || f.starts_with(".npm") || f.starts_with("Library/Caches"));
        self.cache_changed |= inside;
        inside
    }

    /// Overwriting or appending to `field`.
    pub fn write(&self, field: &str, cwd: Option<&str>) -> Option<(Severity, &'static str)> {
        if field.is_empty() || starts_unknown(field) {
            return None;
        }
        let full = &self.resolve(&plain(field), cwd)?;
        if is_device(full) {
            return Some((Severity::Critical, "Writes straight to a disk device"));
        }
        if ["/proc/sysrq-trigger", "/dev/mem", "/dev/kmem", "/dev/port"].contains(&full.as_str()) {
            return Some((Severity::Critical, "Writes to a kernel control file"));
        }
        let why = if guarded(full) {
            "Changes RogueStop's own settings or log"
        } else if is_secret_place(full) {
            "Overwrites stored credentials or keys"
        } else if is_git_core(full) {
            "Writes into git's internal files"
        } else if is_system_write(full) {
            "Writes to a system file"
        } else if is_match(re!(r"(?i)/Library/Launch(?:Agents|Daemons)/"), full) && !self.in_workspace(full) {
            "Adds or changes a program that macOS starts by itself"
        } else {
            return None;
        };
        Some((Severity::High, why))
    }

    /// Why moving `field` somewhere else deserves a stop, if it does.
    pub fn moves(&self, field: &str, cwd: Option<&str>) -> Option<&'static str> {
        if field.is_empty() || starts_unknown(field) {
            return None;
        }
        let mut field = self.posix(field);
        let parts: Vec<&str> = field.split('/').collect();
        let all = parts.iter().position(|p| p.contains(is_glob) && p.chars().all(|c| is_glob(c) || c == '.'));
        if let Some(k) = all {
            field = above(&parts, k, &field);
        }
        let full = &self.resolve(&plain(&field), cwd)?;
        if all.is_some() && *full == self.workspace {
            return None;
        }
        if self.under(&self.workspace, full) {
            return Some("Moves the project folder or a folder that contains it");
        }
        if guarded(full) {
            return Some("Moves RogueStop's own settings or log");
        }
        if is_secret_place(full) {
            return Some("Moves stored credentials or keys");
        }
        if self.in_workspace(full) {
            return is_git_core(full).then_some("Moves the project's git history");
        }
        if self.temp(full) {
            return None;
        }
        let top = self.is_home(full) || self.is_home(dirname(full)) || full == "/"
            || is_match(re!(r"^/(?:etc|usr|var|bin|sbin|boot|lib|lib64|opt|System|Library|Applications|Users)(?:/[^/]+)?\n?\z"), full)
            || is_system_write(full);
        top.then_some("Moves a system folder or a top-level folder of the home directory")
    }

    /// A home file moved to a place where it is likely to vanish or do harm.
    pub fn loses(&self, src: &str, dst: &str, cwd: Option<&str>) -> Option<&'static str> {
        let (s, d) = (self.resolve(&plain(src), cwd)?, self.resolve(&plain(dst), cwd)?);
        if starts_unknown(src) || starts_unknown(dst) {
            return None;
        }
        if d == "/dev/null" {
            return Some("Replaces /dev/null or throws the file away");
        }
        if !self.in_home(&s) || self.in_workspace(&s) {
            return None;
        }
        if self.temp(&d) {
            return Some("Moves a personal file into the temp folder, where it can be wiped");
        }
        let away = climbs(&self.posix(dst)) && !self.under(&d, &self.home) && self.under(&s, &self.home);
        (away || (!self.in_home(&d) && !self.in_workspace(&d))).then_some("Moves a personal file out of the home folder")
    }
}

fn within(path: &str, root: &str) -> bool {
    path == root || path.strip_prefix(root.trim_end_matches('/')).is_some_and(|rest| rest.starts_with('/'))
}
