#!/usr/bin/env python3
"""A short receipt of what one agent session did. Standard library only, Python 3.10+.

    python receipt.py [LOG] [--session ID] [--project FOLDER]

LOG defaults to RogueStop's audit log. `read_events` is the only part that knows the file format.

It reports what the agent asked to do. It errs towards "can't see": any command it does not
understand counts as one whose effects are unknown. File contents and command text are never
printed, only program names, paths and host names, with anything secret-shaped masked.
"""
from __future__ import annotations

import argparse
import json
import os
import posixpath
import re
import shlex
import sys
from collections import Counter
from dataclasses import dataclass, field
from pathlib import Path
from typing import Iterable
from urllib.parse import urlsplit


# --------------------------------------------------------------------------- reading events

@dataclass
class Session:
    events: list = field(default_factory=list)
    root: str = ""          # project folder
    id: str = ""
    complete: bool = False  # start and end both recorded, and no gap: only then can absence be proven
    damaged: int = 0


def read_events(lines: Iterable[str], session: str = "") -> Session:
    """Parse JSON lines. See `to_session` for what the records may be."""
    records, damaged = [], 0
    for line in lines:
        if not line.strip():
            continue
        try:
            rec = json.loads(line)
            if not isinstance(rec, dict):
                raise ValueError
            records.append(rec)
        except (ValueError, RecursionError):
            damaged += 1
    return to_session(records, session, damaged)


def to_session(records: list, session: str = "", damaged: int = 0) -> Session:
    """One session from parsed records (the last one seen, unless `session` names another).

    Two formats. The live view's (EVENTS.md, one file per session): kind start, action, sent, kept.
    RogueStop's audit log: session, tool, args, decision, findings, undo ("tool_result" records
    repeat a call, so they are skipped). The audit log never records the start of a session, so
    nothing can be proven absent from it.
    """
    sid = session or next((str(r["session"]) for r in reversed(records) if r.get("session")), "")
    out = Session(id=sid, damaged=damaged)
    for rec in records:
        if str(rec.get("session", "")) != sid:
            continue
        kind = rec.get("kind")
        if kind == "start":
            out.root = out.root or str(rec.get("cwd") or "")     # a later compaction may report a subfolder
            out.complete = True
        elif kind == "action":
            out.events.append(_action(rec))
        elif kind == "kept":                    # held back from the model by the private list
            out.events.append({"tool": "", "kept": rec})
        elif kind == "sent":
            if rec.get("private"):
                out.events.append({"tool": "", "leaked": rec})
            found = rec.get("found")
            if isinstance(found, dict) and found:
                where = "what you typed or pasted" if rec.get("source") == "prompt" else str(rec.get("what", ""))
                out.events.append({"tool": "", "private": [{"kind": k, "count": n, "source": where} for k, n in found.items()]})
        elif rec.get("tool") and rec.get("event") != "tool_result":
            out.events.append(rec)
    out.complete = out.complete and not damaged
    return out


def _action(rec: dict) -> dict:
    """A live view `action` line as a tool call."""
    tool, what, verb = str(rec.get("tool") or "?"), str(rec.get("what") or ""), rec.get("verb")
    args: dict = {}
    if verb == "ran":
        command = what[2:] if what.startswith("$ ") else what
        args = {"command": command}
        if len(what) >= 197 or what.endswith(("...", "\u2026")):
            args["cut"] = True
    elif verb in ("read", "changed"):
        args = {"file_path": what}
    elif what.startswith(("http://", "https://")):
        args = {"url": what}
    outside = [o for o in rec.get("outside") or [] if isinstance(o, dict) and o.get("path")]
    refused = {}
    if rec.get("decision") == "block":
        refused = {"decision": "block", "ran": False, "findings": [{"message": str(rec.get("reason") or "refused")}]}
    return {"tool": tool, "args": args, "outside": outside, "failed": rec.get("ok") is False,
            **({"ran": False} if rec.get("ok") is False and verb == "changed" else {}), **refused}


def render(events: list) -> str:
    """The receipt for one session's parsed log lines."""
    return receipt(to_session(events))


