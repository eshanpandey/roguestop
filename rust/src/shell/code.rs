//! Deletes and shell commands inside JavaScript, Ruby, Perl, PHP and AppleScript snippets. These are matched
//! as text: string pieces are joined and simple variables filled in. Nothing is executed.
//! Port of the second half of `shell/code.py`; Python is in `python.rs`.

use super::decode::{base64, lossy};
use super::interp::{cut, Env, Res, Shell};
use super::marks::UQ;
use super::parser::is_word;
use super::paths::join;
use super::programs::{judge_delete, judge_move};
use crate::models::Severity::High;
use crate::re::{is_match, Captures, Regex};

pub use super::python::check as check_python;

macro_rules! string {
    () => {
        r#"(?:'(?:[^'\\]++|\\.)*+'|"(?:[^"\\]++|\\.)*+")"#
    };
}

const RECURSIVE: [&str; 14] = ["rmSync", "rimraf", "rimrafSync", "rm_rf", "rm_r", "rmtree", "remove_tree", "remove_dir", "remove_entry_secure", "removeSync",
                               "emptyDirSync", "rm", "rmdirSync", "deleteRecursively"];
const DELETES: [&str; 6] = ["unlinkSync", "unlink", "rm_f", "delete", "remove", "rmdir"];

/// Every match, as groups.
fn all<'t>(re: &'t Regex, text: &'t str) -> impl Iterator<Item = Captures<'t, str>> {
    re.captures_iter(text).map(|m| m.expect("pattern gave up"))
}

fn swap(re: &Regex, text: &str, with: impl Fn(&Captures<str>) -> String) -> String {
    re.try_replacen(text, 0, |m: &Captures<str>| with(m)).expect("pattern gave up").into_owned()
}

fn literals(text: &str) -> Vec<String> {
    all(re!(concat!("(?s)", string!())), text).map(|m| m[0].to_string()).collect()
}

/// What the quoted text stands for.
fn unquote(lit: &str) -> String {
    let mut out = String::new();
    let mut rest = lit.get(1..lit.len().saturating_sub(1)).unwrap_or("");
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let Some(c) = rest.chars().next() else {
            out.push('\\');
            break;
        };
        let digits = match c {
            'x' => 2,
            'u' => 4,
            _ => 0,
        };
        let code = rest.get(1..1 + digits).filter(|d| digits > 0 && d.bytes().all(|b| b.is_ascii_hexdigit()));
        if let Some(code) = code {
            out.push(u32::from_str_radix(code, 16).ok().and_then(char::from_u32).unwrap_or('\u{fffd}'));
            rest = &rest[1 + digits..];
            continue;
        }
        out.push(match c {
            'n' => '\n',
            't' => '\t',
            c => c,
        });
        rest = &rest[c.len_utf8()..];
    }
    out + rest
}

