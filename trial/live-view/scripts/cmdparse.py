"""A light reading of shell command text: which files it reads, which paths it names, and a shorter label.
These are guesses from the text. A script can do anything its command line does not show."""
import glob, os, re

COMMAND_TOOLS = ("Bash", "PowerShell", "Monitor")
READERS = {"cat", "head", "tail", "less", "more", "bat", "nl", "tac", "wc", "xxd", "od", "base64", "strings",
           "sort", "uniq", "cut", "diff", "grep", "egrep", "fgrep", "rg", "sed", "awk", "jq",
           "get-content", "gc", "type", "select-string", "sls", "import-csv"}
PATTERN_FIRST = {"grep", "egrep", "fgrep", "rg", "sed", "awk", "jq", "select-string", "sls"}
# Flags whose next word is a value, not a file.
VALUED = {"head": {"-n", "-c"}, "tail": {"-n", "-c"}, "cut": {"-d", "-f", "-c"}, "sort": {"-k", "-t", "-o"},
          "grep": {"-e", "-f", "-m", "-A", "-B", "-C"}, "egrep": {"-e", "-m", "-A", "-B", "-C"},
          "fgrep": {"-e", "-m", "-A", "-B", "-C"}, "rg": {"-e", "-m", "-A", "-B", "-C", "-g", "-t"},
          "sed": {"-e", "-f"}, "awk": {"-F", "-v", "-f"}, "jq": {"--arg", "--argjson"}}
POWERSHELL_VALUED = {"-totalcount", "-head", "-first", "-tail", "-encoding", "-pattern", "-delimiter", "-context"}
START = re.compile(r"(?i)^(?:~|/|\.\.(?:[\\/]|$)|[a-z]:[\\/]|\$env:(?:USERPROFILE|HOME)\b|\$\{?HOME\}?|%USERPROFILE%)")
HOME = re.compile(r"(?i)^(\$env:USERPROFILE|\$env:HOME|\$\{HOME\}|\$HOME|%USERPROFILE%|~)(?=[\\/]|$)")

def segments(command):
    """Split on ; && || | & and new lines that are not inside quotes. Returns (text, separator before it)."""
    command = re.sub(r"<<-?\s*(['\"]?)(\w+)\1([^\n]*)\n.*?(?:\n\s*\2(?=\n|$)|$)", r"\3", command[:20_000], flags=re.S)
    out, buf, quote, sep, i = [], "", "", "", 0
    while i < len(command):
        c = command[i]
        if quote:
            buf += c
            if c == quote:
                quote = ""
        elif c == "\\" and command[i + 1:i + 2] in ("'", '"', " ", ";", "|", "&"):
            buf += command[i:i + 2]
            i += 1
        elif c in "\"'":
            quote = c
            buf += c
        elif c in ";|\n&" and not (c == "&" and (buf.endswith((">", "<")) or command[i + 1:i + 2] == ">" or not buf.strip())):
            step = command[i:i + 2] if command[i:i + 2] in ("&&", "||") else c
            if buf.strip():
                out.append((buf.strip(), sep))
            buf, sep = "", step
            i += len(step) - 1
        else:
            buf += c
        i += 1
    if buf.strip():
        out.append((buf.strip(), sep))
    return out

def tokens(segment, powershell):
    """Words of one command with their quotes removed. Redirections come out as their own word."""
    pattern = (r'"[^"]*"|\'(?:\'\'|[^\'])*\'|[<>]+&?|[^\s"\'<>]+' if powershell else
               r'"(?:\\.|[^"\\])*"|\'[^\']*\'|[<>]+&?|\\[\'" ;|&]|[^\s"\'<>\\]+|\\')
    out, word, end = [], "", -1
    for m in re.finditer(pattern, segment):
        t = m.group()
        if t[0] in "<>" or (word and m.start() != end):
            if word:
                out.append(word)
            word = ""
        if t[0] in "<>":
            out.append(t)
        elif t[0] == '"' and len(t) > 1:
            word += t[1:-1]
        elif t[0] == "'" and len(t) > 1:
            word += t[1:-1].replace("''", "'") if powershell else t[1:-1]
        else:
            word += t[1:] if len(t) == 2 and t[0] == "\\" else t
        end = m.end()
    if word:
        out.append(word)
    return out