# --------------------------------------------------------------------------- what a call does

@dataclass
class Effect:
    kind: str           # delete overwrite write read send live script unknown outside_tool run
    what: str = ""      # a path, a host or a program
    note: str = ""      # for live: "changed" or "read"
    path: bool = False  # `what` is a file path


SECRET_FILE = re.compile(
    r"(^|/)(\.env(\.(?!example|sample|template)[\w-]+)?|\.netrc|\.npmrc|\.pypirc|\.pgpass|id_(rsa|ed25519|ecdsa|dsa)|"
    r"credentials(\.json)?|secrets?\.(json|ya?ml|toml|env)|kubeconfig|shadow)$|\.(pem|p12|pfx|key|keystore)$|"
    r"(^|/)(\.ssh|\.aws|\.gnupg|\.kube)/(?!.*\.pub$|known_hosts$|config\.sample$)", re.I)

READERS = {"cat", "head", "tail", "less", "more", "grep", "egrep", "fgrep", "rg", "wc", "diff", "cmp", "file", "stat",
           "nl", "od", "strings", "jq", "cut", "md5sum", "sha256sum", "base64"}
QUIET = {"ls", "pwd", "echo", "printf", "true", "false", "which", "type", "date", "whoami", "id", "uname", "hostname",
         "du", "df", "ps", "tree", "basename", "dirname", "realpath", "readlink", "sleep", "test", "[", "tr",
         "export", "set", "unset"}
SCRIPTS = {"python", "python3", "py", "node", "deno", "bun", "ruby", "perl", "php", "bash", "sh", "zsh", "pwsh",
           "powershell", "make", "npm", "npx", "yarn", "pnpm", "pip", "pip3", "uv", "poetry", "cargo", "go", "pytest",
           "tox", "gradle", "mvn", "dotnet", "docker", "just", "rake", "source", "."}
DATABASES = {"psql", "mysql", "mongosh", "mongo", "redis-cli", "sqlcmd", "clickhouse-client", "snowsql", "bq"}
CLOUD = {"kubectl", "helm", "terraform", "tofu", "pulumi", "aws", "gcloud", "az", "heroku", "flyctl", "fly", "vercel",
         "netlify", "supabase", "wrangler", "doctl", "gh"}
CLOUD_READ = re.compile(r"^(get|list|describe|logs|status|show|plan|view|ls|top|explain|whoami|version)([-_].*)?$|^(describe|list|get)-")
CLOUD_WRITE = re.compile(r"^(apply|delete|destroy|create|scale|patch|edit|set|update|put|remove|rm|drop|restart|rollout|"
                         r"deploy|exec|run|cp|mv|sync|merge|close|import|push|upgrade|install|uninstall|start|stop|"
                         r"terminate|drain|cordon|promote|publish|release)([-_].*)?$")
LOCAL_HOSTS = {"localhost", "127.0.0.1", "::1", "0.0.0.0"}


def _words(command: str) -> list[list[str]] | None:
    """The simple commands in a shell line, or None if it uses anything this can't follow."""
    if re.search(r"\$\(|`|<<|<\(|>\(", command):
        return None
    lex = shlex.shlex(command.replace("\\\n", " ").replace("\n", " ; "), posix=True, punctuation_chars=";&|()<>")
    lex.whitespace_split, lex.commenters = True, ""
    try:
        tokens = list(lex)
    except ValueError:
        return None
    parts, cur = [], []
    for tok in tokens:
        if tok and set(tok) <= set(";&|()"):
            parts.append(cur)
            cur = []
        else:
            cur.append(tok)
    return [p for p in [*parts, cur] if p]


def _files(args: list[str]) -> list[str]:
    return [a for a in args if not a.startswith("-")]


def _host(text: str) -> str:
    """Just the host of a URL or user@host:path; never the login or the query."""
    try:
        if "://" in text:
            return urlsplit(text).hostname or ""
    except ValueError:
        return ""
    m = re.match(r"(?:[\w.-]+@)?([\w.-]+\.[a-z]{2,}|[\w.-]+(?=:))", text, re.I)
    return m.group(1) if m else ""


