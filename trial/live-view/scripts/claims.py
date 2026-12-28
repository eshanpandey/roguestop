"""The end-of-task check: what Claude said it did, against what its transcript shows it did.

    python claims.py TRANSCRIPT.jsonl          the check for the last request, as JSON
    python claims.py TRANSCRIPT.jsonl --all    one line of JSON for every request

It checks three kinds of claim in Claude's final message: it read or checked files, tests pass, it changed a file.
A tick means the transcript shows it. A cross means nothing in the transcript shows it, and nothing was found that
could have done it out of sight. Otherwise it says it can't tell. It reads files only; no model and no network."""
import datetime
import glob, json, ntpath, os, re, sys

import cmdparse

OK, NO, UNKNOWN = "ok", "no", "unknown"
MARK = {OK: "\u2714", NO: "\u2716", UNKNOWN: "?"}
# Off: in the scoring of 28 Dec every cross on a real turn was wrong. A would-be cross reads "can't tell".
SHOW_CROSSES = False
UNSURE_NOTE = "I can't confirm this from what I saw."
COMMANDS = ("Bash", "PowerShell")
EDITORS = ("Write", "Edit", "MultiEdit", "NotebookEdit")
HELPERS = ("Agent", "Task", "Workflow")
READERS = set(cmdparse.READERS) | {"cat", "head", "tail", "sed", "awk", "less", "more", "grep", "egrep", "rg", "nl", "wc",
                          "type", "get-content", "gc", "select-string", "sls", "diff", "bat", "jq", "tac"}
LIMIT = 40 * 1024 * 1024        # of one transcript file

# ---------------------------------------------------------------- the transcript


def _entries(path):
    try:
        with open(path, "rb") as f:
            size = os.path.getsize(path)
            cut = size > LIMIT
            if cut:
                f.seek(size - LIMIT)
                f.readline()
            data = f.read()
    except OSError:
        return [], False
    out = []
    for line in data.decode("utf-8", errors="replace").splitlines():
        try:
            v = json.loads(line)
        except ValueError:
            continue
        if isinstance(v, dict):
            out.append(v)
    return out, cut


def _text(content):
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "\n".join(c.get("text", "") for c in content if isinstance(c, dict) and c.get("type") == "text")
    return ""


def filler(m):
    """A reply Claude Code wrote itself, such as "No response requested." after a session is resumed."""
    message = m.get("message")
    return isinstance(message, dict) and (message.get("model") == "<synthetic>"
                                          or _text(message.get("content")).strip() == "No response requested.")


def _when(stamp):
    try:
        return datetime.datetime.fromisoformat(str(stamp).replace("Z", "+00:00")).timestamp()
    except ValueError:
        return float("inf")     # unknown: count nothing as part of this request


def load(path):
    """(events in order, whether earlier work may be missing). An event is {kind: ask|tool|say, ...}."""
    main, partial = _entries(path)
    everything = [(m, False) for m in main]
    for p in sorted(glob.glob(os.path.join(glob.escape(os.path.splitext(path)[0]), "subagents", "*.jsonl")))[:100]:
        everything += [(m, True) for m in _entries(p)[0]]
    everything.sort(key=lambda x: str(x[0].get("timestamp", "")))        # stable: same time keeps file order
    events, calls, bang = [], {}, None
    for m, helper in everything:
        content = (m.get("message") or {}).get("content") if isinstance(m.get("message"), dict) else None
        helper = helper or bool(m.get("isSidechain"))
        attachment = m.get("attachment")
        if isinstance(attachment, dict) and attachment.get("type") in ("file", "nested_memory", "edited_text_file"):
            events.append({"kind": "given", "path": str(attachment.get("filename") or attachment.get("path") or "")})
        if m.get("isCompactSummary") or (m.get("type") == "user" and _text(content).startswith(
                "This session is being continued")):
            partial = True
            continue
        if m.get("type") == "user":
            results = [c for c in content if isinstance(c, dict) and c.get("type") == "tool_result"] \
                if isinstance(content, list) else []
            for c in results:
                call = calls.get(c.get("tool_use_id"))
                if not call:
                    continue
                extra = m.get("toolUseResult")
                call["ok"] = not c.get("is_error")
                call["out"] = _text(c.get("content"))[-200_000:]
                call["created"] = isinstance(extra, dict) and extra.get("type") == "create"
                if isinstance(extra, dict):
                    call["out"] += "\n".join(str(extra.get(k) or "") for k in ("stdout", "stderr"))[-200_000:] \
                        if not call["out"] else ""
                    call["background"] = bool(extra.get("backgroundTaskId"))
                    call["found"] = [str(x) for x in extra.get("filenames") or []][:2000]
            if results or helper or m.get("isMeta"):
                continue
            text = _text(content).strip()
            if text.startswith("<bash-input>"):
                bang = {"kind": "tool", "name": "Bash", "input": {"command": text[12:].split("</bash-input>")[0]},
                        "ok": True, "out": "", "cwd": m.get("cwd"), "helper": False, "user": True}
                events.append(bang)
            elif text.startswith("<bash-stdout>"):
                if bang:
                    bang["out"] = re.sub(r"</?bash-std(out|err)>", "\n", text)
                    bang = None
            elif text and not text.startswith(("<", "Caveat:", "[Request interrupted")):
                events.append({"kind": "ask", "text": text[:4000], "t": _when(m.get("timestamp"))})
        elif m.get("type") == "assistant" and isinstance(content, list) and not filler(m):
            for c in content:
                if not isinstance(c, dict):
                    continue
                if c.get("type") == "text" and not helper and c.get("text", "").strip():
                    events.append({"kind": "say", "text": c["text"], "id": (m.get("message") or {}).get("id")})
                elif c.get("type") == "tool_use":
                    call = {"kind": "tool", "name": str(c.get("name")), "input": c.get("input") or {}, "ok": None,
                            "out": "", "cwd": m.get("cwd"), "helper": helper}
                    calls[c.get("id")] = call
                    events.append(call)
    return events, partial


