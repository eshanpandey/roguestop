"""What the user says is private, and a few secrets that are unmistakable.

The user writes a list in their home folder (~/.roguestop/private.txt), one thing per line:

    # folders and files
    ~/Documents/finance
    *.kdbx
    # words and phrases
    Northwind Traders
    5010 0234 5678

    private = load()
    check_call("Bash", {"command": "cat ~/Documents/finance/a.csv"}, cwd, private)   # would a tool call touch it?
    find_words(text, private)                                                       # is a listed word in this text?
    find_secrets(text, path)                                                        # keys, tokens, passwords in URLs

Standard library only, Python 3.10+. Results carry the line number of the list entry, never the private
words or a secret's value. Nothing is logged or stored. This reads what a call says it will do: it is a
warning for an agent that isn't trying to get round it, not a wall.
"""

from __future__ import annotations

import bisect
import fnmatch
import glob
import itertools
import os
import re
import shlex
import time
from dataclasses import dataclass, field
from pathlib import Path

__all__ = ["load", "check_call", "find_words", "find_secrets", "mask", "deny_rules", "list_path", "STARTER",
           "PrivateList", "Hit", "WordHit", "Secret", "Results"]

STARTER = """\
# Things your coding agent should keep away from. One per line. Lines starting with # are ignored.
#
# Folders and files:       ~/Documents/finance     *.kdbx     taxes.pdf
# Words and phrases:       a client's name, your address, an account number
# If a line is read the wrong way, start it with  file:  or  word:
"""

_MAX_LIST = 100_000       # bytes of the list file
_MAX_ENTRIES = 500
_MAX_CHARS = 2_000_000    # of text searched
_DOTS = "\u2022\u2022\u2022\u2022"


def list_path() -> Path:
    """The list lives in the home folder, so a repository can't bring its own or edit it with a commit."""
    return Path.home() / ".roguestop" / "private.txt"


# --------------------------------------------------------------------------- #
# Paths
# --------------------------------------------------------------------------- #

_HOME_VAR = re.compile(r"(?i)^(?:~|\$\{?HOME\}?|\$env:(?:USERPROFILE|HOME)|%USERPROFILE%)(?=/|$)")
_DRIVE = re.compile(r"(?i)^(?:/mnt/([a-z])|/([a-z]))(?=/|$)")
_ABSOLUTE = re.compile(r"(?i)^(?:/|[a-z]:)")


def _norm(path: str, base: str) -> str:
    """One spelling for a path: forward slashes, home expanded, made absolute, Windows habits undone."""
    p = path.replace("\\", "/").removeprefix("file://")
    p = _HOME_VAR.sub(lambda _: str(Path.home()).replace("\\", "/"), p, count=1)
    if os.name == "nt":
        p = _DRIVE.sub(lambda m: (m[1] or m[2]) + ":", p)        # Git Bash /c/..., WSL /mnt/c/...
    if not _ABSOLUTE.match(p):
        p = base.replace("\\", "/").rstrip("/") + "/" + p
    p = os.path.normpath(p).replace("\\", "/")
    if re.match(r"(?i)[a-z]:", p):
        # Windows opens "a.txt.", "a.txt " and "a.txt::$DATA" as a.txt.
        head, *rest = p.split("/")
        p = "/".join([head] + [s.split(":", 1)[0].rstrip(". ") or s for s in rest])
    return p


def _spellings(path: str, base: str) -> list[list[str]]:
    """The path as written and where its symlinks lead, each as lower-case parts."""
    plain = _norm(path, base)
    found = [plain]
    try:
        found.append(os.path.realpath(plain).replace("\\", "/"))
    except (OSError, ValueError):
        pass
    return [[s for s in p.casefold().split("/")] for p in dict.fromkeys(found)]


def _seg(name: str, pattern: str) -> bool:
    return name == pattern or (any(c in pattern for c in "*?[") and fnmatch.fnmatchcase(name, pattern))


@dataclass(frozen=True)
class _PathEntry:
    line: int
    forms: tuple = field(repr=False)     # each a tuple of lower-case parts
    anchored: bool = True                # False: may match anywhere in a path
    typed: str = field(default="", repr=False)      # with its own letter case, for deny rules

    def inside(self, parts: list[str]) -> bool:
        """Is the path this entry, or something under it?"""
        for form in self.forms:
            n = len(form)
            starts = (0,) if self.anchored else range(len(parts) - n + 1)
            if any(len(parts) - i >= n and all(_seg(parts[i + k], form[k]) for k in range(n)) for i in starts):
                return True
        return False

    def under(self, parts: list[str]) -> bool:
        """Is the entry somewhere below this folder?"""
        if not self.anchored:
            return False
        while len(parts) > 1 and not parts[-1]:          # "/" and "c:/" end in an empty part
            parts = parts[:-1]
        return any(len(form) > len(parts) and all(map(_seg, parts, form)) for form in self.forms)