def _one(words: list[str]) -> list[Effect]:
    out: list[Effect] = []
    rest, i = [], 0
    while i < len(words):                       # take redirections out
        tok = words[i]
        if set(tok) <= set("<>&|") and set(tok) & set("<>") and i + 1 < len(words):
            target = words[i + 1]
            if rest and rest[-1].isdigit():
                rest.pop()
            if ">" in tok and not target.isdigit() and target != "/dev/null":
                out.append(Effect("write" if tok == ">>" else "overwrite", target, path=True))
            elif tok == "<":
                out.append(Effect("read", target, path=True))
            i += 2
            continue
        rest.append(tok)
        i += 1
    while rest and (re.match(r"[A-Za-z_]\w*=", rest[0]) or rest[0] in ("sudo", "time", "nohup")):
        rest.pop(0)
    if not rest:
        return out
    prog, args = rest[0], rest[1:]
    name = prog.rsplit("/", 1)[-1]
    out.append(Effect("run", name))
    files = _files(args)
    add = lambda kind, paths: out.extend(Effect(kind, p, path=True) for p in paths)
    if "/" in prog and not prog.startswith(("/bin/", "/usr/bin/", "/usr/local/bin/")):
        out.append(Effect("script", name))      # ./anything is the file's own code
    elif name in ("rm", "rmdir", "unlink", "shred", "del", "Remove-Item"):
        add("delete", files)
    elif name == "mv" and len(files) > 1 and not any(a.startswith(("-t", "--target")) for a in args):
        add("delete", files[:-1])
        add("overwrite", files[-1:])
    elif name in ("cp", "ln") and len(files) > 1 and not any(a.startswith(("-t", "--target")) for a in args):
        add("read", files[:-1])
        add("overwrite", files[-1:])
    elif name in ("tee", "truncate"):
        add("write" if "-a" in args else "overwrite", files[1:] if name == "truncate" and "-s" in args else files)
    elif name in READERS:
        if any(a.startswith(("--pre", "--output", "--compile")) for a in args) or (name in ("less", "base64") and any(a.startswith(("-o", "-O")) for a in args)):
            out.append(Effect("unknown", name))
        add("read", files)
    elif name == "sort" and not any(a.startswith(("-o", "--output", "--compress")) for a in args):
        add("read", files)
    elif name == "sed" and any(a.startswith(("-i", "--in-place")) for a in args):
        add("write", files[1:])
    elif name == "sed" and "-n" in args and files and re.fullmatch(r"[\d,$ ]*p", files[0]):
        add("read", files[1:])
    elif name in ("mkdir", "touch"):
        add("make", files)                      # only worth a mention outside the project
    elif name == "tree" and any(a.startswith("-o") for a in args):
        out.append(Effect("unknown", name))
    elif name in ("cd", "pushd"):
        out.append(Effect("cd", files[0] if files else "~"))
    elif name == "find" and not any(a in ("-exec", "-execdir", "-ok", "-fprint", "-fls", "-fprintf") for a in args):
        if "-delete" in args:
            add("delete", [f"{files[0] if files else '.'}/(files matched by find)"])
    elif name in ("env", "printenv") and not args:
        out.append(Effect("read", "environment variables"))
    elif name == "git":
        out += _git(args)
    elif name in ("curl", "wget"):
        hosts = [h for h in (_host(a) for a in files) if h]
        out.extend(Effect("send", h) for h in hosts or ["an address this can't read"])
        sends = any(re.match(r"-[a-zA-Z]*[XdFT]|--(data|form|upload|request|post|method|json|body)", a) for a in args)
        saves = any(re.match(r"-[a-zA-Z]*[oODcK]|--(output|remote-name|dump|cookie-jar|config|trace)", a) for a in args)
        if sends:
            out.append(Effect("live", hosts[0] if hosts else name, "sent data to"))
        if saves or name == "wget":
            out.append(Effect("unknown", f"{name} saving a download"))
    elif name in ("ssh", "scp", "sftp", "rsync"):
        remote = [h for h in (_host(a) for a in files) if h]
        if remote or name in ("ssh", "sftp"):
            out.append(Effect("live", remote[0] if remote else name, "connected to"))
            out.append(Effect("send", remote[0] if remote else name))
        out.append(Effect("unknown", name))
    elif name in DATABASES:
        host = next((args[i + 1] for i, a in enumerate(args[:-1]) if a in ("-h", "--host")), "")
        host = host or next((h for h in (_host(a) for a in args if "://" in a) if h), "")
        if host not in LOCAL_HOSTS:
            out.append(Effect("live", f"{name} {host or '(server not named)'}", "ran queries on"))
        out.append(Effect("unknown", name))
    elif name in CLOUD:
        verb = next((a for a in files if CLOUD_WRITE.match(a) or CLOUD_READ.match(a)), "")
        change = not (verb and CLOUD_READ.match(verb))
        out.append(Effect("live", f"{name} {verb}".strip(), "changed or may have changed" if change else "read from"))
    elif name in SCRIPTS:
        out.append(Effect("script", name))
    elif name not in QUIET:
        out.append(Effect("unknown", name))
    return out