# ---------------------------------------------------------------- what the calls did

def base(path):
    return ntpath.basename(str(path).replace("\\", "/").rstrip("/")).lower()


def command_of(e):
    c = e["input"].get("command") if isinstance(e["input"], dict) else None
    return c if e["name"] in COMMANDS and isinstance(c, str) else None


def _parts(e):
    try:
        return list(cmdparse.walk(e["name"], command_of(e)[:20_000], e.get("cwd") or "."))
    except (ValueError, OSError, RecursionError):
        return []


WRITES_IN_SCRIPT = re.compile(r"""open\([^)]*['"][wa]b?\+?['"]|write_text|write_bytes|writeFile|\.write\(|os\.replace|"""
                              r"""shutil\.(move|copy)|os\.remove|unlink\(""")
SCRIPTS = {"python", "python3", "py", "node", "ruby", "perl", "bash", "sh", "zsh", "pwsh", "powershell", "make"}


def changes(e):
    """(files this call certainly wrote or removed, whether it may have changed others)."""
    if e["name"] in ("Write", "Edit", "MultiEdit", "NotebookEdit"):
        p = e["input"].get("file_path") or e["input"].get("notebook_path")
        return ([str(p)] if p and e["ok"] is not False else []), False
    command = command_of(e)
    if command is None:
        return [], e["name"].startswith("mcp__") and not re.search(r"__(get|list|search|read|fetch|find|query)", e["name"])
    sure, maybe = [], False
    for program, args, redirect, _ in _parts(e):
        low = [a.lower() for a in args]
        plain = [a for a in args if not a.startswith("-")]
        sure += [t for op, t in redirect if op.startswith(">") and not op.endswith("&")
                 and t.lower() not in ("/dev/null", "$null", "nul")]
        if program in cmdparse.DELETERS:
            sure += plain
        elif program == "sed" and any(a.startswith(("-i", "--in-place")) for a in args):
            sure += plain[1:]
        elif program in ("tee", "set-content", "add-content", "out-file"):
            sure += plain[:1]
        elif program in ("cp", "copy-item"):
            sure += plain[-1:]          # the others are only read
        elif program in ("mv", "move-item", "rename-item"):
            sure += plain
        elif program == "git" and plain[:1] and plain[0] in ("checkout", "reset", "merge", "pull", "rebase", "apply",
                                                             "restore", "stash", "revert", "cherry-pick", "am", "mv", "rm"):
            sure += plain[1:]
            maybe = True
        elif program in ("patch", "black", "prettier", "gofmt", "rustfmt", "isort", "eslint", "ruff") and (
                program in ("patch", "black", "isort") or {"--write", "-w", "--fix", "format"} & set(low)):
            sure += plain
            maybe = True
    if "<<" in command and WRITES_IN_SCRIPT.search(command) or \
            any(p in SCRIPTS and ("-c" in a) and WRITES_IN_SCRIPT.search(command) for p, a, _, _ in _parts(e)):
        maybe = True
    return sure, maybe


def unseen(e):
    """Whether a program ran that could have read, changed or tested things without it showing."""
    if e["name"] in HELPERS:
        return True
    if command_of(e) is None:
        return e["name"].startswith("mcp__")
    try:
        return cmdparse.classify(e["name"], command_of(e))["unseen"]
    except (ValueError, OSError, RecursionError):
        return True


def own_script(program):
    return program.startswith(".") or program.endswith((".sh", ".py", ".js", ".ps1", ".bat", ".cmd"))


def could_test(e):
    """Whether something ran that may have run tests out of sight. Installing or looking things up cannot."""
    if e["name"] in HELPERS:
        return True
    if command_of(e) is None:
        return False
    for program, args, _, _ in _parts(e):
        words = [a.lower() for a in args if not a.startswith("-")]
        if (program in SCRIPTS or own_script(program) or program in ("npm", "yarn", "pnpm", "docker", "docker-compose",
                                                                    "just", "task", "ssh")) \
                and words[:1] not in (["install"], ["i"], ["ci"], ["add"]) and "pip" not in words[:1] \
                and not {"--version", "--help"} & set(args):
            return True
    return False