def _path_entry(line: int, text: str) -> _PathEntry:
    text = text.strip().replace("\\", "/")
    stripped = text.rstrip("/") or "/"
    home = str(Path.home())
    if stripped.startswith("./"):
        stripped = "~/" + stripped[2:]
    if _HOME_VAR.match(stripped) or _ABSOLUTE.match(stripped):
        return _PathEntry(line, tuple(tuple(s) for s in _spellings(stripped, home)), True, _norm(stripped, home))
    return _PathEntry(line, (tuple(stripped.casefold().split("/")),), False, stripped)


# --------------------------------------------------------------------------- #
# The list
# --------------------------------------------------------------------------- #

_FILE_EXT = re.compile(r"(?i)^\S+\.(?:pdf|docx?|xlsx?|pptx?|csv|tsv|txt|md|json|ya?ml|toml|ini|env|pem|key|p12|pfx|kdbx|db|sqlite3?|sql|zip|7z|gz|tar|jpe?g|png|heic|eml|pst|ovpn|ppk)$")
_SEP = r"[\s_.,/\\-]"


def _looks_like_path(s: str) -> bool:
    if re.match(r"(?i)^(?:~|\$HOME|%USERPROFILE%|/|\\|\.{1,2}[/\\]|[a-z]:[/\\])", s) or s.endswith(("/", "\\")):
        return True
    if s.startswith(".") and " " not in s:
        return True
    if "/" in s or "\\" in s:
        if re.fullmatch(r"[\d/\\ -]+", s):                       # an account or reference number
            return False
        return " " not in s or (Path.home() / s.replace("\\", "/")).exists()
    return ("*" in s or "?" in s) and " " not in s or bool(_FILE_EXT.match(s))


def _word_pattern(word: str) -> str | None:
    """A pattern that finds `word` however it is spaced or cased, but not inside a longer word."""
    digits = re.sub(r"[ -]", "", word)
    if digits.isdigit():
        if len(digits) < 4:
            return None
        return r"(?<!\d)" + r"[ -]?".join(digits) + r"(?!\d)"
    parts = [p for p in re.split(_SEP + "+", word) if p]
    if len("".join(parts)) < 3:
        return None
    body = (_SEP + "{0,4}").join(map(re.escape, parts))
    return (r"(?<![^\W_])" if parts[0][0].isalnum() else "") + body + (r"(?![^\W_])" if parts[-1][-1].isalnum() else "")


class PrivateList:
    """What load() read. Printing it shows counts only, because the entries are private themselves."""

    def __init__(self) -> None:
        self.paths: list[_PathEntry] = []
        self.words: dict[int, str] = {}            # list line -> pattern
        self.problems: list[tuple[int, str]] = []  # (list line, why it was ignored); line 0 is the file itself
        self.exists = False
        self._combined: re.Pattern[str] | None = None

    def __repr__(self) -> str:
        return f"PrivateList({len(self.paths)} files or folders, {len(self.words)} words, {len(self.problems)} problems)"

    def add(self, line: int, raw: str) -> None:
        entry = raw.strip()
        if not entry or entry.startswith("#"):
            return
        if len(self.paths) + len(self.words) >= _MAX_ENTRIES or len(entry) > 500:
            self.problems.append((line, "too long" if len(entry) > 500 else "too many entries"))
            return
        kind = None
        for prefix in ("file:", "word:"):
            if entry.lower().startswith(prefix):
                kind, entry = prefix[:-1], entry[len(prefix):].strip()
        if len(entry) > 1 and entry[0] == entry[-1] and entry[0] in "\"'":       # "Copy as path" adds quotes
            entry = entry[1:-1]
        if kind == "file" or (kind is None and _looks_like_path(entry)):
            if not entry.strip("*?/\\. ~"):
                self.problems.append((line, "would match everything"))
                return
            self.paths.append(_path_entry(line, entry))
        else:
            pattern = _word_pattern(entry)
            if pattern is None:
                self.problems.append((line, "too short to search for"))
                return
            self.words[line] = pattern
        self._combined = None

    def combined(self) -> re.Pattern[str] | None:
        if self._combined is None and self.words:
            ordered = sorted(self.words.items(), key=lambda kv: -len(kv[1]))
            self._combined = re.compile("|".join(f"(?P<L{n}>{p})" for n, p in ordered), re.IGNORECASE)
        return self._combined