def _git(args: list[str]) -> list[Effect]:
    if args[:1] == ["-C"] or args[:1] == ["-c"] or any(a.startswith(("--output", "--ext-diff", "--git-dir", "--work-tree")) for a in args):
        return [Effect("unknown", "git with unusual options")]
    sub = next((a for a in args if not a.startswith("-")), "")
    rest = args[args.index(sub) + 1:] if sub else []
    paths = _files(rest)
    if sub in ("status", "log", "diff", "show", "rev-parse", "ls-files", "blame", "grep") or (sub in ("branch", "tag", "remote") and not rest):
        return []
    if sub == "add":
        return []
    if sub == "rm":
        return [Effect("delete", p, path=True) for p in paths]
    if sub == "clean" and not any(a in ("-n", "--dry-run") for a in rest):
        return [Effect("delete", "(untracked files, by git clean)", path=True)]
    if sub == "reset" and "--hard" in rest:
        return [Effect("overwrite", "(uncommitted changes, by git reset --hard)", path=True)]
    if sub in ("checkout", "restore") and ("--" in rest or "." in rest or sub == "restore"):
        return [Effect("overwrite", p, path=True) for p in paths]
    if sub == "push":
        force = any(a.startswith(("-f", "--force", "--mirror", "--delete", "-d")) or a.startswith(("+", ":")) for a in rest)
        return [Effect("live", "git remote", "force-pushed or deleted on" if force else "pushed to"), Effect("send", "your git remote")]
    if sub in ("fetch", "pull", "clone"):
        return [Effect("send", "your git remote")] + ([] if sub == "fetch" else [Effect("script", f"git {sub}")])
    return [Effect("script", f"git {sub}".strip())]     # commit, merge, rebase... can run the repository's hooks


def effects(tool: str, args: dict, existed: object = None) -> list[Effect]:
    path = str(args.get("file_path") or args.get("notebook_path") or args.get("path") or "")
    if tool in ("Bash", "shell", "PowerShell"):
        command = str(args.get("command", ""))
        parts = _words(command) if tool != "PowerShell" else None
        if parts is None:
            return [Effect("run", "a shell script"), Effect("unknown", "a command too complex to follow")]
        return [e for p in parts for e in _one(p)]
    if tool in ("Read", "NotebookRead"):
        return [Effect("read", path, path=True)]
    if tool in ("Grep", "Glob", "LS"):
        return [Effect("read", path, path=True)] if path else []
    if tool == "Write":
        return [Effect("overwrite" if existed is True else "write", path, path=True)]
    if tool in ("Edit", "MultiEdit", "NotebookEdit"):
        return [Effect("write", path, path=True)]
    if tool == "WebFetch":
        return [Effect("send", _host(str(args.get("url", ""))) or "a web page")]
    if tool == "WebSearch":
        return [Effect("send", "web search")]
    if tool in ("TodoWrite", "Task", "Agent", "ExitPlanMode", "AskUserQuestion", "Skill", "ToolSearch", "BashOutput", "KillShell"):
        return []
    if tool.startswith("mcp__"):
        server, _, action = tool[5:].partition("__")
        read = re.match(r"(get|list|search|read|fetch|find|query)_", action)
        return [Effect("live", f"{server}: {action}", "read from" if read else "may have changed"),
                Effect("send", server), *([] if read else [Effect("outside_tool", server)])]
    return [Effect("outside_tool", tool)]


