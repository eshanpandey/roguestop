//! Rewrite PowerShell (and cmd.exe) control flow as the plain list of commands the shell parser reads.
//! Port of `shell/powershell.py`.
//!
//! `if (Test-Path $d) { Remove-Item $d }` becomes `Remove-Item $d` on a line of its own, `$d = "x"` becomes
//! `d="x"`, and script blocks are laid out one after another. Which branch runs doesn't matter here:
//! every command that could run is judged.

use crate::re::{captures, is_match, Captures, Regex};
use std::collections::HashSet;

/// Marks the script block of ForEach-Object, handed over as hex so that no quoting can break it.
pub const BLOCK: &str = "block:";
const KEEPS: [&str; 9] = ["where-object", "where", "?", "select-object", "select", "sort-object", "sort", "measure-object", "group-object"];
const EACH: [&str; 3] = ["foreach-object", "foreach", "%"];

/// Every stage of the pipe has to be one that only shows or reshapes text. A script block, a backtick or a
/// variable in a stage's arguments is not looked into, and a pipe that carries on at the next line isn't excused.
macro_rules! display {
    () => {
        concat!(
            r"(?:select-string|sls|select-object|select|convertfrom-json|convertto-json|format-list|format-table",
            r"|fl|ft|out-host|out-string|measure-object|python[\d.]*[ \t]+-m[ \t]+json\.tool)(?![\w.\\/-])"
        )
    };
}

fn var_pattern() -> &'static Regex {
    re!(r"(?i)\$(?:\{(env:)?(\w+)\}|(env:)?(\w+))(\\?)")
}

fn static_pattern() -> &'static Regex {
    re!(r"(?i)^(?:\[void\]\s*)?\[(?:System\.)?IO\.(?:Directory|File)\]::(Delete|ReadAll\w+|ReadLines|WriteAll\w+|AppendAll\w+)\s*(?=\()")
}

/// What a pattern that starts with `^` captures at the start of `text`, and how long the match is.
fn head<'t>(re: &Regex, text: &'t str) -> Option<(Captures<'t, str>, usize)> {
    captures(re, text).map(|m| {
        let end = m.get(0).map_or(0, |g| g.end());
        (m, end)
    })
}

/// What is between the bracket before `from` and the one that ends at `end`, which may never have closed.
fn inside(s: &str, from: usize, end: usize) -> &str {
    let mut chars = s.get(from..end).unwrap_or("").chars();
    chars.next_back();
    chars.as_str()
}

fn group<'t>(m: &Captures<'t, str>, n: usize) -> Option<&'t str> {
    m.get(n).map(|g| g.as_str())
}

fn var_name(m: &Captures<str>) -> String {
    group(m, 2).or(group(m, 4)).unwrap_or("").to_lowercase()
}

fn var(m: &Captures<str>) -> String {
    let env = group(m, 1).or(group(m, 3)).is_some();
    let name = var_name(m);
    let slash = group(m, 5).unwrap_or("");
    // $HOME can't be reassigned, whatever the case.
    let new = if name == "home" || (env && ["userprofile", "homepath"].contains(&name.as_str())) {
        "$HOME"
    } else if env && (name == "temp" || name == "tmp") {
        "/tmp"
    } else if name == "pwd" {
        "$PWD"
    } else {
        return format!("${{{}{name}}}{slash}", if env { "env_" } else { "" });
    };
    format!("{new}{}", if slash.is_empty() { "" } else { "/" })
}

/// End of the string that starts at `i`; the end of the text if it never closes.
fn string(s: &str, i: usize) -> usize {
    let b = s.as_bytes();
    let (quote, mut j) = (b[i], i + 1);
    while j < b.len() {
        if quote == b'"' && b[j] == b'`' {
            j += 2;
        } else if b[j] == quote {
            if b.get(j + 1) != Some(&quote) || j == i + 1 {
                return j + 1;
            }
            j += 2;
        } else {
            j += 1;
        }
    }
    b.len()
}

/// A string literal with its variables spelled the shell's way.
fn quoted(text: &str) -> String {
    if !text.starts_with('"') {
        return text.into();
    }
    let text = re!(r"(?i)\$\(\s*(\$\w+)(?:\.(?:FullName|PSPath))?\s*\)").replace_all(text, "$1");
    var_pattern().replace_all(&text, |m: &Captures<str>| var(m)).into_owned()
}