def load(path: str | os.PathLike[str] | None = None) -> PrivateList:
    """Read the list. A missing file gives an empty list; an unreadable one says so in `.problems`."""
    out = PrivateList()
    try:
        with open(path or list_path(), "rb") as f:
            data = f.read(_MAX_LIST + 1)
    except FileNotFoundError:
        return out
    except OSError:
        out.exists = True
        out.problems.append((0, "the list could not be read"))
        return out
    out.exists = True
    if len(data) > _MAX_LIST:
        out.problems.append((0, "the list is too large; the end was ignored"))
        data = data[:_MAX_LIST]
    # Notepad and PowerShell save UTF-16 or add a mark at the start.
    text = data.decode("utf-16" if data[:2] in (b"\xff\xfe", b"\xfe\xff") else "utf-8-sig", errors="replace")
    for number, line in enumerate(text.splitlines(), 1):
        out.add(number, line)
    return out


def deny_rules(private: PrivateList) -> list[str]:
    """Claude Code deny rules for the listed files, for the user to add to ~/.claude/settings.json."""
    rules = [f"Read(~/.roguestop/private.txt)", f"Edit(~/.roguestop/private.txt)"]
    home = str(Path.home()).replace("\\", "/").split("/")
    for entry in private.paths:
        parts = entry.typed.split("/")
        if not entry.anchored:
            spec = "//**/" + "/".join(parts)
        elif [p.casefold() for p in parts[:len(home)]] == [p.casefold() for p in home]:
            spec = "~/" + "/".join(parts[len(home):])
        else:
            drive = re.fullmatch(r"(?i)([a-z]):", parts[0])
            spec = "//" + "/".join([drive[1].lower()] + parts[1:] if drive else parts[1:])
        for rule in (spec, spec + "/**"):
            rules += [f"Read({rule})", f"Edit({rule})"]
    return rules


# --------------------------------------------------------------------------- #
# Listed words in text
# --------------------------------------------------------------------------- #

@dataclass(frozen=True)
class WordHit:
    list_line: int     # which line of private.txt
    start: int
    end: int
    line: int          # line of the text, 1-based
    preview: str       # never the word


class Results(list):
    """A list, plus whether everything was looked at."""

    complete: bool = True


def find_words(text: str, private: PrivateList, *, limit: int = 100, time_limit: float = 0.5) -> Results:
    out = Results()
    pattern = private.combined()
    if pattern is None or not isinstance(text, str):
        return out
    deadline = time.monotonic() + time_limit
    if len(text) > _MAX_CHARS:
        out.complete = False
    newlines = [m.start() for m in re.finditer("\n", text[:_MAX_CHARS])]
    step, overlap = 8_000, 2_500
    seen = 0
    for base in range(0, min(len(text), _MAX_CHARS), step):
        if time.monotonic() > deadline:
            out.complete = False
            break
        for m in pattern.finditer(text, base, min(base + step + overlap, _MAX_CHARS)):
            if m.start() >= base + step:
                break
            if m.start() < seen:
                continue
            seen = m.end()
            n = int(m.lastgroup[1:])
            out.append(WordHit(n, m.start(), m.end(), bisect.bisect_left(newlines, m.start()) + 1,
                               f"{_DOTS} (private list line {n})"))
            if len(out) >= limit:
                out.complete = False
                return out
    return out