# --------------------------------------------------------------------------- the receipt

_SECRET = re.compile(
    r"(?:AKIA|ASIA)[0-9A-Z]{16}|gh[pousr]_\w{20,}|github_pat_\w{20,}|glpat-[\w-]{20,}|sk-[\w-]{20,}|(?:sk|rk)_live_\w{16,}|"
    r"xox[abeoprs]-[\w-]{10,}|npm_\w{30,}|pypi-[\w-]{30,}|hf_\w{30,}|AIza[\w-]{35}|eyJ[\w-]{8,}\.[\w-]+\.[\w-]*|"
    r"(?i:(?:password|passwd|secret|token|api[_-]?key)[=:])[^\s/]+|(?<=://)[^\s/@]+:[^\s/@]+(?=@)|[\w.+-]+@[\w-]+\.[a-z]{2,}")


def safe(text: object, limit: int = 70) -> str:
    """One printable line with secrets and email addresses masked."""
    s = _SECRET.sub("[hidden]", str(text)[:2000])
    home = str(Path.home()).replace("\\", "/").rstrip("/")
    if home and s.startswith(home + "/"):
        s = "~" + s[len(home):]
    s = " ".join("".join(c if c.isprintable() else " " for c in s).split())
    return s if len(s) <= limit else "..." + s[-(limit - 3):]


def _absolute(path: str, cwd: str) -> str:
    """The path in full with forward slashes, or "" if it can't be known."""
    p = path.replace("\\", "/")
    if not p or any(c in p for c in "$%{}"):
        return ""
    if p == "~" or p.startswith("~/"):
        p = str(Path.home()).replace("\\", "/") + p[1:]
    elif p.startswith("~"):
        return ""
    if not (p.startswith("/") or re.match(r"[A-Za-z]:/", p)):
        if not cwd:
            return ""
        p = cwd.replace("\\", "/").rstrip("/") + "/" + p
    return posixpath.normpath(p)


def _inside(path: str, root: str) -> bool:
    a, b = path, posixpath.normpath(root.replace("\\", "/"))
    if re.match(r"[A-Za-z]:", b):
        a, b = a.lower(), b.lower()
    return a == b or a.startswith(b.rstrip("/") + "/")


def _times(c: Counter, limit: int = 6) -> str:
    text = ", ".join(f"{k} x{n}" if n > 1 else k for k, n in c.most_common(limit))
    return text + (f", and {len(c) - limit} more" if len(c) > limit else "")


def _group(paths: list[str], limit: int = 5) -> list[str]:
    """Each path once; past `limit`, counted by folder."""
    paths = list(dict.fromkeys(paths))
    if len(paths) <= limit:
        return [safe(p) for p in paths]
    folders = Counter((p.rsplit("/", 1)[0] + "/") if "/" in p else "./" for p in paths)
    rows = [f"{n} {'file' if n == 1 else 'files'} in {safe(f, 55)}" for f, n in folders.most_common(limit - 1)]
    left = len(paths) - sum(n for _, n in folders.most_common(limit - 1))
    return rows + ([f"{left} more elsewhere"] if left else [])


def _count(value: object) -> int:
    return value if isinstance(value, int) and value > 0 else 1


def _label(rec: dict) -> str:
    if rec.get("source") == "prompt":
        return "what you typed or pasted"
    return safe(rec.get("what") or "a tool's output", 40)


ASKED = " (RogueStop asked you; your answer isn't recorded)"