def resolve(path, base):
    """A path as the shell would see it, made absolute. Git Bash writes C:\\x as /c/x."""
    home = os.path.expanduser("~")
    path = HOME.sub(lambda _: home, path)
    if os.name == "nt":
        path = re.sub(r"^/([A-Za-z])(?=/|$)", r"\1:", path)
    return os.path.normpath(os.path.join(base, path))

def walk(tool, command, cwd):
    """(program, arguments, redirection targets, folder) for each command, following `cd`."""
    powershell, here = tool == "PowerShell", cwd
    for text, _ in segments(command):
        words, redirect, plain, expect = tokens(text, powershell), [], [], None
        for w in words:
            if expect:
                redirect.append((expect, w))
                expect = None
            elif w[0] in "<>":
                if plain and plain[-1] in ("1", "2"):
                    plain.pop()
                expect = w
            else:
                plain.append(w)
        while plain and (re.match(r"^\w+=", plain[0]) or plain[0] in ("sudo", "env", "time", "nohup", "command", "&", "then", "do", "{")):
            plain = plain[1:]
        if not plain:
            continue
        program = plain[0].replace("\\", "/").rsplit("/", 1)[-1].lower()
        program = program[:-4] if program.endswith(".exe") else program
        yield program, plain[1:], redirect, here
        if program in ("cd", "pushd", "set-location", "sl"):
            target = next((a for a in plain[1:] if not a.startswith("-")), "~")
            here = resolve(target, here)

def reads(tool, command, cwd):
    """Files the command text says it reads, and that exist. A guess."""
    found = []
    for program, args, redirect, here in walk(tool, command, cwd):
        names = [t for op, t in redirect if op == "<"]
        if program in READERS:
            plain, skip = [], False
            for a in args:
                if skip:
                    skip = False
                elif a.startswith("-"):
                    skip = a in VALUED.get(program, ()) or (tool == "PowerShell" and a.lower() in POWERSHELL_VALUED)
                else:
                    plain.append(a)
            if program in PATTERN_FIRST and not any(a in ("-e", "-f") or a.lower() == "-pattern" for a in args):
                plain = plain[1:]
            names += plain
        for name in names:
            for part in name.split(",") if tool == "PowerShell" else [name]:
                if not part or len(part) > 500 or "\n" in part:
                    continue
                full = resolve(part, here)
                try:
                    matches = glob.glob(full)[:20] if any(c in part for c in "*?") else [full]
                    found += [p for p in matches if os.path.isfile(p) and p not in found]
                except (OSError, ValueError):
                    pass
    return found[:30]

def named_paths(tool, command, cwd):
    """Paths written in the command that are absolute, start at home, or go up a folder."""
    found = []
    for program, args, redirect, here in walk(tool, command, cwd):
        for word in args + [t for _, t in redirect]:
            inner = [word] + re.findall(r"""["']([^"'\n]{1,400})["']""", word[:4000] if " " in word and "(" in word else "")
            if "=" in word:
                inner.append(word.split("=", 1)[1])
            for w in inner:
                if 2 < len(w) <= 500 and "\n" not in w and "(" not in w[:1] and START.match(w):
                    if w.startswith(("/dev/", "/usr/", "/bin/")):
                        continue
                    full = resolve(w, here)
                    if full not in found:
                        found.append(full)
    return found[:20]

def short(command):
    """The command without the plumbing agents add: stream redirects and exit status echoes."""
    out = []
    for text, sep in segments(command):
        text = re.sub(r"\s*(?<![\w\"'])(?:2>&1|1>&2|(?:[12&*])?>\s*(?:/dev/null|\$null))(?![\w\"'])", "", text).strip()
        noise = re.match(r"(?i)^(?:echo|printf|write-host|write-output)\b", text) and re.search(r"\$\?|\$LASTEXITCODE|[=\-#*]{3}", text) \
            and not re.search(r">|`|\$\(", text)
        if not text or noise:
            continue
        out.append(("" if not out else " | " if sep == "|" else f" {sep} " if sep in ("&&", "||", "&") else " ; ") + text)
    return "".join(out) or command.strip()
