"""Code the agent wrote this session, checked as strictly as a typed command when something runs it.

A script that was already in the project is judged leniently (see `Shell.script`), so that a project's
own cleanup scripts don't ask at every run. That reason does not apply to a file the agent wrote or
edited. This module keeps track of those files and follows the runners that reach them without naming
them: make and just targets, npm scripts, test runners and imports. Nothing is run.

What can't be read is listed in `Shell.unread` and never guessed at.
"""

from __future__ import annotations

import ast
import json
import os
import posixpath
import sys
import time
import warnings
from dataclasses import replace
from typing import TYPE_CHECKING, Callable

from .. import lazyre as re
from .. import watchdog
from .marks import plain, unknown
from .paths import real

if TYPE_CHECKING:
    from .interp import Env, Shell

MAX_CHARS = 800_000         # of file content checked for one command
MAX_SCANNED = 200           # files opened to find out what a test run imports
MAX_ENTRIES = 3_000         # directory entries looked at to find test files
WALK_SECONDS = 1.0

_PY, _JS = (".py",), (".js", ".mjs", ".cjs", ".ts", ".mts", ".cts", ".jsx", ".tsx")
KINDS = {**{e: "python" for e in _PY}, **{e: "node" for e in _JS}, ".rb": "ruby", ".pl": "perl", ".php": "php"}
_SKIP_DIRS = {".git", "node_modules", ".venv", "venv", "__pycache__", "dist", "build", "target", ".tox", "vendor"}
_PY_TEST = re.compile(r"^(?:test_.*|.*_test|conftest)\.py$")
_JS_TEST = re.compile(r"(?:\.(?:test|spec)\.[cm]?[jt]sx?$)|(?:(?:^|/)(?:tests?|__tests__)/[^/]+\.[cm]?[jt]sx?$)")
_JS_IMPORT = re.compile(r"""(?:\brequire\s*\(|\bimport\s*\(|\bfrom\s|\bimport\s)\s*['"](\.{1,2}(?:/[^'"\n]*)?)['"]""")


def key(path: str) -> str:
    """One spelling per file, whatever links or letter case name it."""
    try:
        path = os.path.realpath(real(path))
    except (OSError, ValueError):
        pass
    # A Mac's disk ignores letter case too: `make` finds "Makefile" when it asks for "makefile".
    return path.lower() if sys.platform == "darwin" else os.path.normcase(path)


def has_any(sh: "Shell") -> bool:
    return bool(sh.authored)


def is_authored(sh: "Shell", path: str) -> bool:
    return bool(sh.authored) and key(path) in sh.authored


def wrote(sh: "Shell", target: str, env: "Env", sources: tuple[str, ...] | list[str] = ()) -> None:
    """This command makes or changes `target`."""
    if env.remote or unknown(target) or plain(target).startswith("/dev/") or plain(target) in ("NUL", "$null"):
        return
    # A copy of a file the agent never touched is still somebody else's text.
    if sources and not any(not unknown(s) and (p := sh.where(s, env)) and is_authored(sh, p) for s in sources):
        return
    for cwd in env.cwds:
        full = sh.paths.resolve(plain(target), cwd)
        if not full or len(sh.made) >= 100:
            continue
        names = [full]
        if sources and os.path.isdir(real(full)):
            names = [posixpath.join(full, posixpath.basename(plain(s))) for s in sources]
        for name in names:
            sh.authored.add(key(name))
            sh.made.append(real(name))


def cannot_read(sh: "Shell", path: str, why: str) -> None:
    note = f"{posixpath.basename(path.rstrip('/')) or path} ({why})"
    if note not in sh.unread and len(sh.unread) < 20:
        sh.unread.append(note)