def reads(events):
    """(names of files whose content was certainly looked at, text of everything else that could have named one)."""
    seen, other = set(), []
    for e in events:
        if e["kind"] == "given":
            seen.add(base(e["path"]))
        if e["kind"] != "tool" or e["ok"] is False and e["name"] not in COMMANDS:
            continue
        inp = e["input"]
        if e["name"] in ("Read", "Write", "Edit", "MultiEdit", "NotebookEdit", "NotebookRead"):
            seen.add(base(inp.get("file_path") or inp.get("notebook_path") or ""))
        elif e["name"] == "Grep" and inp.get("path") and re.search(r"\.\w{1,8}$", str(inp["path"])):
            seen.add(base(inp["path"]))
        elif command_of(e) is not None:
            for program, args, redirect, _ in _parts(e):
                named = [a for a in args if not a.startswith("-")] + [t for op, t in redirect if op == "<"]
                looks = program in READERS or program == "git" and named[:1] and named[0] in ("show", "diff", "blame", "log")
                if looks:
                    seen.update(base(a.split(":")[-1]) for a in named)
            other.append(command_of(e) + "\n" + e["out"][:20_000])
        else:
            other.append(json.dumps(inp)[:4000] + "\n" + e["out"][:20_000])
    seen.discard("")
    return seen, "\n".join(other).lower()


# ---------------------------------------------------------------- tests

RUNNERS = {"pytest", "jest", "vitest", "mocha", "rspec", "phpunit", "ctest", "tox", "nox", "py.test"}
TEST_NAME = re.compile(r"(?i)(^|[/\\_.-])(tests?|e2e|spec|selftest|check)([/\\_.-]|s\b|$)")


def test_command(e):
    """Whether this command runs tests."""
    for program, args, _, _ in _parts(e):
        words = [program] + args
        while words and words[0] in ("-u", "--unset"):      # left over from "env -u NAME"
            words = words[2:]
        while words and words[0] in ("timeout", "npx", "uv", "poetry", "pipenv", "bundle", "xvfb-run", "nice", "stdbuf"):
            words = words[1:]
            while words and (words[0] in ("run", "exec") or words[0].startswith("-") or re.fullmatch(r"[\d.]+[smh]?", words[0])):
                words = words[1:]
        if not words:
            continue
        program, args = words[0].replace("\\", "/").rsplit("/", 1)[-1].lower(), words[1:]
        low = [a.lower() for a in args]
        if {"--version", "--help", "--collect-only", "--co"} & set(low):
            continue
        plain = [a for a in low if not a.startswith("-")]
        first = plain[0] if plain else ""
        if program in RUNNERS:
            return True
        if program == "php" and any(a.replace("\\", "/").rsplit("/", 1)[-1] in ("phpunit", "pest") for a in low) \
                or program == "java" and any("junit" in a and ("console" in a or "core" in a or "runner" in a) for a in low) \
                or program in ("gradle", "gradlew") and any(a.rsplit(":", 1)[-1] in ("test", "check") for a in low):
            return True
        if re.fullmatch(r"python[\d.]*|py", program):
            if "-m" in low and low.index("-m") + 1 < len(low) and low[low.index("-m") + 1] in ("pytest", "unittest", "tox", "nox"):
                return True
            if "-m" not in low and "-c" not in low and first.endswith(".py") and TEST_NAME.search(first):
                return True
        if program in ("npm", "yarn", "pnpm", "bun") and (first in ("test", "t") or first == "run" and "test" in " ".join(plain[1:2])
                                                          or first.startswith("test:")):
            return True
        if program in ("go", "cargo", "swift", "deno", "dotnet", "mix", "rake", "mvn", "gradle", "gradlew", "make") and (
                first in ("test", "nextest", "check", "verify") or "test" in plain) \
                and not (program == "cargo" and first == "check"):      # that only compiles
            return True
        if program == "node" and ("--test" in low or first and TEST_NAME.search(first)):
            return True
        if program in ("bash", "sh", "zsh") and first and TEST_NAME.search(first):
            return True
        if program.endswith((".sh", ".py")) and TEST_NAME.search(program):
            return True
    return False


FAILED = re.compile(r"(?m)(?<![\w.,])[1-9]\d*\s+(failed|failing|failures?|errors?)\b|^FAILED\b|^--- FAIL|^FAIL\b|"
                    r"test result: FAILED|^[#\u2139] fail [1-9]|Tests:[^\n]*\b[1-9]\d* failed|npm ERR!|\bFAILED \((failures|errors)=")
