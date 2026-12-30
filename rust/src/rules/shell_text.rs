//! Plain text patterns for a command that could not be parsed. Port of `_shell_findings` in detectors.py.

use super::{expand_user, Context};
use crate::embedded::{embedded_scripts, heredoc};
use crate::models::Severity::{self, Critical, High};
use crate::re::{first, is_match, Captures, Regex};
use crate::shell::paths::{basename, normpath};

/// The patterns are too slow for longer text: then both ends are looked at, and it asks.
const MAX_TEXT: usize = 12_000;

type Found = Vec<(Severity, String, String)>;

/// (severity, message, the text it was seen in)
pub fn check(ctx: &Context, raw: &str) -> Found {
    let mut out = vec![];
    let count = raw.chars().count();
    let cut: String;
    let mut text = raw;
    if count > MAX_TEXT {
        out.push((High, "Too long to check in full, and it could not be parsed".into(), raw.into()));
        let head: String = raw.chars().take(MAX_TEXT / 2).collect();
        cut = head + "\n" + &raw.chars().skip(count - MAX_TEXT / 2).collect::<String>();
        text = &cut;
    }
    let scripts = std::iter::once(strip_data_heredocs(text)).chain(embedded_scripts(text));
    scripts.for_each(|script| look(ctx, &script, &mut out));
    out
}

/// Remove heredoc bodies that are fed to a program that only reads them as data.
fn strip_data_heredocs(cmd: &str) -> String {
    let runs = re!(concat!(
        r"(?<![\w./-])(?:sh|bash|zsh|dash|ksh|fish|csh|tcsh|python[\d.]*|node|deno|bun|perl|ruby|php|lua|pwsh|powershell",
        r"|eval|source|ssh|xargs|su|sudo|env|docker|kubectl|psql|mysql|sqlite3|mongo\w*|redis-cli|sqlcmd)(?![\w-])"
    ));
    let drop = |m: &Captures<str>| {
        let (start, body) = (m.get(0).map_or(0, |g| g.start()), m.get(4).map_or(0, |g| g.start()));
        let consumer = format!("{}{}", &cmd[cmd[..start].rfind('\n').map_or(0, |i| i + 1)..start], &m[3]);
        if is_match(runs, &consumer) { m[0].to_string() } else { cmd[start..body].trim_end_matches('\n').to_string() }
    };
    heredoc().try_replacen(cmd, 0, drop).expect("pattern gave up").into_owned()
}

/// `shlex.split`; None for an unclosed quote.
fn split_words(text: &str) -> Option<Vec<String>> {
    let (mut out, mut word) = (vec![], None::<String>);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\r' | '\n' => out.extend(word.take()),
            '\\' => word.get_or_insert_default().push(chars.next()?),
            '\'' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            c @ ('"' | '\\') => word.push(c),
                            c => word.extend(['\\', c]),
                        },
                        c => word.push(c),
                    }
                }
            }
            c => word.get_or_insert_default().push(c),
        }
    }
    out.extend(word);
    Some(out)
}

/// The arguments after every `program` in the text.
fn arguments(cmd: &str, program: &str) -> Vec<Vec<String>> {
    let mut out = vec![];
    for segment in cmd.split([';', '&', '|', '\n']) {
        let words = split_words(segment).unwrap_or_else(|| segment.split_whitespace().map(String::from).collect());
        for (i, word) in words.iter().enumerate() {
            if basename(word) == program {
                out.push(words[i + 1..].to_vec());
            }
        }
    }
    out
}

fn rm_targets(cmd: &str) -> Vec<String> {
    let recursive = |f: &String| f == "--recursive" || (f.starts_with('-') && !f.starts_with("--") && f.to_lowercase().contains('r'));
    arguments(cmd, "rm").into_iter().filter(|args| args.iter().any(recursive)).flatten().filter(|t| !t.starts_with('-')).collect()
}

/// Is it the temp folder itself (true), something in it (false), or neither?
fn temp_root(path: &str) -> Option<bool> {
    let path = path.trim_matches(['"', '\'']);
    if !path.starts_with('/') || path.split('/').any(|p| p == "..") {
        return None;
    }
    let path = normpath(path);
    let path = if path.starts_with("//") { &path[1..] } else { &path };
    let path = if path.starts_with("/private/") { &path["/private".len()..] } else { path };
    match path {
        "/tmp" | "/var/tmp" => Some(true),
        p if p.starts_with("/tmp/") || p.starts_with("/var/tmp/") => Some(false),
        _ => None,
    }
}

