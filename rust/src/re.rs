//! Regular expressions with Python's syntax, compiled on first use.
//!
//! `fancy-regex` hands a pattern to the fast `regex` engine unless it needs lookaround or backreferences.
//! A search that exceeds the backtracking limit panics on purpose: the hook turns that into a question.
//! Port notes (see DESIGN.md): `\Z` is `\z` here, and Python's `$` also matches before a final newline,
//! so write `(?=\n?\z)` where that matters. `compile_python` does both for a user's own patterns.

pub use fancy_regex::{Captures, Regex};

/// A built-in pattern as a `&'static Regex`, compiled the first time the line runs.
#[macro_export]
macro_rules! re {
    ($pattern:expr) => {{
        static RE: std::sync::LazyLock<$crate::re::Regex> =
            std::sync::LazyLock::new(|| $crate::re::compile($pattern));
        &*RE
    }};
}

/// How often a pattern may step back before it gives up: well under a second, and enough for 100 KB of text.
const PATIENCE: usize = 10_000_000;

/// Compile a pattern of ours.
pub fn compile(pattern: &str) -> Regex {
    fancy_regex::RegexBuilder::new(pattern).backtrack_limit(PATIENCE).build().expect("built-in pattern")
}

/// `pattern.search(text).group(0)`.
pub fn first<'t>(re: &Regex, text: &'t str) -> Option<&'t str> {
    re.find(text).expect("pattern gave up").map(|m| m.as_str())
}

pub fn is_match(re: &Regex, text: &str) -> bool {
    re.is_match(text).expect("pattern gave up")
}

pub fn captures<'t>(re: &Regex, text: &'t str) -> Option<Captures<'t, str>> {
    re.captures(text).expect("pattern gave up")
}

/// Compile a pattern written for Python's `re` (a custom rule in a policy file).
pub fn compile_python(pattern: &str) -> Result<Regex, String> {
    let multiline = pattern.starts_with("(?") && pattern[2..].split(')').next().is_some_and(|f| f.contains('m'));
    let mut out = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    let mut in_class = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('Z') => out.push_str("\\z"),
                Some(next) => {
                    out.push('\\');
                    out.push(next);
                }
                None => out.push('\\'),
            },
            '[' if !in_class => {
                in_class = true;
                out.push(c);
            }
            ']' if in_class => {
                in_class = false;
                out.push(c);
            }
            '$' if !in_class && !multiline => out.push_str("(?=\\n?\\z)"),
            _ => out.push(c),
        }
    }
    Regex::new(&out).map_err(|e| e.to_string())
}