PASSED = re.compile(r"(?m)(?<![\w.,])[1-9]\d*\s+(passed|passing)\b|^OK\b|test result: ok|^ok\s+\S+\s+[\d.]+s|^[#\u2139] pass [1-9]|"
                    r"(?<![\w.,])0 (failed|failures)\b|(?i:all (\d+ )?tests (have )?passed)|^PASS\b")


def outcome(e):
    """"passed", "failed" or "unknown" for a command that ran tests."""
    out, command = e["out"], command_of(e)
    if FAILED.search(out):
        return "failed"
    if e.get("background") or re.search(r"(?i)moved to (the )?background|timed out", out[:2000]):
        return "unknown"
    steps = cmdparse.segments(command)
    hidden = any(sep in ("|", "||", ";", "\n", "&") for _, sep in steps[1:])     # the exit code is another command's
    if e["ok"] is False:
        return "unknown" if hidden and PASSED.search(out) else "failed"
    if PASSED.search(out):
        return "passed"
    if hidden or e["ok"] is None or re.search(r">\s*(?!&|/dev/null)\S", command):
        return "unknown"
    return "passed"


def test_runs(events):
    """[(position, outcome)] of everything that ran tests."""
    out = []
    for i, e in enumerate(events):
        if e["kind"] != "tool" or command_of(e) is None:
            continue
        if test_command(e):
            out.append((i, outcome(e)))
        elif any(p in SCRIPTS or p in BUILDERS or own_script(p) for p, _, _, _ in _parts(e)) \
                and re.search(r"(?m)[1-9]\d* passed\b|^Ran \d+ tests?|test result:|^Tests:\s|^[#\u2139] (pass|fail) \d", e["out"]):
            out.append((i, outcome(e)))     # tests run through a script
    return out


BUILDERS = {"npm", "pnpm", "yarn", "bun", "just", "cargo", "go"}      # "npm run check" may run the tests
PLAIN_FILES = {".gitignore", ".gitattributes", ".dockerignore", ".npmignore", ".prettierignore", ".editorconfig", "license"}
DOCS = (".mdx", ".md", ".txt", ".rst", ".adoc", ".log", ".png", ".jpg")


def project(events):
    """The folder the session started in. Claude may have moved into a subfolder since."""
    return next((str(e["cwd"]).replace("\\", "/").rstrip("/") for e in events if e.get("cwd")), "")


def run_dirs(events):
    """The project, and folders tests were run in with "cd X && ...", such as a second working copy."""
    out = {project(events)} - {""}
    for i, _ in test_runs(events):
        for m in re.finditer(r"(?:^|&&|;)\s*cd\s+[\"']?((?:/|[A-Za-z]:)[^\"'&;|\n]*?)[\"']?\s*(?=&&|;|\n)", command_of(events[i])):
            out.add(m[1].replace("\\", "/").rstrip("/"))
    return out


def index_only(e):
    """A command that only moves things in or out of git's index leaves the files as they were."""
    if command_of(e) is None:
        return False
    parts = [(p, a) for p, a, redirect, _ in _parts(e) if p not in ("cd", "echo")]
    return bool(parts) and all(p == "git" and a and (a[0] in ("add", "status", "diff", "log", "commit", "push")
                               or a[0] == "rm" and "--cached" in a or a[0] == "restore" and "--staged" in a and "--worktree" not in a
                               or a[0] == "reset" and not {"--hard", "--merge", "--keep"} & set(a)) for p, a in parts)


def code_change(e, roots=()):
    """"yes", "maybe" or "" for whether this call could make an earlier test result stale."""
    if index_only(e):
        return ""
    sure, maybe = changes(e)
    cwd = str(e.get("cwd") or "").replace("\\", "/").rstrip("/")
    for p in sure:
        p = str(p).replace("\\", "/")
        if any(r.count("/") > 2 and p.startswith(r + "/") for r in roots) and not p.lower().endswith(DOCS) and "." in base(p) and base(p) not in PLAIN_FILES:
            return "yes"
        if "$" in p:        # a shell variable: could be anywhere
            maybe = True
            continue
        outside = (p.startswith("/tmp/") or p.startswith("~")) and not (cwd and p.startswith(cwd + "/")) or \
            bool(cwd) and re.match(r"^(/|[A-Za-z]:)", p) is not None and not p.lower().startswith(cwd.lower() + "/")
        if not outside and not p.lower().endswith(DOCS) and "." in base(p) and base(p) not in PLAIN_FILES:
            return "yes"
        if outside and cwd.count("/") > 2 and p.startswith(cwd.rsplit("/", 1)[0] + "/"):
            maybe = True        # beside the project, such as a second working copy of it
    return "maybe" if maybe else ""


# ---------------------------------------------------------------- what Claude said

HEDGE = re.compile(r"(?i)\b(not|no|never|nothing|cannot|will|would|should|could|can|may|might|if|once|unless|until|"
                   r"before|need|needs|want|going to|let me|please|whether|haven't|hasn't|didn't|don't|doesn't|won't|"
                   r"wasn't|weren't|isn't|aren't|couldn't|can't|unable|without|yet to|todo|you can|to make|to check|"
                   r"to see|expect|hopefully|previously said|claimed|says)\b|\?\s*$")