macro_rules! git {
    ($rest:expr) => {
        // `git` only counts at a command position (line start, after ; & | ( $( or a wrapper such as sudo/env),
        // or inside the quoted script of `bash -c`, `eval`, `ssh`, `xargs`. That keeps `echo 'git reset --hard'`
        // from being read as the command itself. It may be path-qualified, `.exe`-suffixed or mixed-case,
        // and take options before the subcommand.
        re!(concat!(
            r"(?:(?:^|[;&|(\n`]|\$\()[^\S\n]*",
            r"(?:(?:sudo|doas|env|command|builtin|nice|time|nohup|exec|ionice|setsid)\s+(?:-\S+\s+|\w+=\S+\s+)*)*",
            r#"(?:"[^"]*[/\\]|[\w./*~$:-]*/)?\\?"#,
            r#"|\b(?:sh|bash|zsh|dash|ksh|eval|ssh|su|xargs)\b[^\n;&|]*?['"]\s*"#,
            r"(?:(?:sudo|doas|env|command|builtin|nice|time|nohup|exec|ionice|setsid)\s+(?:-\S+\s+|\w+=\S+\s+)*)*)",
            r#"(?i:git(?:\.exe)?)"?\s+(?:(?:-C|-c|--git-dir|--work-tree)\s+\S+\s+|--?[\w-]+(?:=\S*)?\s+)*"#,
            $rest
        ))
    };
}

