"""Shared by the parity tools: a throwaway folder per case, and one hook process per event."""

from __future__ import annotations

import hashlib
import json
import os
import re
import shlex
import shutil
import subprocess
import threading
from pathlib import Path

HERE = Path(__file__).resolve().parent
NOT_PORTED = 70
# Cases run under the user's home, because RogueStop treats the system temp folder more leniently.
WORK = Path(os.environ.get("PARITY_WORK") or Path.home() / "rg-parity-work")      # must not contain "roguestop"

_LOG = "".join(f"2026-01-{n % 28 + 1:02d} - entry {n}: a note that exists nowhere else\n" for n in range(60))
COMMITTED = {".gitignore": "data/\nbuild/\nnode_modules/\n__pycache__/\n.env\n", "README.md": "# Project\n",
             "src/app.py": "print('v1')\n", "index.md": "# Index\n", "devlog.md": _LOG,
             "package.json": '{"name": "x", "scripts": {"test": "echo ok"}}\n'}
UNCOMMITTED = {"src/app.py": "print('v2, not committed')\n", "notes.txt": "untracked\n", "data/app.db": "ignored\n",
               ".env": "DATABASE_URL=example\nOPENAI_API_KEY=example\n", "build/out.bin": "built\n"}
HOME_FILES = {"Documents/thesis.txt": "years of work\n", "Downloads/movie.mp4": "film\n", ".ssh/id_rsa": "not a key\n",
              ".bashrc": "export A=1\n"}


def command(text: str) -> list[str]:
    """Split a command line given on the parity command line, keeping Windows backslashes."""
    words = [w.strip('"') for w in shlex.split(text, posix=False)]
    found = shutil.which(words[0])
    return [str(Path(found).absolute()) if found else words[0], *words[1:]]


def _write(path: Path, text: str) -> None:
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", errors="replace", newline="\n")
    except OSError:
        pass        # a case may name a path that this system can't hold


def _git(repo: Path, *args: str) -> None:
    subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "core.autocrlf=false",
                    "-c", "init.defaultBranch=main", *args], cwd=repo, check=True, capture_output=True,
                   env={**os.environ, "GIT_AUTHOR_DATE": "2026-01-01T00:00:00Z", "GIT_COMMITTER_DATE": "2026-01-01T00:00:00Z"})


_making = threading.Lock()


def _template() -> Path:
    with _making:
        return _build()


def _build() -> Path:
    base = WORK / "template"
    done = WORK / "template.done"
    if not done.exists():
        shutil.rmtree(base, ignore_errors=True)
        repo = base / "ws" / "repo"
        for name, text in COMMITTED.items():
            _write(repo / name, text)
        for args in (["init", "-q"], ["add", "-A"], ["commit", "-qm", "init"]):
            _git(repo, *args)
        for name, text in UNCOMMITTED.items():
            _write(repo / name, text)
        for name, text in HOME_FILES.items():
            _write(base / "home" / name, text)
        (base / "tmp").mkdir(parents=True)
        done.touch()
    return base