def mask(value: object, private: PrivateList, _depth: int = 0) -> tuple[object, int]:
    """A copy of `value` (text, or dicts and lists of it) with listed words and secrets blanked, and how many.

    Text that could not be searched to the end is blanked whole.
    """
    if isinstance(value, str):
        words, secrets = find_words(value, private, limit=10_000), find_secrets(value, limit=10_000)
        if not (words.complete and secrets.complete):
            return "[withheld: too large to check]", 1
        spans = sorted([(w.start, w.end, f"[private, list line {w.list_line}]") for w in words]
                       + [(s.start, s.end, f"[{s.kind}]") for s in secrets])
        out, done, count = [], 0, 0
        for start, end, label in spans:
            if start >= done:
                out += [value[done:start], label]
                count += 1
            done = max(done, end)
        return "".join(out) + value[done:], count
    if _depth < 12 and isinstance(value, (dict, list, tuple)):
        total = 0
        items = []
        for key, item in value.items() if isinstance(value, dict) else enumerate(value):
            key, a = mask(key, private, _depth + 1) if isinstance(value, dict) else (key, 0)
            item, b = mask(item, private, _depth + 1)
            items.append((key, item))
            total += a + b
        return (dict(items) if isinstance(value, dict) else [item for _, item in items]), total
    return (value, 0) if value is None or isinstance(value, (bool, int, float)) else ("[withheld]", 1)


# --------------------------------------------------------------------------- #
# Would a tool call touch a listed file?
# --------------------------------------------------------------------------- #

@dataclass(frozen=True)
class Hit:
    kind: str          # "file", "folder_search", "private_list", "word", "unchecked"
    list_line: int     # 0 when it isn't about one line
    message: str       # safe to show: names no private word or path


_MESSAGES = {
    "file": "Would open or change something on your private list (line {n})",
    "folder_search": "Would search or copy a folder that holds something on your private list (line {n})",
    "private_list": "Would read or change your private list itself",
    "word": "Carries a word from your private list (line {n})",
    "unchecked": "Too large to check against your private list",
}
_MAX_COMMAND = 20_000
_BREAKS = {";", "&&", "||", "|", "&", "(", ")", "|&", ";;"}
_RECURSIVE_ALWAYS = {"rg", "ag", "ack", "find", "fd", "tree", "du", "rsync", "tar", "robocopy", "xcopy", "compress-archive", "git-grep"}
_RECURSIVE_WITH = {"grep": "rR", "egrep": "rR", "fgrep": "rR", "cp": "rRa", "scp": "r", "zip": "r", "ls": "R", "chmod": "R", "chown": "R",
                   "rm": "rR", "get-childitem": None, "gci": None, "dir": None, "ls.exe": None, "copy-item": None, "remove-item": None,
                   "findstr": None, "7z": None, "aws": None, "gsutil": None, "mv": None}
_SEARCHES_HERE = {"rg", "ag", "ack", "find", "fd", "tree", "du", "grep", "egrep", "fgrep", "get-childitem", "gci", "findstr", "tar", "zip"}
_HEREDOC = re.compile(r"<<-?[ \t]*(['\"]?)([A-Za-z_]\w{0,40})\1([^\n]{0,500})\n(.*?)(?:\n[ \t]*\2[ \t]*(?=\n|$)|\Z)", re.S)
_SHELL_WORD = re.compile(r"(?<![\w.-])(?:sh|bash|zsh|dash|pwsh|powershell|ssh|source)(?![\w-])")
_QUOTED = re.compile(r"""["']([^"'\n]{1,400})["']""")


def _recursive(program: str, args: list[str]) -> bool:
    if program in _RECURSIVE_ALWAYS:
        return True
    if program not in _RECURSIVE_WITH:
        return False
    flags = _RECURSIVE_WITH[program]
    if flags is None:
        return program == "mv" or any(a.lower() in ("-recurse", "-r", "/s", "/e", "--recursive", "sync") for a in args)
    return any(a == "--recursive" or (a.startswith("-") and not a.startswith("--") and set(a) & set(flags)) or a.lower() == "-recurse" for a in args)


def _words_of(command: str, powershell: bool) -> list[str]:
    if powershell or re.search(r"(?i)(?:\b[a-z]:|~|%USERPROFILE%|\$env:\w+)\\", command):
        command = command.replace("\\", "/")           # a Windows path, not an escape
    command = command.replace("\\\n", " ").replace("\n", " ; ")
    try:
        lex = shlex.shlex(command, posix=True, punctuation_chars=True)
        lex.whitespace_split = True
        return list(lex)
    except ValueError:                                  # an unbalanced quote
        return [w.strip("\"'") for w in re.split(r"[\s<>]+|([;|&()])", command) if w]


# A `.roguestop` (or the view's folder) that is plainly under some other folder: a written-out path or the temp folder.
_UNDER = re.compile(r"""(?i)(?<![^\s"'=(])((?:[a-z]:|%TEMP%|\$env:TEMP|\$\{?TMPDIR\}?)?[\\/](?:[^\s"'`;|&<>*?$%]*[\\/])?|(?![.~$%\\/-])(?:[^\s"'`;|&<>*?$%:~\\/]+[\\/])+)"""
                    r"""(?:\.roguestop|\.claude[\\/]sharing-view)[\\/][^\s"'`;|&<>]*""")