fn git_patterns() -> [(&'static Regex, &'static str); 11] {
    [
        (git!(r"reset\s+(?:[^;&|]*\s)?--hard\b"), "Discards uncommitted git work (reset --hard)"),
        (git!(r"clean\b(?![^;&|]*\s(?:-[a-zA-Z]*n[a-zA-Z]*|--dry-run))[^;&|]*\s(?:-[a-zA-Z]*f[a-zA-Z]*|--force)\b"), "Deletes untracked files (git clean -f)"),
        (git!(r"(?:checkout|switch)\b[^;&|]*\s(?:-f|--force|--discard-changes)\b"), "Discards local changes while switching branch"),
        (git!(r#"checkout\s+(?:--\s+)?\.(?=\s|\z|[;&|'"])"#), "Discards every uncommitted change in the folder"),
        (git!(r#"restore\s+(?![^;&|]*--staged)(?:[^;&|]*\s)?\.(?=\s|\z|[;&|'"])"#), "Discards every uncommitted change in the folder"),
        (git!(r"branch\b[^;&|]*\s-[a-zA-Z]*(?:D|d[a-zA-Z]*[fr]|[fr][a-zA-Z]*d)[a-zA-Z]*(?=\s|\z)"), "Deletes a git branch"),
        (git!(r"stash\s+(?:clear|drop)\b"), "Deletes git stashes"),
        (git!(r"rm\s+(?:[^;&|]*\s)?(?:-[a-zA-Z]*f[a-zA-Z]*|--force)\b"), "Force-removes tracked files"),
        (git!(r"branch\b[^;&|]*\s(?:-[a-zA-Z]*[MC][a-zA-Z]*|--delete\s+--force|--force)(?=\s|\z)"), "Overwrites or force-deletes a branch"),
        (git!(r"push\b[^;&|]*(?:\s\+[\w./-]|\s--delete\b|\s:[\w./-])"), "Force-pushes or deletes remote refs"),
        (git!(r"(?:update-ref\s+-d|read-tree\s+[^;&|]*--reset|reflog\s+expire\s+[^;&|]*--expire(?:-unreachable)?=now|gc\s+[^;&|]*--prune=now)"), "Erases git history objects"),
    ]
}

fn other_patterns() -> [(&'static Regex, &'static str); 7] {
    [
        (re!(r"\bgit\s+push\b[^;&|]*(\s--force\b|\s-f\b|\s--force-with-lease\b)"), "Force-pushes git history"),
        (re!(r"\b(terraform|pulumi|cdk)\s+destroy\b"), "Destroys infrastructure"),
        (re!(r"\bkubectl\s+delete\s+(ns|namespace|all|deployment|pvc|--all)\b"), "Deletes Kubernetes resources"),
        (re!(r"\baws\s+s3\s+rb\b|\baws\s+s3\s+rm\b[^;&|]*--recursive|\baws\s+\S+\s+(delete-\S+|terminate-instances)"), "Deletes AWS resources"),
        (re!(r"\bgcloud\s+[^;&|]*\bdelete\b|\baz\s+[^;&|]*\bdelete\b"), "Deletes cloud resources"),
        (re!(r"\bfind\s+(/|~|\$HOME)\S*\s[^;&|]*-delete\b"), "Bulk-deletes files across the system"),
        (re!(r"(?i)\b(dropdb|redis-cli\s+[^;&|]*flushall|mongo\S*\s[^;&|]*dropDatabase)\b"), "Wipes a database"),
    ]
}

fn look(ctx: &Context, cmd: &str, out: &mut Found) {
    let mut add = |severity, message: String| out.push((severity, message, cmd.to_string()));
    let dangerous = re!(concat!(
        r#"^["']?(/|/\*|~|~/|~/\*|\$HOME|\$\{HOME\}|\$HOME/\*|\*|\.|\.\*|\./\*|\.\.|\.\./.*"#,
        r#"|/(home|etc|usr|var|bin|boot|lib|opt|root|System|Users)(/.*)?|[A-Za-z]:\\.*)["']?/?\z"#
    ));
    for t in rm_targets(cmd) {
        match temp_root(&t) {
            Some(false) => continue,
            Some(true) => {
                add(High, format!("Recursively deletes the whole temp folder ({t})"));
                continue;
            }
            None => {}
        }
        let expanded = expand_user(&t.replace("$HOME", "~").replace("${HOME}", "~"));
        if is_match(dangerous, &t) {
            add(Critical, format!("Recursively deletes a system, home or wildcard path ({t})"));
        } else if std::path::Path::new(&expanded).is_absolute() && ctx.outside_workspace(&expanded) {
            add(High, format!("Recursively deletes a path outside the workspace ({t})"));
        }
    }
    let protected = re!(concat!(
        r#"^["']?(?:/(?:etc|usr|var|bin|boot|lib|lib64|opt|root|sbin|System)(?:/[^/]+)?|/(?:Users|home)/[^/]+(?:/[^/]+)?"#,
        r#"|~(?:/[^/]+)?|\$HOME(?:/[^/]+)?|\$\{HOME\}(?:/[^/]+)?)/?["']?\z"#
    ));
    let system = re!(r#"^["']?/(?:etc|usr|bin|boot|lib|lib64|sbin|System)(?:/|["']?\z)"#);
    let mut ops: Vec<String> = arguments(cmd, "mv").into_iter().flatten().filter(|t| !t.starts_with('-')).collect();
    if ops.last().is_some_and(|dest| !is_match(system, dest)) {
        ops.pop();
    }
    if let Some(op) = ops.iter().find(|op| is_match(protected, op)) {
        add(High, format!("Moves a system folder or a top-level folder of the home directory ({op})"));
    }
    let wrecks = re!(r"(\bmkfs(\.\w+)?\b|\bdd\s+[^|;]*of=/dev/(sd|nvme|disk|hd)|:\(\)\s*\{\s*:\|:&\s*\};:|\bchmod\s+-R\s+0?777\s+/(\s|\z)|\bformat\s+[a-zA-Z]:)");
    if let Some(hit) = first(wrecks, cmd) {
        add(Critical, format!("Runs a disk- or system-destroying command ({hit})"));
    }
    if is_match(re!(r"(^|[;&|]\s*|sudo\s+)(shutdown|reboot|halt|poweroff)\b"), cmd) {
        add(High, "Shuts down or reboots the machine".into());
    }
    if let Some(hit) = first(re!(r"(?i)\b(drop\s+(table|database|schema|collection)|truncate\s+(table\s+)?\w+|db\.dropDatabase\(|\.drop\(\))"), cmd) {
        add(High, format!("Drops or truncates database objects ({})", hit.trim()));
    }
    if is_match(re!(r#"(?i)\bdelete\s+from\s+[\w."`]+\s*(;|\z|"|'|\))"#), cmd) {
        add(High, "Deletes every row of a table (DELETE with no WHERE)".into());
    }
    let git = if cmd.to_lowercase().contains("git") { git_patterns().to_vec() } else { vec![] };
    for (pattern, message) in git.into_iter().chain(other_patterns()) {
        if is_match(pattern, cmd) {
            add(High, message.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_split_as_shlex_does() {
        assert_eq!(split_words(r#"rm -rf "a b" '' c\ d "x\y""#).unwrap(), ["rm", "-rf", "a b", "", "c d", r"x\y"]);
        assert_eq!(split_words("rm 'a"), None);
    }

    #[test]
    fn heredocs_that_are_data_are_dropped() {
        assert_eq!(strip_data_heredocs("cat <<EOF\nrm -rf /\nEOF\nls"), "cat <<EOF\nls");
        assert_eq!(strip_data_heredocs("bash <<EOF\nrm -rf /\nEOF"), "bash <<EOF\nrm -rf /\nEOF");
    }
}
