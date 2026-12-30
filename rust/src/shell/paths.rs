//! Port of `shell/paths.py`. So far only what keeps RogueStop's own files safe: `posix`, `spellings` and
//! `guarded`. `Paths` and its judgements are W2.

use crate::home;
use crate::re::{self, is_match};
use std::path::Path;

/// `C:\x` and `C:/x` as `/c/x`, the way Git Bash writes them, and macOS's `/private/etc` as `/etc`.
pub fn posix(path: &str) -> String {
    let mut chars = path.chars();
    match (chars.next(), chars.next(), chars.next()) {
        (Some(drive), Some(':'), slash) if drive.is_ascii_alphabetic() && matches!(slash, None | Some('/' | '\\')) => {
            format!("/{}{}", drive.to_ascii_lowercase(), &path[2..]).replace('\\', "/")
        }
        _ if path.starts_with("/private/") => path[8..].to_string(),
        _ => path.to_string(),
    }
}

/// An absolute path as written and with links resolved, both with `/`.
fn spellings(path: &str) -> Vec<String> {
    let resolved = home::real(Path::new(path)).to_string_lossy().into_owned();
    [path, resolved.as_str()].iter().map(|p| {
        let p = posix(p).replace('\\', "/");
        // Windows ignores trailing dots and spaces, and `x::$DATA` is x itself.
        let p = re!(r"(?i)(?:::\$DATA|[ .])+(?=\n?\z)").replace_all(&p, "").into_owned();
        if cfg!(windows) { p.to_lowercase() } else { p }
    }).collect()
}

/// Is this absolute path one of the files that keep RogueStop running?
pub fn guarded(path: &str) -> bool {
    let guard: &re::Regex = re!(concat!(
        r"(?i)/(?:\.(?:roguestop|agentguard)(?:/|(?=\n?\z))|\.?(?:roguestop|agentguard)\.ya?ml(?=\n?\z)|\.claude/settings(?:\.local)?\.json(?=\n?\z)",
        r"|\.claude/plugins/.*(?:roguestop|agent-?guard)|\.codex/(?:hooks\.json|config\.toml)(?=\n?\z)|\.gemini/settings\.json(?=\n?\z)",
        r"|\.cursor/hooks\.json(?=\n?\z)|\.github/hooks/roguestop\.json(?=\n?\z))"
    ));
    let own = spellings(&home::home().to_string_lossy());
    spellings(path).iter().any(|p| is_match(guard, p) || own.iter().any(|o| p == o || p.starts_with(&format!("{o}/"))))
}