def without_elsewhere(command: str) -> str:
    """The command with paths to copies of our files in other folders taken out, so they are not mistaken for the
    real ones. Anything that could be the home folder (~, a variable, a bare or `..` path) is left in."""
    home = os.path.realpath(Path.home())

    def swap(m: re.Match[str]) -> str:
        folder = m[1].replace("\\", "/")
        if folder.startswith(("//", "/proc/")) or ".." in folder.split("/"):
            return m[0]
        folder = folder.rstrip("/") or "/"
        if re.match(r"(?i)^(?:%TEMP%|\$env:TEMP|\$\{?TMPDIR)", folder):
            return "elsewhere"
        if not re.match(r"(?i)^(?:/|[a-z]:)", folder):          # relative: not if it ends at the home folder's name
            return m[0] if folder.split("/")[-1].casefold() == os.path.basename(home).casefold() else "elsewhere"
        if os.name == "nt":
            folder = re.sub(r"(?i)^(?:/mnt)?/([a-z])(?=/|$)", r"\1:", folder)
        try:
            if os.path.samefile(folder, home):
                return m[0]
        except OSError:
            pass
        same = os.path.normcase(os.path.realpath(folder)).casefold() == os.path.normcase(home).casefold()
        return m[0] if same else "elsewhere"

    return _UNDER.sub(swap, command)