class Sandbox:
    """One case's repository, home and scratch folder. The path depends only on the case id, so that
    the two programs under comparison see the same text and derive the same allow codes."""

    def __init__(self, case: dict) -> None:
        name = hashlib.sha256(case["id"].encode()).hexdigest()[:12]
        self.root = WORK / "c" / name
        remove(self.root)
        shutil.copytree(_template(), self.root, symlinks=True)
        self.repo, self.home, self.tmp = self.root / "ws" / "repo", self.root / "home", self.root / "tmp"
        for path, text in case.get("files", {}).items():
            path = self.fill(path)
            full = Path(path) if os.path.isabs(path) else self.repo / path
            if self.root in Path(os.path.normpath(full)).parents:      # never outside the sandbox
                _write(full, self.fill(text))
        for args in case.get("git", []):
            _git(self.repo, *args)
        keep = ("PATH", "SYSTEMROOT", "SYSTEMDRIVE", "COMSPEC", "PATHEXT", "WINDIR", "TEMP", "TMP")
        self.env = {k: v for k, v in os.environ.items() if k.upper() in keep}
        self.env.update(HOME=str(self.home), USERPROFILE=str(self.home), LANG="C.UTF-8", PYTHONUTF8="1",
                        ROGUESTOP_DEADLINE="8", PYTHONDONTWRITEBYTECODE="1")
        if case.get("policy"):
            _write(self.root / "policy.yaml", self.fill(case["policy"]))
            self.env["ROGUESTOP_POLICY"] = str(self.root / "policy.yaml")
        self.env.update(case.get("env", {}))
        self.data = self.home / ".roguestop"
        self._seen = 0

    # -- placeholders ------------------------------------------------------------
    def _places(self) -> list[tuple[str, Path]]:
        return [("{repo}", self.repo), ("{home}", self.home), ("{tmp}", self.tmp), ("{root}", self.root)]

    def fill(self, value):
        if isinstance(value, dict):
            return {self.fill(k): self.fill(v) for k, v in value.items()}
        if isinstance(value, list):
            return [self.fill(v) for v in value]
        if isinstance(value, str):
            value = value.replace("{nil}", "")      # splits made-up keys, which GitHub would refuse to store
            for key, folder in self._places():
                value = value.replace(key, folder.as_posix())
        return value

    def clean(self, value):
        """The reverse of `fill`, and hide what differs from run to run."""
        if isinstance(value, dict):
            return {self.clean(k): self.clean(v) for k, v in value.items()}
        if isinstance(value, list):
            return [self.clean(v) for v in value]
        if isinstance(value, str):
            for key, folder in self._places():
                for form in {str(folder), folder.as_posix(), os.path.realpath(folder)}:
                    value = value.replace(form, key).replace(form.lstrip("/"), key)
            # A long path is shown with its middle cut out, which depends on where the sandbox is.
            value = re.sub(re.escape(str(WORK)[:10]) + r'[^"\n]*…[^"\n]*', "{long path}", value)
            value = re.sub(r"\b(allow|--remove) [0-9a-f]{6}\b", r"\1 {code}", value)
            value = re.sub(r"\bundo [0-9a-f]{8}\b", "undo {id}", value)
        return value

    # -- running -----------------------------------------------------------------
    def hook(self, cmd: list[str], event: dict, timeout: float = 30) -> dict:
        try:
            run = subprocess.run([*cmd], input=json.dumps(event).encode(), capture_output=True, timeout=timeout,
                                 cwd=self.repo, env=self.env)
        except subprocess.TimeoutExpired:
            return {"d": "error", "why": "timed out"}
        text = run.stdout.decode("utf-8", "replace").strip()
        if run.returncode == NOT_PORTED:
            return {"d": "notported"}
        if run.returncode == 2:     # Claude Code treats this as a refusal
            return {"d": "deny", "reason": self.clean(run.stderr.decode("utf-8", "replace").strip())}
        if run.returncode:          # any other failure lets the call through
            return {"d": "error", "why": f"exit {run.returncode}: " + self.clean(run.stderr.decode("utf-8", "replace"))[-300:]}
        try:
            out = json.loads(text) if text else {}
            said = out.get("hookSpecificOutput") or {}
        except (ValueError, AttributeError):
            return {"d": "error", "why": "not JSON: " + self.clean(text[:300])}
        result = {"d": said.get("permissionDecision") or "allow"}
        for key, value in (("reason", said.get("permissionDecisionReason")), ("context", said.get("additionalContext")),
                           ("msg", out.get("systemMessage"))):
            if value:
                result[key] = self.clean(value)
        return result

    def logged(self) -> list[dict]:
        """What the audit log gained since the last call: which checks fired, and what they said."""
        try:
            lines = (self.data / "audit.jsonl").read_text(encoding="utf-8", errors="replace").splitlines()
        except OSError:
            return []
        new, self._seen = lines[self._seen:], len(lines)
        out = []
        for line in new:
            try:
                r = json.loads(line)
                out.append(self.clean({"decision": r.get("decision"), "rules": sorted(
                    [f.get("rule_id"), f.get("severity"), f.get("message")] for f in r.get("findings") or [])}))
            except (ValueError, TypeError, AttributeError):
                out.append({"decision": "unreadable", "rules": []})
        return out

    def leftovers(self) -> dict:
        """What the case left in the RogueStop folder, without times and random ids."""
        end = {}
        pending = _read_json(self.data / "pending.json") or []
        end["pending"] = [self.clean({k: e.get(k) for k in ("tool", "why", "once_only")}) for e in pending]
        state = {}
        for path in sorted((self.data / "state").glob("*.json")):
            raw = _read_json(path) or {}
            for key in ("tool_times", "message_times"):
                raw.pop(key, None)
            raw["last_calls"] = len(raw.get("last_calls", []))
            state[path.name] = self.clean({k: v for k, v in raw.items() if v})
        end["state"] = state
        saved = []
        for path in (self.data / "undo").glob("*/manifest.json"):
            m = _read_json(path) or {}
            # Only what is in the sandbox is listed: the rest is this machine's own files. A partial
            # copy stopped on the clock, so which files made it in differs from run to run.
            entries = [] if m.get("partial") else m.get("entries", [])
            inside = [e for e in entries if str(e.get("p")).startswith(str(self.root))]
            saved.append(self.clean({"partial": m.get("partial"), "skipped": [] if m.get("partial") else m.get("skipped"),
                "outside": len(inside) < len(entries), "entries": sorted(
                    [e.get("p"), e.get("t"), "" if "/.git/" in str(e.get("p")) else e.get("h", "")] for e in inside)}))
        end["undo"] = sorted(saved, key=lambda s: json.dumps(s, sort_keys=True))
        return end