def strictly(sh: "Shell", path: str, chars: int, run: Callable[[], str]) -> str:
    """Run the check of one authored file: every finding counts, and a file too big for it is recorded."""
    if sh.chars + chars > MAX_CHARS or watchdog.too_long("x" * chars):
        cannot_read(sh, path, "too long to check")
        return ""
    sh.chars += chars
    hits, over, changes = len(sh.hits), len(sh.over), len(sh.changes)
    steps, sh.steps = sh.steps, 0               # its own budget, so a long file can't use up the command's
    uncalled, sh.uncalled = sh.uncalled, {}
    outer, sh.from_disk = sh.from_disk, False
    from .interp import TooComplex
    try:
        out = run()
        sh.finish()                             # functions it defines and never calls
    except (TooComplex, RecursionError):
        cannot_read(sh, path, "too tangled to follow")
        out = ""
    finally:
        sh.steps, sh.uncalled, sh.from_disk = steps, uncalled, outer
        sh.hits[hits:] = [replace(h, own=True, checked=True) for h in sh.hits[hits:]]
        sh.own_over.extend(sh.over[over:])
        sh.own_changes.extend(sh.changes[changes:])
    return out


def only_authored(sh: "Shell", run: Callable[[], None]) -> None:
    """Go through text the agent did not write, and keep only what is found in files that it did."""
    hits, over, changes = len(sh.hits), len(sh.over), len(sh.changes)
    own_over, own_changes = len(sh.own_over), len(sh.own_changes)
    try:
        run()
    finally:
        sh.hits[hits:] = [h for h in sh.hits[hits:] if h.own]
        sh.over[over:] = sh.own_over[own_over:]
        sh.changes[changes:] = sh.own_changes[own_changes:]


def _once(sh: "Shell", *what: str) -> bool:
    if what in sh.followed:
        return False
    sh.followed.add(what)
    return True


def _read(sh: "Shell", path: str, env: "Env") -> str | None:
    loaded = sh.load(path, env)
    return loaded[0] if loaded else None


# -- what runs a file without naming it -----------------------------------------
def follow(sh: "Shell", name: str, args: list[str], env: "Env") -> None:
    """Called for every program. Does nothing until the agent has written a file."""
    if env.remote or not env.cwds or not env.cwds[0] or not has_any(sh):
        return
    words = [plain(a) for a in args]
    if name in ("make", "gmake", "just"):
        _make(sh, name, args, env)
    elif name in ("bun", "deno") and words[:1] == ["test"]:
        _tests(sh, "node", words[1:], env)
    elif name in ("npm", "yarn", "pnpm", "bun"):
        _npm(sh, name, words, env)
    elif name in ("pytest", "py.test", "nose2"):
        _tests(sh, "python", words, env)
    elif name in ("jest", "vitest", "mocha", "ava"):
        _tests(sh, "node", words, env)
    elif name in ("node", "nodejs") and "--test" in words:
        _tests(sh, "node", words, env)
    elif name in ("go", "cargo") and words[:1] == ["test"]:
        ext = ".go" if name == "go" else ".rs"
        for path in sorted(sh.authored):
            if path.endswith(ext):
                cannot_read(sh, path, f"RogueStop does not read {ext} files")
    elif name in ("npx", "bunx") or (name in ("uv", "poetry", "pipenv", "pdm", "rye", "hatch") and words[:1] == ["run"]):
        rest = args[1:] if words[:1] == ["run"] else args
        while rest and plain(rest[0]).startswith("-"):
            rest = rest[1:]
        if rest:
            sh.run(rest, env.fork(), "")


def module(sh: "Shell", mod: str, args: list[str], env: "Env") -> None:
    """`python -m mod`."""
    if env.remote or not env.cwds or not env.cwds[0] or not has_any(sh):
        return
    if mod in ("pytest", "unittest", "nose2"):
        _tests(sh, "python", [plain(a) for a in args], env)
    elif path := _find_module(sh, mod, env.cwds[0], env):
        if is_authored(sh, path):
            sh.script(path, args, env, "", "python")
        elif (text := _read(sh, path, env)) is not None:
            only_authored(sh, lambda: imports(sh, path, text, "python", env))


# -- make and just ----------------------------------------------------------------
_RULE = re.compile(r"^([^\s#:=][^:=#]*?)\s*::?(?![=])\s*([^;#]*)(?:;(.*))?$")
_ASSIGN = re.compile(r"^\s*(?:export\s+|override\s+)?([A-Za-z_]\w*)\s*(?::=|::=|\?=|\+=|=)\s*(.*)$")
_REF = re.compile(r"\$(?:\(([A-Za-z_]\w*)\)|\{([A-Za-z_]\w*)\})")


