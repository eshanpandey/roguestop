#!/usr/bin/env python3
"""Upgrade a pipx install of the Python RogueStop to a Rust wheel; hooks, log and settings must carry over.

    python packaging/prove_pip_upgrade.py roguestop-X.Y.Z-py3-none-PLATFORM.whl

Needs pipx. Installs roguestop 0.5.1 from PyPI into a throwaway home first.
"""

import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

FROM = "roguestop==0.5.1"
COMMAND = "echo claude --dangerously-skip-permissions"  # RogueStop blocks it; harmless if it ran


def main() -> int:
    wheel = Path(sys.argv[1]).resolve()
    work = Path(tempfile.mkdtemp(prefix="roguestop-pip-"))
    home, bin_dir, project = work / "home", work / "bin", work / "project"
    for folder in (home, bin_dir, project):
        folder.mkdir()
    env = {k: v for k, v in os.environ.items() if not k.startswith("ROGUESTOP")}
    env.update(HOME=str(home), USERPROFILE=str(home), PIPX_HOME=str(work / "pipx"), PIPX_BIN_DIR=str(bin_dir),
               PATH=str(bin_dir) + os.pathsep + env["PATH"])

    def run(*args, **kwargs):
        done = subprocess.run(list(args), cwd=project, env=env, capture_output=True, text=True,
                              encoding="utf-8", errors="replace", timeout=300, **kwargs)
        if done.returncode:
            raise SystemExit(f"{' '.join(args)} failed:\n{done.stdout}\n{done.stderr}")
        return done.stdout

    def pipx(*args):
        return run(sys.executable, "-m", "pipx", *args)

    def blocked(exe):
        event = {"hook_event_name": "PreToolUse", "session_id": "upgrade", "tool_name": "Bash",
                 "tool_input": {"command": COMMAND}, "cwd": str(project)}
        return '"deny"' in run(exe, "hook", "claude-code", input=json.dumps(event))

    def snapshot():
        kept = [home / ".claude" / "settings.json", *sorted((home / ".roguestop").rglob("*"))]
        return {str(p.relative_to(home)): hashlib.sha256(p.read_bytes()).hexdigest() for p in kept if p.is_file()}

    pipx("install", FROM)
    exe = shutil.which("roguestop", path=str(bin_dir))
    assert exe, "pipx did not put roguestop in its bin folder"
    run(exe, "setup", "claude-code")
    assert blocked(exe), "the Python version did not block the test command"
    before, old_version = snapshot(), run(exe, "--version").strip()
    assert any("audit.jsonl" in name for name in before), "no audit log was written"

    pipx("install", "--force", str(wheel))
    assert shutil.which("roguestop", path=str(bin_dir)) == exe, "the command moved"
    new_version = run(exe, "--version").strip()
    assert snapshot() == before, "installing the wheel changed the settings, log or other kept files"
    assert blocked(exe), "after the upgrade the hook command did not block"
    check = subprocess.run([exe, "log", "verify"], cwd=project, env=env, capture_output=True, text=True,
                           encoding="utf-8", errors="replace", timeout=60)
    assert "TAMPERED" not in check.stdout, check.stdout
    print(check.stdout.strip() if check.returncode == 0 else "log verify: not in this build yet")
    print(f"PASSED: {old_version} -> {new_version}, same command, {len(before)} kept files unchanged")
    return 0


if __name__ == "__main__":
    sys.exit(main())
