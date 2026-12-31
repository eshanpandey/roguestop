//! Which files a command brings in from the internet, so that running one later can be asked about.
//! Port of `shell/downloads.py`, except what tells undo which files an archive would unpack over (W8).
//!
//! A download and the run are often two separate calls (`curl -o setup.sh ...`, then `bash setup.sh`), so the
//! paths are kept with the session. A name that ends in `/` means everything under that folder (an unpacked
//! download). Package installs are not tracked: `pip install` and `npm install` stay quiet.

use super::interp::{Env, Hit, Shell};
use super::marks::{plain, show, unknown, UN};
use super::paths::{basename, join};
use crate::models::Severity;
use crate::re::is_match;

pub const MAX_KEPT: usize = 200;
const CURL_LONG: [&str; 27] = [
    "--header", "--data", "--data-raw", "--data-binary", "--data-urlencode", "--request", "--user", "--user-agent", "--referer", "--cookie",
    "--cookie-jar", "--form", "--upload-file", "--max-time", "--connect-timeout", "--retry", "--retry-delay", "--proxy", "--cacert", "--cert",
    "--key", "--write-out", "--range", "--json", "--config", "--resolve", "--url",
];

fn is_url(word: &str) -> bool {
    unknown(word) || is_match(re!(r"(?i)^(?:(?:https?|ftps?)://|[\w-]+(?:\.[\w-]+)+(?::\d+)?/)"), word)
}

fn is_local(url: &str) -> bool {
    is_match(re!(r"(?i)^(?:(?:https?|ftp)://)?(?:localhost|127\.\d+\.\d+\.\d+|0\.0\.0\.0|\[::1?\])(?::\d+)?(?:[/?#]|\n?\z)"), &plain(url))
}

/// Note the files this program saves from a URL.
pub fn fetches(sh: &mut Shell, name: &str, args: &[String], env: &Env) {
    if env.is_remote() {
        return; // saved inside a container or on another machine, not here
    }
    let low = |a: &String| plain(a).to_lowercase();
    match name {
        "curl" | "wget" | "iwr" | "irm" | "invoke-webrequest" | "invoke-restmethod" if args.iter().any(|a| low(a) == "-outfile") => {
            for pair in args.windows(2) {
                if low(&pair[0]) == "-outfile" {
                    keep(sh, &pair[1], env, "");
                }
            }
        }
        "start-bitstransfer" => {
            if let Some(pair) = args.windows(2).find(|p| low(&p[0]) == "-destination") {
                keep(sh, &pair[1], env, "");
            }
        }
        "curl" => curl(sh, args, env),
        "wget" => wget(sh, args, env),
        "certutil" if args.iter().any(|a| matches!(low(a).as_str(), "-urlcache" | "/urlcache")) => {
            let rest: Vec<&String> = args.iter().filter(|a| {
                let w = plain(a);
                !w.is_empty() && (!w.starts_with(['-', '/']) || w.contains("://"))
            }).collect();
            if let [_, target] = rest.as_slice() {
                keep(sh, target, env, "");
            }
        }
        _ => {}
    }
}

/// The value of an option at `i`: what follows the `=`, or else the next word.
fn valued(args: &[String], i: &mut usize, glued: Option<&str>) -> String {
    match glued {
        Some(value) => value.into(),
        None => {
            *i += 1;
            args.get(*i).cloned().unwrap_or_default()
        }
    }
}

/// Where in `-abc` the first letter that takes a value is, and what is glued to it.
fn short_value<'a>(word: &'a str, letters: &str) -> Option<(char, Option<&'a str>)> {
    let (at, c) = word.char_indices().skip(1).find(|(_, c)| letters.contains(*c))?;
    let glued = &word[at + c.len_utf8()..];
    Some((c, (!glued.is_empty()).then_some(glued)))
}