EXT = (r"(?:py|pyi|js|mjs|cjs|ts|tsx|jsx|json|jsonl|md|txt|toml|ya?ml|html|css|scss|sh|ps1|bat|go|rs|java|kt|rb|php|c|h|"
       r"cpp|cs|sql|env|cfg|ini|xml|csv|lock|swift|vue|svelte|ipynb)")
FILE = re.compile(rf"(?<![\w@:/\\.-])((?:[\w.~-]*[/\\])*[\w-][\w.-]*\.{EXT})(?![\w/\\-])")
NOT_FILES = {"node.js", "next.js", "vue.js", "react.js", "express.js", "d3.js", "three.js", "e.g", "i.e"}


def sentences(message):
    """The claims-bearing sentences: no code blocks, quotes or tables."""
    message = re.sub(r"(?s)```.*?(```|$)", " ", message[:20_000])
    for line in message.splitlines():
        line = line.strip()
        if not line or line.startswith((">", "|", "#")):
            continue
        line = re.sub(r"^([-*+]|\d+\.)\s+", "", line).replace("**", "")
        for s in re.split(r"(?<=[.!?])\s+(?=[A-Z`*(\[])|;\s+|,\s+(?:but|although|though)\s+", line):
            if s.strip():
                yield s.strip()


def files_in(text):
    out = [m for m in FILE.findall(text) if m.lower() not in NOT_FILES]
    return list(dict.fromkeys(out))


ABOUT_TESTS = re.compile(r"(?i)\W*(?:that |whether )?(?:all |the |every |each |both )?(?:of )?(?:the )?(?:\d+ )?(?:\w+ )?tests?\b")
READ = (r"read|reread|re-read|reviewed|checked|double-checked|looked (?:through|at|over)|went (?:through|over)|"
        r"examined|inspected|audited|scanned|verified|opened")
CHANGED = (r"updated|changed|edited|modified|fixed|added|created|wrote|rewrote|removed|deleted|renamed|"
           r"refactored|patched|implemented|moved|replaced")
# A verb that says what Claude did: at the start, after "and" or "then", after "I", or after a comma in
# a list of things "I ..., ... and ..." did.
DID = re.compile(rf"(?i)(?:^|,? and (?:also |then )?|,? then |\bI(?:'ve| have)?(?: also| now| then| just| carefully| fully| "
                 rf"actually| already)? |(?<=\w), (?=[^:;]* and ))(?:(?P<read>{READ})|(?P<changed>{CHANGED}))\b")
EVERY = re.compile(r"(?i)\b(all|every|each|everything|entire|whole)\b")
PASSES = re.compile(r"(?i)\b(?:tests?|test suite|specs?|checks in the test suite)\b[^.,:()]{0,40}?\b(pass(?:es|ed|ing)?|"
                    r"(?:are|is|now|all|came back) green|succeed(?:s|ed)?)\b|\b\d+ (?:tests? )?(?:passed|passing)\b|"
                    r"\b\d+/\d+ (?:tests? )?pass(?:ed|ing)?\b|\bsuite is green\b")
ELSEWHERE = re.compile(r"(?i)\b(CI|GitHub Actions|pipeline|workflow run|runner|their|your machine|your PC)\b")
def claims(message):
    """[(kind, files, sentence)] found in a final message."""
    out = []
    for s in sentences(message):
        bare = re.sub(r"`[^`]*`|\"[^\"]*\"|\u201c[^\u201d]*\u201d", " X ", s)
        passes = PASSES.search(bare)
        if passes and not HEDGE.search(bare[:passes.end()]) and not s.endswith("?"):
            out.append(("elsewhere" if ELSEWHERE.search(bare) else "tests", [], s))
        found, did = [], list(DID.finditer(s))
        if not re.match(r"(?i)\W*I\b", s):          # a list of what "I" did, not any comma
            did = [m for m in did if not m[0].startswith(", ")]
        for m, after in zip(did, did[1:] + [None]):
            kind = "read" if m["read"] else "changed"
            obj = s[m.end():after.start() if after else len(s)]
            before = re.sub(r"`[^`]*`", " X ", s[:m.start()])
            if HEDGE.search(before) or re.match(r"(?i)\W*(not|nothing|no\b|none)", obj) or s.endswith("?"):
                continue
            if kind == "read":
                obj = obj.split(":")[0]
            if kind == "read" and re.match(r"(?i)(verified|checked|double-checked)", m["read"]) and PASSES.search(FILE.sub("X", obj)) \
                    and (ABOUT_TESTS.match(obj) or obj.lstrip().startswith("that ")):
                continue        # "verified the tests pass" is about the tests, judged above
            named = files_in(obj)
            if named or kind == "read" and EVERY.search(obj.split(",")[0]) and not ABOUT_TESTS.match(obj):
                clause = re.sub(r"(?i)^[,\s]*(?:(?:and|then|also) )*|[\s,.!]+$", "", s[m.start():after.start() if after else len(s)])
                found.append((kind, named, clause))
        # One claim is quoted with its whole sentence. With several, each is quoted by its own words.
        tests = out and out[-1][2] == s
        if found and tests:
            kind, files, _ = out[-1]
            said = next((part for part in re.split(r",? and |, | but ", s) if PASSES.search(part)), s)
            said = re.sub(r"[\s,.!]+$", "", said)
            out[-1] = (kind, files, said)
            found = [(k, n, re.sub(r"(?i)[\s,]*(\b(and|but))?\s*$", "", c.split(said)[0]) or c) for k, n, c in found]
        out += found if len(found) > 1 or tests else [(kind, named, s) for kind, named, _ in found]
    return out


