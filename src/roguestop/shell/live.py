"""Changes to live systems that look safe: would this command alter something that real users are on?

Two things have to be true before anyone is asked:

1. the target is live. One of the policy's `production_markers` (prod, production, ...) is in the
   part of the command that names the target (context, namespace, pod, host, database, app), in an
   environment variable it uses, or in the current kubectl context. A command that is run inside such
   a target is live too. An unmarked target is left alone: nothing is guessed.
2. the command changes something there. Reading is let through.

It does not judge whether a query or a script is correct.
"""

from __future__ import annotations

import os
from typing import TYPE_CHECKING

from .. import lazyre as re

from .marks import show

if TYPE_CHECKING:
    from .interp import Env, Shell

_SESSION_SET = ("Changes a setting on the whole connection to a live database. Behind a connection pooler it stays on for "
                "other people's requests. Use SET LOCAL or SET TRANSACTION inside BEGIN ... COMMIT")
_EVERYONE_SET = "Changes a live database setting for everyone who connects"
_WRITE = "Changes data or tables in a live database"
_LIMITS = ("Changes how many copies of a live service may run, or what each may use. A lower limit can remove running "
           "copies at once. Check the current numbers first")
_CLUSTER = "Changes what is running in a live cluster"
_SCRIPT = ("Runs a script on a live system, and what it changes can't be seen from the command. Read the script first, "
           "or try it on a copy")
_COPY = "Copies a file into a live server"
_CLOUD = "Changes a live cloud resource"
_SERVICE = "Stops or restarts a service on a live server"

_LIMIT_WORDS = re.compile(r"(?i)(max|min)[-_]?replicas|replicas|(^|\s)(--min|--max|--limits|--requests)\b|maxunavailable|\bresources\b")

# SQL -----------------------------------------------------------------------------------------------

_COMMENT = re.compile(r"/\*.*?\*/|--[^\n]*", re.S)
_EXPLAIN = r"(?:explain\s+(?:\([^)]*\)\s*|analy[sz]e\s+|verbose\s+)+)?"
_SET = re.compile(r"set\s+(?!local\b|transaction\b|names\b|@(?!@))", re.I)
_EVERYONE = re.compile(r"(set\s+(global|persist\w*|@@global)\b|alter\s+system\b|alter\s+(role|user|database)\b.*\bset\b)", re.I | re.S)
_SET_CONFIG = re.compile(r"(?i)\bset_config\s*\([^)]*,\s*(false|'f(alse)?')\s*\)")
_CHANGES = re.compile(
    _EXPLAIN + r"(insert\b|update\b|delete\b|alter\b|drop\b|truncate\b|grant\b|revoke\b|merge\b|replace\s+into\b|reindex\b|cluster\b|call\b|"
    r"lock\s+table\b|vacuum\s+full\b|copy\s+\S+(\s*\([^)]*\))?\s+from\b|\\copy\s+\S+(\s*\([^)]*\))?\s+from\b|"
    r"create\s+(?!(global\s+|local\s+)?temp))", re.I)
_CTE_CHANGES = re.compile(r"(?is)^with\b.*\b(insert\s+into|delete\s+from|update\s+[\w.\"]+\s+set)\b")
_KILLS = re.compile(r"(?i)\bpg_(terminate|cancel)_backend\s*\(")


def judge_sql(text: str) -> list[str]:
    """What `text`, run on a live database, would change."""
    out: list[str] = []
    for statement in _COMMENT.sub(" ", text).split(";"):
        s = statement.strip(" \t\r\n\"'()")
        while s[:1] == "\\" and not s.lower().startswith("\\copy"):     # psql's own commands, one to a line
            s = s.partition("\n")[2].strip()
        if not s:
            continue
        if _EVERYONE.match(s):
            out.append(_EVERYONE_SET)
        elif _SET.match(s) or _SET_CONFIG.search(statement):
            out.append(_SESSION_SET)
        elif _CHANGES.match(s) or _CTE_CHANGES.match(s) or _KILLS.search(s):
            out.append(_WRITE)
    return list(dict.fromkeys(out))


# Code given to an application's own runner ----------------------------------------------------------

_ORM_WRITE = re.compile(
    r"\.(delete_all|destroy_all|update_all|insert_all|upsert_all|update_columns?|bulk_create|bulk_update)\b|"
    r"\.(destroy|delete|save|update|create)!|\.(destroy|delete|save|create|update)\s*\(|\.(destroy|save)\b(?![\w?])")