def _rules(text: str) -> tuple[dict[str, tuple[list[str], list[str]]], dict[str, str], str]:
    """target -> (prerequisites, recipe lines), the plain variables, and the first target."""
    rules: dict[str, tuple[list[str], list[str]]] = {}
    variables: dict[str, str] = {}
    current: list[str] = []
    first = ""
    for line in text.replace("\\\n\t", " ").replace("\\\n", " ").split("\n")[:5_000]:
        if line[:1] in ("\t", " ") and current and line.strip():
            for t in current:
                rules[t][1].append(line.strip().lstrip("@+-"))
            continue
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        if m := _ASSIGN.match(line):
            variables[m.group(1)] = m.group(2).strip()
            current = []
        elif m := _RULE.match(line):
            current = m.group(1).split()
            for t in current:
                deps, recipe = rules.setdefault(t, ([], []))
                deps.extend(m.group(2).split())
                if m.group(3):
                    recipe.append(m.group(3).strip())
                if not first and not t.startswith(".") and "%" not in t:
                    first = t
        else:
            current = []
    return rules, variables, first


def _expand(line: str, variables: dict[str, str], target: str, deps: list[str]) -> str:
    line = line.replace("$$", "\0")
    line = line.replace("$@", target).replace("$<", deps[0] if deps else "").replace("$^", " ".join(deps))
    line = re.sub(r"\{\{\s*([A-Za-z_]\w*)\s*\}\}", lambda m: variables.get(m.group(1), "$" + m.group(1)), line)     # just
    for _ in range(4):
        line = _REF.sub(lambda m: variables.get(m.group(1) or m.group(2), "${" + (m.group(1) or m.group(2)) + "}"), line)
    line = re.sub(r"\$\(shell\s+", "$(", line)
    return line.replace("\0", "$")[:20_000]


def _make(sh: "Shell", name: str, args: list[str], env: "Env") -> None:
    folder, file, targets, given = env.cwds[0], "", [], {}
    it = iter(args)
    for a in it:
        word = plain(a)
        if word in ("-C", "--directory", "--working-directory", "-d") and (name != "make" or word != "-d"):
            folder = sh.paths.resolve(plain(next(it, ".")), folder) or folder
        elif word.startswith(("--directory=", "--working-directory=")):
            folder = sh.paths.resolve(word.split("=", 1)[1], folder) or folder
        elif word in ("-f", "--file", "--makefile", "--justfile"):
            file = plain(next(it, ""))
        elif word in ("-n", "--dry-run", "--just-print", "--list", "-l"):
            return
        elif m := re.match(r"([A-Za-z_]\w*)=(.*)", word, re.S):
            given[m.group(1)] = m.group(2)
        elif not word.startswith("-") and not word.isdigit():
            targets.append(word)
    names = [file] if file else (["justfile", "Justfile", ".justfile"] if name == "just" else ["GNUmakefile", "makefile", "Makefile"])
    child = env.fork(cwds=[folder])
    path = next((p for n in names if (p := sh.paths.resolve(n, folder)) and (p in sh.files or os.path.isfile(real(p)))), None)
    if not path:
        return
    text = _read(sh, path, child)
    if text is None:
        if is_authored(sh, path):
            cannot_read(sh, path, "could not be read")
        return
    rules, variables, first = _rules(text)
    variables.update(given)
    order: list[str] = []

    def visit(target: str, depth: int = 0) -> None:
        if target in rules and target not in order and depth < 20 and len(order) < 60:
            for dep in _expand(" ".join(rules[target][0]), variables, target, []).split():
                visit(dep, depth + 1)
            order.append(target)

    for target in targets or [first]:
        visit(target)
    order = [t for t in order if _once(sh, "make", path, t)]

    def recipes() -> str:
        for target in order:
            deps, lines = rules[target]
            for line in lines:
                if not line.startswith("#"):
                    sh.text(_expand(line, variables, target, deps), child.fork(), lenient=True)
        return ""

    if is_authored(sh, path):
        strictly(sh, path, len(text), recipes)
    else:
        only_authored(sh, recipes)


