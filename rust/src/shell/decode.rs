//! Decoders and `printf` on known text, for the filters that the interpreter simulates.
//! Port of the helpers at the end of `shell/interp.py`.

use super::marks::{plain, unknown};
use super::parser::ansi_c;
use crate::re::{captures, compile_python, is_match, Captures};
use std::collections::HashMap;

/// Like Python's `b64decode`: characters outside the alphabet are skipped, and missing padding is an error.
pub fn base64(text: &str) -> Option<Vec<u8>> {
    let (mut out, mut have, mut bits, mut pads) = (vec![], 0u32, 0u32, 0);
    for b in text.bytes() {
        let value = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                pads += 1; // in the middle of the text it is skipped too
                continue;
            }
            _ => continue,
        };
        pads = 0;
        bits = (bits << 6) | u32::from(value);
        if have > 0 {
            out.push((bits >> (6 - 2 * have)) as u8);
        }
        have = (have + 1) % 4;
    }
    (have == 0 || (have >= 2 && have + pads >= 4)).then_some(out)
}

/// The same, for text whose padding may have been left off.
pub fn base64_padded(text: &str) -> Option<Vec<u8>> {
    base64(&format!("{text}{}", "=".repeat(text.len().wrapping_neg() % 4)))
}

pub fn base32(text: &str) -> Option<Vec<u8>> {
    let padded = text.len().next_multiple_of(8);
    let data = text.trim_end_matches('=');
    if !matches!(padded - data.len(), 0 | 1 | 3 | 4 | 6) {
        return None;
    }
    let (mut out, mut bits, mut have) = (vec![], 0u32, 0);
    for b in data.bytes() {
        let value = match b {
            b'A'..=b'Z' => b - b'A',
            b'2'..=b'7' => b - b'2' + 26,
            _ => return None,
        };
        bits = (bits << 5) | u32::from(value);
        have += 5;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
        }
    }
    Some(out)
}

pub fn unhex(text: &str) -> Option<Vec<u8>> {
    let digits: Option<Vec<u32>> = text.chars().map(|c| c.to_digit(16)).collect();
    let digits = digits.filter(|d| d.len() % 2 == 0)?;
    Some(digits.chunks(2).map(|d| (d[0] * 16 + d[1]) as u8).collect())
}