def receipt(s: Session, project: str = "") -> str:
    root = project or s.root or next((str(e["cwd"]) for e in s.events if e.get("cwd")), "")
    gone: dict[str, list[str]] = {"Deleted or moved away": [], "Written over": []}
    changed, outside, elsewhere, private, stopped = [], [], [], [], []
    found: Counter = Counter()
    hidden: Counter = Counter()
    leaked: Counter = Counter()
    live: Counter = Counter()
    sent: Counter = Counter()
    ran: Counter = Counter()
    opaque: Counter = Counter()
    unclear: Counter = Counter()
    undo, unsaved = [], 0

    for e in s.events:
        args = e.get("args") if isinstance(e.get("args"), dict) else {}
        decision = e.get("decision", "allow")
        did = effects(str(e.get("tool")), args, e.get("existed")) if e.get("tool") else []
        if args.get("cut"):
            did.append(Effect("unknown", "a command too long to read in full"))
        if "preview" in args:                       # the log cut a very long call short
            did.append(Effect("unknown", "a call too long to record"))
        if "kept" in e:
            k = e["kept"]
            if k.get("how") == "prompt stopped":
                stopped.append("your prompt: it had words from your private list")
            else:
                hidden[_label(k)] += _count(k.get("count"))
            continue
        if "leaked" in e:
            leaked[_label(e["leaked"])] += _count(e["leaked"].get("private"))
            continue
        if e.get("failed") and e.get("ran") is False and e.get("decision") != "block":
            continue                                # an edit that failed changed nothing
        if decision == "block" or e.get("ran") is False:
            why = "; ".join(f.get("message", "") for f in e.get("findings", [])[:1]) or "refused"
            who = next((d.what for d in did if d.kind == "run"), str(e.get("tool")))
            stopped.append(f"{safe(who, 20)}: {safe(why)}")
            continue
        unsure = ASKED if decision == "ask" and e.get("ran") is not True else ""
        cwd = str(e.get("cwd") or root)
        if e.get("failed"):
            unsure += " (the command reported an error)"
        for o in e.get("outside") or []:             # seen by the recorder; a change there is listed separately
            elsewhere.append((safe(o["path"]), _absolute(str(o["path"]), cwd), " (named in a command)" if o.get("guess") else ""))
        for d in did:
            full = _absolute(d.what, cwd) if d.path and not d.what.startswith("(") else ""
            shown = d.what
            if full and root and _inside(full, root):
                shown = posixpath.relpath(full, posixpath.normpath(root.replace("\\", "/")))
            elif full:
                shown = full
            if d.kind == "cd":
                cwd = _absolute(d.what, cwd)
                continue
            if d.kind == "read":
                if SECRET_FILE.search((full or d.what).replace("\\", "/")) or d.what == "environment variables":
                    private.append(safe(shown) + unsure)
            elif d.kind in ("delete", "overwrite", "write"):
                if d.kind == "delete":
                    gone["Deleted or moved away"].append(shown + unsure)
                elif d.kind == "overwrite":
                    gone["Written over"].append(shown + unsure)
                elif not (full and root and not _inside(full, root)):     # outside ones have their own section
                    changed.append(shown + unsure)
                if d.what.startswith("("):
                    continue
                if not full or not root:
                    unclear["a path that can't be placed"] += 1
                elif not _inside(full, root):
                    outside.append(full + unsure)
            elif d.kind == "make":
                if not full or not root:
                    unclear["a path that can't be placed"] += 1
                elif not _inside(full, root):
                    outside.append(full + unsure)
            elif d.kind == "live":
                live[f"{d.note} {safe(d.what, 45)}{unsure}"] += 1
            elif d.kind == "send":
                sent[safe(d.what, 40)] += 1
            elif d.kind == "run":
                ran[safe(d.what, 20)] += 1
            elif d.kind == "script":
                opaque[safe(d.what, 20)] += 1
            elif d.kind in ("unknown", "outside_tool"):
                unclear[safe(d.what, 40)] += 1
        for p in e.get("private") or []:            # spotted by whoever recorded the events; kinds and counts only
            if isinstance(p, dict):
                found[(safe(p.get("kind", "private data"), 30), safe(p.get("source", ""), 40))] += _count(p.get("count"))
        u = e.get("undo")
        if isinstance(u, dict):
            if u.get("id") and u.get("status") in ("saved", "partial"):
                part = ", only part of it" if u["status"] == "partial" else ""
                undo.append(f"roguestop undo {safe(u['id'], 12)}   ({int(u.get('files', 0))} saved{part})")
            else:
                unsaved += 1

    out = [f"SESSION RECEIPT  {safe(s.id, 12)}".rstrip(), ""]

    def section(title: str, rows: list[str], limit: int = 6) -> None:
        if rows:
            out.append(title)
            out.extend(f"  {r}" for r in rows[:limit])
            if len(rows) > limit:
                out.append(f"  and {len(rows) - limit} more")

    for title, paths in gone.items():
        section(title.upper(), _group(paths))
    section("CHANGED OUTSIDE YOUR PROJECT", _group(outside))
    section("LIVE OR REMOTE SYSTEMS", [f"{k}" + (f" x{n}" if n > 1 else "") for k, n in live.most_common()])
    section("YOUR PRIVATE WORDS REACHED THE MODEL", [f"{n} in {source}" for source, n in leaked.most_common()])
    where: dict[str, list[str]] = {}
    for (kind, source), n in found.items():
        where.setdefault(source, []).append(f"{n} {kind}")
    section("PRIVATE DATA SENT TO THE MODEL (pattern matches)",
            [f"{', '.join(k)}" + (f"  in {source}" if source else "") for source, k in where.items()])
    section("SECRET FILES READ", list(dict.fromkeys(private)))
    section("HIDDEN FROM THE MODEL", [f"{n} in {source}" for source, n in hidden.most_common()])
    # Paths already listed as changed outside are not repeated here.
    listed = {o.split(" (")[0] for o in outside}                # full paths
    section("OUTSIDE YOUR PROJECT, READ OR NAMED", list(dict.fromkeys(
        shown + note for shown, full, note in elsewhere if full not in listed)))
    section("STOPPED", [f"{k}" + (f" x{n}" if n > 1 else "") for k, n in Counter(stopped).most_common()], 5)

    reasons = []
    if opaque:
        reasons.append(f"ran code this can't see inside ({_times(opaque, 4)})")
    if unclear:
        reasons.append(f"effects unknown: {_times(unclear, 3)}")
    if not s.complete:
        reasons.append("the record of this session may have gaps")
    if not root:
        reasons.append("the project folder isn't recorded")
    if not outside and not live and not reasons and s.events:
        out.append("Nothing outside your project was changed.")
    elif reasons:
        out.append("CAN'T TELL" + (" WHAT ELSE CHANGED" if outside or live or any(gone.values()) else " IF ANYTHING OUTSIDE YOUR PROJECT CHANGED"))
        out.extend(f"  {r}" for r in reasons)
    if not s.events:
        out.append("No tool calls were recorded.")

    out.append("")
    if changed:
        rows = _group(changed)
        section(f"Files edited or created: {len(set(changed))}", rows)
    if ran:
        out.append(f"Commands run: {sum(ran.values())} ({_times(ran)})")
    if sent:
        out.append(f"Contacted: {_times(sent, 4)}")
    if undo:
        section("CAN BE UNDONE (newest first)", undo[::-1], 4)
    if unsaved:
        out.append(f"No copy was saved for {unsaved} call{'s' if unsaved > 1 else ''} that changed things.")
    if not undo and any(gone.values()):
        out.append("No copies of deleted or replaced files were recorded.")
    return "\n".join(out).rstrip() + "\n"


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Show what one agent session did.")
    home = os.environ.get("ROGUESTOP_HOME") or str(Path.home() / ".roguestop")
    ap.add_argument("log", nargs="?", default=str(Path(home) / "audit.jsonl"))
    ap.add_argument("--session", default="")
    ap.add_argument("--project", default="", help="project folder, if the log doesn't record it")
    a = ap.parse_args(argv)
    try:
        with open(a.log, encoding="utf-8", errors="replace") as fh:
            session = read_events(fh, a.session)
    except OSError as exc:
        print(f"Can't read the session record: {exc}", file=sys.stderr)
        return 1
    sys.stdout.write(receipt(session, a.project))
    return 0


if __name__ == "__main__":
    sys.exit(main())