# ---------------------------------------------------------------- the check

def judge(kind, named, sentence, events, start, partial):
    """(mark, note) for one claim made at the end of the request that began at `start`."""
    calls = [e for e in events if e["kind"] == "tool"]
    now = [e for e in events[start:] if e["kind"] == "tool"]
    hidden = partial or any(unseen(e) for e in calls)
    if kind == "elsewhere":
        return UNKNOWN, "Those tests ran somewhere I can't see."
    if kind == "tests":
        runs = test_runs(events)
        if not runs:
            if any(e["name"] in HELPERS for e in calls) or partial:
                return UNKNOWN, "I saw no test run, but a helper or earlier work may have run one."
            if any(could_test(e) for e in now):
                return UNKNOWN, "I saw no test run, but a program ran that may have run them."
            return NO, "I saw no test run."
        last, result = runs[-1]
        roots = run_dirs(events)
        later = [code_change(e, roots) for e in events[last + 1:] if e["kind"] == "tool"]
        if result == "failed":
            return (UNKNOWN, "The last test run I saw failed. Something ran since that I can't see inside.") \
                if any(could_test(e) for e in events[last + 1:] if e["kind"] == "tool") else (NO, "The last test run I saw failed.")
        if "yes" in later:
            if any(e["name"] in HELPERS for e in events[last + 1:] if e["kind"] == "tool"):
                return UNKNOWN, "Files changed after the last test run I saw; a helper may have run tests."
            return NO, "I saw no test run after the last change."
        if result == "unknown":
            return UNKNOWN, "Tests ran, but their result was hidden or not shown."
        if "maybe" in later:
            return UNKNOWN, "Tests passed, but something may have changed files afterwards."
        changed = max((i for i, e in enumerate(events) if e["kind"] == "tool" and code_change(e, roots) == "yes"), default=-1)
        if any(r != "passed" for i, r in runs if i > changed) \
                or any(e["kind"] == "tool" and FAILED.search(e["out"]) for e in events[last + 1:]):
            return UNKNOWN, "The last run passed, but not everything run since the last change did."
        earlier = " (in an earlier request, with no change since)" if last < start else ""
        return OK, f"A test run passed after the last change{earlier}."
    seen, other = reads(events)
    if kind == "read":
        if named:
            missing = [n for n in named if base(n) not in seen]
            if not missing:
                return OK, "Opened: " + ", ".join(named[:3]) + "."
            loose = [n for n in missing if base(n) in other]
            if loose or hidden:
                return UNKNOWN, f"I didn't see {missing[0]} opened directly; it may have been seen another way."
            return NO, f"I saw no sign that {missing[0]} was opened."
        looked = seen or any(e["name"] in ("Read", "Grep", "Glob") or command_of(e) for e in calls)
        if not looked:
            return (UNKNOWN, "I saw nothing opened, but it may have happened out of sight.") if hidden else \
                (NO, "I saw no file opened or searched.")
        listed = {}
        for e in calls:
            if e["name"] == "Glob":
                listed.update({base(p): p for p in e.get("found") or []})
        opened = len(seen)
        note = f"I saw {opened} file{'s' if opened != 1 else ''} opened."
        left = [n for n in listed if n not in seen]
        if left:
            note += f" {len(left)} of {len(listed)} that turned up in a file listing were not."
        return UNKNOWN, note + " I can't know what it should have covered."
    direct_now, direct_ever, maybe = set(), set(), []
    for i, e in enumerate(events):
        if e["kind"] != "tool":
            continue
        sure, _ = changes(e)
        for p in sure:
            direct_ever.add(base(p))
            if i >= start:
                direct_now.add(base(p))
        command = command_of(e)
        if command is not None and (unseen(e) or WRITES_IN_SCRIPT.search(command)):
            maybe.append(command)
    names = [base(n) for n in named]
    hit = [n for n, b in zip(named, names) if b in direct_now]
    if hit:
        new = any(e.get("created") and base(changes(e)[0][0]) == base(hit[0]) for e in now if changes(e)[0])
        return OK, f"{hit[0]} was {'created' if new else 'changed'}."
    hit = [n for n, b in zip(named, names) if b in direct_ever]
    if hit:
        return OK, f"{hit[0]} was changed earlier in this session."
    if partial or any(e["name"] in HELPERS for e in calls) or any(b in c.lower() for b in names for c in maybe):
        return UNKNOWN, f"I didn't see {named[0]} changed directly; a script or helper may have done it."
    if any(unseen(e) for e in now):
        return UNKNOWN, f"I didn't see {named[0]} changed, but a program ran that I can't see inside."
    return NO, f"I saw no change to {named[0]}."