pub fn lossy(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Output of a decoder (base64 -d, xxd -r, rev, tr...) on known text; None if it can't be told.
pub fn decode(name: &str, args: &[String], text: &str) -> Option<String> {
    if unknown(text) {
        return None;
    }
    let first = args.first().map_or("", String::as_str);
    match name {
        "openssl" if first != "base64" && first != "enc" => None,
        "base64" | "gbase64" | "base32" | "openssl" => {
            if !args.iter().any(|a| ["-d", "-D", "--decode", "-di", "-id"].contains(&a.as_str())) {
                return None;
            }
            let raw: String = text.chars().filter(|c| !c.is_whitespace()).collect();
            if !raw.is_ascii() {
                return None;
            }
            if name == "base32" { base32(&raw) } else { base64_padded(&raw) }.map(lossy)
        }
        "xxd" if args.iter().any(|a| a.starts_with('-') && a.contains('r')) => {
            unhex(&text.chars().filter(char::is_ascii_hexdigit).collect::<String>()).map(lossy)
        }
        "rev" => Some(text.split('\n').map(|l| l.chars().rev().collect::<String>()).collect::<Vec<_>>().join("\n")),
        "tr" => tr(args, text),
        "sed" => sed(args, text),
        _ => None,
    }
}

fn tr(args: &[String], text: &str) -> Option<String> {
    let flag = re!(r"^-[cdsCt]+\z");
    let sets: Vec<Vec<char>> = args.iter().filter(|a| !is_match(flag, a)).map(|a| tr_set(&plain(a))).collect();
    if !sets.is_empty() && args.iter().any(|a| is_match(flag, a) && a.contains('d')) {
        return Some(text.chars().filter(|c| !sets[0].contains(c)).collect());
    }
    let [a, b] = sets.as_slice() else { return None };
    let last = *b.last()?;
    let map: HashMap<char, char> = a.iter().enumerate().map(|(i, c)| (*c, b.get(i).copied().unwrap_or(last))).collect();
    Some(text.chars().map(|c| map.get(&c).copied().unwrap_or(c)).collect())
}

fn sed(args: &[String], text: &str) -> Option<String> {
    let mut scripts = args.iter().filter(|a| !a.starts_with('-'));
    let script = plain(scripts.next().filter(|_| scripts.next().is_none())?);
    let m = captures(re!(r"(?s)^s(.)(.*?)\1(.*?)\1([gi]*)\z"), &script)?;
    if m[2].contains(['*', '+', '?', '{', '(', '|']) {
        return None; // plain text only: a repeat could take forever
    }
    let new = re!(r"\\(\W)").replace_all(&m[3], "$1").into_owned();
    let count = if m[4].contains('g') { 0 } else { text.matches('\n').count() + 1 };
    Some(compile_python(&m[2]).ok()?.replacen(text, count, fancy_regex::NoExpand(&new)).into_owned())
}

fn tr_set(spec: &str) -> Vec<char> {
    let spec = ansi_c(spec).replace("[:lower:]", "a-z").replace("[:upper:]", "A-Z").replace("[:space:]", " \t\n").replace("[:digit:]", "0-9");
    let spec: Vec<char> = spec.chars().collect();
    let (mut out, mut i) = (vec![], 0);
    while i < spec.len() {
        if i + 2 < spec.len() && spec[i + 1] == '-' && spec[i] <= spec[i + 2] {
            out.extend((spec[i]..=spec[i + 2]).take(301));
            i += 3;
        } else {
            out.push(spec[i]);
            i += 1;
        }
    }
    out
}

pub fn printf(args: &[String]) -> String {
    let args = if args.first().is_some_and(|a| a == "--") { &args[1..] } else { args };
    let Some(format) = args.first().filter(|a| *a != "-v") else { return String::new() };
    let format = ansi_c(&plain(format));
    let mut rest = args[1..].iter();
    let mut out = String::new();
    for _ in 0..50 {
        let mut used = false;
        let fill = |m: &Captures<str>| {
            let kind = &m[1];
            if kind == "%" {
                return "%".to_string();
            }
            used = true;
            let arg = rest.next().map(|a| plain(a)).unwrap_or_default();
            let number = arg.parse::<u128>().ok().filter(|_| arg.bytes().all(|b| b.is_ascii_digit()));
            match (kind, number) {
                ("b", _) => ansi_c(&arg),
                ("c", _) => arg.chars().take(1).collect(),
                ("x", Some(n)) => format!("{n:x}"),
                ("X", Some(n)) => format!("{n:X}"),
                ("o", Some(n)) => format!("{n:o}"),
                ("d" | "i", _) if arg.is_empty() => "0".into(),
                _ => arg,
            }
        };
        out.push_str(&re!(r"%[-+ #0]*[\d*]*(?:\.\d+)?([%sbcdiuxXofeEgGq])").replace_all(&format, fill));
        if rest.len() == 0 || !used {
            break;
        }
    }
    out
}

/// A shell pattern as a regular expression that finds it anywhere, longest match last.
pub fn glob_regex(glob: &str) -> String {
    let chars: Vec<char> = glob.chars().collect();
    let stars = chars.iter().rposition(|c| *c == '*');
    let (mut out, mut i) = (String::new(), 0);
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            '*' => {
                let last = Some(i - 1) == stars;
                out.push_str(if last { ".*" } else { ".*?" });
            }
            '?' => out.push('.'),
            '[' => {
                let negated = chars.get(i) == Some(&'!');
                let from = i + usize::from(negated);
                match chars.get(from + 1..).and_then(|r| r.iter().position(|c| *c == ']')) {
                    Some(at) => {
                        let set: String = chars[from..from + 1 + at].iter().collect();
                        out.push_str(if negated { "[^" } else { "[" });
                        out.push_str(&set.replace('\\', r"\\").replace('[', r"\[").replace(']', r"\]").replace('^', r"\^").replace('&', r"\&").replace('~', r"\~"));
                        out.push(']');
                        i = from + at + 2;
                    }
                    None => out.push_str(r"\["),
                }
            }
            c => out.push_str(&fancy_regex::escape(&c.to_string())),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::base64;

    /// The answers of Python 3.13's `b64decode`, which 0.5.1 uses.
    #[test]
    fn base64_reads_what_python_reads() {
        let known: [(&str, Option<&[u8]>); 10] = [
            ("QUI=", Some(b"AB")), ("QUI", None), ("QUI=QUJD", None), ("QQ==QUJD", None), ("QUI=Q", Some(b"AB\x10")),
            ("QUI=QQ", None), ("Q=UI", None), ("QQ=QQ", Some(b"A\x04\x10")), ("QUJD==QUJD", Some(b"ABCABC")), ("QQ=I=", Some(b"A\x02")),
        ];
        for (text, bytes) in known {
            assert_eq!(base64(text).as_deref(), bytes, "{text}");
        }
    }
}