fn curl(sh: &mut Shell, args: &[String], env: &Env) {
    let (mut outputs, mut urls, mut folder, mut by_name) = (vec![], vec![], String::new(), false);
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        let word = plain(a);
        if word.starts_with("--") {
            let flag = word.split('=').next().unwrap_or("");
            let glued = a.split_once('=').map(|p| p.1);
            match flag {
                "--remote-name" | "--remote-name-all" => by_name = true,
                "--output" => outputs.push(valued(args, &mut i, glued)),
                "--output-dir" => folder = valued(args, &mut i, glued),
                "--url" => urls.push(valued(args, &mut i, glued)),
                flag if CURL_LONG.contains(&flag) => {
                    valued(args, &mut i, glued);
                }
                _ => {}
            }
        } else if word.starts_with('-') && word.len() > 1 {
            let found = short_value(a, "AbcCdDeEFhHKmoPQrtTuUwxXyYz");
            let flags = found.map_or(a.as_str(), |(c, glued)| &a[..a.len() - glued.map_or(0, str::len) - c.len_utf8()]);
            by_name |= flags.contains('O');
            if let Some((c, glued)) = found {
                let value = valued(args, &mut i, glued);
                if c == 'o' {
                    outputs.push(value);
                }
            }
        } else if is_url(&word) {
            urls.push(a.clone());
        }
        i += 1;
    }
    if !urls.is_empty() && urls.iter().all(|u| is_local(u)) {
        return;
    }
    if by_name {
        outputs.extend(urls.iter().map(|u| name_of(u)));
    }
    for out in outputs {
        keep(sh, &out, env, &folder);
    }
}

fn wget(sh: &mut Shell, args: &[String], env: &Env) {
    let (mut output, mut urls, mut folder) = (None, vec![], String::new());
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        let word = plain(a);
        if word == "--spider" {
            return;
        }
        if word.starts_with("--") {
            let glued = a.split_once('=').map(|p| p.1);
            match word.split('=').next().unwrap_or("") {
                "--output-document" => output = Some(valued(args, &mut i, glued)),
                "--directory-prefix" => folder = valued(args, &mut i, glued),
                _ => {}
            }
        } else if word.starts_with('-') && word.len() > 1 {
            if let Some((c, glued)) = short_value(a, "aoOtTwQPBUeiADRIXl") {
                let value = valued(args, &mut i, glued);
                match c {
                    'O' => output = Some(value),
                    'P' => folder = value,
                    _ => {}
                }
            }
        } else if is_url(&word) {
            urls.push(a.clone());
        }
        i += 1;
    }
    if urls.is_empty() || urls.iter().all(|u| is_local(u)) {
        return;
    }
    match output {
        Some(output) => keep(sh, &output, env, ""), // wget's -P does not apply to -O
        None => urls.iter().for_each(|u| keep(sh, &name_of(u), env, &folder)),
    }
}

fn name_of(url: &str) -> String {
    let url = plain(url);
    let path = re!(r"^[A-Za-z]+://").replace(&url, "");
    let path = path.split(['?', '#']).next().unwrap_or("");
    path.rsplit_once('/').map_or(String::new(), |p| p.1.into())
}

fn keep(sh: &mut Shell, target: &str, env: &Env, folder: &str) {
    if target.is_empty() || ["-", "/dev/null", "/dev/stdout", "NUL", "$null"].contains(&plain(target).as_str()) {
        return;
    }
    let target = if folder.is_empty() || plain(target).starts_with('/') { target.into() } else { format!("{}/{target}", folder.trim_end_matches('/')) };
    sh.overwrites(&target, env, &[]);
    sh.env_lost(&target, env, &[], false);
    sh.note_write(env, &target); // an existing file is replaced: undo copies it first
    if let Some(path) = sh.place(&target, env) {
        sh.downloads.insert(path);
    }
}

/// The word after the first of `flags`, or what follows `--long=`.
fn option(args: &[String], flags: impl Fn(&str) -> bool, long: &str) -> Option<String> {
    args.windows(2).find(|p| flags(&plain(&p[0]))).map(|p| p[1].clone())
        .or_else(|| args.iter().find_map(|a| plain(a).strip_prefix(long).map(String::from)))
}

