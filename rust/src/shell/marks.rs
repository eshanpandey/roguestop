//! Private-use characters that carry shell meaning through an expanded string. Port of `shell/marks.py`.
//!
//! After expansion a word is plain text, but some facts must survive: "this `*` is a live wildcard, not
//! a quoted star", "this part is only known at run time". Each such fact is one private-use character.
//! `clean` removes them from untrusted input first, so a command can't forge them.

pub const UQ: char = '\u{e000}'; // unknown text from a quoted expansion: stays inside one word
pub const UU: char = '\u{e001}'; // unknown text from an unquoted expansion: could split into several words
pub const US: char = '\u{e002}'; // unknown but harmless text: a generated name that is never empty
pub const UN: char = '\u{e003}'; // unknown text that came from the network
pub const KEY: char = '\u{e004}'; // what is inside a file of secrets, or the whole environment
pub const TOKEN: char = '\u{e005}'; // a credential printed by a command made for that (`gh auth token`)
pub const STAR: char = '\u{e010}';
pub const QMARK: char = '\u{e011}';
pub const BRACKET: char = '\u{e012}';
pub const TILDE: char = '\u{e013}';
pub const LBRACE: char = '\u{e020}';
pub const RBRACE: char = '\u{e021}';
pub const COMMA: char = '\u{e022}';
pub const SEP: char = '\u{e030}'; // word boundary produced by an unquoted expansion
pub const EMPTY: char = '\u{e031}'; // a quoted section, which keeps an otherwise empty word

pub fn is_unknown(c: char) -> bool {
    (UQ..=TOKEN).contains(&c)
}

pub fn is_glob(c: char) -> bool {
    (STAR..=BRACKET).contains(&c)
}

/// The live form of a character typed outside quotes.
pub fn active(c: char) -> char {
    match c {
        '*' => STAR,
        '?' => QMARK,
        '[' => BRACKET,
        '{' => LBRACE,
        '}' => RBRACE,
        ',' => COMMA,
        c => c,
    }
}

fn plain_char(c: char) -> Option<char> {
    Some(match c {
        STAR => '*',
        QMARK => '?',
        BRACKET => '[',
        TILDE => '~',
        LBRACE => '{',
        RBRACE => '}',
        COMMA => ',',
        SEP => ' ',
        EMPTY => return None,
        c => c,
    })
}

pub fn clean(text: &str) -> String {
    text.chars().map(|c| if ('\u{e000}'..'\u{e040}').contains(&c) { '?' } else { c }).collect()
}

/// Wildcards and braces back to ordinary characters; unknown parts stay marked.
pub fn plain(text: &str) -> String {
    text.chars().filter_map(plain_char).collect()
}

/// Readable form for messages.
pub fn show(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().filter_map(plain_char) {
        match c {
            UQ | UU => out.push_str("$…"),
            US => out.push('…'),
            UN => out.push_str("$(download)"),
            KEY => out.push_str("$(secrets)"),
            TOKEN => out.push_str("$(credential)"),
            c => out.push(c),
        }
    }
    out
}

pub fn unknown(text: &str) -> bool {
    text.contains(is_unknown)
}

/// Does the text begin with something only known at run time?
pub fn starts_unknown(text: &str) -> bool {
    text.starts_with(is_unknown)
}