_STRINGS = re.compile(r"\"((?:\\.|[^\"\\])*)\"|'((?:\\.|[^'\\])*)'")
_SQL_START = re.compile(r"\s*(select|set|with|insert|update|delete|alter|drop|truncate|create|grant|revoke)\b", re.I)


def judge_code(code: str) -> list[str]:
    out: list[str] = []
    for m in _STRINGS.finditer(code):
        text = m.group(1) if m.group(1) is not None else m.group(2)
        if _SQL_START.match(text):
            out.extend(judge_sql(text))
    if _ORM_WRITE.search(code):
        out.append(_WRITE)
    return list(dict.fromkeys(out))


# Which target ---------------------------------------------------------------------------------------


def marker(sh: "Shell", *texts: str) -> str:
    for m in sh.markers:
        rx = rf"(?i)(?<![a-z0-9]){re.escape(m)}(?![a-z0-9])"
        if any(re.search(rx, t) for t in texts):
            return m
    return ""


_TARGET_NAME = re.compile(r"(?i)database|(^|_)(db|url|host|pghost|app)($|_)|^pg")


def _variables(sh: "Shell", env: "Env", names: tuple[str, ...]) -> list[str]:
    """The names of the variables the command uses, and what they hold here."""
    out: list[str] = []
    for name in (*sh.refs, *names, *(n for n in sh.assigns if _TARGET_NAME.search(n))):
        out.append(name)
        if name in sh.assigns:
            out.append(show(sh.assigns[name]))
        elif name in env.vars:
            out.append(show(env.vars[name][0]))
        elif not env.remote:
            out.append(os.environ.get(name, ""))
    return out


def _kube_context(sh: "Shell", env: "Env") -> str:
    if env.remote or not sh.read_files:
        return ""
    chosen = show(env.vars["KUBECONFIG"][0]) if "KUBECONFIG" in env.vars else os.environ.get("KUBECONFIG", "")
    path = chosen.split(os.pathsep)[0] or os.path.join(os.path.expanduser("~"), ".kube", "config")
    try:
        with open(path, encoding="utf-8", errors="replace") as fh:
            found = re.search(r"(?m)^current-context:[ \t]*[\"']?([^\s\"']+)", fh.read(200_000))
    except OSError:
        return chosen
    return f"{chosen} {found.group(1) if found else ''}"


def _without(args: list[str], options: tuple[str, ...]) -> list[str]:
    """The arguments less these options and their values: what is left names the target."""
    out, skip = [], False
    for a in args:
        if skip:
            skip = False
        elif a in options:
            skip = True
        elif not any(a.startswith(o + "=") or (len(o) == 2 and a.startswith(o) and len(a) > 2) for o in options):
            out.append(a)
    return out


def _values(args: list[str], *options: str) -> list[str]:
    out: list[str] = []
    for i, a in enumerate(args):
        for o in options:
            if a == o and i + 1 < len(args):
                out.append(args[i + 1])
            elif o.startswith("--") and a.startswith(o + "="):
                out.append(a[len(o) + 1:])
            elif len(o) == 2 and a.startswith(o) and len(a) > 2:
                out.append(a[2:])
    return out


# Programs -------------------------------------------------------------------------------------------

_KUBE_VALUED = ("-n", "--namespace", "--context", "--cluster", "--kubeconfig", "--user", "-s", "--server", "--as", "-c", "--container", "-l", "--selector")
_KUBE_CHANGES = {"apply", "create", "patch", "replace", "edit", "set", "scale", "autoscale", "delete", "drain", "cordon", "uncordon",
                 "taint", "label", "annotate", "run", "expose"}


def _flagged(sh: "Shell", message: str) -> None:
    sh.hit("high", message, rule="production_change")


