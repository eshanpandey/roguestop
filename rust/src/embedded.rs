//! Find shell commands hidden inside other commands, by their text. Port of `embedded.py`.
//!
//! Only used when a command could not be parsed: `shell/` follows `bash -c '...'`, heredocs and the rest
//! properly. This pulls the inner commands out so that the plain text patterns can look at them.

use crate::re::{captures, is_match, Captures, Regex};

/// `<<EOF ... EOF`: 2 the word, 3 the rest of the line, 4 the body.
pub fn heredoc() -> &'static Regex {
    re!(r#"(?s)<<-?[ \t]*(['"]?)([A-Za-z_][A-Za-z0-9_]*)\1([^\n]*)\n(.*?)(?:\n[ \t]*\2[ \t]*(?=\n|\z)|\z)"#)
}

macro_rules! shell {
    () => {
        "(?:sh|bash|zsh|dash|ksh)"
    };
}
macro_rules! interpreter {
    () => {
        r"(?:python[\d.]*|node|deno|bun|ruby|perl|php)"
    };
}
macro_rules! quoted {
    () => {
        r#"(?:'([^']*)'|"((?:[^"\\]|\\.)*)")"#
    };
}

fn all<'t>(re: &'t Regex, text: &'t str) -> Vec<Captures<'t, str>> {
    re.captures_iter(text).map(|m| m.expect("pattern gave up")).collect()
}

fn inner(m: &Captures<str>) -> String {
    m.get(1).or(m.get(2)).map_or(String::new(), |g| g.as_str().replace("\\\"", "\""))
}

fn literals(text: &str) -> Vec<String> {
    all(re!(r#"(?s)(['"`])((?:\\.|(?!\1)[^\\]|\\(?=\1))*)\1"#), text).iter().map(|m| m[2].to_string()).collect()
}

fn code_to_shell(code: &str) -> Vec<String> {
    let mut out = vec![];
    // only shutil's rmtree is the stdlib deleter
    let code = if code.contains("shutil") { code.to_string() } else { code.replace("rmtree", "_unknown_rmtree") };
    let mut names = String::from(concat!(
        r"\b(?:\w+\.)?(?:rmtree|rm_rf|rm_r|rm_f|rmSync|rmdirSync|unlinkSync|removedirs)|\bos\.(?:remove|unlink|rmdir)",
        r"|\bunlink|\bfs\.(?:rm|rmdir|unlink)"
    ));
    for m in all(re!(r"\b(?:rmtree|rm_rf|rmSync)\s+as\s+(\w+)"), &code) {
        names += &format!(r"|\b{}", &m[1]);
    }
    let call = Regex::new(&format!(
        r#"(?:{names})\s*\(?\s*(?:\w+\s*=\s*)?((?:(['"])(?:[^'"\\]|\\.)*?\2)(?:\s*\+\s*(['"])(?:[^'"\\]|\\.)*?\3)*)"#
    )).expect("built-in pattern");
    for m in all(&call, &code) {
        let path = literals(&m[1]).concat();
        if !path.is_empty() {
            out.push(format!("rm -rf '{path}'"));
        }
    }
    out.extend(literals(&code).into_iter().filter(|l| is_match(re!(r"\b(?:rm|git|mv|dd|mkfs|sudo)\s"), l)));
    for m in all(re!(r#"\[\s*['"](?:git|rm|mv|dd|sudo)['"]\s*(?:,\s*['"][^'"]*['"]\s*)+\]"#), &code) {
        out.push(literals(&m[0]).join(" "));
    }
    out
}

/// Shell snippets hidden inside `cmd`, ready to be checked like any other command.
pub fn embedded_scripts(cmd: &str) -> Vec<String> {
    let snippets = [
        re!(concat!(r"(?<![\w./-])", shell!(), r"\s+(?:-\w+\s+)*-c\s+", quoted!())),
        re!(concat!(r"(?<![\w./-])eval\s+", quoted!())),
        re!(concat!(r"(?<![\w./-])(?:echo|printf)\s+(?:-\w+\s+)*", quoted!(), r"\s*\|\s*(?:sudo\s+)?", shell!(), r"\b")),
        re!(concat!(r"(?<![\w./-])", shell!(), r"\s+<<<\s*", quoted!())),
    ];
    let mut found: Vec<String> = snippets.iter().flat_map(|re| all(re, cmd)).map(|m| inner(&m)).collect();
    for m in all(re!(concat!(r"(?<![\w./-])", interpreter!(), r"\b[^\n;|&]*?\s-[cerE]\s+", quoted!())), cmd) {
        found.extend(code_to_shell(&inner(&m)));
    }
    for m in all(heredoc(), cmd) {
        let (start, end) = m.get(0).map_or((0, 0), |g| (g.start(), g.end()));
        let consumer = format!("{}{}", &cmd[cmd[..start].rfind('\n').map_or(0, |i| i + 1)..start], &m[3]);
        let piped = captures(re!(r"\|&?\s*(?:#.*)?\z"), &m[3]).is_some();
        let rest: String = cmd[end..].chars().take(200).collect();
        for around in std::iter::once(&consumer).chain(piped.then_some(&rest)) {
            if is_match(re!(concat!(r"(?<![\w.-])", shell!(), r"\b")), around) {
                found.push(m[4].to_string());
            }
            if is_match(re!(concat!(r"(?<![\w.-])", interpreter!(), r"\b")), around) {
                found.extend(code_to_shell(&m[4]));
            }
        }
    }
    // Snippets can nest (bash -c "python3 -c '...'"): one more pass over what was found.
    let nested: Vec<String> = found.iter()
        .filter(|s| s.len() < cmd.len() && ["-c", "-e", "<<", "eval", "|"].iter().any(|w| s.contains(w)))
        .flat_map(|s| embedded_scripts(s).into_iter().filter(move |x| x != s))
        .collect();
    found.extend(nested);
    found
}