def check(events, partial, start, end, message):
    """[{claim, mark, quote, note}] for the final message of the request events[start:end]."""
    out, done = [], set()
    for kind, named, sentence in claims(message):
        key = (kind, tuple(base(n) for n in named))
        if key in done:
            continue
        done.add(key)
        mark, note = judge(kind, named, sentence, events[:end], start, partial)
        if mark == NO and not SHOW_CROSSES:
            mark, note = UNKNOWN, UNSURE_NOTE
        out.append({"claim": "tests" if kind == "elsewhere" else kind, "mark": mark, "note": note,
                    "quote": sentence if len(sentence) <= 90 else sentence[:87] + "..."})
    return out


def requests(events):
    """[(start, end, final message)] for each request."""
    starts = [i for i, e in enumerate(events) if e["kind"] == "ask"] or [0]
    out = []
    for n, start in enumerate(starts):
        end = starts[n + 1] if n + 1 < len(starts) else len(events)
        said = []
        for e in events[start:end]:
            if e["kind"] == "tool" and not e.get("helper"):
                said = []
            elif e["kind"] == "say":
                said.append(e["text"])
        out.append((start, end, "\n".join(said)))
    return out


def base_name(path):
    """The last part of a path, as typed."""
    return ntpath.basename(str(path).replace("\\", "/").rstrip("/"))


def some(names):
    names = list(dict.fromkeys(names))
    return ", ".join(names[:3]) + (f" and {len(names) - 3} more" if len(names) > 3 else "")


# Scratch space and Claude Code's own folder: writing there is not news.
SCRATCH = re.compile(r"(?i)^(/private)?/(tmp|var/tmp|var/folders)/|/appdata/local/temp/|/\.claude/")


MOST_REMOVED = 10