# -- npm scripts ------------------------------------------------------------------
def _npm(sh: "Shell", name: str, words: list[str], env: "Env") -> None:
    folder, rest = env.cwds[0], []
    it = iter(words)
    for word in it:
        if word in ("--prefix", "--cwd", "--dir", "-C"):
            folder = sh.paths.resolve(next(it, "."), folder) or folder
        elif word.startswith(("--prefix=", "--cwd=", "--dir=")):
            folder = sh.paths.resolve(word.split("=", 1)[1], folder) or folder
        elif word == "--":
            break
        elif not word.startswith("-"):
            rest.append(word)
    sub = rest[0] if rest else ("install" if name == "yarn" else "")
    wanted: list[str] = []
    if sub in ("run", "run-script", "rum", "urn"):
        wanted = rest[1:2]
    elif sub in ("test", "t", "tst"):
        wanted = ["test"]
    elif sub in ("start", "stop", "restart"):
        wanted = [sub]
    elif sub in ("install", "i", "ci", "add"):
        wanted = ["preinstall", "install", "postinstall", "prepare"]
    elif name != "npm" and sub:
        wanted = [sub]
    if not wanted:
        return
    path = None
    here = folder
    for _ in range(6):
        p = posixpath.join(here, "package.json")
        if p in sh.files or os.path.isfile(real(p)):
            path = p
            break
        if here == sh.paths.workspace or posixpath.dirname(here) == here:
            break
        here = posixpath.dirname(here)
    if not path:
        return
    text = _read(sh, path, env)
    try:
        scripts = json.loads(text or "")["scripts"]
        lines = [(n, scripts[n]) for w in wanted for n in ("pre" + w, w, "post" + w) if isinstance(scripts.get(n), str)]
    except (ValueError, KeyError, TypeError, AttributeError, RecursionError):
        if is_authored(sh, path):
            cannot_read(sh, path, "no scripts could be read from it")
        return
    lines = [(n, line) for n, line in lines if _once(sh, "npm", path, n)]
    child = env.fork(cwds=[posixpath.dirname(path)])

    def run() -> str:
        for _, line in lines:
            sh.text(line, child.fork(), lenient=True)
        return ""

    if is_authored(sh, path):
        strictly(sh, path, sum(len(line) for _, line in lines), run)
    else:
        only_authored(sh, run)


# -- imports and tests -------------------------------------------------------------
def _exists(sh: "Shell", path: str) -> bool:
    return path in sh.files or os.path.isfile(real(path))


def _find_module(sh: "Shell", mod: str, folder: str, env: "Env", near: str = "") -> str | None:
    tail = mod.replace(".", "/")
    roots = [r for r in (near, folder, posixpath.join(folder, "src"), sh.paths.workspace, posixpath.join(sh.paths.workspace, "src")) if r]
    for root in dict.fromkeys(roots):
        for candidate in (f"{tail}.py", f"{tail}/__init__.py", f"{tail}/__main__.py"):
            path = posixpath.normpath(posixpath.join(root, candidate))
            if _exists(sh, path):
                return path
    return None


def _imported(sh: "Shell", path: str, text: str, kind: str, env: "Env") -> list[str]:
    """The files of this project that `text` imports."""
    folder, out = posixpath.dirname(path), []
    if kind == "node":
        for spec in _JS_IMPORT.findall(text)[:100]:
            base = posixpath.normpath(posixpath.join(folder, spec))
            stems = [base] + [base + e for e in _JS] + [base + "/index" + e for e in _JS]
            if base.endswith((".js", ".mjs", ".cjs")):
                stems += [base.rsplit(".", 1)[0] + e for e in (".ts", ".tsx", ".mts", ".cts")]
            out += [s for s in stems if _exists(sh, s)][:1]
        return out
    try:
        with warnings.catch_warnings():
            warnings.simplefilter("ignore")
            tree = ast.parse(text)
    except (SyntaxError, ValueError, MemoryError, RecursionError):
        return []
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            names, near = [a.name for a in node.names], folder
        elif isinstance(node, ast.ImportFrom):
            near = folder
            for _ in range(node.level - 1):
                near = posixpath.dirname(near)
            base = node.module or ""
            names = ([base] if base else []) + [f"{base}.{a.name}".lstrip(".") for a in node.names]
        else:
            continue
        for name in names[:50]:
            if found := _find_module(sh, name, env.cwds[0], env, near):
                out.append(found)
    return out[:100]