/// `$a, "b, c"` as its two arguments.
fn arguments(args: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut i = 0;
    while let Some(c) = args[i..].chars().next() {
        let j = match c {
            '\'' | '"' => string(args, i),
            '(' | '{' | '[' => matching(args, i),
            _ => i + c.len_utf8(),
        };
        if c == ',' {
            parts.push(String::new());
        } else if let Some(last) = parts.last_mut() {
            last.push_str(&args[i..j]);
        }
        i = j;
    }
    parts
}

/// `[IO.Directory]::Delete($d, $true)` as `remove-item -recurse $d`, and where the call ends.
fn static_call(method: &str, open: usize, s: &str, depth: usize) -> Option<(String, usize)> {
    let end = matching(s, open);
    let parts = arguments(inside(s, open + 1, end));
    let method = method.to_lowercase();
    let name = if method == "delete" {
        let all = parts.get(1).is_some_and(|p| !["$false", "0"].contains(&p.trim().to_lowercase().as_str()));
        if all { "remove-item -recurse" } else { "remove-item" }
    } else if method.starts_with("read") {
        "get-content"
    } else {
        "set-content"
    };
    let mut out = format!("{name} {}", value(&parts[0], depth)?);
    // A command inside the arguments, `Delete("x", $(rm y))`, runs too.
    for p in parts.iter().filter(|p| p.contains('(')) {
        out.push('\n');
        out.push_str(&flatten(p, depth + 1)?);
    }
    Some((out, end))
}

