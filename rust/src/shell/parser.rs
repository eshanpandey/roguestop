//! A small, forgiving parser for POSIX/Bash command lines, with the zsh forms people type on a Mac.
//! Port of `shell/parser.py`.
//!
//! It keeps what the rules need (words with their quoting, pipelines, redirections, heredocs, loops,
//! functions, substitutions) and skips what they don't. It accepts more than Bash does, because reading
//! too much is safer here than giving up. Only an unterminated quote or bracket is an error: a real
//! shell would refuse to run that command too. `TooDeep` stands for Python's RecursionError.

use super::marks::{active, plain, TILDE, UQ, UU};
use super::powershell::flatten;
use std::cell::{Cell, OnceCell};
use std::rc::Rc;

pub const MAX_DEPTH: usize = 40;

#[derive(Debug)]
pub enum ParseError {
    /// A quote, bracket or block never closes. `done` holds the complete lines before it.
    Unterminated { what: String, done: Option<Seq> },
    TooDeep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartKind {
    Lit,
    Var,
    Sub,
    PSub,
    Arith,
}

#[derive(Debug, Clone)]
pub struct Part {
    pub kind: PartKind,
    /// Literal text or variable name.
    pub text: String,
    pub quoted: bool,
    /// Parameter-expansion operator, e.g. ":-".
    pub op: String,
    /// Its operand, or the inside of `$(( ))`.
    pub arg: Option<Box<Word>>,
    pub body: Option<Box<Seq>>,
}

#[derive(Debug, Clone, Default)]
pub struct Word {
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone)]
pub struct Redir {
    pub op: &'static str,
    /// Set once: a heredoc's text is only read when its line ends.
    pub target: Rc<OnceCell<Word>>,
    pub heredoc: bool,
}

/// `NAME=word` or `NAME=(word word)`.
#[derive(Debug, Clone)]
pub enum Assigned {
    One(Word),
    List(Vec<Word>),
}

#[derive(Debug, Clone, Default)]
pub struct Simple {
    /// (name, is `+=`, value)
    pub assigns: Vec<(String, bool, Assigned)>,
    pub words: Vec<Word>,
    pub redirs: Vec<Redir>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompoundKind {
    Group,
    Subshell,
    If,
    Loop,
    For,
    Case,
    Func,
    Test,
}

#[derive(Debug, Clone)]
pub struct Compound {
    /// Tells one definition from another, as `id(node)` does in Python.
    pub id: usize,
    pub kind: CompoundKind,
    /// Shared, so that defining a function does not copy its body.
    pub blocks: Vec<Rc<Seq>>,
    pub name: String,
    pub words: Vec<Word>,
    pub redirs: Vec<Redir>,
}

#[derive(Debug, Clone)]
pub enum Command {
    Simple(Simple),
    Compound(Compound),
}

#[derive(Debug, Clone)]
pub struct Pipeline {
    pub commands: Vec<Command>,
    /// `! command`
    pub negated: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Seq {
    /// (pipeline, operator after it)
    pub items: Vec<(Pipeline, &'static str)>,
}

type Parsed<T> = Result<T, ParseError>;

impl Part {
    fn new(kind: PartKind, text: impl Into<String>, quoted: bool) -> Part {
        Part { kind, text: text.into(), quoted, op: String::new(), arg: None, body: None }
    }

    fn lit(text: impl Into<String>, quoted: bool) -> Part {
        Part::new(PartKind::Lit, text, quoted)
    }

    fn var(name: &str, quoted: bool, op: impl Into<String>) -> Part {
        Part { op: op.into(), ..Part::new(PartKind::Var, name, quoted) }
    }

    fn body(kind: PartKind, body: Seq, quoted: bool) -> Part {
        Part { body: Some(Box::new(body)), ..Part::new(kind, "", quoted) }
    }
}

impl Compound {
    fn new(kind: CompoundKind) -> Compound {
        thread_local!(static NEXT: Cell<usize> = const { Cell::new(0) });
        Compound { id: NEXT.replace(NEXT.get() + 1), kind, blocks: vec![], name: String::new(), words: vec![], redirs: vec![] }
    }
}

fn unterminated<T>(what: &str) -> Parsed<T> {
    Err(ParseError::Unterminated { what: what.into(), done: None })
}

/// Python's `\w`.
pub fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Length of the `[A-Za-z_]\w*` at the start of `s`, or 0.
pub fn name_len(s: &str) -> usize {
    if !s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        return 0;
    }
    s.find(|c| !is_word(c)).unwrap_or(s.len())
}

/// Decode $'...' and echo -e escapes.
pub fn ansi_c(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let Some(c) = rest.chars().next() else {
            out.push('\\');
            break;
        };
        let digits = |from: usize, max: usize, radix: u32| {
            rest[from..].chars().take(max).take_while(|c| c.is_digit(radix)).count()
        };
        let hex = match c {
            'x' => digits(1, 2, 16),
            'u' => digits(1, 4, 16),
            'U' => digits(1, 8, 16),
            _ => 0,
        };
        let octal = digits(0, 3, 8);
        if hex > 0 {
            let code = u32::from_str_radix(&rest[1..=hex], 16).unwrap_or(u32::MAX);
            // A lone surrogate can't live in a String.
            out.push(char::from_u32(code).unwrap_or(if code < 0x110000 { '\u{fffd}' } else { '?' }));
            rest = &rest[1 + hex..];
        } else if octal > 0 {
            out.push(char::from((u32::from_str_radix(&rest[..octal], 8).unwrap_or(0) & 0xff) as u8));
            rest = &rest[octal..];
        } else if let ('c', Some(control)) = (c, rest[c.len_utf8()..].chars().next()) {
            out.push(char::from((control as u32 & 0x1f) as u8));
            rest = &rest[1 + control.len_utf8()..];
        } else {
            match c {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'a' => out.push('\x07'),
                'b' => out.push('\x08'),
                'e' | 'E' => out.push('\x1b'),
                'f' => out.push('\x0c'),
                'v' => out.push('\x0b'),
                '\\' | '\'' | '"' | '?' => out.push(c),
                c => {
                    out.push('\\');
                    out.push(c);
                }
            }
            rest = &rest[c.len_utf8()..];
        }
    }
    out.push_str(rest);
    out
}

/// In a list's stop words: a command right after a finished one, with no `;`, also ends it.
const SHORT: &str = "\0short";
const RESERVED: [&str; 22] = ["if", "then", "elif", "else", "fi", "while", "until", "do", "done", "for", "select", "foreach", "end", "always",
                             "case", "esac", "function", "in", "{", "}", "!", "[["];


type Stops = &'static [&'static str];