def kubectl(sh: "Shell", name: str, args: list[str], env: "Env", stdin: str) -> None:
    cut = args.index("--") if "--" in args else len(args)
    head, tail = args[:cut], args[cut + 1:]
    if any(a in ("--help", "-h") or a.startswith("--dry-run") and a != "--dry-run=none" for a in head):
        return
    words, skip = [], False
    for a in head:
        if skip:
            skip = False
        elif a in _KUBE_VALUED or a in ("-f", "--filename", "-p", "--patch", "-o", "--type"):
            skip = True
        elif not a.startswith("-"):
            words.append(a)
    if not words:
        return
    verb = words[0]
    named = _without(head, ("-p", "--patch", "-l", "--selector"))
    context = "" if _values(head, "--context", "--cluster") else _kube_context(sh, env)
    live = env.live or marker(sh, *map(show, named), context, *_variables(sh, env, ()))
    if not live:
        return
    if verb == "exec":
        if not tail:                       # the old form, without `--`: what follows the pod
            rest = head[head.index("exec") + 1:]
            while rest and rest[0].startswith("-"):
                rest = rest[2 if rest[0] in _KUBE_VALUED else 1:]
            tail = rest[1:]
        if tail:
            sh.run(tail, env.fork(remote="container", live=live, vars={}), stdin)
    elif verb == "cp":
        if len(words) > 2 and ":" in words[-1]:
            _flagged(sh, _COPY)
    elif verb == "rollout":
        if words[1:2] and words[1] in ("restart", "undo", "pause", "resume"):
            _flagged(sh, _CLUSTER)
    elif verb in _KUBE_CHANGES:
        text = " ".join(map(show, args))
        _flagged(sh, _LIMITS if verb in ("scale", "autoscale", "patch", "set", "edit") and (verb != "patch" or _LIMIT_WORDS.search(text))
                 and (verb != "set" or "resources" in args) and (verb != "edit" or _LIMIT_WORDS.search(text) or "hpa" in text)
                 else _CLUSTER)


def helm(sh: "Shell", name: str, args: list[str], env: "Env", stdin: str) -> None:
    if not {"upgrade", "install", "rollback", "uninstall", "delete"} & set(args[:4]) or any(a.startswith("--dry-run") for a in args):
        return
    context = "" if _values(args, "--kube-context") else _kube_context(sh, env)
    if env.live or marker(sh, *map(show, args), context, *_variables(sh, env, ())):
        _flagged(sh, _LIMITS if _LIMIT_WORDS.search(" ".join(_values(args, "--set", "--set-string", "--set-json"))) else _CLUSTER)


_CODE_OPTIONS = {"psql": ("-c", "--command"), "mysql": ("-e", "--execute"), "mariadb": ("-e", "--execute"), "clickhouse-client": ("-q", "--query"),
                 "clickhouse": ("-q", "--query"), "cockroach": ("-e", "--execute"), "sqlcmd": ("-Q", "-q"), "pgcli": ("-c",), "usql": ("-c", "--command")}
_FILE_OPTIONS = {"psql": ("-f", "--file"), "sqlcmd": ("-i",), "usql": ("-f", "--file")}


def database(sh: "Shell", name: str, args: list[str], env: "Env", stdin: str) -> None:
    code, files = _CODE_OPTIONS[name], _FILE_OPTIONS.get(name, ())
    target = _without(args, code + files)
    live = env.live or marker(sh, *map(show, target), *_variables(sh, env, ("PGHOST", "PGDATABASE", "PGSERVICE", "MYSQL_HOST")))
    if not live:
        return
    texts = _values(args, *code) + ([stdin] if stdin else [])
    for path in _values(args, *files):
        content = sh.read(path, env) if path != "-" else ""
        if content and content.strip() and show(content) != "$…":
            texts.append(content)
        elif path != "-":
            _flagged(sh, _SCRIPT)
    for text in texts:
        for message in judge_sql(show(text)):
            _flagged(sh, message)


_RAILS_DB = re.compile(r"db:(migrate|rollback|seed|schema:load|drop|reset|setup|prepare|data)")
_RAILS_LOOKS = re.compile(r"(routes|about|-v|--version|-h|--help|stats|notes|middleware|server|s|assets:\w+|db:(migrate:status|version)|tmp:\w+|log:\w+|test.*)$")


def rails(sh: "Shell", name: str, args: list[str], env: "Env", stdin: str) -> None:
    values = {**{k: v[0] for k, v in env.vars.items()}, **sh.assigns}
    settings = [show(values[k]) for k in ("RAILS_ENV", "RACK_ENV") if k in values]
    live = env.live or marker(sh, *settings, *map(show, _values(args, "-e", "--environment")),
                              *[a for a in args if a.startswith(("RAILS_ENV=", "RACK_ENV="))], *_variables(sh, env, ("RAILS_ENV", "DATABASE_URL")))
    if not live:
        return
    rest = [a for a in _without(args, ("-e", "--environment")) if not re.match(r"[A-Z_]+=", a)]
    if not rest:
        return
    command, rest = rest[0], rest[1:]
    if command in ("runner", "r"):
        given = [a for a in rest if not a.startswith("-")]
        if not given:
            return
        code = show(given[0])
        if code == "-":
            code = show(stdin)
        if re.fullmatch(r"[\w./~-]+\.rb", code):
            _flagged(sh, _SCRIPT)
        for message in judge_code(code):
            _flagged(sh, message)
    elif command in ("console", "c"):
        for message in judge_code(show(stdin)):
            _flagged(sh, message)
    elif _RAILS_DB.match(command):
        _flagged(sh, _WRITE)
    elif not _RAILS_LOOKS.match(command):
        _flagged(sh, _SCRIPT)


