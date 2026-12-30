//! Deletes and shell commands inside Python snippets. Port of the first half of `shell/code.py`.
//!
//! The program is parsed (by ruff's parser) and followed, so `wipe = print` or a renamed import is read
//! properly. Nothing is executed.

use super::decode::{base32, base64_padded, lossy, unhex};
use super::interp::{Change, Env, Res, Shell};
use super::marks::{UQ, US};
use super::parser::is_word;
use super::paths::{basename, dirname, join};
use super::programs::{judge_delete, judge_move};
use crate::models::Severity::Medium;
use crate::re::{is_match, Captures};
use ruff_python_ast::{self as ast, ExceptHandler, Expr, InterpolatedStringElement, Number, Operator, Stmt, UnaryOp};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Text or lists longer than this are not worked out.
const MAX_VALUE: usize = 1_000_000;
const MODULES: [&str; 14] = ["os", "shutil", "subprocess", "pathlib", "tempfile", "base64", "builtins", "importlib", "pty", "sys", "codecs", "shlex",
                             "glob", "send2trash"];
const TREE: [&str; 3] = ["shutil.rmtree", "os.removedirs", "send2trash.send2trash"];
const FILE: [&str; 3] = ["os.remove", "os.unlink", "os.rmdir"];
const RUN: [&str; 12] = ["os.system", "os.popen", "subprocess.getoutput", "subprocess.getstatusoutput", "pty.spawn", "subprocess.run", "subprocess.call",
                         "subprocess.check_call", "subprocess.check_output", "subprocess.Popen", "asyncio.create_subprocess_shell", "commands.getoutput"];
const MOVE: [&str; 3] = ["shutil.move", "os.rename", "os.replace"];
const COPY: [&str; 4] = ["shutil.copy", "shutil.copyfile", "shutil.copy2", "shutil.copytree"];

#[derive(Clone)]
enum Value {
    /// Something named in a module, e.g. shutil.rmtree.
    Ref(Rc<str>),
    Path(Rc<str>),
    Str(Rc<str>),
    Bytes(Rc<[u8]>),
    Int(i64),
    Bool(bool),
    Float(f64),
    None,
    List(Rc<Vec<Value>>),
    Dict(Rc<Vec<(Value, Value)>>),
    /// An attribute of a value: a method, when it is called.
    Attr(Rc<(Value, String)>),
    /// A lambda, and the scope it was made in.
    Lambda(&'static ast::ExprLambda, Scope),
    /// functools.partial
    Partial(Rc<(Value, Vec<Value>)>),
    /// Something else that is known, such as `...`.
    Other,
    Unknown,
}

use Value::{Bytes, Int, List, Path, Ref, Str, Unknown};

type Scope = Rc<RefCell<HashMap<Rc<str>, Vec<Value>>>>;
type Named = Vec<(String, Vec<Value>)>;

impl Value {
    fn str(text: impl AsRef<str>) -> Value {
        Str(text.as_ref().into())
    }

    fn path(text: impl AsRef<str>) -> Value {
        Path(text.as_ref().into())
    }

    fn list(items: Vec<Value>) -> Value {
        List(Rc::new(items))
    }

    /// Python counts True and False as whole numbers.
    fn int(&self) -> Option<i64> {
        match self {
            Int(n) => Some(*n),
            Value::Bool(b) => Some(i64::from(*b)),
            _ => None,
        }
    }

    fn text(&self) -> String {
        match self {
            Str(s) | Path(s) => s.to_string(),
            Bytes(b) => lossy(b.to_vec()),
            Int(n) => n.to_string(),
            Value::Bool(b) => if *b { "True" } else { "False" }.into(),
            Value::Float(f) => format!("{f:?}"),
            _ => UQ.into(),
        }
    }

    fn is_key(&self, key: &Value) -> bool {
        match (self, key) {
            (Str(a), Str(b)) => a == b,
            _ => self.int().is_some() && self.int() == key.int(),
        }
    }
}

fn fork(scope: &Scope) -> Scope {
    Rc::new(RefCell::new(scope.borrow().clone()))
}

fn put(scope: &Scope, name: &str, values: Vec<Value>) {
    scope.borrow_mut().insert(name.into(), values);
}

fn bind(scope: &Scope, name: &str, mut values: Vec<Value>, maybe: bool) {
    values.truncate(4);
    if maybe {
        values.extend(scope.borrow().get(name).into_iter().flatten().cloned());
        values.truncate(6);
    }
    put(scope, name, values);
}

/// The hook's process ends after one check, so parsed snippets are kept for as long as it lives.
fn parse(text: &str) -> Option<&'static [Stmt]> {
    if text.contains('\0') {
        return None;
    }
    let module = ruff_python_parser::parse_module(text).ok()?.into_syntax();
    Some(&Box::leak(Box::new(module)).body)
}

/// What the program prints, as far as it is known; None if `text` is not valid Python.
pub fn check(sh: &mut Shell, text: &str, env: &Env, argv: &[String]) -> Res<Option<String>> {
    let body = if text.starts_with(char::is_whitespace) { parse(&format!("if 1:\n{text}")) } else { parse(text.trim_matches('\n')) };
    let Some(body) = body else { return Ok(None) };
    let argv = std::iter::once("-c".to_string()).chain(argv.iter().cloned()).collect();
    let mut run = Python { sh, env: env.clone(), argv, funcs: HashMap::new(), called: HashSet::new(), depth: 0, printed: String::new() };
    run.block(&[body], &Scope::default(), false)?;
    Ok(Some(run.printed))
}

struct Python<'a> {
    sh: &'a mut Shell,
    env: Env,
    argv: Vec<String>,
    funcs: HashMap<String, &'static ast::StmtFunctionDef>,
    called: HashSet<String>,
    depth: usize,
    printed: String,
}