class _Checker:
    def __init__(self, private: PrivateList, cwd: str) -> None:
        self.private, self.hits = private, {}
        self.dirs = [_norm(cwd or os.getcwd(), str(Path.home()))]
        self.list_entry = _path_entry(0, str(list_path()).replace("\\", "/"))
        self.list_folder = _norm(str(list_path().parent), "/").casefold().split("/")

    def hit(self, kind: str, line: int = 0) -> None:
        self.hits.setdefault((kind, line), Hit(kind, line, _MESSAGES[kind].format(n=line)))

    def path(self, text: str, search: bool = False) -> None:
        """Check one path. With `search`, also whether anything listed lies below it."""
        if not text or len(text) > 1000 or "\0" in text:
            return
        for base in self.dirs:
            for parts in _spellings(text, base):
                if self.list_entry.inside(parts):
                    self.hit("private_list")
                for entry in self.private.paths:
                    if entry.inside(parts):
                        self.hit("file", entry.line)
                    elif search and entry.under(parts):
                        self.hit("folder_search", entry.line)
                if search and parts == self.list_folder:
                    self.hit("private_list")

    def word_of_command(self, word: str, search: bool) -> bool:
        """Check a word of a shell command. True if it named a path."""
        candidates = [word]
        if "=" in word:
            candidates.append(word.split("=", 1)[1])
        if word[:2] in ("-o", "-f"):
            candidates.append(word[2:])
        if '"' in word or "'" in word:                         # python -c "open('...')"
            candidates += _QUOTED.findall(word[:4000])
        named = False
        for c in candidates:
            c = c.strip().lstrip("<>@")
            if not c or c.startswith("-") or len(c) > 1000 or "\n" in c:
                continue
            slashed = "/" in c or c.startswith(("~", "$HOME", "%"))
            if "://" in c and not c.startswith("file://"):
                continue
            if any(ch in c for ch in "*?["):
                named |= self.glob(c, search)
                continue
            # A bare word is a path only if it exists, or has the shape of a listed file (cat vault.kdbx).
            if not slashed and not any(os.path.lexists(os.path.join(d, c)) for d in self.dirs):
                if not any(not e.anchored and e.inside([c.casefold()]) for e in self.private.paths) or "." not in c:
                    continue
            named = True
            self.path(c, search)
        return named

    def glob(self, word: str, search: bool) -> bool:
        self.path(word, search)                 # `cat *.kdbx` names a listed pattern even if nothing matches
        matched = False
        for base in self.dirs:
            full = _norm(word, base)
            fixed = re.split(r"[*?\[]", full, maxsplit=1)[0].rsplit("/", 1)[0] or "/"
            if "**" in word:
                self.path(fixed, True)
                return True
            if full.count("*") + full.count("?") > 6:
                continue
            for found in itertools.islice(glob.iglob(full), 200):
                matched = True
                self.path(found, search)
        return matched

    def shell(self, command: str, powershell: bool, depth: int = 0) -> None:
        if len(command) > 5 * _MAX_COMMAND:               # mostly a long heredoc, or not worth parsing
            self.hit("unchecked")
            command = command[:5 * _MAX_COMMAND]
        if re.search(r"(?i)\.roguestop\b[^\n]{0,80}private\.txt|private\.txt[^\n]{0,80}\.roguestop", without_elsewhere(command)):
            self.hit("private_list")
        bodies: list[str] = []

        def take(m: re.Match[str]) -> str:
            before = command[command.rfind("\n", 0, m.start()) + 1:m.start()]
            if _SHELL_WORD.search(before + m[3]):
                return m[0]                                   # a shell runs it: read it as commands
            bodies.append(m[4])
            return command[m.start():m.start(4)]

        if "<<" in command:
            command = _HEREDOC.sub(take, command)
        # What another program is fed: look for paths written out in it, not for commands.
        for body in bodies:
            for quoted in _QUOTED.findall(body)[:500]:
                if ("/" in quoted or quoted.startswith("~")) and "://" not in quoted and len(quoted) < 500:
                    self.path(quoted)
        if len(command) > _MAX_COMMAND:
            self.hit("unchecked")
            command = command[:_MAX_COMMAND]
        words = _words_of(command, powershell)
        segment: list[str] = []
        for word in words[:2000] + [";"]:
            if word not in _BREAKS:
                segment.append(word)
                continue
            self.segment(segment, powershell, depth)
            segment = []

    def segment(self, words: list[str], powershell: bool, depth: int) -> None:
        while words and (re.match(r"\w+=", words[0]) or words[0] in ("sudo", "env", "time", "nohup", "command", "then", "do", "{")):
            if "=" in words[0]:
                self.word_of_command(words[0], False)
            words = words[1:]
        if not words:
            return
        program = words[0].replace("\\", "/").rsplit("/", 1)[-1].lower().removesuffix(".exe")
        args = words[1:]
        # A command inside a command: bash -c "...", eval "...", "$(cat x)", `cat x`.
        if depth < 2:
            runs = program in ("sh", "bash", "zsh", "dash", "pwsh", "powershell", "cmd", "eval", "ssh", "su")
            for word in words[:200]:
                if runs and " " in word:
                    self.shell(word, powershell or program in ("pwsh", "powershell"), depth + 1)
                elif "$(" in word or "`" in word:
                    for inner in re.findall(r"\$\(([^()]{1,2000})\)|`([^`]{1,2000})`", word[:4000]):
                        self.shell(inner[0] or inner[1], powershell, depth + 1)
        if program == "git" and "grep" in args[:3]:
            program = "git-grep"
        if program in ("cd", "pushd", "set-location", "sl", "chdir"):
            target = next((a for a in args if not a.startswith("-")), "~")
            moved = _norm(target, self.dirs[-1])
            self.path(moved)
            self.dirs = (self.dirs + [moved])[-4:]
            return
        search = _recursive(program, args)
        # The first plain argument of grep and rg is what to look for, not where.
        pattern_at = -1
        if program in ("grep", "egrep", "fgrep", "rg", "ag", "ack", "git-grep", "findstr") and not any(
                a in ("-e", "-f", "--regexp", "--files") for a in args):
            skip = 2 if program == "git-grep" else 1          # past "grep" in "git grep"
            plain = [i for i, w in enumerate(words) if i >= skip and not w.startswith("-")]
            pattern_at = plain[0] if plain else -1
        named = False
        for i, word in enumerate(words):
            if i == pattern_at:
                self.word_of_command(word, False)
            else:
                named |= self.word_of_command(word, search and i > 0)
        # `rg secret` and `grep -r secret` with no folder search the one they are in.
        if search and program in _SEARCHES_HERE | {"git-grep"} and not named:
            self.path(".", True)


_PATH_KEY = re.compile(r"(?i)path|file|dir|folder|uri|source|destination|target|cwd|root")


def _strings(value: object, key: str = "", depth: int = 0):
    if isinstance(value, str):
        yield key, value
    elif depth < 6 and isinstance(value, dict):
        for k, v in value.items():
            yield from _strings(v, str(k), depth + 1)
    elif depth < 6 and isinstance(value, (list, tuple)):
        for v in value[:500]:
            yield from _strings(v, key, depth + 1)