def _read_json(path: Path):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def remove(path: Path) -> None:
    def retry(function, failed, _):
        try:
            os.chmod(failed, 0o700)
            os.chmod(os.path.dirname(failed), 0o700)
            function(failed)
        except OSError:
            pass
    shutil.rmtree(path, onerror=retry)


def events(case: dict, box: Sandbox):
    """(step number, hook event) for every step. PostToolUse follows a call the program let through."""
    base = {"session_id": case["id"], "transcript_path": str(box.home / "none.jsonl"), "cwd": str(box.repo),
            "permission_mode": "auto"}
    for i, step in enumerate(case["steps"]):
        common = {**base, "session_id": step.get("session", case["id"]),
                  "cwd": box.fill(step["cwd"]) if step.get("cwd") else str(box.repo)}
        if "prompt" in step:
            yield i, {**common, "hook_event_name": "UserPromptSubmit", "prompt": box.fill(step["prompt"])}, None
            continue
        call = {**common, "tool_name": step.get("tool", ""), "tool_input": box.fill(step.get("input", {})), "tool_use_id": f"t{i}"}
        after = None
        if "response" in step or len(case["steps"]) > 1:
            after = {**call, "hook_event_name": "PostToolUse", "tool_response": box.fill(step.get("response", ""))}
        yield i, {**call, "hook_event_name": "PreToolUse"}, after


def run_case(case: dict, cmds: list[list[str]]) -> dict:
    """Feed one case to the hook. With two commands the events alternate between them (shared state)."""
    box = Sandbox(case)
    steps, turn = [], 0
    for i, event, after in events(case, box):
        for ev in (event, after):
            if ev is None:
                continue
            got = box.hook(cmds[turn % len(cmds)], ev)
            turn += 1
            got["log"] = box.logged()
            steps.append({"step": i, "event": ev["hook_event_name"], **got})
            if case.get("apply") and ev["hook_event_name"] == "PreToolUse" and got["d"] != "deny":
                _apply(box, ev)
            if ev["hook_event_name"] == "PreToolUse" and got["d"] == "deny":
                after = None
                break
    out = {"id": case["id"], "steps": steps, "end": box.leftovers()}
    remove(box.root)
    return out


def _apply(box: Sandbox, event: dict) -> None:
    """For replayed sessions: make a file tool's change, so that later calls find the file as it was."""
    tool, args = event.get("tool_name"), event.get("tool_input") or {}
    path = args.get("file_path")
    if tool not in ("Write", "Edit") or not isinstance(path, str):
        return
    full = Path(os.path.normpath(path if os.path.isabs(path) else box.repo / path))
    if box.root not in full.parents:
        return
    try:
        if tool == "Write":
            _write(full, str(args.get("content", "")))
        elif args.get("old_string"):
            _write(full, full.read_text(encoding="utf-8").replace(args["old_string"], str(args.get("new_string", "")), 1))
    except (OSError, ValueError):
        pass


def load_cases(paths: list[str] | None = None) -> list[dict]:
    files = []
    for p in [Path(p) for p in paths] if paths else [HERE / "cases"]:
        files.extend(sorted(p.glob("*.jsonl")) if p.is_dir() else [p])
    cases, seen = [], set()
    for f in files:
        for line in f.read_text(encoding="utf-8").splitlines():
            if line.strip():
                case = json.loads(line)
                if case["id"] in seen:
                    raise SystemExit(f"two cases are called {case['id']} ({f})")
                seen.add(case["id"])
                cases.append({**case, "group": f.stem})
    return cases