fn quote(text: &str) -> String {
    let q = if text.contains('\'') && !text.contains('"') { '"' } else { '\'' };
    let mut out = String::from(q);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c == q => out.extend(['\\', c]),
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

/// Put the text of a constant where its name is used: `x` and, inside text, `${x}` or `#{x}`.
fn fill_in(code: &str, name: &str, lit: &str) -> String {
    let mut out = String::with_capacity(code.len());
    let mut done = 0;
    for (at, _) in code.match_indices(name) {
        if at < done {
            continue;
        }
        let (before, after) = (code[..at].chars().next_back(), &code[at + name.len()..]);
        let apart = !before.is_some_and(|c| is_word(c) || ".$@".contains(c)) && !after.starts_with(|c| is_word(c) || c == '\'' || c == '"');
        let assigned = after.trim_start().strip_prefix('=').is_some_and(|r| !r.is_empty() && !r.starts_with('='));
        if apart && !assigned {
            out.push_str(&code[done..at]);
            out.push_str(lit);
            done = at + name.len();
        }
    }
    let code = out + &code[done..];
    let bare = name.trim_start_matches(['$', '@']);
    if !code.contains(&format!("{{{bare}}}")) {
        return code;
    }
    let text = unquote(lit);
    let mut out = String::with_capacity(code.len());
    let mut rest = code.as_str();
    while let Some(at) = rest.find(['$', '#']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        match rest[1..].strip_prefix('{').and_then(|r| r.strip_prefix(bare)).and_then(|r| r.strip_prefix('}')) {
            Some(after) => {
                out.push_str(&text);
                rest = after;
            }
            None => {
                out.push_str(&rest[..1]);
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

fn fold(code: &str, home: &str) -> String {
    let homes = re!(concat!(
        r#"process\.env(?:\.HOME|\[['"]HOME['"]\])|(?:require\(['"](?:node:)?os['"]\)|\bos)\.homedir\(\)|Dir\.home(?!\w)"#,
        r#"|ENV\[['"]HOME['"]\]|\$ENV\{['"]?HOME['"]?\}|getenv\(['"]HOME['"]\)|\$_SERVER\[['"]HOME['"]\]"#
    ));
    let mut code = swap(homes, code, |_| quote(home));
    // `const`, `my` and the like may come first; a name is looked for only where a word starts.
    let constant = re!(concat!(r"((?:[$@]|(?<!\w))[A-Za-z_]\w*+)\s*+(?<![=!<>])=\s*+(", string!(), r"|`[^`$]*`)(?=\s*(?:[;,\n)]|\z))"));
    let constants: Vec<(String, String)> = all(constant, &code).take(20).map(|m| (m[1].to_string(), m[2].to_string())).collect();
    for (name, lit) in constants {
        code = fill_in(&code, &name, &lit);
    }
    for _ in 0..6 {
        let joined = re!(concat!("(", string!(), r#")\s*(?:\+|\.(?=\s*['"])|\.\.)\s*("#, string!(), ")"));
        let new = swap(joined, &code, |m| quote(&(unquote(&m[1]) + &unquote(&m[2]))));
        let list = re!(concat!(r"\[\s*(", string!(), r"(?:\s*,\s*", string!(), r")*)\s*\]\s*\.\s*join\s*\(\s*(", string!(), r")?\s*\)"));
        let new = swap(list, &new, |m| {
            let parts: Vec<String> = literals(&m[1]).iter().map(|x| unquote(x)).collect();
            quote(&parts.join(&m.get(2).map_or(",".into(), |by| unquote(by.as_str()))))
        });
        let path = re!(concat!(r"\b(?:path\.join|path\.resolve|File\.join)\s*\(\s*(", string!(), r"(?:\s*,\s*", string!(), r")*)\s*\)"));
        let new = swap(path, &new, |m| quote(&literals(&m[1]).iter().map(|x| unquote(x)).reduce(|a, b| join(&a, &b)).unwrap_or_default()));
        if new == code || new.len() > 200_000 {
            break;
        }
        code = new;
    }
    let packed = re!(r#"(?:Buffer\.from|atob|base64_decode|Base64\.decode64|decode_base64)\s*\(\s*(['"])([A-Za-z0-9+/=]{8,})\1\s*(?:,\s*['"]base64['"]\s*)?\)(?:\.toString\([^)]*\))?"#);
    swap(packed, &code, |m| base64(&format!("{}==", &m[2])).map_or(m[0].to_string(), |b| quote(&lossy(b))))
}

/// String arguments of a call, in order, up to its end. Unknown first arguments come back as unknown text.
fn arguments(code: &str) -> Vec<String> {
    let literal = re!(concat!("(?s)^(?:", string!(), r"|`(?:[^`\\]++|\\.)*+`)"));
    let mut out = vec![];
    let (mut at, mut depth, mut left) = (0, 0, 4000usize);
    while let Some(c) = code[at..].chars().next().filter(|_| left > 0) {
        match c {
            '\'' | '"' | '`' => {
                let Some(lit) = crate::re::first(literal, &code[at..]) else { break };
                out.push(swap(re!(r"\$\{[^}]*\}|#\{[^}]*\}"), &unquote(lit), |_| UQ.into()));
                at += lit.len();
                left = left.saturating_sub(lit.chars().count());
                continue;
            }
            '(' | '[' => depth += 1,
            ')' | ']' => {
                depth -= 1;
                if depth < 0 {
                    break;
                }
            }
            ';' | '\n' | '{' if depth <= 0 => break,
            _ => {}
        }
        at += c.len_utf8();
        left -= 1;
    }
    out
}

/// `{ rm } = require(...)` or `import { rm } from ...`
fn imports(code: &str, name: &str) -> bool {
    code.match_indices('{').any(|(at, _)| {
        let inside = &code[at + 1..];
        let end = inside.find('}');
        let list = &inside[..end.unwrap_or(inside.len())];
        let named = || list.split(|c| !is_word(c)).any(|w| w == name);
        let assigned = || end.is_some_and(|e| inside[e + 1..].trim_start().starts_with('='));
        (assigned() || code[..at].trim_end().ends_with("import")) && named()
    })
}

fn check_osascript(sh: &mut Shell, code: &str, env: &Env) -> Res<()> {
    let far = env.elsewhere();
    for m in all(re!(r#"do shell script\s+"((?:\\.|[^"\\])*)""#), code) {
        sh.text_lenient(&m[1].replace("\\\"", "\""), &far)?;
    }
    // the same in JavaScript
    for m in all(re!(r#"(?s)doShellScript\(\s*(["'`])((?:\\.|(?!\1)[^\\]|\\(?=\1))*)\1"#), code) {
        sh.text_lenient(&re!(r"(?s)\\(.)").replace_all(&m[2], "$1"), env)?;
    }
    let said = swap(re!(r#""(?:\\.|[^"\\])*""#), code, |_| "\"\"".into()); // what it does, without the text it shows
    if is_match(re!(r"\b(?:restart|shut down|log out)\b"), &said) {
        sh.hit(High, "Shuts down or reboots the machine");
    }
    if is_match(re!(r"\bempty\s+(?:the\s+)?trash\b"), &said) {
        sh.hit(High, "Empties the Trash");
    } else if is_match(re!(r"\bdelete\b"), &said) && is_match(re!(r#"\bapp(?:lication)?\s+(?:id\s+)?""#), code) {
        sh.hit(High, "Tells a Mac app to delete something");
    }
    Ok(())
}

/// Check the snippet; returns what it plainly prints.
pub fn check_script(sh: &mut Shell, kind: &str, code: &str, env: &Env) -> Res {
    if kind == "osascript" {
        check_osascript(sh, code, env)?;
        return Ok(String::new());
    }
    let code = fold(code, &sh.paths.home);
    let code = swap(re!(r#"\[\s*(['"])([A-Za-z_]\w*)\1\s*\](?=\s*\()"#), &code, |m| format!(".{}", &m[2])); // x['exec']( is x.exec(
    let imported = matches!(kind, "perl" | "ruby" | "php");
    if imported {
        let ticks = re!(r"(?s)`((?:\\.|[^`\\])*)`|(?:%x|\bqx)\s*(?:\{([^}]*)\}|\(([^)]*)\)|\[([^\]]*)\]|([/|!])(.*?)\5)");
        for m in all(ticks, &code) {
            if let Some(command) = [1, 2, 3, 4, 6].into_iter().find_map(|g| m.get(g)) {
                sh.text_lenient(command.as_str(), env)?;
            }
        }
    }
    let call = re!(concat!(
        r"(?s)(?<![\w$])(?P<name>(?:[\w$]++(?:\([^()]*\))?(?:\.|::|->))*(?P<fn>rmSync|rmdirSync|unlinkSync|rimrafSync|rimraf|rm_rf|rm_r|rm_f|rmtree|rmdir|remove_tree|remove_dir|remove_entry_secure|removeSync|emptyDirSync",
        r"|unlink|delete|remove|rm|removeAllItems|removeItemAtPath|deleteRecursively",
        r"|execute|execSync|execFileSync|execFile|exec|spawnSync|spawn|system|popen|shell_exec|passthru|proc_open|popen3|capture3|capture2|Command|sh",
        r"|writeFileSync|writeFile|file_put_contents|renameSync|rename|mv))\b\s*\(?\s*"
    ));
    let mut named: Option<Vec<String>> = None;
    for m in all(call, &code) {
        sh.tick(1)?;
        let (name, function) = (&m["name"], &m["fn"]);
        let after = &code[m.get(0).map_or(0, |g| g.end())..];
        let mut args = arguments(after);
        let dotted = name != function;
        let deletes = RECURSIVE.contains(&function) || DELETES.contains(&function);
        if args.is_empty() && deletes && dotted && after.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_' || c == '$') {
            // The path is in a variable, often from a loop: judge the absolute paths the snippet names.
            let paths = || literals(&code).iter().filter(|x| x[1..].starts_with(['/', '~'])).map(|x| unquote(x)).collect();
            args = named.get_or_insert_with(paths).clone();
        }
        if args.is_empty() || (!after.is_empty() && !m[0].ends_with(['(', ' ', '\t', '\'', '"'])) {
            continue;
        }
        if deletes {
            let common = matches!(function, "delete" | "remove" | "rm" | "rmdir" | "unlink");
            if common && !dotted && !imported && !imports(&code, function) {
                continue;
            }
            let asks = matches!(function, "rmdirSync" | "rmdir") || (matches!(function, "rm" | "rmSync") && kind != "ruby");
            let tree = if asks { cut(after, 600).contains("recursive") } else { RECURSIVE.contains(&function) };
            for a in args.iter().filter(|a| !["recursive", "force", "utf8"].contains(&a.as_str())) {
                judge_delete(sh, env, a, tree);
            }
        } else if matches!(function, "writeFileSync" | "writeFile" | "file_put_contents") {
            sh.write(&args[0], env, false);
        } else if matches!(function, "renameSync" | "rename" | "mv") {
            if args.len() > 1 && (dotted || imported) {
                judge_move(sh, env, &args[..1], Some(&args[1]));
            }
        } else if args.len() > 1 && !args[0].contains(' ') {
            let words: Vec<String> = args.into_iter().filter(|a| a != "inherit").collect();
            sh.run_child(&words, env, "")?;
        } else {
            sh.text_lenient(&args[0], env)?;
        }
    }
    let said = re!(concat!(r"(?s)(?<![\w.])(?:print|puts|echo|say|console\.log|process\.stdout\.write)\b\s*\(?\s*(", string!(), ")"));
    let out: String = all(said, &code).map(|m| unquote(&m[1]) + "\n").collect();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_and_joins_are_filled_in() {
        assert_eq!(fold("const d = '/ho' + 'me'; rm(d)", "/h"), "const d = '/home'; rm(d)");
        assert_eq!(fold("let d='/a'; rm(d, `${d}/b`)", "/h"), "let d='/a'; rm('/a', `${'/a'}/b`)"); // as 0.5.1 does
        assert_eq!(fold("rm(path.join(os.homedir(), 'x'))", "/h"), "rm('/h/x')");
        assert_eq!(fold("x(atob('cm0gLXJmIC8='))", "/h"), "x('rm -rf /')");
    }
}