/// A downloaded archive unpacked into a folder of its own makes that folder downloaded too.
pub fn unpacks(sh: &mut Shell, name: &str, args: &[String], env: &Env, stdin: &str) {
    let words: Vec<String> = args.iter().map(|a| plain(a)).collect();
    let (archive, into) = match name {
        "unzip" => {
            let ops = (0..args.len()).find(|&i| !words[i].starts_with('-') && (i == 0 || words[i - 1] != "-d"));
            (ops.map(|i| args[i].clone()), args.windows(2).find(|p| plain(&p[0]) == "-d").map(|p| p[1].clone()))
        }
        "tar" | "gtar" | "bsdtar" => {
            let extracts = is_match(re!(r"^-?[A-Za-z]*x"), words.first().map_or("", String::as_str));
            if !extracts && !words.iter().any(|w| w == "--extract" || w == "--get") {
                return;
            }
            (option(args, |w| is_match(re!(r"^(?:-?[a-zA-Z]*f|--file)\z"), w), "--file="),
             option(args, |w| w == "-C" || w == "--directory", "--directory="))
        }
        _ => return,
    };
    let piped = stdin.contains(UN) && archive.as_deref().is_none_or(|a| a == "-");
    let downloaded = archive.is_some_and(|a| holds(sh, sh.place(&a, env).as_deref()));
    if !piped && !downloaded {
        return;
    }
    let folder = match into.filter(|i| !i.is_empty()) {
        Some(into) => sh.place(&into, env),
        None => env.cwd().map(String::from),
    };
    let Some(folder) = folder else { return };
    // Not a folder that holds the project, the home folder or all of /tmp: everything in it would be asked about.
    let shared = re!(r"(?i)^(?:/usr(?:/local)?|/opt|/etc|/var|/Applications|/Library)\n?\z|/(?:s?bin|lib|\.local)\n?\z");
    let bare = folder.trim_end_matches('/');
    if ["/", "/tmp", "/var/tmp", ""].contains(&folder.as_str()) || is_match(shared, &folder) || sh.paths.is_home(&folder)
        || folder == sh.paths.workspace || sh.paths.workspace.starts_with(&format!("{bare}/"))
    {
        return;
    }
    sh.downloads.insert(format!("{bare}/"));
}

/// Did this file, or the folder it is in, come from the internet?
pub fn holds(sh: &Shell, path: Option<&str>) -> bool {
    let Some(path) = path.filter(|p| !p.is_empty()) else { return false };
    let fold = |p: &str| if sh.paths.windows { p.to_lowercase() } else { p.to_string() };
    let path = fold(path);
    sh.downloads.iter().map(|k| fold(k)).any(|k| k == path || (k.ends_with('/') && path.starts_with(&k)))
}

/// A copy or a move of a downloaded file is still a downloaded file.
pub fn follow(sh: &mut Shell, source: &str, dest: &str, env: &Env) {
    if sh.downloads.is_empty() || dest.is_empty() || !holds(sh, sh.place(source, env).as_deref()) {
        return;
    }
    let Some(mut to) = sh.place(dest, env) else { return };
    let folder = plain(dest).ends_with(['/', '\\']) || ["bin", ".", ".."].contains(&basename(&to))
        || env.cwds.iter().any(|c| c.as_ref() == Some(&to)) || to == sh.paths.workspace;
    if folder {
        to = join(&to, basename(plain(source).trim_end_matches('/')));
    }
    sh.downloads.insert(to);
}

/// PowerShell's `Start-Process x.exe` and cmd's `start x.exe` run a program too.
pub fn starts(sh: &mut Shell, name: &str, args: &[String], env: &Env) {
    if !["start-process", "saps", "start"].contains(&name) || !sh.paths.backslash {
        return;
    }
    let named = args.windows(2).find(|p| plain(&p[0]).to_lowercase() == "-filepath").map(|p| p[1].clone()).filter(|t| !t.is_empty());
    let target = named.or_else(|| args.iter().find(|a| !a.is_empty() && !plain(a).starts_with(['-', '/'])).cloned());
    if let Some(target) = target {
        runs(sh, &target, env, true);
    }
}

/// `program` is about to be run or sourced: ask if it came from the internet.
///
/// `script`: it was handed to a shell or an interpreter, so a plain name means a file in this folder.
pub fn runs(sh: &mut Shell, program: &str, env: &Env, script: bool) {
    if sh.downloads.is_empty() || env.is_remote() || unknown(program) {
        return;
    }
    let bare = plain(program);
    let named = bare.contains(['/', '\\']);
    let mut path = if named || script { sh.place(program, env) } else { None };
    if !holds(sh, path.as_deref()) {
        path = if sh.paths.windows { sh.place(program, env) } else { None };
        if !holds(sh, path.as_deref()) {
            if named {
                return;
            }
            // A bare name finds a program on PATH: one that was saved or moved into a bin folder.
            path = sh.downloads.iter().find(|k| k.ends_with(&format!("/bin/{bare}"))).cloned();
        }
    }
    if let Some(path) = path {
        sh.hits.push(Hit {
            severity: Severity::High,
            message: format!("Runs a file that was downloaded from the internet ({})", show(program)),
            rule: "supply_chain",
            guess: false,
            path,
            checked: false,
        });
    }
}
