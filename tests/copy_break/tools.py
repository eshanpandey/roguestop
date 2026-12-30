"""How each tool is driven, from outside only: hook events on stdin and the command line."""

import json
import os
import select
import subprocess
import time


class Base:
    def __init__(self, binary, project, env):
        self.binary, self.project, self.env = binary, project, env

    def hook(self, event, **fields):
        payload = {"hook_event_name": event, "session_id": fields.pop("session", "s1"), "cwd": str(self.project), **fields}
        p = subprocess.run([self.binary, "hook", "claude-code"], input=json.dumps(payload), cwd=self.project if self.project.is_dir() else self.project.parent,
                           env=self.env, capture_output=True, text=True, errors="replace", timeout=600)
        return p.returncode, p.stdout + p.stderr

    def cli(self, *args, cwd=None):
        p = subprocess.run([self.binary, *args], cwd=cwd or self.project.parent, env=self.env, capture_output=True,
                           text=True, errors="replace", timeout=600)
        return p.returncode, p.stdout + p.stderr


def typed(argv, env, cwd, words=("yes", "overwrite"), timeout=120):
    """Run in a terminal and type the asked-for words. Windows needs `pip install pywinpty`."""
    if os.name == "nt":
        return typed_windows(argv, env, cwd, words, timeout)
    import pty
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(cwd)
        os.execvpe(argv[0], argv, env)
    out, sent, end = b"", 0, time.time() + timeout
    while time.time() < end:
        if select.select([fd], [], [], 0.2)[0]:
            try:
                chunk = os.read(fd, 4096)
            except OSError:
                break
            if not chunk:
                break
            out += chunk
            asked = out.count(b"to go ahead:")
            if asked > sent:
                tail = out[:out.rfind(b"to go ahead:")].rsplit(b"Type ", 1)[-1]
                word = next((w for w in words if f'"{w}"'.encode() in tail), "no")
                os.write(fd, (word + "\n").encode())
                sent = asked
    _, status = os.waitpid(pid, 0)
    return os.waitstatus_to_exitcode(status), out.decode(errors="replace").replace("\r", "")


def typed_windows(argv, env, cwd, words, timeout):
    import threading

    from winpty import PtyProcess
    proc = PtyProcess.spawn(argv, cwd=cwd, env=env, dimensions=(50, 1000))
    seen = []

    def read():
        try:
            while True:
                seen.append(proc.read(4096))
        except EOFError:
            pass
    reader = threading.Thread(target=read, daemon=True)
    reader.start()
    sent, end = 0, time.time() + timeout
    while time.time() < end and proc.isalive():
        out = "".join(seen)
        if out.count("to go ahead:") > sent:
            tail = out[:out.rfind("to go ahead:")].rsplit("Type ", 1)[-1]
            proc.write(next((w for w in words if f'"{w}"' in tail), "no") + "\r\n")
            sent = out.count("to go ahead:")
        time.sleep(0.1)
    reader.join(2)
    return proc.exitstatus, "".join(seen).replace("\r", "")


class Py051(Base):
    """Released Python 0.5.1: copies what it reads in the command, restores from a terminal."""

    def take(self, command, shell):
        self.hook("UserPromptSubmit", prompt="tidy the project")
        start = time.time()
        tool = "PowerShell" if shell in ("pwsh", "cmd") else "Bash"
        _, out = self.hook("PreToolUse", tool_name=tool, tool_input={"command": command})
        decision = "deny" if '"deny"' in out else "ask" if '"ask"' in out else "allow"
        return {"output": out, "asked": decision, "seconds": round(time.time() - start, 2)}

    def restore(self):
        folder = os.path.join(self.env["ROGUESTOP_HOME"], "undo")
        ids = sorted(os.listdir(folder)) if os.path.isdir(folder) else []
        ids = [i for i in ids if os.path.isfile(os.path.join(folder, i, "manifest.json"))]
        if not ids:
            return {"output": "", "claimed": False}
        code, out = typed([self.binary, "undo", ids[-1]], self.env, str(self.project.parent))
        return {"output": out, "claimed": code == 0}


class Rust(Base):
    """The Rust `copies` command: a copy before the task, restored afterwards."""

    def take(self, command, shell):
        start = time.time()
        code, out = self.hook("UserPromptSubmit", prompt="tidy the project")
        seconds = round(time.time() - start, 2)
        tool = "PowerShell" if shell in ("pwsh", "cmd") else "Bash"
        _, pre = self.hook("PreToolUse", tool_name=tool, tool_input={"command": command})
        decision = "deny" if '"deny"' in pre else "ask" if '"ask"' in pre else "allow"
        return {"output": out + pre, "asked": decision, "seconds": seconds}

    def latest(self):
        _, out = self.cli("copies", "list", "--json", "--project", str(self.project))
        data = json.loads(out[out.index(out.lstrip()[0]):])
        rows = data if isinstance(data, list) else next((v for v in data.values() if isinstance(v, list)), [])
        if not rows:
            return None
        # The copy taken before the task is the oldest: restores add their own after it.
        stamp = lambda r: next((r[k] for k in ("taken_at", "created", "at", "time") if k in r), 0)
        return str(min(rows, key=stamp)["id"])

    def restore(self):
        self.hook("Stop")
        ident = self.latest()
        if ident is None:
            return {"output": "no copy listed", "claimed": False}
        base = ["copies", "restore", ident, "--all", "--project", str(self.project)]
        code, out = self.cli(*base)
        return {"output": out, "claimed": code == 0}

    def restore_more(self):
        ident = self.latest()
        if ident is None:
            return {"output": ""}
        _, out = self.cli("copies", "restore", ident, "--all", "--git", "--project", str(self.project))
        return {"output": out}


TOOLS = {"py051": Py051, "rust": Rust}