/// Index just after the bracket that closes the one at `i`.
fn matching(s: &str, mut i: usize) -> usize {
    let b = s.as_bytes();
    let mut stack = vec![];
    while i < b.len() {
        match b[i] {
            b'\'' | b'"' => {
                i = string(s, i);
                continue;
            }
            b'`' => i += 1,
            b'(' => stack.push(b')'),
            b'{' => stack.push(b'}'),
            b'[' => stack.push(b']'),
            c if stack.last() == Some(&c) => {
                stack.pop();
                if stack.is_empty() {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    b.len()
}

/// End of the statement that starts at `i`.
fn statement(s: &str, mut i: usize) -> usize {
    let b = s.as_bytes();
    while i < b.len() && !b";\n}".contains(&b[i]) {
        i = match b[i] {
            b'\'' | b'"' => string(s, i),
            b'(' | b'{' | b'[' => matching(s, i),
            b'`' => i + 2,
            _ => i + 1,
        };
    }
    i.min(b.len())
}

/// Nothing in this command could run or write what a variable holds. Printing a variable is not running it,
/// but the shell reader takes `$r.Content` on its own for a command, so then it is rewritten to `echo`.
fn is_quiet(s: &str) -> bool {
    let can_run: &Regex = re!(concat!(
        r"(?i)\b(iex|icm|invoke(?!-(?:webrequest|restmethod)\b)[\w-]*|start(?:-\w+)?|powershell|pwsh|cmd|bash|sh|zsh|wsl|ssh|node|deno|bun|py|mshta|ruby|perl",
        r"|php|scriptblock|executioncontext|(?:set|new)-alias|sal|nal|set-content|add-content|out-file|sc|ac|tee(?:-object)?)\b",
        r"|\bpython[\d.]*\b(?!\s+-m\s+json\.tool\b)|-outf\w*|\.invoke|::",
        r"|(?:^|[;\n|{(=])[ \t]*[&.][ \t]*[$('\x22{]",
        r"|>(?!\s*(?:\$null\b|&\d))",
        r"|-(?:outv\w*|ov|pv|pipelinev\w*)\b" // keeps the value in another variable
    ));
    // `[Math]::Min` only picks a number. Nor with a script block or a bracket left open over lines: what
    // happens to its output is further on.
    s.contains('$') && !s.replace("${", "").contains('{') && s.split('\n').all(|x| x.matches('(').count() == x.matches(')').count())
        && !is_match(can_run, &s.replace("[Math]::Min", ""))
}

/// `None` when script blocks nest too deeply.
pub fn flatten(s: &str, depth: usize) -> Option<String> {
    if depth > 20 {
        return None;
    }
    let condition = re!(r"(?i)^(?:if|elseif|while|until|switch)\s*(?=\()");
    let cmd_if = re!(r#"(?i)^if\s+(?:/i\s+)?(?:not\s+)?(?:exist\s+(?:"[^"]*"|\S+)|defined\s+\S+|errorlevel\s+\d+|\S+==\S+)\s+"#);
    let foreach = re!(r"(?i)^foreach\s*\(\s*\$(\w+)\s+in\s+");
    let opener = re!(r"(?i)^(?:(?:else|try|finally|do|begin|process|end)\s*(?=\{)|catch\b[^{\n]*(?=\{)|(?:function|filter)\s+[\w:-]+\s*(?:\([^)]*\))?\s*(?=\{))");
    let for_head = re!(r"(?i)^(?:for|param)\s*(?=\()");
    let assign = re!(r"(?i)^\$(?:script:|global:|local:)?(\w+)\s*=(?!=)\s*");
    let call = re!(r#"^(?:&|\.)\s*(?=["'$\w])"#);
    let acts = re!(r"(?i)\b(?:remove-|clear-|stop-|invoke-|rm|del|rd|rmdir|erase|ri)\b");
    let delete_method = re!(r"(?i)^\.Delete\(\s*(\$true|1)?\s*\)");
    let here = re!(r#"(?s)^@(['"])[ \t]*\r?\n(.*?)\r?\n\1@"#);
    let shown: &Regex = re!(concat!(
        r"(?i)^\$\{?[\w:]+\}?(?:\.\w+\b(?!\())*",
        r"(?:\.Substring\((?:\s|\d|,|\$\w+(?:\.\w+)*\.Length\b|\[Math\]::Min\b|[()])*\))?",
        r"(?:[ \t]*\|[ \t]*", display!(), r#"(?:[^|;&\r\n{}()`$'"]|'[^'\r\n]*'|"[^"\r\n$`]*")*)*"#,
        r"[ \t]*(?=\n?\z|;|\r?\n(?![\s]*[|#<)}]))"
    ));
    // `"$($r.Length)"` reads a property; written as a command it would look like running what `$r` holds.
    let property = re!(r"\$\(\s*(\$\{?[\w:]+\}?(?:\.\w+)+)\s*\)");
    let var_here = re!(r"(?i)^\$(?:\{(env:)?(\w+)\}|(env:)?(\w+))(\\?)");

    let mut out = String::with_capacity(s.len() + 16);
    let mut phrases: HashSet<String> = HashSet::new(); // variables that hold one text with spaces in it: PowerShell never splits those
    let (mut i, mut start, mut first) = (0, true, String::new());
    // Inside a block or bracket (depth > 0) the whole command isn't in view.
    let quiet = depth == 0 && is_quiet(s);
    let mut looks = 2_000_000i64; // bytes to cross looking for closing brackets: an unclosed one crosses the whole text
    while let Some(c) = s[i..].chars().next() {
        let rest = &s[i..];
        let next = rest[c.len_utf8()..].chars().next();
        if rest.starts_with("<#") {
            i = rest.find("#>").map_or(s.len(), |end| i + end + 2);
            continue;
        }
        if let ('@', Some(quote @ ('\'' | '"')), Some(b'\n' | b'\r')) = (c, next, rest.as_bytes().get(2)) {
            // here-string: text
            out.push_str("''");
            i = rest.find(&format!("\n{quote}@")).map_or(s.len(), |end| i + end + 3);
            start = false;
            continue;
        }
        if c == '@' && next == Some('{') {
            out.push_str("''");
            i = matching(s, i + 1);
            start = false;
            continue;
        }
        if c == '@' && next == Some('(') {
            i += 1;
            continue;
        }
        if rest.starts_with("&&") {
            // not the call operator `&`
            out.push_str("&&");
            (i, start) = (i + 2, true);
            first.clear();
            continue;
        }
        if start {
            if let Some((m, len)) = head(foreach, rest) {
                let end = matching(s, i + rest.find('(').unwrap_or(0));
                let list = inside(s, i + len, end);
                out.push_str(&format!("{}={}\n", m[1].to_lowercase(), value(list, depth)?));
                i = end;
                continue;
            }
            if let Some((_, len)) = head(condition, rest) {
                let end = matching(s, i + len);
                if is_match(acts, &s[i + len..end]) {
                    out.push_str(&flatten(inside(s, i + len + 1, end), depth + 1)?);
                    out.push('\n');
                }
                i = end;
                continue;
            }
            if let Some((_, len)) = head(for_head, rest) {
                i = matching(s, i + len);
                continue;
            }
            if let Some((_, len)) = head(opener, rest).or_else(|| head(cmd_if, rest)).or_else(|| head(call, rest)) {
                i += len;
                continue;
            }
            if looks > 0 {
                if let Some((m, len)) = head(static_pattern(), rest) {
                    let end = matching(s, i + len);
                    looks -= (end - i - len) as i64;
                    if s.as_bytes()[end - 1] == b')' && end > i + len + 1 {
                        let (text, end) = static_call(&m[1], i + len, s, depth)?;
                        out.push_str(&text);
                        (i, start) = (end, false);
                        continue;
                    }
                }
            }
            if c == '(' && looks > 0 {
                let end = matching(s, i);
                looks -= (end - i) as i64;
                if let Some((m, len)) = head(delete_method, &s[end..]) {
                    // (Get-Item x).Delete($true)
                    let all = if m.get(1).is_some() { "-recurse " } else { "" };
                    out.push_str(&format!("remove-item {all}$({})", flatten(inside(s, i + 1, end), depth + 1)?));
                    (i, start) = (end + len, false);
                    continue;
                }
            }
            if c == '$' {
                if let Some((v, v_len)) = head(var_here, rest) {
                    if let Some((m, len)) = head(delete_method, &rest[v_len..]) {
                        let all = if m.get(1).is_some() { "-recurse " } else { "" };
                        out.push_str(&format!("remove-item {all}{}", var(&v)));
                        (i, start) = (i + v_len + len, false);
                        continue;
                    }
                }
            }
            if let Some((m, len)) = head(assign, rest) {
                let from = i + len;
                if head(static_pattern(), &s[from..]).is_some() {
                    i = from;
                    continue;
                }
                let mut end = statement(s, from);
                let name = m[1].to_lowercase();
                phrases.remove(&name);
                let text;
                if let Some((h, len)) = head(here, &s[from..]) {
                    end = from + len;
                    text = format!("'{}'", h[2].replace('\'', "''"));
                    phrases.insert(name.clone());
                } else {
                    text = value(&s[from..end], depth)?;
                    if text.contains(char::is_whitespace) && is_match(re!(r#"^(?:'[^']*'|"[^"]*")\z"#), s[from..end].trim()) {
                        phrases.insert(name.clone());
                    }
                }
                if name != "home" {
                    out.push_str(&format!("{name}={text}"));
                }
                (i, start) = (end, false);
                continue;
            }
        }
        let each = EACH.contains(&first.as_str());
        if each && rest.starts_with("($_)") {
            i += 4; // `ForEach-Object ($_) { ... }`, a common slip
            continue;
        }
        match c {
            '{' if each || KEEPS.contains(&first.as_str()) => {
                let end = matching(s, i);
                if each {
                    out.push_str(BLOCK);
                    for b in inside(s, i + 1, end).bytes() {
                        out.push_str(&format!("{b:02x}"));
                    }
                    out.push(' ');
                }
                i = end;
            }
            '{' | '}' | ';' | '\n' | '|' | '&' | '(' => {
                out.push(if c == '{' || c == '}' { '\n' } else { c });
                (i, start) = (i + 1, true);
                first.clear();
            }
            '\'' | '"' => {
                let end = string(s, i);
                let text = &s[i..end];
                let spelled = quoted(text);
                out.push_str(&if quiet && c == '"' { property.replace_all(&spelled, "$$(echo $1)").into_owned() } else { spelled });
                if first.is_empty() {
                    first = text.into();
                }
                (i, start) = (end, false);
            }
            '$' if head(var_here, rest).is_some() => {
                let Some((m, len)) = head(var_here, rest) else { continue };
                if start && quiet && is_match(shown, rest) {
                    out.push_str("echo ");
                }
                if !start && phrases.contains(&var_name(&m)) {
                    out.push_str(&format!("\"{}\"", var(&m)));
                } else {
                    out.push_str(&var(&m));
                }
                if first.is_empty() {
                    first = "$".into();
                }
                (i, start) = (i + len, false);
                if let Some((_, len)) = head(re!(r"(?i)^\.(?:FullName|PSPath)\b"), &s[i..]) {
                    i += len;
                }
            }
            c if start && (super::parser::is_word(c) || c == '?' || c == '%') => {
                let len = c.len_utf8();
                let len = len + rest[len..].find(|c| !super::parser::is_word(c) && c != '-').unwrap_or(rest.len() - len);
                let word = &rest[..len];
                first = word.to_lowercase();
                out.push_str(match first.as_str() {
                    "?" => "where-object",
                    "%" => "foreach-object",
                    _ => word,
                });
                (i, start) = (i + len, false);
            }
            '#' if i == 0 || s[..i].ends_with(char::is_whitespace) => i = rest.find('\n').map_or(s.len(), |end| i + end),
            '`' => {
                let len = 1 + next.map_or(0, char::len_utf8);
                out.push_str(&rest[..len]);
                (i, start) = (i + len, false);
            }
            c => {
                out.push(c);
                i += c.len_utf8();
                start = start && c.is_whitespace();
            }
        }
    }
    Some(out)
}

/// The right side of an assignment, as shell text.
fn value(expr: &str, depth: usize) -> Option<String> {
    let expr = expr.trim();
    let mut expr = expr.strip_prefix('@').unwrap_or(expr);
    let Some(c) = expr.chars().next() else { return Some("''".into()) };
    let unknown = || Some("${unknown_value}".to_string());
    if depth > 20 {
        return unknown();
    }
    let info: &Regex = re!(r#"(?i)^(?:new-object\s+(?:-typename\s+)?(?:System\.)?IO\.(?:Directory|File)Info\b(?:\s+-argumentlist\b)?|\[(?:System\.)?IO\.(?:Directory|File)Info\](?:::new\b)?)\s*(?=[("'$\w])"#);
    if let Some((_, len)) = head(info, expr) {
        // a file or folder object stands for its path
        let rest = &expr[len..];
        let inner = if rest.starts_with('(') { inside(rest, 1, rest.len()) } else { rest };
        return value(inner, depth);
    }
    if let Some((_, len)) = head(re!(r"(?i)^\[(?:System\.)?IO\.Path\]::Combine\s*(?=\()"), expr) {
        if matching(expr, len) == expr.len() {
            let args: Option<Vec<String>> = arguments(inside(expr, len + 1, expr.len())).iter().map(|a| value(a, depth + 1)).collect();
            return Some(format!("$(join-path {})", args?.join(" ")));
        }
    }
    if is_match(re!(r"(?i)^\$\w+\.(?:FullName|PSPath)\z"), expr) {
        expr = expr.rsplit_once('.').map_or(expr, |p| p.0);
    }
    if "'\"$".contains(c) && is_match(re!(r#"^(?:\$\{?[\w:]+\}?|'[^']*'|"[^"]*")\z"#), expr) {
        return Some(if c == '$' { var_pattern().replace_all(expr, |m: &Captures<str>| var(m)).into_owned() } else { quoted(expr) });
    }
    if "'\"".contains(c) && is_match(re!(r#"^(?:'[^']*'|"[^"]*")(?:\s*,\s*(?:'[^']*'|"[^"]*"))+\z"#), expr) {
        let items: Vec<&str> = expr.split(',').map(|p| { let p = p.trim(); let mut c = p.chars(); c.next(); c.next_back(); c.as_str() }).collect();
        return Some(format!("'{}'", items.join(" ")));
    }
    if c.is_ascii_alphabetic() || c == '(' || c == '&' {
        let inner = if c == '(' && matching(expr, 0) == expr.len() { inside(expr, 1, expr.len()) } else { expr };
        return Some(format!("$({})", flatten(inner, depth + 1)?));
    }
    unknown()
}
