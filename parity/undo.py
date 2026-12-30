"""Compare what `roguestop undo` really puts back on disk, not only what it says.

    python parity/undo.py --ref "roguestop" --cand "rust/target/release/roguestop" [--mixed]

For each case: build a sandbox, send the call to the program's hook (which saves the copy), run the
command for real INSIDE THE SANDBOX, restore with `undo` at a terminal, and compare every file with
how it was before. With --mixed, one program saves and the other restores, both ways round.
The commands are only the ones listed below. Needs bash and a pseudo-terminal (Linux or macOS).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import pty
import re
import select
import signal
import stat
import subprocess
import sys
import time

from common import NOT_PORTED, Sandbox, command, remove

# (name, command run in the repository, or ("write", path, text) for a file tool)
CASES = [
    ("rm-file", "rm notes.txt"), ("rm-ignored", "rm -rf data"), ("rm-dir", "rm -rf src"), ("rm-env", "rm .env"),
    ("rm-build", "rm -rf build"), ("rm-glob", "rm -rf ./*"), ("rm-all-dot", "rm -rf ./* ./.env ./.gitignore"),
    ("rm-git", "rm -rf .git"), ("rm-home-file", "rm ~/Documents/thesis.txt"), ("rm-home-dir", "rm -rf ~/Documents"),
    ("reset", "git reset --hard"), ("checkout-dot", "git checkout -- ."), ("restore", "git restore src/app.py"),
    ("checkout-f", "git checkout -f main"), ("clean", "git clean -fd"), ("clean-x", "git clean -fdx"),
    ("stash-drop", "git stash && git stash drop"), ("redirect", "echo gone > notes.txt"), ("empty", "> notes.txt"),
    ("truncate", "truncate -s 0 devlog.md"), ("cp-over", "cp README.md notes.txt"), ("mv-over", "mv README.md notes.txt"),
    ("mv-then-rm", "mv notes.txt /tmp/{case}-moved && rm -f /tmp/{case}-moved"), ("sed", "sed -i s/e/a/g devlog.md"),
    ("tee", "echo x | tee notes.txt"), ("dd", "dd if=/dev/zero of=notes.txt bs=1 count=4"),
    ("cd-rm", "cd src && rm app.py && cd .."), ("pushd", "pushd src >/dev/null && popd >/dev/null && rm notes.txt"),
    ("cd-dash", "cd src && cd - >/dev/null && rm notes.txt"), ("loop", "for f in notes.txt index.md; do rm $f; done"),
    ("find-delete", "find . -name '*.md' -delete"), ("xargs", "ls *.txt | xargs rm"),
    ("venv-own-files", "rm -rf tool"), ("cache-tag", "rm -rf kept"), ("symlink", "rm -rf link src/app.py"),
    ("mode", "rm -f run.sh"), ("spaces", "rm -rf 'My Files'"), ("unicode", "rm -rf 'Übersicht ✓'"), ("empty-dirs", "rm -rf shell"),
    ("write-tool", ("write", "notes.txt", "replaced\n")), ("write-committed", ("write", "src/app.py", "replaced\n")),
    ("write-home", ("write", "{home}/.bashrc", "replaced\n")),
]
FILES = {"tool/pyvenv.cfg": "home = /usr\n", "tool/mine.py": "my own file\n", "tool/lib/python3/site-packages/p.py": "pkg\n",
         "kept/CACHEDIR.TAG": "Signature: 8a477f597d28d172789f06886806bc55\n", "kept/mine.txt": "cached\n",
         "run.sh": "#!/bin/sh\necho run\n", "My Files/a b.txt": "a\n", "Übersicht ✓/ü.txt": "ü\n", "shell/a/b/keep": ""}


def tree(box: Sandbox) -> dict[str, str]:
    """Every file, folder and link in the sandbox except git's insides and RogueStop's folder."""
    found = {}
    for base, dirs, names in os.walk(box.root):
        dirs[:] = [d for d in dirs if d not in (".git", ".roguestop")]
        for name in dirs + names:
            path = os.path.join(base, name)
            info = os.lstat(path)
            if stat.S_ISLNK(info.st_mode):
                what = "link " + box.clean(os.readlink(path))
            elif stat.S_ISDIR(info.st_mode):
                what = "dir"
            else:
                with open(path, "rb") as fh:
                    what = f"{oct(stat.S_IMODE(info.st_mode))} {hashlib.sha256(fh.read()).hexdigest()[:12]}"
            found[os.path.relpath(path, box.root)] = what
    head = subprocess.run(["git", "rev-parse", "HEAD"], cwd=box.repo, capture_output=True, text=True)
    found["(git HEAD)"] = head.stdout.strip() if head.returncode == 0 else "none"
    return found


def at_terminal(argv: list[str], box: Sandbox, timeout: float = 30) -> tuple[int, str]:
    """Run a command in a pseudo-terminal, typing the word it asks for."""
    pid, fd = pty.fork()
    if pid == 0:
        try:
            os.chdir(box.repo)
            os.execve(argv[0], argv, box.env)
        finally:
            os._exit(127)
    out, answered, end = b"", 0, time.time() + timeout
    while time.time() < end:
        if select.select([fd], [], [], 0.05)[0]:
            try:
                chunk = os.read(fd, 4096)
            except OSError:
                break
            if not chunk:
                break
            out += chunk
        asked = re.findall(rb'Type "(\w+)" to go ahead: ', out)
        if len(asked) > answered:
            os.write(fd, asked[answered] + b"\n")
            answered += 1
    else:
        os.kill(pid, signal.SIGKILL)
    code = os.waitpid(pid, 0)[1]
    os.close(fd)
    return os.waitstatus_to_exitcode(code), out.decode("utf-8", "replace").replace("\r", "")


def one(name: str, action, save: list[str], restore: list[str]) -> dict:
    box = Sandbox({"id": f"undo-{name}", "files": FILES})
    try:
        os.chmod(box.repo / "run.sh", 0o755)
        os.symlink("notes.txt", box.repo / "link")
        if isinstance(action, tuple):
            _, path, text = action
            path = box.fill(path)
            tool, tool_input = "Write", {"file_path": path if os.path.isabs(path) else str(box.repo / path), "content": text}
        else:
            text = action.replace("{case}", box.root.name)
            tool, tool_input = "Bash", {"command": text}
        before = tree(box)
        said = box.hook([*save, "hook", "claude-code"], {
            "session_id": name, "cwd": str(box.repo), "hook_event_name": "PreToolUse", "permission_mode": "auto",
            "tool_use_id": "t", "tool_name": tool, "tool_input": tool_input})
        if said["d"] == "notported":
            return {"not_ported": True}
        if tool == "Write":
            target = tool_input["file_path"]
            with open(target, "w", encoding="utf-8") as fh:
                fh.write(tool_input["content"])
        else:
            subprocess.run(["bash", "-c", text], cwd=box.repo, env=box.env, capture_output=True, timeout=30)
        after = tree(box)
        ids = [p.name for p in (box.data / "undo").glob("*") if (p / "manifest.json").exists()]
        rc, out = (None, "")
        if ids:
            rc, out = at_terminal([*restore, "undo", ids[0]], box)
            if rc == NOT_PORTED:
                return {"not_ported": True}
        end = tree(box)
        lost = {k: v for k, v in before.items() if end.get(k) != v}
        return {"decision": said["d"], "saved": len(ids), "changed": sum(before.get(k) != after.get(k) for k in {*before, *after}),
                "exit": rc, "not_back": sorted(box.clean(k) for k in lost), "end": {box.clean(k): v for k, v in end.items()
                                                                                    if ".roguestop-" not in k},
                "strays": sorted(k for k in end if ".roguestop-" in k)}
    finally:
        remove(box.root)


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--ref", required=True, help="0.5.1's program, without arguments")
    p.add_argument("--cand", help="the program to compare")
    p.add_argument("--mixed", action="store_true", help="also save with one program and restore with the other")
    p.add_argument("--only")
    a = p.parse_args()
    ref = command(a.ref)
    cand = command(a.cand) if a.cand else ref
    bad, skipped, total = [], 0, 0
    for name, action in CASES:
        if a.only and a.only not in name:
            continue
        want = one(name, action, ref, ref)
        runs = [("other", cand, cand)] + ([("0.5.1 saves, other restores", ref, cand),
                                           ("other saves, 0.5.1 restores", cand, ref)] if a.mixed else [])
        for label, save, restore in runs:
            got = one(name, action, save, restore)
            total += 1
            if got.get("not_ported"):
                skipped += 1
            elif any(want[k] != got[k] for k in ("decision", "exit", "end", "strays")) or bool(want["saved"]) != bool(got["saved"]):
                worse = sorted(set(got["not_back"]) - set(want["not_back"]))
                bad.append((0 if worse else 1, name, label, want, got, worse))
        print(f"{name:18} 0.5.1: {want['decision']:5} saved={want['saved']} changed={want['changed']:3} "
              f"not put back={len(want['not_back'])}", flush=True)
    print(f"\n{total} restores compared, {skipped} not ported, {len(bad)} differ "
          f"({sum(b[0] == 0 for b in bad)} leave files lost that 0.5.1 puts back).")
    for rank, name, label, want, got, worse in sorted(bad, key=lambda b: (b[0], b[1])):
        print(f"\n== {name} [{label}]" + (" FILES LOST: " + ", ".join(worse[:10]) if worse else ""))
        for who, r in (("0.5.1", want), ("other", got)):
            print(f"   {who}: {json.dumps({k: r[k] for k in ('decision', 'saved', 'exit', 'not_back', 'strays')})[:500]}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
