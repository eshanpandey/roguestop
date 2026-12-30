//! Port of `shell/parser.py`. The tree below is the contract between the parser (W1) and the
//! interpreter (W2); the parser itself is not ported yet. `TooDeep` stands for Python's RecursionError.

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
    pub op: String,
    pub target: Option<Word>,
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
    pub kind: CompoundKind,
    pub blocks: Vec<Seq>,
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
    pub items: Vec<(Pipeline, String)>,
}