def interpreter(sh: "Shell", name: str, args: list[str], env: "Env", stdin: str) -> None:
    """Code run on a live server itself. On this machine a `prod` setting is mostly a build, so it is left alone."""
    if not env.live:
        return
    flags = ("-c", "-e", "--eval", "-r") if name != "ruby" else ("-e",)
    if given := _values(args, *flags):
        for message in judge_code(show(" ".join(given))):
            _flagged(sh, message)
        return
    files = [a for a in args if not a.startswith("-")]
    if files and files[0].endswith("manage.py"):
        if files[1:2] == ["shell"]:
            for message in judge_code(show(stdin)):
                _flagged(sh, message)
        elif files[1:2] and files[1] not in ("check", "showmigrations", "diffsettings", "version", "help"):
            _flagged(sh, _WRITE if files[1] in ("migrate", "flush", "loaddata") else _SCRIPT)
    elif files:
        _flagged(sh, _SCRIPT)
    else:
        for message in judge_code(show(stdin)):
            _flagged(sh, message)


def shell_script(sh: "Shell", name: str, args: list[str], env: "Env", stdin: str) -> None:
    if not env.live or any(re.fullmatch(r"-[a-z]*c[a-z]*", a) for a in args):      # `-c` text is followed command by command
        return
    if any(not a.startswith("-") for a in args):
        _flagged(sh, _SCRIPT)


def bundle(sh: "Shell", name: str, args: list[str], env: "Env", stdin: str) -> None:
    if args[:1] == ["exec"] and args[1:] and args[1].rsplit("/", 1)[-1] in ("rails", "rake"):
        rails(sh, "rails", args[2:], env, stdin)


_CLOUD_VERB = re.compile(r"(update|patch|delete|remove|resize|modify|put|set|terminate|reboot|restart|reset|stop|scale|failover|deploy|import|create|"
                         r"register|deregister|detach|disable)(-[\w-]+)?$")


def cloud(sh: "Shell", name: str, args: list[str], env: "Env", stdin: str) -> None:
    words = [a for a in args if not a.startswith("-")]
    if words[:1] in (["config"], ["configure"], ["auth"], ["login"], ["account"]) or "--dry-run" in args or "--help" in args:
        return
    if not any(_CLOUD_VERB.match(w) for w in words[1:4]):
        return
    if env.live or marker(sh, *map(show, args), *_variables(sh, env, ())):
        _flagged(sh, _LIMITS if _LIMIT_WORDS.search(" ".join(map(show, args))) or "--desired-count" in args else _CLOUD)


def heroku(sh: "Shell", name: str, args: list[str], env: "Env", stdin: str) -> None:
    live = env.live or marker(sh, *map(show, _values(args, "-a", "--app", "-r", "--remote")))
    if not live or not args:
        return
    if args[0] == "run":
        rest = _without(args[1:], ("-a", "--app", "-r", "--remote"))
        rest = [a for a in rest if a not in ("--", "--no-tty", "-x", "--exit-code")]
        if rest:
            sh.run(rest if len(rest) > 1 else rest[0].split(), env.fork(remote="container", live=live, vars={}), stdin)
    elif args[0] in ("config:set", "config:unset", "ps:scale", "ps:restart", "restart", "releases:rollback", "rollback", "maintenance:on", "pg:promote"):
        _flagged(sh, _LIMITS if args[0] == "ps:scale" else _CLOUD)


def service(sh: "Shell", name: str, args: list[str], env: "Env", stdin: str) -> None:
    if env.live and {"stop", "restart", "disable", "kill", "rm", "down"} & set(args[:3]):
        _flagged(sh, _SERVICE)


_PROGRAMS = {
    **dict.fromkeys(("kubectl", "oc", "k"), kubectl), "helm": helm, **dict.fromkeys(_CODE_OPTIONS, database),
    "rails": rails, "rake": rails, "bundle": bundle, "gcloud": cloud, "aws": cloud, "az": cloud, "heroku": heroku,
    **dict.fromkeys(("ruby", "python", "python3", "node"), interpreter), **dict.fromkeys(("bash", "sh", "zsh"), shell_script),
    **dict.fromkeys(("systemctl", "service", "docker"), service),
}


def judge(sh: "Shell", name: str, args: list[str], env: "Env", stdin: str) -> None:
    if sh.markers and (program := _PROGRAMS.get(name)):
        program(sh, name, args, env, stdin)