struct Heredoc {
    target: Rc<OnceCell<Word>>,
    delim: String,
    quoted: bool,
    strip: bool,
}

struct Parser<'a> {
    s: &'a str,
    i: usize,
    ps: bool,
    depth: usize,
    pending: Vec<Heredoc>,
    /// Open `{` blocks: zsh lets `}` end one without a `;` before it.
    braces: usize,
    /// Functions that define functions, `a() b() c() ...`, which no list depth counts.
    functions: usize,
}

impl<'a> Parser<'a> {
    fn new(s: &'a str, ps: bool, depth: usize) -> Parser<'a> {
        Parser { s, i: 0, ps, depth, pending: vec![], braces: 0, functions: 0 }
    }

    fn parse(&mut self) -> Parsed<Seq> {
        self.seq(&[], None, true)
    }

    // -- small helpers -------------------------------------------------------
    fn rest(&self) -> &'a str {
        self.s.get(self.i..).unwrap_or("")
    }

    fn at(&self, token: &str) -> bool {
        self.rest().starts_with(token)
    }

    fn ended(&self) -> bool {
        self.i >= self.s.len()
    }

    /// The character here; `\0` past the end.
    fn peek(&self) -> char {
        self.rest().chars().next().unwrap_or('\0')
    }

    /// The character after a one-byte one.
    fn after(&self) -> &'a str {
        let rest = self.s.get(self.i + 1..).unwrap_or("");
        &rest[..rest.chars().next().map_or(0, char::len_utf8)]
    }

    /// One character on.
    fn step(&mut self) {
        self.i += self.peek().len_utf8();
    }

    fn find(&self, needle: &str, from: usize) -> Option<usize> {
        self.s.get(from..)?.find(needle).map(|at| at + from)
    }

    fn nested<'b>(&self, text: &'b str) -> Parsed<Parser<'b>> {
        if self.depth + 1 > MAX_DEPTH {
            return Err(ParseError::TooDeep);
        }
        Ok(Parser::new(text, self.ps, self.depth + 1))
    }

    fn blanks(&mut self) {
        while !self.ended() {
            match self.s.as_bytes()[self.i] {
                b' ' | b'\t' | b'\r' => self.i += 1,
                b'\\' if self.at("\\\n") => self.i += 2,
                b'#' => self.i = self.find("\n", self.i).unwrap_or(self.s.len()),
                _ => return,
            }
        }
    }

    fn newline(&mut self) -> Parsed<()> {
        self.i += 1;
        for doc in std::mem::take(&mut self.pending) {
            let mut body = String::new();
            while !self.ended() {
                let end = self.find("\n", self.i).unwrap_or(self.s.len());
                let mut line = &self.s[self.i..end];
                self.i = (end + 1).min(self.s.len());
                if doc.strip {
                    line = line.trim_start_matches('\t');
                }
                if line.trim_end_matches('\r') == doc.delim || (doc.strip && line.trim() == doc.delim) {
                    break;
                }
                body.push_str(line);
                body.push('\n');
            }
            let word = if doc.quoted { Word { parts: vec![Part::lit(body, true)] } } else { self.nested(&body)?.heredoc_word()? };
            let _ = doc.target.set(word);
        }
        Ok(())
    }

    /// Skip blanks, comments and newlines (where a command may continue).
    fn gap(&mut self) -> Parsed<()> {
        loop {
            self.blanks();
            if !self.at("\n") {
                return Ok(());
            }
            self.newline()?;
        }
    }

    fn reserved(&self) -> &'static str {
        let rest = self.rest();
        RESERVED.iter().copied()
            .find(|w| rest.strip_prefix(w).is_some_and(|after| after.chars().next().is_none_or(|c| c.is_whitespace() || ";|&()<>".contains(c))))
            .unwrap_or("")
    }

    /// End of `((...))`, or None when the two brackets close apart: then it is a nested subshell.
    fn arith_end(&self, start: usize) -> Option<usize> {
        let mut level = 2;
        for (j, c) in self.s.bytes().enumerate().skip(start + 2) {
            if c == b'(' {
                level += 1;
            } else if c == b')' {
                level -= 1;
                if level == 1 {
                    return self.s[j..].starts_with("))").then_some(j + 2);
                }
            }
        }
        None
    }

    // -- lists and pipelines ---------------------------------------------------
    fn seq(&mut self, stops: Stops, close: Option<char>, top: bool) -> Parsed<Seq> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(ParseError::TooDeep);
        }
        let mut out = Seq::default();
        let mut complete = 0; // items on finished lines: those run even if a later line is broken
        let result = self.items(stops, close, &mut out, &mut complete);
        self.depth -= 1;
        match result {
            Ok(()) => Ok(out),
            Err(ParseError::Unterminated { what, .. }) if top => {
                out.items.truncate(complete);
                Err(ParseError::Unterminated { what, done: Some(out) })
            }
            Err(e) => Err(e),
        }
    }

    fn items(&mut self, stops: Stops, close: Option<char>, out: &mut Seq, complete: &mut usize) -> Parsed<()> {
        loop {
            let before = self.i;
            self.blanks();
            if self.ended() {
                if let Some(c) = close {
                    return unterminated(&c.to_string());
                }
                if !stops.is_empty() {
                    return unterminated(&stops.join("/"));
                }
                if !self.pending.is_empty() {
                    self.newline()?;
                }
                return Ok(());
            }
            let c = self.peek();
            if c == '\n' {
                self.newline()?;
                *complete = out.items.len();
                continue;
            }
            if close == Some(c) || (stops.contains(&";;") && (self.at(";;") || self.at(";&"))) {
                return Ok(());
            }
            if ";&)|".contains(c) {
                self.i += 1; // `)` and `|` are stray here, a syntax error in Bash: skip them and keep reading
                continue;
            }
            if stops.contains(&self.reserved()) {
                return Ok(());
            }
            let pipe = self.pipeline()?;
            self.blanks();
            let op = ["&&", "||", ";;", ";&", ";", "&", "\n"].into_iter().find(|t| self.at(t)).unwrap_or("");
            match op {
                "&&" | "||" => {
                    self.i += 2;
                    self.gap()?;
                }
                ";" | "&" => self.i += 1,
                _ => {}
            }
            out.items.push((pipe, op));
            if op.is_empty() && stops.contains(&SHORT) && self.i > before && !stops.contains(&self.reserved())
                && !self.ended() && !")|".contains(self.peek())
            {
                return Ok(());
            }
            if self.i == before {
                self.step();
            }
        }
    }

    fn pipeline(&mut self) -> Parsed<Pipeline> {
        let mut out = Pipeline { commands: vec![], negated: false };
        loop {
            self.blanks();
            while self.reserved() == "!" {
                self.i += 1;
                out.negated = !out.negated;
                self.blanks();
            }
            out.commands.push(self.command()?);
            self.blanks();
            if self.at("||") || !self.at("|") {
                return Ok(out);
            }
            self.i += if self.at("|&") { 2 } else { 1 };
            self.gap()?;
        }
    }

    // -- commands -------------------------------------------------------------
    fn command(&mut self) -> Parsed<Command> {
        let mut node = None;
        let word = self.reserved();
        if self.at("((") {
            if let Some(end) = self.arith_end(self.i) {
                let inner = self.nested(&self.s[self.i + 2..end - 2])?.heredoc_word()?;
                self.i = end;
                node = Some(Compound { words: vec![inner], ..Compound::new(CompoundKind::Test) });
            }
        }
        if node.is_none() {
            node = match word {
                _ if self.at("(") => {
                    self.i += 1;
                    let body = self.seq(&[], Some(')'), false)?;
                    self.i += 1;
                    Some(Compound { blocks: vec![Rc::new(body)], ..Compound::new(CompoundKind::Subshell) })
                }
                "{" => {
                    let mut group = Compound { blocks: vec![self.brace_block()?], ..Compound::new(CompoundKind::Group) };
                    self.blanks();
                    if self.reserved() == "always" {
                        // zsh: { try } always { clean up }
                        self.i += 6;
                        self.gap()?;
                        if self.reserved() == "{" {
                            group.blocks.push(self.brace_block()?);
                        }
                    }
                    Some(group)
                }
                "if" => Some(self.if_block()?),
                "while" | "until" => {
                    self.i += word.len();
                    let cond = Rc::new(self.seq(&["do", SHORT], None, false)?);
                    let body = if self.reserved() == "do" {
                        self.i += 2;
                        let body = Rc::new(self.seq(&["done"], None, false)?);
                        self.i += 4;
                        body
                    } else {
                        self.short_body()?
                    };
                    Some(Compound { blocks: vec![cond, body], ..Compound::new(CompoundKind::Loop) })
                }
                "for" | "select" => Some(self.for_loop(word)?),
                "foreach" if !self.ps && self.foreach() => Some(self.for_loop(word)?),
                "case" => Some(self.case()?),
                "[[" => Some(self.double_bracket()?),
                "function" => {
                    self.i += 8;
                    self.blanks();
                    let rest = self.rest();
                    let len = rest.find(|c: char| c.is_whitespace() || "(){}".contains(c)).unwrap_or(rest.len());
                    if len > 0 {
                        self.i += len;
                        self.blanks();
                        if let Some(inner) = self.rest().strip_prefix('(') {
                            if let Some(after) = inner.trim_start().strip_prefix(')') {
                                self.i = self.s.len() - after.len();
                            }
                        }
                        Some(self.function_body(&rest[..len])?)
                    } else {
                        None
                    }
                }
                _ => match self.function_head() {
                    Some((name, end)) => {
                        self.i = end;
                        Some(self.function_body(name)?)
                    }
                    None => None,
                },
            };
        }
        let Some(mut node) = node else { return Ok(Command::Simple(self.simple()?)) };
        loop {
            self.blanks();
            if !self.redirect(&mut node.redirs)? {
                return Ok(Command::Compound(node));
            }
        }
    }

    /// `foreach name (`, zsh's form.
    fn foreach(&self) -> bool {
        let Some(rest) = self.rest().strip_prefix("foreach") else { return false };
        let name = rest.trim_start_matches([' ', '\t']);
        let len = name.find(|c| !is_word(c)).unwrap_or(name.len());
        name.len() < rest.len() && len > 0 && name[len..].trim_start_matches([' ', '\t']).starts_with('(')
    }

    /// `name()`: the name, and where the brackets end.
    fn function_head(&self) -> Option<(&'a str, usize)> {
        let rest = self.rest();
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic() || "_:.".contains(c)) {
            return None;
        }
        let len = rest.find(|c| !is_word(c) && !":.-".contains(c)).unwrap_or(rest.len());
        let blank = [' ', '\t'];
        let end = rest[len..].trim_start_matches(blank).strip_prefix('(')?.trim_start_matches(blank).strip_prefix(')')?;
        Some((&rest[..len], self.s.len() - end.len()))
    }

    fn brace_block(&mut self) -> Parsed<Rc<Seq>> {
        self.i += 1;
        self.braces += 1;
        let body = self.seq(&["}"], None, false)?;
        self.braces -= 1;
        self.i += 1;
        Ok(Rc::new(body))
    }

    /// The body of a zsh `if` or loop written without then, do or fi: one command or a `{ block }`.
    fn short_body(&mut self) -> Parsed<Rc<Seq>> {
        Ok(Rc::new(Seq { items: vec![(self.pipeline()?, "")] }))
    }

    fn if_block(&mut self) -> Parsed<Compound> {
        let mut node = Compound::new(CompoundKind::If);
        let mut word = "if";
        while word != "fi" {
            self.i += word.len();
            let condition = word == "if" || word == "elif";
            let stops: Stops = if condition { &["then", "elif", "else", "fi", SHORT] } else { &["then", "elif", "else", "fi"] };
            node.blocks.push(Rc::new(self.seq(stops, None, false)?));
            word = self.reserved();
            if condition && !["then", "elif", "else", "fi"].contains(&word) {
                // zsh: if [[ x ]] { a } elif [[ y ]] { b } else { c }
                node.blocks.push(self.short_body()?);
                self.blanks();
                word = self.reserved();
                if word == "else" {
                    self.i += 4;
                    self.gap()?;
                    node.blocks.push(self.short_body()?);
                }
                if word != "elif" {
                    return Ok(node);
                }
            }
        }
        self.i += 2;
        Ok(node)
    }

    fn function_body(&mut self, name: &str) -> Parsed<Compound> {
        self.functions += 1;
        if self.functions > 200 {
            return Err(ParseError::TooDeep);
        }
        self.gap()?;
        let pipe = Pipeline { commands: vec![self.command()?], negated: false };
        self.functions -= 1;
        Ok(Compound { blocks: vec![Rc::new(Seq { items: vec![(pipe, "")] })], name: name.into(), ..Compound::new(CompoundKind::Func) })
    }

    fn for_loop(&mut self, word: &str) -> Parsed<Compound> {
        self.i += word.len();
        self.blanks();
        let mut node = Compound::new(CompoundKind::For);
        let mut short = false;
        if self.at("((") {
            let Some(end) = self.find("))", self.i) else { return unterminated("))") };
            self.i = end + 2;
        } else {
            let len = name_len(self.rest());
            node.name = self.rest()[..len].into();
            self.i += len;
            self.gap()?;
            if self.at("(") {
                // zsh: for x (a b c) command
                short = true;
                self.i += 1;
                loop {
                    self.gap()?;
                    if self.ended() {
                        return unterminated(")");
                    }
                    if self.at(")") {
                        self.i += 1;
                        break;
                    }
                    self.word_into(&mut node.words)?;
                }
            } else if self.reserved() == "in" {
                self.i += 2;
                loop {
                    self.blanks();
                    if self.ended() || ";\n&|)".contains(self.peek()) {
                        break;
                    }
                    self.word_into(&mut node.words)?;
                }
            } else {
                node.words.push(Word { parts: vec![Part::var("@", true, "")] });
            }
        }
        loop {
            self.gap()?;
            if !self.at(";") {
                break;
            }
            self.i += 1;
        }
        if self.reserved() == "do" {
            self.i += 2;
            node.blocks.push(Rc::new(self.seq(&["done"], None, false)?));
            self.i += 4;
        } else if self.reserved() == "{" {
            node.blocks.push(self.brace_block()?);
        } else if word == "foreach" {
            node.blocks.push(Rc::new(self.seq(&["end"], None, false)?));
            self.i += 3;
        } else if short {
            node.blocks.push(self.short_body()?);
        }
        Ok(node)
    }

    /// Read a word, and move on even if there is none here.
    fn word_into(&mut self, into: &mut Vec<Word>) -> Parsed<()> {
        let start = self.i;
        into.push(self.word()?);
        if self.i == start {
            self.step();
        }
        Ok(())
    }

    fn case(&mut self) -> Parsed<Compound> {
        self.i += 4;
        self.blanks();
        let mut node = Compound { words: vec![self.word()?], ..Compound::new(CompoundKind::Case) };
        self.gap()?;
        if self.reserved() == "in" {
            self.i += 2;
        }
        loop {
            self.gap()?;
            if self.ended() {
                return unterminated("esac");
            }
            if self.reserved() == "esac" {
                self.i += 4;
                return Ok(node);
            }
            if self.at("(") {
                self.i += 1;
            }
            while !self.ended() && !self.at(")") {
                let start = self.i;
                self.blanks();
                if !self.ended() && !")|\n".contains(self.peek()) {
                    self.word()?;
                }
                if self.at("|") || self.at("\n") {
                    self.i += 1;
                }
                if self.i == start {
                    self.step();
                }
            }
            self.i += 1;
            node.blocks.push(Rc::new(self.seq(&[";;", "esac"], None, false)?));
            if let Some(token) = [";;&", ";;", ";&"].into_iter().find(|t| self.at(t)) {
                self.i += token.len();
            }
        }
    }

    fn double_bracket(&mut self) -> Parsed<Compound> {
        self.i += 2;
        let mut node = Compound::new(CompoundKind::Test);
        loop {
            self.gap()?;
            if self.ended() {
                return unterminated("]]");
            }
            if self.at("]]") {
                self.i += 2;
                return Ok(node);
            }
            if ";|&<>()".contains(self.peek()) {
                self.i += 1;
            } else {
                self.word_into(&mut node.words)?;
            }
        }
    }

    /// `name=`, `name+=` or `name[i]=`: (name, is `+=`, where the value starts).
    fn assignment(&self) -> Option<(&'a str, bool, usize)> {
        let rest = self.rest();
        let len = name_len(rest);
        if len == 0 {
            return None;
        }
        let mut after = &rest[len..];
        if let Some(index) = after.strip_prefix('[') {
            let end = index.find([']', '\n'])?;
            after = index[end..].strip_prefix(']')?;
        }
        let append = after.starts_with('+');
        let value = after.strip_prefix('+').unwrap_or(after).strip_prefix('=')?;
        Some((&rest[..len], append, self.s.len() - value.len()))
    }

    fn simple(&mut self) -> Parsed<Simple> {
        let mut cmd = Simple::default();
        loop {
            self.blanks();
            if self.ended() || ";|)\n".contains(self.peek()) {
                return Ok(cmd);
            }
            if self.redirect(&mut cmd.redirs)? {
                continue;
            }
            let c = self.peek();
            if c == '&' || (c == '}' && self.braces > 0 && !cmd.words.is_empty() && self.reserved() == "}") {
                return Ok(cmd);
            }
            if c == '(' {
                self.i += 1; // syntax error in Bash; read past it
                continue;
            }
            if let Some((name, append, value)) = self.assignment().filter(|_| cmd.words.is_empty()) {
                self.i = value;
                let assigned = if self.at("(") {
                    self.i += 1;
                    let mut items = vec![];
                    loop {
                        self.gap()?;
                        if self.ended() {
                            return unterminated(")");
                        }
                        if self.at(")") {
                            self.i += 1;
                            break;
                        }
                        if ";|&<>(".contains(self.peek()) {
                            self.i += 1;
                        } else {
                            self.word_into(&mut items)?;
                        }
                    }
                    Assigned::List(items)
                } else {
                    Assigned::One(self.word()?)
                };
                cmd.assigns.push((name.into(), append, assigned));
                continue;
            }
            self.word_into(&mut cmd.words)?;
        }
    }

    /// A redirection operator here, after an optional `2`, `{fd}` or `&`: (starts with `&`, operator, its end).
    fn redirect_op(&self) -> Option<(bool, &'static str, usize)> {
        let rest = self.rest();
        let prefix = match rest.as_bytes().first()? {
            b'<' | b'>' => 0,
            b'&' => 1,
            b'{' => {
                let len = rest[1..].find(|c| !is_word(c)).filter(|n| *n > 0)?;
                rest[1 + len..].starts_with('}').then_some(len + 2)?
            }
            _ => rest.find(|c: char| !c.is_numeric()).filter(|n| *n > 0)?,
        };
        let tail = &rest[prefix..];
        let op = ["<<<", "<<-", "<<", "<>", "<&", ">&", ">>", ">|", "<", ">"].into_iter().find(|op| tail.starts_with(op))?;
        if tail.starts_with("<(") || tail.starts_with(">(") {
            return None;
        }
        Some((rest.starts_with('&'), op, self.i + prefix + op.len()))
    }

    fn redirect(&mut self, into: &mut Vec<Redir>) -> Parsed<bool> {
        let Some((both, op, end)) = self.redirect_op() else { return Ok(false) };
        if both && op != ">" && op != ">>" {
            return Ok(false);
        }
        self.i = end;
        self.blanks();
        let target = Rc::new(OnceCell::new());
        let start = self.i;
        let word = self.word()?;
        let heredoc = op == "<<" || op == "<<-";
        if heredoc {
            let raw = &self.s[start..self.i.min(self.s.len())];
            let delim: String = word.parts.iter().flat_map(|p| p.text.chars()).map(|c| if c == TILDE { c } else { plain_mark(c) }).collect();
            self.pending.push(Heredoc { target: target.clone(), delim, quoted: raw.contains(['\'', '"', '\\']), strip: op == "<<-" });
        } else {
            let _ = target.set(word);
        }
        into.push(Redir { op, target, heredoc });
        Ok(true)
    }

    // -- words ------------------------------------------------------------------
    fn word(&mut self) -> Parsed<Word> {
        let mut out: Vec<Part> = vec![];
        let mut buf = String::new();
        let start = self.i;
        let mut windows = false;
        fn flush(out: &mut Vec<Part>, buf: &mut String) {
            if !buf.is_empty() {
                out.push(Part::lit(std::mem::take(buf), false));
            }
        }
        while !self.ended() {
            let rest = self.rest();
            let run = rest.find(|c: char| c.is_whitespace() || c == UQ || ";|&<>()'\"\\$`*?[{},~#@!+".contains(c)).unwrap_or(rest.len());
            if run > 0 {
                buf.push_str(&rest[..run]);
                self.i += run;
                continue;
            }
            let c = self.peek();
            match c {
                ' ' | '\t' | '\r' | '\n' | ';' | '|' | '&' | ')' => break,
                '<' | '>' => {
                    if self.after() != "(" {
                        break;
                    }
                    self.i += 2;
                    flush(&mut out, &mut buf);
                    let body = self.seq(&[], Some(')'), false)?;
                    self.i += 1;
                    out.push(Part::body(PartKind::PSub, body, false));
                }
                '(' => {
                    // An extended glob, e.g. !(keep)
                    if self.i == start || !b"@?!+*".contains(&self.s.as_bytes()[self.i - 1]) {
                        break;
                    }
                    let Some(end) = self.find(")", self.i) else { return unterminated(")") };
                    buf.pop();
                    buf.push(active('*'));
                    self.i = end + 1;
                }
                '\'' => {
                    let Some(end) = self.find("'", self.i + 1) else { return unterminated("'") };
                    flush(&mut out, &mut buf);
                    out.push(Part::lit(&self.s[self.i + 1..end], true));
                    self.i = end + 1;
                }
                '"' => {
                    flush(&mut out, &mut buf);
                    self.i += 1;
                    out.extend(self.double_quoted(true)?);
                }
                '\\' if !self.ps => {
                    let next = self.after();
                    let drive = out.is_empty() && buf.len() == 2 && buf.ends_with(':') && buf.starts_with(|c: char| c.is_ascii_alphabetic());
                    if windows || (drive && next.starts_with(|c: char| c.is_alphanumeric() || c == '*')) {
                        windows = true; // C:\Users: Bash eats the backslashes, but the intent is a path
                        buf.push('\\');
                        self.i += 1;
                        continue;
                    }
                    self.i += 1 + next.len();
                    if !next.is_empty() && next != "\n" {
                        flush(&mut out, &mut buf);
                        out.push(Part::lit(next, true));
                    }
                }
                '`' if self.ps => {
                    flush(&mut out, &mut buf);
                    out.push(Part::lit(self.after(), true));
                    self.i += 1 + self.after().len();
                }
                '$' | '`' => {
                    flush(&mut out, &mut buf);
                    out.extend(self.dollar(false)?);
                }
                '~' if self.i == start => {
                    buf.push(TILDE);
                    self.i += 1;
                }
                UQ => {
                    buf.push(UU);
                    self.step();
                }
                c => {
                    buf.push(active(c));
                    self.step();
                }
            }
        }
        flush(&mut out, &mut buf);
        Ok(Word { parts: out })
    }

    /// `closes`: it ends at a `"`. Otherwise it is the whole text.
    fn double_quoted(&mut self, closes: bool) -> Parsed<Vec<Part>> {
        let mut out = vec![Part::lit("", true)];
        loop {
            if self.ended() {
                return if closes { unterminated("\"") } else { Ok(out) };
            }
            let rest = self.rest();
            let run = rest.find(['"', '\\', '$', '`']).unwrap_or(rest.len());
            if run > 0 {
                out.push(Part::lit(&rest[..run], true));
                self.i += run;
                continue;
            }
            match self.peek() {
                '"' => {
                    self.i += 1;
                    if closes {
                        return Ok(out);
                    }
                    out.push(Part::lit("\"", true));
                }
                '\\' if !self.ps => {
                    let next = self.after();
                    self.i += 1 + next.len();
                    if next != "\n" {
                        let bare = matches!(next, "" | "$" | "`" | "\\") || (next == "\"" && closes);
                        out.push(Part::lit(if bare { next.to_string() } else { format!("\\{next}") }, true));
                    }
                }
                '\\' => {
                    out.push(Part::lit("\\", true));
                    self.i += 1;
                }
                '`' if self.ps => {
                    out.push(Part::lit(self.after(), true));
                    self.i += 1 + self.after().len();
                }
                _ => out.extend(self.dollar(true)?),
            }
        }
    }

    /// The whole text read like the inside of double quotes.
    fn heredoc_word(&mut self) -> Parsed<Word> {
        Ok(Word { parts: self.double_quoted(false)? })
    }

    /// Where the quote opened just before `from` closes, stepping over `\x`.
    fn closing(&self, quote: u8, from: usize) -> Parsed<usize> {
        let bytes = self.s.as_bytes();
        let mut j = from;
        while j < bytes.len() && bytes[j] != quote {
            j += if bytes[j] == b'\\' { 2 } else { 1 };
        }
        if j >= bytes.len() { unterminated(&char::from(quote).to_string()) } else { Ok(j) }
    }

    fn dollar(&mut self, quoted: bool) -> Parsed<Vec<Part>> {
        let (s, i) = (self.s, self.i);
        if self.at("`") {
            let j = self.closing(b'`', i + 1)?;
            self.i = j + 1;
            let mut inner = String::new();
            let mut chars = s[i + 1..j].chars().peekable();
            while let Some(c) = chars.next() {
                match chars.peek() {
                    Some(&n) if c == '\\' && "`\\$".contains(n) => {
                        inner.push(n);
                        chars.next();
                    }
                    _ => inner.push(c),
                }
            }
            let body = self.nested(&inner)?.parse()?;
            return Ok(vec![Part::body(PartKind::Sub, body, quoted)]);
        }
        let next = self.after();
        if next == "'" && !quoted {
            let j = self.closing(b'\'', i + 2)?;
            self.i = j + 1;
            return Ok(vec![Part::lit(ansi_c(&s[i + 2..j]), true)]);
        }
        if next == "\"" && !quoted {
            self.i += 2;
            return self.double_quoted(true);
        }
        if self.at("$((") {
            if let Some(j) = self.arith_end(i + 1) {
                self.i = j;
                let inner = self.nested(&s[i + 3..j - 2])?.heredoc_word()?;
                return Ok(vec![Part { arg: Some(Box::new(inner)), ..Part::new(PartKind::Arith, "", quoted) }]);
            }
        }
        if next == "(" {
            self.i += 2;
            let body = self.seq(&[], Some(')'), false)?;
            self.i += 1;
            return Ok(vec![Part::body(PartKind::Sub, body, quoted)]);
        }
        if next == "{" {
            return Ok(vec![self.param(quoted)?]);
        }
        let len = name_len(&s[i + 1..]);
        if len > 0 {
            self.i += 1 + len;
            return Ok(vec![Part::var(&s[i + 1..=i + len], quoted, "")]);
        }
        if !next.is_empty() && "@*#?$!-0123456789_".contains(next) {
            self.i += 2;
            return Ok(vec![Part::var(next, quoted, "")]);
        }
        self.i += 1;
        Ok(vec![Part::lit("$", true)])
    }

    /// ${name}, ${name:-default}, ${name:0:1}, ${#name}, ${!name}, ${name[0]}...
    fn param(&mut self, quoted: bool) -> Parsed<Part> {
        let (s, bytes) = (self.s, self.s.as_bytes());
        let (mut j, mut level) = (self.i + 2, 1);
        while j < bytes.len() && level > 0 {
            match bytes[j] {
                b'\\' => j += 1,
                b'\'' if !quoted => match self.find("'", j + 1) {
                    Some(end) => j = end,
                    None => return unterminated("'"),
                },
                b'{' => level += 1,
                b'}' => level -= 1,
                _ => {}
            }
            j += 1;
        }
        if level > 0 {
            return unterminated("}");
        }
        let mut inner = &s[self.i + 2..j - 1];
        self.i = j;
        let mut prefix = "";
        if inner.len() > 1 && inner.starts_with(['#', '!']) {
            (prefix, inner) = inner.split_at(1);
        }
        let mut len = name_len(inner);
        if len == 0 {
            len = inner.find(|c: char| !c.is_numeric()).unwrap_or(inner.len());
        }
        if len == 0 && inner.starts_with(['@', '*', '#', '?', '$', '!', '-']) {
            len = 1;
        }
        if len == 0 {
            return Ok(Part::var("", quoted, "?unknown"));
        }
        let (name, mut rest) = inner.split_at(len);
        let mut index = "";
        if let Some(end) = rest.strip_prefix('[').and_then(|r| r.find(']')) {
            (index, rest) = rest.split_at(end + 2);
        }
        if !prefix.is_empty() {
            return Ok(Part::var(name, quoted, format!("{prefix}{rest}")));
        }
        if rest.is_empty() {
            return Ok(Part::var(name, quoted, index));
        }
        const OPS: [&str; 21] = [":-", ":=", ":?", ":+", "-", "=", "?", "+", "##", "#", "%%", "%", "//", "/", "^^", "^", ",,", ",", "@", ":", ""];
        let op = OPS.into_iter().find(|op| rest.starts_with(op)).unwrap_or("");
        if op.is_empty() {
            return Ok(Part::var(name, quoted, "?unknown"));
        }
        let mut sub = self.nested(&rest[op.len()..])?;
        let parts = if quoted { sub.double_quoted(false)? } else { sub.loose_word()? };
        Ok(Part { arg: Some(Box::new(Word { parts })), ..Part::var(name, quoted, op) })
    }

    /// Everything up to the end as one word; spaces and operators are plain text.
    fn loose_word(&mut self) -> Parsed<Vec<Part>> {
        let mut out = vec![];
        while !self.ended() {
            let start = self.i;
            out.extend(self.word()?.parts);
            if self.i == start || (!self.ended() && " \t\r\n;|&<>()".contains(self.peek())) {
                let c = self.rest().chars().next();
                out.push(Part::lit(c.map(String::from).unwrap_or_default(), false));
                self.step();
            }
        }
        Ok(out)
    }
}

/// Wildcards and braces back to the characters that were typed.
fn plain_mark(c: char) -> char {
    plain(&c.to_string()).chars().next().unwrap_or(c)
}

pub fn parse(text: &str, powershell: bool) -> Result<Seq, ParseError> {
    if powershell {
        let flat = flatten(text, 0).ok_or(ParseError::TooDeep)?;
        return Parser::new(&flat, true, 0).parse();
    }
    Parser::new(text, false, 0).parse()
}