impl Python<'_> {
    // -- statements ------------------------------------------------------------
    fn block(&mut self, parts: &[&'static [Stmt]], scope: &Scope, maybe: bool) -> Res<()> {
        for node in parts.iter().copied().flatten() {
            self.stmt(node, scope, maybe)?;
        }
        for node in parts.iter().copied().flatten() {
            if let Stmt::FunctionDef(f) = node {
                if self.called.insert(f.name.to_string()) {
                    self.enter(f, vec![], scope)?;
                }
            }
        }
        Ok(())
    }

    fn stmt(&mut self, node: &'static Stmt, scope: &Scope, maybe: bool) -> Res<()> {
        self.sh.tick(1)?;
        match node {
            Stmt::Import(s) => {
                for a in &s.names {
                    let full = a.name.as_str();
                    let top = full.split('.').next().unwrap_or(full);
                    match &a.asname {
                        Some(name) => bind(scope, name.as_str(), vec![Ref(full.into())], maybe),
                        None => bind(scope, top, vec![Ref(top.into())], maybe),
                    }
                }
            }
            Stmt::ImportFrom(s) => {
                let module = s.module.as_ref().map_or("None", |m| m.as_str());
                for a in &s.names {
                    if a.name.as_str() == "*" && MODULES.contains(&module) {
                        for full in TREE.iter().chain(&FILE).chain(&RUN).chain(&MOVE).chain(&COPY) {
                            if let Some(name) = full.strip_prefix(module).and_then(|r| r.strip_prefix('.')) {
                                put(scope, name, vec![Ref((*full).into())]);
                            }
                        }
                    } else {
                        let name = a.asname.as_ref().unwrap_or(&a.name);
                        bind(scope, name.as_str(), vec![Ref(format!("{module}.{}", a.name).into())], maybe);
                    }
                }
            }
            Stmt::FunctionDef(f) => {
                self.funcs.insert(f.name.to_string(), f);
                bind(scope, f.name.as_str(), vec![Ref(format!("def:{}", f.name).into())], maybe);
            }
            Stmt::ClassDef(s) => self.block(&[&s.body], &fork(scope), true)?,
            Stmt::Assign(s) => {
                let values = self.values(&s.value, scope)?;
                for t in &s.targets {
                    self.target(t, &values, &s.value, scope, maybe)?;
                }
            }
            Stmt::AnnAssign(s) => match (&s.value, &*s.target) {
                (Some(value), Expr::Name(name)) => {
                    let values = self.values(value, scope)?;
                    bind(scope, &name.id, values, maybe);
                }
                _ => {
                    self.values(&s.target, scope)?;
                    self.values(&s.annotation, scope)?;
                    if let Some(value) = &s.value {
                        self.values(value, scope)?;
                    }
                }
            },
            Stmt::AugAssign(s) => match &*s.target {
                Expr::Name(name) if matches!(s.op, Operator::Add | Operator::Div) => {
                    self.sh.tick(1)?;
                    let values = self.both(&s.target, s.op, &s.value, scope)?;
                    bind(scope, &name.id, values, maybe);
                }
                target => {
                    self.values(target, scope)?;
                    self.values(&s.value, scope)?;
                }
            },
            Stmt::For(s) => {
                let items = self.items(&s.iter, scope)?;
                let or_unknown = |v: Vec<Value>| if v.is_empty() { vec![Unknown] } else { v };
                match &*s.target {
                    Expr::Name(name) => bind(scope, &name.id, or_unknown(items), false),
                    Expr::Tuple(t) => {
                        for (k, t) in t.elts.iter().enumerate() {
                            if let Expr::Name(name) = t {
                                let at = |i: &Value| if let List(l) = i { l.get(k).cloned() } else { None };
                                bind(scope, &name.id, or_unknown(items.iter().filter_map(at).collect()), false);
                            }
                        }
                    }
                    _ => {}
                }
                self.block(&[&s.body, &s.orelse], scope, true)?;
            }
            Stmt::If(s) => {
                self.values(&s.test, scope)?;
                self.block(&[&s.body], scope, true)?;
                for clause in &s.elif_else_clauses {
                    if let Some(test) = &clause.test {
                        self.values(test, scope)?;
                    }
                    self.block(&[&clause.body], scope, true)?;
                }
            }
            Stmt::While(s) => {
                self.values(&s.test, scope)?;
                self.block(&[&s.body], scope, true)?;
                self.block(&[&s.orelse], scope, true)?;
            }
            Stmt::With(s) => {
                for item in &s.items {
                    let values = self.values(&item.context_expr, scope)?;
                    if let Some(Expr::Name(name)) = item.optional_vars.as_deref() {
                        bind(scope, &name.id, values, maybe);
                    }
                }
                self.block(&[&s.body], scope, maybe)?;
            }
            Stmt::Try(s) => {
                self.block(&[&s.body], scope, maybe)?;
                for ExceptHandler::ExceptHandler(h) in &s.handlers {
                    self.block(&[&h.body], scope, true)?;
                }
                self.block(&[&s.orelse, &s.finalbody], scope, maybe)?;
            }
            Stmt::Match(s) => {
                for case in &s.cases {
                    self.block(&[&case.body], scope, true)?;
                }
            }
            Stmt::Return(s) => self.each(s.value.as_deref(), scope)?,
            Stmt::Expr(s) => self.each([&*s.value], scope)?,
            Stmt::Raise(s) => self.each(s.exc.as_deref().into_iter().chain(s.cause.as_deref()), scope)?,
            Stmt::Assert(s) => self.each(std::iter::once(&*s.test).chain(s.msg.as_deref()), scope)?,
            Stmt::TypeAlias(s) => self.each([&*s.name, &*s.value], scope)?,
            _ => {}
        }
        Ok(())
    }

    fn each(&mut self, nodes: impl IntoIterator<Item = &'static Expr>, scope: &Scope) -> Res<()> {
        nodes.into_iter().try_for_each(|n| self.values(n, scope).map(|_| ()))
    }

    /// Everything a loop over `node` could hand out.
    fn items(&mut self, node: &'static Expr, scope: &Scope) -> Res<Vec<Value>> {
        let mut out = vec![];
        for v in self.values(node, scope)? {
            if let List(items) = v { out.extend(items.iter().cloned()) } else { out.push(Unknown) }
        }
        Ok(out)
    }

    fn target(&mut self, t: &'static Expr, values: &[Value], source: &'static Expr, scope: &Scope, maybe: bool) -> Res<()> {
        fn elts(e: &'static Expr) -> Option<&'static [Expr]> {
            match e {
                Expr::Tuple(t) => Some(&t.elts),
                Expr::List(l) => Some(&l.elts),
                _ => None,
            }
        }
        if let Expr::Name(name) = t {
            bind(scope, &name.id, values.to_vec(), maybe);
        } else if let Some(names) = elts(t) {
            let parts = elts(source).filter(|p| p.len() == names.len());
            for (k, name) in names.iter().enumerate() {
                if let Expr::Name(name) = name {
                    let values = match parts {
                        Some(parts) => self.values(&parts[k], scope)?,
                        None => vec![Unknown],
                    };
                    bind(scope, &name.id, values, maybe);
                }
            }
        } else if let Expr::Attribute(a) = t {
            for base in self.values(&a.value, scope)? {
                if let Ref(base) = base {
                    bind(scope, &format!("\0{base}.{}", a.attr), values.to_vec(), maybe); // os.unlink = print
                }
            }
        }
        Ok(())
    }

    fn enter(&mut self, node: &'static ast::StmtFunctionDef, given: Named, scope: &Scope) -> Res<Vec<Value>> {
        if self.depth > 6 {
            return Ok(vec![Unknown]);
        }
        self.depth += 1;
        let inner = fork(scope);
        let p = &node.parameters;
        for name in p.iter() {
            put(&inner, name.name(), vec![Unknown]);
        }
        for arg in p.posonlyargs.iter().chain(&p.args).rev() {
            if let Some(default) = &arg.default {
                let values = self.values(default, scope)?;
                put(&inner, arg.parameter.name.as_str(), values);
            }
        }
        for (name, values) in given {
            put(&inner, &name, values);
        }
        self.block(&[&node.body], &inner, false)?;
        let mut returns = vec![];
        find_returns(&node.body, 1, &mut returns);
        returns.sort_by_key(|r| r.0); // the outermost first, as Python walks the tree
        let mut out = vec![];
        for (_, value) in returns.into_iter().take(3) {
            out.extend(self.values(value, &inner)?);
        }
        self.depth -= 1;
        Ok(if out.is_empty() { vec![Value::None] } else { out })
    }

    // -- expressions -----------------------------------------------------------
    /// Every value the expression could have, as far as it can be told.
    fn values(&mut self, node: &'static Expr, scope: &Scope) -> Res<Vec<Value>> {
        self.sh.tick(1)?;
        let mut out = self.work_out(node, scope)?;
        if out.is_empty() {
            out.push(Unknown);
        }
        out.truncate(6);
        Ok(out)
    }

    fn value(&mut self, node: &'static Expr, scope: &Scope) -> Res<Value> {
        Ok(self.values(node, scope)?.swap_remove(0))
    }

    fn both(&mut self, left: &'static Expr, op: Operator, right: &'static Expr, scope: &Scope) -> Res<Vec<Value>> {
        let (left, right) = (self.values(left, scope)?, self.values(right, scope)?);
        Ok(left.iter().take(3).flat_map(|a| right.iter().take(3).map(move |b| binop(a, op, b))).collect())
    }

    fn work_out(&mut self, node: &'static Expr, scope: &Scope) -> Res<Vec<Value>> {
        const BUILTINS: [&str; 13] = ["exec", "eval", "compile", "open", "getattr", "vars", "str", "bytes", "chr", "print", "__import__", "map", "list"];
        Ok(match node {
            Expr::StringLiteral(s) => vec![Value::str(s.value.to_str())],
            Expr::BytesLiteral(b) => vec![Bytes(b.value.bytes().collect())],
            Expr::NumberLiteral(n) => vec![match &n.value {
                Number::Int(i) => i.as_i64().map_or(Value::Other, Int),
                Number::Float(f) => Value::Float(*f),
                Number::Complex { .. } => Value::Other,
            }],
            Expr::BooleanLiteral(b) => vec![Value::Bool(b.value)],
            Expr::NoneLiteral(_) => vec![Value::None],
            Expr::EllipsisLiteral(_) => vec![Value::Other],
            Expr::Name(n) => {
                let name = n.id.as_str();
                if let Some(values) = scope.borrow().get(name) {
                    return Ok(values.clone());
                }
                let builtin = BUILTINS.contains(&name) || name == "reversed";
                vec![if builtin { Ref(format!("builtins.{name}").into()) } else { Unknown }]
            }
            Expr::UnaryOp(u) if u.op == UnaryOp::USub => {
                self.values(&u.operand, scope)?.iter().map(|v| v.int().map_or(Unknown, |n| Int(n.wrapping_neg()))).collect()
            }
            Expr::FString(f) => {
                let mut text = String::new();
                for part in f.value.iter() {
                    match part {
                        ast::FStringPartRef::Literal(l) => text.push_str(&l.value),
                        ast::FStringPartRef::FString(f) => {
                            for e in &f.elements {
                                match e {
                                    InterpolatedStringElement::Literal(l) => text.push_str(&l.value),
                                    InterpolatedStringElement::Interpolation(i) => {
                                        let v = self.value(&i.expression, scope)?;
                                        text.push_str(&match v {
                                            Str(_) | Path(_) | Int(_) | Value::Bool(_) => v.text(),
                                            _ => UQ.into(),
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
                vec![Value::str(text)]
            }
            Expr::BinOp(b) => self.both(&b.left, b.op, &b.right, scope)?,
            Expr::If(i) => {
                self.values(&i.test, scope)?;
                let mut out = self.values(&i.body, scope)?;
                out.extend(self.values(&i.orelse, scope)?);
                out
            }
            Expr::BoolOp(b) => {
                let mut out = vec![];
                for x in &b.values {
                    out.extend(self.values(x, scope)?);
                }
                out
            }
            Expr::List(ast::ExprList { elts, .. }) | Expr::Tuple(ast::ExprTuple { elts, .. }) => vec![self.sequence(elts, scope)?],
            Expr::Set(s) => vec![self.sequence(&s.elts, scope)?],
            Expr::ListComp(c) => self.comprehension(&c.elt, &c.generators, scope)?,
            Expr::SetComp(c) => self.comprehension(&c.elt, &c.generators, scope)?,
            Expr::Generator(c) => self.comprehension(&c.elt, &c.generators, scope)?,
            Expr::Attribute(a) => {
                let mut out = vec![];
                for base in self.values(&a.value, scope)? {
                    match base {
                        Ref(base) => {
                            let name = format!("{base}.{}", a.attr);
                            match scope.borrow().get(format!("\0{name}").as_str()).filter(|v| !v.is_empty()) {
                                Some(values) => out.extend(values.iter().cloned()),
                                None => out.push(Ref(name.into())),
                            }
                        }
                        Path(p) if a.attr.as_str() == "parent" => out.push(Value::path(dirname(&p))),
                        base => out.push(Value::Attr(Rc::new((base, a.attr.to_string())))),
                    }
                }
                out
            }
            Expr::Subscript(s) => vec![self.subscript(s, scope)?],
            Expr::Call(c) => self.call(c, scope)?,
            Expr::Named(n) => {
                let values = self.values(&n.value, scope)?;
                if let Expr::Name(name) = &*n.target {
                    bind(scope, &name.id, values.clone(), false);
                }
                values
            }
            Expr::Lambda(l) => {
                let inner = fork(scope);
                for p in l.parameters.iter().flat_map(|p| &p.args) {
                    put(&inner, p.parameter.name.as_str(), vec![Unknown]);
                }
                self.values(&l.body, &inner)?;
                vec![Value::Lambda(l, scope.clone())]
            }
            Expr::Dict(d) => {
                let (mut keys, mut items) = (vec![], vec![]);
                for item in &d.items {
                    keys.push(match &item.key {
                        Some(k) => self.value(k, scope)?,
                        None => Unknown,
                    });
                }
                for (key, item) in keys.into_iter().zip(&d.items) {
                    let value = self.value(&item.value, scope)?;
                    if matches!(key, Str(_)) || key.int().is_some() {
                        items.push((key, value));
                    }
                }
                vec![Value::Dict(Rc::new(items))]
            }
            other => {
                let children: Vec<&'static Expr> = match other {
                    Expr::UnaryOp(e) => vec![&e.operand],
                    Expr::Await(e) => vec![&e.value],
                    Expr::Yield(e) => e.value.as_deref().into_iter().collect(),
                    Expr::YieldFrom(e) => vec![&e.value],
                    Expr::Starred(e) => vec![&e.value],
                    Expr::Compare(e) => e.operands.iter().collect(),
                    Expr::DictComp(e) => e.key.as_deref().into_iter().chain([&*e.value]).collect(),
                    Expr::Slice(e) => [&e.lower, &e.upper, &e.step].into_iter().filter_map(|p| p.as_deref()).collect(),
                    _ => vec![],
                };
                self.each(children, scope)?;
                vec![Unknown]
            }
        })
    }

    fn sequence(&mut self, elts: &'static [Expr], scope: &Scope) -> Res<Value> {
        let mut items = vec![];
        for e in elts {
            if let Expr::Starred(s) = e {
                match self.value(&s.value, scope)? {
                    List(more) => items.extend(more.iter().cloned()),
                    v => items.push(v),
                }
            } else {
                items.push(self.value(e, scope)?);
            }
        }
        Ok(Value::list(items))
    }

    fn comprehension(&mut self, elt: &'static Expr, generators: &'static [ast::Comprehension], scope: &Scope) -> Res<Vec<Value>> {
        let inner = fork(scope);
        if let [ast::Comprehension { target: Expr::Name(name), iter, .. }] = generators {
            let source = self.value(iter, scope)?;
            let source = if let List(items) = &source { &items[..items.len().min(300)] } else { &[Unknown] };
            let mut results = vec![];
            for item in source {
                put(&inner, &name.id, vec![item.clone()]);
                results.push(self.value(elt, &inner)?);
            }
            return Ok(vec![Value::list(results)]);
        }
        for g in generators {
            let mut items = self.items(&g.iter, &inner)?;
            items.truncate(6);
            if let Expr::Name(name) = &g.target {
                put(&inner, &name.id, items);
            }
        }
        Ok(vec![Value::list(self.values(elt, &inner)?)])
    }

    fn subscript(&mut self, node: &'static ast::ExprSubscript, scope: &Scope) -> Res<Value> {
        let base = self.value(&node.value, scope)?;
        if let Expr::Slice(s) = &*node.slice {
            let mut parts = [None; 3];
            let mut known = true;
            for (part, node) in parts.iter_mut().zip([&s.lower, &s.upper, &s.step]) {
                if let Some(node) = node {
                    let v = self.value(node, scope)?;
                    *part = v.int();
                    known &= part.is_some() || matches!(v, Value::None);
                }
            }
            if !known || parts[2] == Some(0) {
                return Ok(Unknown);
            }
            return Ok(match &base {
                Str(s) => Value::str(stride(&s.chars().collect::<Vec<_>>(), parts).iter().collect::<String>()),
                Bytes(b) => Bytes(stride(b, parts).into()),
                List(l) => Value::list(stride(l, parts)),
                _ => Unknown,
            });
        }
        let key = self.value(&node.slice, scope)?;
        let at = |len: usize| key.int().map(|k| if k < 0 { k + len as i64 } else { k }).and_then(|k| usize::try_from(k).ok()).filter(|k| *k < len);
        let found = match (&base, &key) {
            (Value::Dict(d), _) => Some(d.iter().rev().find(|(k, _)| k.is_key(&key)).map_or(Unknown, |(_, v)| v.clone())),
            (Ref(name), Str(key)) if name.ends_with(".__dict__") => Some(Ref(format!("{}.{key}", &name[..name.len() - 9]).into())),
            (Ref(name), _) if &**name == "os.environ" => Some(self.environ(&key)),
            (Ref(name), _) if &**name == "sys.argv" && key.int().is_some_and(|k| k >= 0) => at(self.argv.len()).map(|k| Value::str(&self.argv[k])),
            (Str(s), _) => at(s.chars().count()).and_then(|k| s.chars().nth(k)).map(|c| Value::str(c.to_string())),
            (Bytes(b), _) => at(b.len()).map(|k| Int(b[k].into())),
            (List(l), _) => at(l.len()).map(|k| l[k].clone()),
            _ => None,
        };
        Ok(match (found, &*node.value, key) {
            (Some(found), ..) => found,
            (None, Expr::Attribute(a), Str(key)) if a.attr.as_str() == "modules" => Ref(key),
            _ => Unknown,
        })
    }

    fn environ(&self, key: &Value) -> Value {
        let value = if let Str(key) = key { self.sh.value(key, &self.env) } else { None };
        Value::str(value.unwrap_or(UQ.into()))
    }

    // -- calls -----------------------------------------------------------------
    fn call(&mut self, node: &'static ast::ExprCall, scope: &Scope) -> Res<Vec<Value>> {
        let (mut args, mut kwargs) = (vec![], vec![]);
        for a in &node.arguments.args {
            args.push(self.values(if let Expr::Starred(s) = a { &s.value } else { a }, scope)?);
        }
        for k in &node.arguments.keywords {
            if let Some(name) = &k.arg {
                kwargs.push((name.to_string(), self.values(&k.value, scope)?));
            }
        }
        let mut out = vec![];
        for f in self.values(&node.func, scope)? {
            out.extend(self.invoke(&f, &args, &kwargs, scope)?);
        }
        Ok(out)
    }

    fn invoke(&mut self, f: &Value, args: &[Vec<Value>], kwargs: &Named, scope: &Scope) -> Res<Vec<Value>> {
        let unknown = vec![Unknown];
        let kwarg = |name: &str| kwargs.iter().find(|(k, _)| k == name).map(|(_, v)| v);
        let first = args.first().or(kwargs.first().map(|(_, v)| v)).unwrap_or(&unknown);
        let text = first[0].text();
        let own = matches!(f, Value::Lambda(..) | Value::Partial(_)) && self.depth < 6;
        match f {
            Value::Attr(at) => {
                let args: Vec<&Value> = args.iter().map(|a| &a[0]).collect();
                return Ok(vec![self.method(&at.0, &at.1, &args)?]);
            }
            Value::Lambda(l, made_in) if own => {
                self.depth += 1;
                let inner = fork(made_in);
                for (p, values) in l.parameters.iter().flat_map(|p| &p.args).zip(args) {
                    put(&inner, p.parameter.name.as_str(), values.clone());
                }
                let out = self.values(&l.body, &inner)?;
                self.depth -= 1;
                return Ok(out);
            }
            Value::Partial(p) if own => {
                self.depth += 1;
                let all: Vec<Vec<Value>> = p.1.iter().map(|a| vec![a.clone()]).chain(args.iter().cloned()).collect();
                let out = self.invoke(&p.0, &all, kwargs, scope)?;
                self.depth -= 1;
                return Ok(out);
            }
            _ => {}
        }
        if let Some(target @ (Ref(_) | Value::Lambda(..) | Value::Partial(_))) = kwarg("target").map(|t| &t[0]) {
            // Thread(target=..., args=...)
            let given = match kwarg("args").map(|a| &a[0]) {
                Some(List(l)) => l.iter().map(|a| vec![a.clone()]).collect(),
                _ => vec![],
            };
            self.invoke(target, &given, &vec![], scope)?;
        }
        let Ref(name) = f else { return Ok(unknown) };
        let name = name.replace("builtins.", "").replace("posix.", "os.").replace("nt.", "os.");
        let name = name.as_str();
        if let Some(function) = name.strip_prefix("def:") {
            let Some(node) = self.funcs.get(function).copied() else { return Ok(unknown) };
            self.called.insert(function.into());
            let names = node.parameters.posonlyargs.iter().chain(&node.parameters.args).map(|p| p.parameter.name.to_string());
            let given = names.zip(args.iter().cloned()).chain(kwargs.iter().cloned()).collect();
            return self.enter(node, given, scope);
        }
        let (tree, copies) = (TREE.contains(&name), COPY.contains(&name));
        let out = match name {
            _ if tree || FILE.contains(&name) => {
                self.delete(kwarg("path").unwrap_or(first), tree);
                Unknown
            }
            _ if RUN.contains(&name) => {
                self.run(kwarg("args").unwrap_or(first), kwarg("shell").is_some_and(|s| matches!(s[0], Value::Bool(true))))?;
                if let (Some(input), List(words)) = (kwarg("input"), &first[0]) {
                    if !words.is_empty() {
                        let words: Vec<String> = words.iter().map(Value::text).collect();
                        self.sh.run_child(&words, &self.env, &input[0].text())?;
                    }
                }
                Value::str(UQ.to_string())
            }
            _ if is_match(re!(r"^os\.(?:exec|spawn|posix_spawn)"), name) => {
                let flat: Vec<&Value> = args.iter().map(|a| &a[0]).filter(|a| matches!(a, Str(_) | List(_) | Path(_))).collect();
                let mut words: Vec<Value> = vec![];
                for f in flat.iter().skip(1) {
                    if let List(l) = f { words.extend(l.iter().cloned()) } else { words.push((*f).clone()) }
                }
                if let Some(program) = flat.first() {
                    if words.is_empty() {
                        words.push((*program).clone());
                    }
                    if matches!(program, Str(_)) {
                        words[0] = (*program).clone();
                    }
                }
                self.run(&[Value::list(words)], false)?;
                Unknown
            }
            _ if MOVE.contains(&name) && args.len() > 1 => {
                judge_move(self.sh, &self.env, &[args[0][0].text()], Some(&args[1][0].text()));
                Unknown
            }
            _ if copies && args.len() > 1 => {
                let (from, to) = (args[0][0].text(), args[1][0].text());
                self.sh.write(&to, &self.env, false);
                if name == "shutil.copytree" {
                    let change = Change::Copy { sources: vec![self.sh.paths.posix(&from)], dest: self.sh.paths.posix(&to) };
                    self.sh.note(&self.env, change);
                }
                Unknown
            }
            "open" | "io.open" => {
                let mode = args.get(1).or(kwarg("mode")).map_or(Value::str("r"), |m| m[0].clone());
                self.sh.cred_text.push(text.clone());
                if let Str(mode) = mode {
                    if mode.contains(['w', 'a', 'x', '+']) {
                        self.sh.write_from(&text, &self.env, false, !mode.contains('w'), &[]);
                    }
                }
                Unknown
            }
            "exec" | "eval" => {
                if let Some(body) = Some(&first[0]).filter(|v| matches!(v, Str(_) | Bytes(_)) && self.depth < 6).and_then(|_| parse(&text)) {
                    self.depth += 1;
                    self.block(&[body], scope, false)?;
                    let out = if let [Stmt::Expr(e)] = body { Some(self.values(&e.value, scope)?) } else { None };
                    self.depth -= 1;
                    if let Some(out) = out {
                        return Ok(out);
                    }
                }
                Unknown
            }
            "compile" | "list" | "sorted" | "reversed" | "tuple" => return Ok(first.clone()),
            "__import__" | "importlib.import_module" => {
                let top = |s: &str| if name == "__import__" { s.split('.').next().unwrap_or("").to_string() } else { s.to_string() };
                return Ok(first.iter().filter_map(|v| if let Str(s) = v { Some(Ref(top(s).into())) } else { None }).collect());
            }
            "getattr" if matches!(args.get(1).map(|a| &a[0]), Some(Str(_))) => {
                let attr = args[1][0].text();
                return Ok(first.iter().map(|b| match b {
                    Ref(b) => Ref(format!("{b}.{attr}").into()),
                    b => Value::Attr(Rc::new((b.clone(), attr.clone()))),
                }).collect());
            }
            "pathlib.Path" | "pathlib.PurePath" | "pathlib.PosixPath" | "Path" => {
                let joined = args.iter().map(|a| a[0].text()).collect::<Vec<_>>().join("/");
                Value::path(if joined.is_empty() { "." } else { &joined })
            }
            "pathlib.Path.home" | "Path.home" => Value::path(&self.sh.paths.home),
            "pathlib.Path.cwd" | "os.getcwd" => {
                let cwd = self.env.cwd().filter(|c| !c.is_empty()).map_or(UQ.into(), String::from);
                if name == "os.getcwd" { Value::str(cwd) } else { Value::path(cwd) }
            }
            "os.chdir" => {
                let new = if text.contains(UQ) { None } else { self.sh.paths.resolve(&text, self.env.cwd()) };
                self.env.cwds = vec![new];
                Unknown
            }
            "os.path.join" => {
                let parts = args.iter().map(|a| a[0].text());
                parts.reduce(|a, b| join(&a, &b)).map_or(Unknown, Value::str)
            }
            "os.path.expanduser" | "os.path.expandvars" => {
                let home = self.sh.paths.home.clone();
                let fill = |v: &Value| re!(r"^~(?=/|\n?\z)|\$HOME\b|\$\{HOME\}").replace_all(&v.text(), |_: &Captures<str>| home.clone()).into_owned();
                return Ok(first.iter().map(|v| Value::str(fill(v))).collect());
            }
            "os.path.abspath" | "os.path.realpath" | "os.fspath" | "str" | "os.fsdecode" => return Ok(first.iter().map(|v| Value::str(v.text())).collect()),
            "os.path.dirname" => return Ok(first.iter().map(|v| Value::str(dirname(&v.text()))).collect()),
            "os.path.basename" => return Ok(first.iter().map(|v| Value::str(basename(&v.text()))).collect()),
            "os.getenv" | "os.environ.get" => self.environ(&first[0]),
            "tempfile.gettempdir" => Value::str("/tmp"),
            "tempfile.mkdtemp" | "tempfile.TemporaryDirectory" | "tempfile.NamedTemporaryFile" | "tempfile.mkstemp" => Value::str(format!("/tmp/tmp{US}")),
            "base64.b64decode" | "base64.standard_b64decode" | "base64.urlsafe_b64decode" | "base64.b32decode" | "base64.b16decode"
            | "bytes.fromhex" | "binascii.unhexlify" => {
                let given = Some(&text).filter(|_| matches!(first[0], Str(_) | Bytes(_)));
                let decoded = given.and_then(|t| match name {
                    "base64.b32decode" => base32(t).filter(|_| t.len() % 8 == 0),
                    "base64.b16decode" => unhex(t).filter(|_| !t.contains(|c: char| c.is_ascii_lowercase())),
                    "base64.urlsafe_b64decode" => base64_padded(&t.replace('-', "+").replace('_', "/")),
                    "bytes.fromhex" | "binascii.unhexlify" => unhex(t),
                    _ => base64_padded(t),
                });
                decoded.map_or(Unknown, |b| Bytes(b.into()))
            }
            "bytes" => match &first[0] {
                List(l) => l.iter().map(|n| n.int().and_then(|n| u8::try_from(n).ok())).collect::<Option<Vec<u8>>>().map_or(Unknown, |b| Bytes(b.into())),
                _ => Unknown,
            },
            "chr" => {
                let one = |v: &Value| v.int().and_then(|n| u32::try_from(n).ok()).and_then(char::from_u32).map(|c| Value::str(c.to_string()));
                return Ok(first.iter().filter_map(one).collect());
            }
            "map" => match args.get(1).map(|a| &a[0]) {
                Some(List(items)) => {
                    let mut out = vec![];
                    for item in items.iter().take(200) {
                        out.extend(self.invoke(&first[0], &[vec![item.clone()]], &vec![], scope)?.into_iter().next());
                    }
                    Value::list(out)
                }
                _ => Unknown,
            },
            "codecs.decode" => match (&first[0], args.get(1).map(|a| a[0].text()).as_deref()) {
                (Str(s), Some("rot13" | "rot_13")) => Value::str(s.chars().map(rot13).collect::<String>()),
                _ => Unknown,
            },
            "shlex.split" if matches!(first[0], Str(_)) => Value::list(text.split_whitespace().map(Value::str).collect()),
            "glob.glob" | "glob.iglob" => {
                let base = if args.is_empty() { "." } else { &text };
                Value::list(vec![Value::str(format!("{}/{US}", dirname(base).trim_end_matches('/')))])
            }
            "os.listdir" | "os.scandir" => Value::list(vec![Value::str(US.to_string())]),
            "os.walk" => {
                let top = text.trim_end_matches('/');
                let top = if top.is_empty() { "/usr/lib" } else { top };
                let some = || Value::list(vec![Value::str(US.to_string())]);
                Value::list(vec![Value::list(vec![Value::str(format!("{top}/{US}")), some(), some()])])
            }
            "os.truncate" => {
                self.sh.write(&text, &self.env, false);
                Unknown
            }
            "vars" => match &first[0] {
                Ref(name) => Ref(format!("{name}.__dict__").into()),
                _ => Unknown,
            },
            "functools.partial" => Value::Partial(Rc::new((first[0].clone(), args.iter().skip(1).map(|a| a[0].clone()).collect()))),
            "print" | "sys.stdout.write" => {
                self.printed += &args.iter().map(|a| a[0].text()).collect::<Vec<_>>().join(" ");
                self.printed += if name == "print" { "\n" } else { "" };
                Value::None
            }
            _ => Unknown,
        };
        Ok(vec![out])
    }

    fn method(&mut self, base: &Value, name: &str, args: &[&Value]) -> Res<Value> {
        if let Path(path) = base {
            let bare = path.trim_end_matches('/');
            match name {
                "unlink" | "rmdir" => self.delete(std::slice::from_ref(base), false),
                "rename" | "replace" if !args.is_empty() => judge_move(self.sh, &self.env, &[path.to_string()], Some(&args[0].text())),
                "write_text" | "write_bytes" | "touch" => self.sh.write(path, &self.env, false),
                "read_text" | "read_bytes" | "open" => {
                    self.sh.cred_text.push(path.to_string());
                    if matches!(args.first(), Some(Str(mode)) if mode.contains('w')) {
                        self.sh.write(path, &self.env, false);
                    }
                }
                "glob" | "rglob" | "iterdir" => return Ok(Value::list(vec![Value::path(format!("{bare}/{US}"))])),
                "expanduser" | "resolve" | "absolute" | "as_posix" => {
                    let rest = path.strip_prefix('~').filter(|r| r.is_empty() || r.starts_with('/'));
                    return Ok(rest.map_or(base.clone(), |r| Value::path(format!("{}{r}", self.sh.paths.home))));
                }
                "joinpath" => return Ok(Value::path(args.iter().fold(bare.to_string(), |p, a| p + "/" + &a.text()))),
                _ => {}
            }
            return Ok(Unknown);
        }
        Ok(match (base, name, args) {
            (Bytes(_), "decode", _) => Value::str(base.text()),
            (Str(s), "join", [List(items), ..]) => {
                let texts: Vec<String> = items.iter().map(Value::text).collect();
                Value::str(texts.join(s))
            }
            (Str(s), "encode", _) => Bytes(s.as_bytes().into()),
            (Str(s), "format", _) => {
                let mut it = args.iter();
                Value::str(re!(r"\{\w*\}").replace_all(s, |_: &Captures<str>| it.next().map_or(UQ.into(), |v| v.text())))
            }
            (Str(s), ..) => string_method(s, name, args).unwrap_or(Unknown),
            _ => Unknown,
        })
    }

    fn delete(&mut self, values: &[Value], recursive: bool) {
        for v in values {
            if matches!(v, Str(_) | Path(_) | Bytes(_)) {
                judge_delete(self.sh, &self.env, &v.text(), recursive);
            } else if recursive && matches!(v, Unknown) {
                self.sh.guess(Medium, "Recursively deletes a path that is only known at run time");
            }
        }
    }

    fn run(&mut self, values: &[Value], shell: bool) -> Res<()> {
        for v in values {
            match v {
                List(words) => {
                    let words: Vec<String> = words.iter().map(Value::text).collect();
                    if words.is_empty() {
                        continue;
                    }
                    if shell { self.sh.text(&words[0], &self.env)? } else { self.sh.run_child(&words, &self.env, "")? };
                }
                Str(_) | Path(_) | Bytes(_) => {
                    self.sh.text(&v.text(), &self.env)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// Every `return x`, with how deep in the tree it sits.
fn find_returns(body: &'static [Stmt], depth: usize, out: &mut Vec<(usize, &'static Expr)>) {
    for node in body {
        let next = depth + 1;
        match node {
            Stmt::Return(r) => out.extend(r.value.as_deref().map(|v| (depth, v))),
            Stmt::FunctionDef(s) => find_returns(&s.body, next, out),
            Stmt::ClassDef(s) => find_returns(&s.body, next, out),
            Stmt::For(s) => [&s.body, &s.orelse].into_iter().for_each(|b| find_returns(b, next, out)),
            Stmt::While(s) => [&s.body, &s.orelse].into_iter().for_each(|b| find_returns(b, next, out)),
            Stmt::With(s) => find_returns(&s.body, next, out),
            Stmt::If(s) => {
                find_returns(&s.body, next, out);
                // `elif` is an `if` inside the `else` before it
                for (k, clause) in s.elif_else_clauses.iter().enumerate() {
                    find_returns(&clause.body, next + k + usize::from(clause.test.is_some()), out);
                }
            }
            Stmt::Try(s) => {
                find_returns(&s.body, next, out);
                s.handlers.iter().for_each(|ExceptHandler::ExceptHandler(h)| find_returns(&h.body, next + 1, out));
                [&s.orelse, &s.finalbody].into_iter().for_each(|b| find_returns(b, next, out));
            }
            Stmt::Match(s) => s.cases.iter().for_each(|c| find_returns(&c.body, next + 1, out)),
            _ => {}
        }
    }
}

fn binop(a: &Value, op: Operator, b: &Value) -> Value {
    match (op, a, b) {
        (Operator::Div, Path(a), _) => {
            let tail = if matches!(b, Str(_) | Path(_)) { b.text() } else { UQ.into() };
            Value::path(if tail.starts_with('/') { tail } else { format!("{}/{tail}", a.trim_end_matches('/')) })
        }
        (Operator::Add, List(a), List(b)) if a.len() + b.len() < MAX_VALUE => Value::list(a.iter().chain(b.iter()).cloned().collect()),
        (Operator::Add, Bytes(a), Bytes(b)) if a.len() + b.len() < MAX_VALUE => Bytes([&**a, &**b].concat().into()),
        (Operator::Add, Str(_), _) | (Operator::Add, _, Str(_)) => {
            let half = |v: &Value| if let Str(s) = v { s.to_string() } else { UQ.into() };
            let (a, b) = (half(a), half(b));
            if a.len() + b.len() < MAX_VALUE { Value::str(a + &b) } else { Unknown }
        }
        (Operator::Mod, Str(a), _) => {
            let items = if let List(items) = b { items.to_vec() } else { vec![b.clone()] };
            let mut it = items.iter();
            Value::str(re!(r"%[sdr]").replace_all(a, |_: &Captures<str>| it.next().map_or(UQ.into(), Value::text)))
        }
        (Operator::Mult, Str(a), _) => match b.int() {
            Some(n @ 0..200) if a.len() * (n as usize) < MAX_VALUE => Value::str(a.repeat(n as usize)),
            _ => Unknown,
        },
        _ => Unknown,
    }
}

/// `items[from:to:step]`
fn stride<T: Clone>(items: &[T], [from, to, step]: [Option<i64>; 3]) -> Vec<T> {
    let (len, step) = (items.len() as i64, step.unwrap_or(1));
    let (low, high) = if step > 0 { (0, len) } else { (-1, len - 1) };
    let clamp = |at: i64| (if at < 0 { at.saturating_add(len) } else { at }).clamp(low, high);
    let mut at = from.map_or(if step > 0 { low } else { high }, clamp);
    let end = to.map_or(if step > 0 { high } else { low }, clamp);
    let mut out = vec![];
    while if step > 0 { at < end } else { at > end } {
        out.push(items[at as usize].clone());
        at = at.saturating_add(step);
    }
    out
}

fn rot13(c: char) -> char {
    match c {
        'a'..='m' | 'A'..='M' => (c as u8 + 13) as char,
        'n'..='z' | 'N'..='Z' => (c as u8 - 13) as char,
        _ => c,
    }
}

/// The methods of text that a snippet may use to hide a path. None: it can't be told.
fn string_method(s: &str, name: &str, args: &[&Value]) -> Option<Value> {
    let strs: Vec<&str> = args.iter().map_while(|a| if let Str(a) = a { Some(&**a) } else { None }).collect();
    let limit = args.get(strs.len()).map(|a| a.int());
    if args.len() > strs.len() + usize::from(limit.flatten().is_some()) {
        return None;
    }
    let limit = limit.flatten().and_then(|n| usize::try_from(n).ok());
    Some(match (name, strs.as_slice()) {
        ("replace", [from, to]) if s.len() * to.len().max(1) < MAX_VALUE * 100 => Value::str(limit.map_or_else(|| s.replace(from, to), |n| s.replacen(from, to, n))),
        ("strip", []) => Value::str(s.trim()),
        ("lstrip", []) => Value::str(s.trim_start()),
        ("rstrip", []) => Value::str(s.trim_end()),
        ("strip", [set]) => Value::str(s.trim_matches(|c| set.contains(c))),
        ("lstrip", [set]) => Value::str(s.trim_start_matches(|c| set.contains(c))),
        ("rstrip", [set]) => Value::str(s.trim_end_matches(|c| set.contains(c))),
        ("lower", []) => Value::str(s.to_lowercase()),
        ("upper", []) => Value::str(s.to_uppercase()),
        ("removeprefix", [p]) => Value::str(s.strip_prefix(p).unwrap_or(s)),
        ("removesuffix", [p]) => Value::str(s.strip_suffix(p).unwrap_or(s)),
        ("split", []) => Value::list(s.split_whitespace().map(Value::str).collect()),
        ("split", [by]) if !by.is_empty() => Value::list(match limit {
            Some(n) => s.splitn(n.saturating_add(1), by).map(Value::str).collect(),
            None => s.split(by).map(Value::str).collect(),
        }),
        ("swapcase", []) => Value::str(s.chars().flat_map(|c| if c.is_uppercase() { c.to_lowercase().collect::<Vec<_>>() } else { c.to_uppercase().collect() }).collect::<String>()),
        ("title", []) => {
            let (mut out, mut inside) = (String::new(), false);
            for c in s.chars() {
                if inside { out.extend(c.to_lowercase()) } else { out.extend(c.to_uppercase()) }
                inside = is_word(c) && c.is_alphabetic();
            }
            Value::str(out)
        }
        _ => return None,
    })
}