def imports(sh: "Shell", path: str, text: str, kind: str, env: "Env") -> None:
    """Check the authored files that `path` imports, directly or through other files of the project."""
    if not has_any(sh) or kind not in ("python", "node"):
        return
    _reach(sh, [(path, text)], kind, env)


def _reach(sh: "Shell", start: list[tuple[str, str]], kind: str, env: "Env") -> None:
    queue, scanned, began = list(start), 0, time.monotonic()
    while queue:
        path, text = queue.pop(0)
        for found in _imported(sh, path, text, kind, env):
            if not _once(sh, "import", found):
                continue
            scanned += 1
            if scanned > MAX_SCANNED or time.monotonic() - began > WALK_SECONDS:
                cannot_read(sh, found, "too many imports to follow")
                return
            body = _read(sh, found, env)
            if body is None:
                if is_authored(sh, found):
                    cannot_read(sh, found, "could not be read")
                continue
            if is_authored(sh, found):
                sh.script(found, [], env, "", kind)         # it follows its own imports
            else:
                queue.append((found, body))


def _test_files(sh: "Shell", kind: str, roots: list[str]) -> list[str]:
    """The files a test run would collect under `roots`."""
    pattern = _PY_TEST if kind == "python" else _JS_TEST
    found, seen, began = [], 0, time.monotonic()
    for root in roots:
        if os.path.isfile(real(root)):
            found.append(root)
            continue
        top = real(root)
        for folder, dirs, files in os.walk(top):
            dirs[:] = sorted(d for d in dirs if d not in _SKIP_DIRS and not d.startswith("."))
            seen += len(files) + len(dirs)
            rel = os.path.relpath(folder, top).replace("\\", "/")
            here = root if rel == "." else posixpath.join(root, rel)
            for f in sorted(files):
                path = posixpath.join(here, f)
                if pattern.search(f if kind == "python" else path):
                    found.append(path)
            if seen > MAX_ENTRIES or len(found) > MAX_SCANNED or time.monotonic() - began > WALK_SECONDS:
                cannot_read(sh, root, "too many files to find every test")
                return found[:MAX_SCANNED]
    return found


def _tests(sh: "Shell", kind: str, words: list[str], env: "Env") -> None:
    cwd = env.cwds[0]
    if any(w in ("--collect-only", "--co", "--version", "--help", "-h", "--listTests") for w in words):
        # pytest still imports the files to collect them.
        if "--co" not in words and "--collect-only" not in words:
            return
    named = []
    for w in words:
        if not w.startswith("-") and (p := sh.paths.resolve(w.split("::")[0], cwd)) and (os.path.exists(real(p)) or p in sh.files):
            named.append(p)
    roots = named or [cwd]
    if sh.paths.is_home(cwd) and not named:
        return
    pattern = _PY_TEST if kind == "python" else _JS_TEST
    files = _test_files(sh, kind, roots)
    # Files written earlier in this same command are not on disk yet.
    files += [p for p in sh.files if p.endswith(_PY if kind == "python" else _JS)
              and pattern.search(posixpath.basename(p) if kind == "python" else p)
              and any(p == r or p.startswith(r.rstrip("/") + "/") for r in roots) and p not in files]
    if kind == "python":        # pytest also loads the conftest.py of every folder above a test
        for root in roots:
            here = root if os.path.isdir(real(root)) else posixpath.dirname(root)
            while here == sh.paths.workspace or here.startswith(sh.paths.workspace.rstrip("/") + "/"):
                conf = posixpath.join(here, "conftest.py")
                if _exists(sh, conf) and conf not in files:
                    files.append(conf)
                here = posixpath.dirname(here)
    start = []
    for path in files:
        if not _once(sh, "import", path):
            continue
        text = _read(sh, path, env)
        if text is None:
            if is_authored(sh, path):
                cannot_read(sh, path, "could not be read")
        elif is_authored(sh, path):
            sh.script(path, [], env, "", kind)
        else:
            start.append((path, text))
    _reach(sh, start, kind, env)