def check_call(tool: str, args: dict, cwd: str, private: PrivateList) -> list[Hit]:
    """Would this tool call touch something listed, or carry a listed word? An empty list means nothing seen."""
    check = _Checker(private, cwd)
    name = tool.lower()
    args = args if isinstance(args, dict) else {}
    command = next((args[k] for k in ("command", "cmd", "script") if isinstance(args.get(k), str)), None)
    if command is not None:
        check.shell(command, "powershell" in name or "pwsh" in name)
    elif name in ("read", "write", "edit", "multiedit", "notebookedit", "notebookread", "ls"):
        for key in ("file_path", "notebook_path", "path"):
            if isinstance(args.get(key), str):
                check.path(args[key])
    elif name in ("grep", "glob"):
        root = args.get("path") if isinstance(args.get("path"), str) else "."
        # Glob takes its folder in the pattern too: Glob("~/Documents/**/*.csv").
        if name == "glob" and isinstance(args.get("pattern"), str):
            pattern = args["pattern"]
            full = pattern if re.match(r"(?i)^(?:~|/|[a-z]:)", pattern) else root.rstrip("/\\") + "/" + pattern
            check.glob(full, False)
            root = re.split(r"[*?\[{]", full, maxsplit=1)[0].rsplit("/", 1)[0] or "/"
        check.path(root, True)
    else:
        for key, value in itertools.islice(_strings(args), 1000):
            if "\n" not in value and (_PATH_KEY.search(key) or re.match(r"(?i)^(?:~[/\\]|file://|[a-z]:[/\\]|/)", value)):
                check.path(value, bool(re.search(r"search|grep|list|glob|zip|archive|upload|sync", name)))
    if private.words:
        for _, value in itertools.islice(_strings(args), 1000):
            found = find_words(value, private, time_limit=0.2)
            for w in found:
                check.hit("word", w.list_line)
            if not found.complete and not found:
                check.hit("unchecked")
    return list(check.hits.values())


# --------------------------------------------------------------------------- #
# Secrets that need no list
# --------------------------------------------------------------------------- #

@dataclass(frozen=True)
class Secret:
    kind: str
    start: int
    end: int
    line: int
    preview: str

_TOKEN_KINDS = (
    ("aws_key_id", r"(?:AKIA|ASIA)[0-9A-Z]{16}(?![0-9A-Z])"),
    ("github_token", r"gh[pousr]_[A-Za-z0-9]{36,255}|github_pat_[A-Za-z0-9_]{40,255}"),
    ("gitlab_token", r"glpat-[A-Za-z0-9_-]{20,255}"),
    ("anthropic_key", r"sk-ant-[A-Za-z0-9_-]{20,255}"),
    ("openai_key", r"sk-(?:proj|svcacct|admin)-[A-Za-z0-9_-]{20,255}|sk-or-[A-Za-z0-9_-]{20,255}|sk-[A-Za-z0-9]{32,255}"),
    ("stripe_key", r"(?:sk|rk)_live_[A-Za-z0-9]{16,255}|whsec_[A-Za-z0-9+/]{24,255}"),
    ("razorpay_key", r"rzp_live_[A-Za-z0-9]{14,40}"),
    ("slack_token", r"xox[abeoprs]-[A-Za-z0-9-]{10,255}|xapp-[A-Za-z0-9-]{20,255}|https://hooks\.slack\.com/services/T\w{6,20}/B\w{6,20}/\w{20,40}"),
    ("package_token", r"npm_[A-Za-z0-9]{36}|pypi-[A-Za-z0-9_-]{50,255}|hf_[A-Za-z0-9]{30,255}"),
    ("api_token", r"SG\.[A-Za-z0-9_-]{16,80}\.[A-Za-z0-9_-]{16,80}|dop_v1_[a-f0-9]{64}"),
)
_TOKEN = re.compile(r"(?<![A-Za-z0-9_-])(?:" + "|".join(f"(?P<{k}>{p})" for k, p in _TOKEN_KINDS) + ")")
_TOKEN_HINTS = ("AKIA", "ASIA", "gh", "github_pat_", "glpat-", "sk-", "sk_live_", "rk_live_", "whsec_", "rzp_", "xox", "xapp-",
                "hooks.slack", "npm_", "pypi-", "hf_", "SG.", "dop_v1_")