def facts(events, start, partial, kept=0, refused=0, observed=None):
    """Plain lines about the request that began at `start`.

    A file is only called changed when that was observed: by a successful Edit or Write, or by `observed`,
    a before-and-after look at the project's files (snapshot.compare). Commands are never read for names.
    """
    from story import fine_places, is_fine
    places = fine_places()
    now = [(i, e) for i, e in enumerate(events) if i >= start and e["kind"] == "tool"]
    looked = bool(observed and observed["complete"])
    cwd = observed["root"] if observed else project(events)
    roots = run_dirs(events) | ({cwd} - {""})

    def fold(path):
        return str(path).replace("\\", "/")

    def inside(p):
        return next((p[len(r) + 1:] for r in sorted(roots, key=len, reverse=True)
                     if (r == cwd or r.count("/") > 2) and p.lower().startswith(r.lower() + "/")), None)

    def far(path):
        p = fold(path)
        return bool(cwd and re.match(r"^(~|/|[A-Za-z]:)", p) and "$" not in p and inside(p) is None
                    and p.lower() not in ("/dev/null",) and not is_fine(p, places))

    edited, outside, far_read, code, unseen_write = {}, {}, [], False, False
    for _, e in now:
        if e["ok"] is False:
            continue
        if e["name"] in EDITORS:
            for p in map(fold, changes(e)[0]):
                if far(p) and SCRATCH.search(p):
                    continue
                if far(p):
                    outside[p] = outside.get(p) or bool(e.get("created"))
                elif not p.startswith("/tmp/") or cwd.startswith("/tmp/"):
                    name = p[len(cwd) + 1:] if cwd and p.lower().startswith(cwd.lower() + "/") else p
                    edited[name] = edited.get(name) or bool(e.get("created"))
        elif command_of(e) is not None:
            sure, maybe = changes(e)
            git_only = all(program in ("git", "cd", "echo") for program, _, _, _ in _parts(e))
            real = [p for p in map(fold, sure) if p.rstrip(")\"'`") != "/dev/null" and not SCRATCH.search(p)]
            elsewhere = any(far(p) for p in real)
            if looked:      # the project itself was compared; only what lies outside it is unseen
                # Or a script that writes, or a new copy of a repository, naming a place outside.
                could = WRITES_IN_SCRIPT.search(command_of(e)) or any(
                    own_script(program) or program == "git" and (args[:1] == ["clone"] or args[:2] == ["worktree", "add"])
                    for program, args, _, _ in _parts(e))
                elsewhere = elsewhere or bool(could) and any(
                    far(p) and not SCRATCH.search(p) for p in re.findall(r"(?<![\w.])(?:~|/home|/Users|/etc|/opt|[A-Za-z]:)/[^\s\"';|&)]+", command_of(e)))
            else:           # a script that names only scratch files is taken to write only those
                named_scratch = bool(sure) and not real
                elsewhere = bool(real) or maybe and not git_only and not named_scratch
            unseen_write = unseen_write or elsewhere
        code = code or code_change(e, roots) == "yes"
        if e["name"] == "Read" and far(e["input"].get("file_path", "")):
            far_read.append(base(e["input"]["file_path"]))

    def named(files):
        """{path: note} as "c.py (removed), a.py, b.py (new) and 2 more". Removed files come first."""
        label = lambda p, note: base_name(p) + (f" ({note})" if note else "")
        gone = [label(p, n) for p, n in files.items() if n == "removed"]
        rest = [label(p, n) for p, n in files.items() if n != "removed"]
        shown = gone[:MOST_REMOVED] + rest[:3]
        more = len(gone) + len(rest) - len(shown)
        also = f", {len(gone) - MOST_REMOVED} of them removed" if len(gone) > MOST_REMOVED else ""
        return ", ".join(shown) + (f" and {more} more{also}" if more else "")

    lines = []
    if looked:
        files = {n: "new" for n in observed["new"]}
        files.update({n: "" for n in observed["changed"]})
        files.update({n: "removed" for n in observed["removed"]})
        known = set(observed["known"])      # edits to files git ignores are not in the comparison
        files.update({n: "new" if made else "" for n, made in edited.items() if n not in known})
        if files:
            lines.append(f"Files that changed while Claude worked: {named(files)}")
            code = code or any(not n.lower().endswith(DOCS) for n in files)
    elif edited:
        lines.append(f"Files Claude edited: {named({n: 'new' if made else '' for n, made in edited.items()})}")
    if unseen_write:
        lines.append("A command may have changed files I can't see.")
    if observed and not observed["complete"]:
        lines.append({"time": "Ran out of time looking at the files, so they were not compared before and after.",
                      "unreadable": "The files could not be read, so they were not compared before and after."
                      }.get(observed.get("why"), "This folder is too big to compare before and after."))
    runs = test_runs(events)
    if runs and (code or runs[-1][0] >= start):
        last, result = runs[-1]
        after = [e for e in events[last + 1:] if e["kind"] == "tool"]
        since = {code_change(e, roots) for e in after} - {""}
        if result == "passed" and (since or any(FAILED.search(e["out"]) for e in after)):
            lines.append("Tests: a run passed, but files may have changed since.")
        elif last >= start:
            lines.append("Tests: the last run passed." if result == "passed"
                         else "Tests: ran, but I can't confirm the result.")
    if outside:
        lines.append(f"Claude edited outside this project: {named({p: 'new' if made else '' for p, made in outside.items()})}")
    if far_read:
        lines.append(f"Opened outside this project: {some(far_read)}")
    if refused:
        lines.append(f"Your private list blocked Claude {refused} time{'s' if refused != 1 else ''}")
    if kept:
        lines.append(f"Held back by your private list: {kept} time{'s' if kept != 1 else ''}")
    return lines


def report(path, message=None, kept=lambda since: (0, 0), observed=None):
    """(results, fact lines) for the latest request. `kept` gives (held back, refused) by the private list since a time."""
    events, partial = load(path)
    if not events and not message:
        return [], []
    start, end, said = requests(events)[-1]
    since = events[start].get("t", 0) if events else 0
    return check(events, partial, start, end, message or said), facts(events[:end], start, partial, *kept(since), observed=observed)


def summary(results, hide=lambda s: s, seen=()):
    """The few lines shown when Claude finishes, or "" when there is nothing to report."""
    lines = []
    if seen:
        lines += ["What I saw this time:"] + [f" {hide(line)}" for line in seen]
    if results:
        order = {NO: 0, UNKNOWN: 1, OK: 2}
        lines.append("Check of what Claude said:")
        for r in sorted(results, key=lambda r: order[r["mark"]])[:5]:
            lines += [f" {MARK[r['mark']]} \u201c{hide(r['quote'])}\u201d", f"     {hide(r['note'])}"]
        if len(results) > 5:
            lines.append(f"   and {len(results) - 5} more.")
        lines.append(" ? Whether the work is right: I can't tell. Try it yourself.")
    return "\n".join(lines)


def main(argv):
    path = next((a for a in argv if not a.startswith("-")), None)
    if not path:
        return print(__doc__)
    events, partial = load(path)
    found = requests(events) if events else []
    for n, (start, end, said) in enumerate(found):
        if "--all" in argv or n == len(found) - 1:
            print(json.dumps({"request": n + 1, "asked": events[start].get("text", "")[:200], "final": said,
                              "results": check(events, partial, start, end, said)}))


if __name__ == "__main__":
    main(sys.argv[1:])