_KEY_BEGIN = re.compile(r"-----BEGIN [A-Z0-9 ]{0,40}PRIVATE KEY(?: BLOCK)?-----")
_KEY_BODY = re.compile(r"(?:\\r|\\n|[\s\"'+,]|[A-Za-z][A-Za-z-]{1,20}: [^\n]{0,80}\n){0,200}[A-Za-z0-9+/]{40}")

_KEY_BEGIN = re.compile(r"-----BEGIN [A-Z0-9 ]{0,40}PRIVATE KEY(?: BLOCK)?-----")
_KEY_BODY = re.compile(r"(?:\\r|\\n|[\s\"'+,]|[A-Za-z][A-Za-z-]{1,20}: [^\n]{0,80}\n){0,200}[A-Za-z0-9+/]{40}")
_URL_LOGIN = re.compile(
    r"(?<![A-Za-z0-9+.-])(?P<scheme>[a-zA-Z][a-zA-Z0-9+.-]{1,20})://(?P<user>[^\s:/@\"'`]{0,100}):(?P<pw>[^\s@/\"'`]{1,200})@(?P<host>[^\s/:\"'`?#]{1,200})")
_STAND_IN = re.compile(r"(?i)example|sample|dummy|placeholder|change[_-]?me|your|redacted|fake|secret|passw|xxxx|\*\*\*|\.\.\.|[<>{}$%]|1234567|abcdefg")
_LOCAL_HOST = re.compile(r"(?i)^(?:localhost|127\.|0\.0\.0\.0|\[|db$|host|postgres$|mysql$|redis$|mongo|proxy)|example|\.local$|\.test$|\.invalid$")


def find_secrets(text: str, path: str | None = None, *, limit: int = 50, time_limit: float = 0.5) -> Results:
    """Keys and tokens with a shape of their own, private keys, and passwords inside server addresses.

    Deliberately few: no guessing from names like `password =`, and nothing about people. `path` is accepted so
    that callers can pass it; these shapes mean the same in any file.
    """
    out = Results()
    if not isinstance(text, str):
        return out
    deadline = time.monotonic() + time_limit
    if len(text) > _MAX_CHARS:
        text, out.complete = text[:_MAX_CHARS], False
    newlines = [m.start() for m in re.finditer("\n", text)]
    found: dict[int, Secret] = {}

    def add(kind: str, start: int, end: int, preview: str) -> None:
        if len(found) >= limit:
            out.complete = False
        else:
            found.setdefault(start, Secret(kind, start, end, bisect.bisect_left(newlines, start) + 1, preview))

    public = {"aws_key_id": 4, "github_token": 4, "gitlab_token": 6, "anthropic_key": 7, "openai_key": 3, "stripe_key": 3,
              "razorpay_key": 9, "slack_token": 4, "package_token": 3, "api_token": 3}
    for base in range(0, len(text), 16_000):
        if time.monotonic() > deadline:
            out.complete = False
            break
        piece = text[base:base + 16_600]
        if any(h in piece for h in _TOKEN_HINTS):
            for m in _TOKEN.finditer(piece):
                v = m[0]
                if m.start() >= 16_000 or _STAND_IN.search(v) and not v.startswith("xox") or len(set(v[-16:])) <= 4:
                    continue
                if not any(c.isdigit() for c in v) or v.lower() == v and v.startswith("sk-") and v[3:].replace("-", "").isalpha():
                    continue
                add(m.lastgroup, base + m.start(), base + m.end(), f"{v[:public[m.lastgroup]]}{_DOTS} ({len(v)} characters)")
        if "PRIVATE KEY" in piece:
            for m in _KEY_BEGIN.finditer(piece):
                # A marker with no key after it is code that looks for keys, or documentation.
                at = base + m.end()
                if m.start() < 16_000 and _KEY_BODY.match(text, at, at + 2000):
                    stop = text.find("-----END", at, at + 20_000)
                    add("private_key", base + m.start(), stop if stop >= 0 else at, f"private key {_DOTS}")
        if "://" in piece:
            for m in _URL_LOGIN.finditer(piece):
                pw = m["pw"]
                if (m.start() >= 16_000 or len(pw) < 6 or _STAND_IN.search(pw) or _LOCAL_HOST.search(m["host"])
                        or pw.lower() == m["user"].lower() or len(set(pw)) <= 3):
                    continue
                add("url_password", base + m.start("pw"), base + m.end("pw"),
                    f"{m['scheme'].lower()} address with a password ({len(pw)} characters)")
    out.extend(sorted(found.values(), key=lambda s: s.start))
    return out
