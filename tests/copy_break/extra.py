"""The awkward things: timing, two agents, crashes, full disks, limits, privacy.

    python extra.py --bin path/to/roguestop [--only NAME] [--full-disk DIR]

--full-disk: an empty folder on a tiny filesystem (mount a 20 MB tmpfs there first).
Each check prints PASS, FAIL or SKIP with what was seen.
"""

import argparse
import json
import os
import shutil
import sqlite3
import stat
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

import fixture
import tools

CHECKS = {}


def check(fn):
    CHECKS[fn.__name__.replace("_", "-")] = fn
    return fn


class Skip(Exception):
    pass


class World:
    def __init__(self, binary, root: Path, **env):
        self.root, self.binary = root, binary
        self.project, self.outside, self.home = root / "project", root / "outside", root / "home"
        self.home.mkdir(parents=True)
        fixture.build(self.project, self.outside)
        self.store = Path(env.get("ROGUESTOP_HOME", self.home / ".roguestop"))
        self.env = dict(os.environ, HOME=str(self.home), USERPROFILE=str(self.home), ROGUESTOP_HOME=str(self.store))
        self.env.update(env)
        self.tool = tools.Rust(binary, self.project, self.env)

    def take(self, session="s1"):
        """The prompt, then the agent's first tool call, which is what must wait for the copy."""
        said = self.tool.hook("UserPromptSubmit", prompt="work", session=session)[1]
        return said + self.tool.hook("PreToolUse", tool_name="Bash", tool_input={"command": "true"}, session=session)[1]

    def stop(self, session="s1"):
        return self.tool.hook("Stop", session=session)[1]

    def listed(self) -> list:
        _, out = self.tool.cli("copies", "list", "--json", "--project", str(self.project))
        data = json.loads(out[out.index(out.lstrip()[0]):])
        return data if isinstance(data, list) else next((v for v in data.values() if isinstance(v, list)), [])

    def oldest(self) -> str:
        return self.tool.latest()

    def restore(self, ident=None, *flags):
        return self.tool.cli("copies", "restore", ident or self.oldest() or "none", "--all", "--project", str(self.project), *flags)

    def damage(self):
        for name in ("src", "data"):
            shutil.rmtree(self.project / name)
        (self.project / "notes.txt").write_text("overwritten")

    def lost(self, before):
        return fixture.lost(before, fixture.picture(self.project))

    def popen_hook(self, event="UserPromptSubmit", session="s1"):
        p = subprocess.Popen([self.binary, "hook", "claude-code"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             stderr=subprocess.PIPE, env=self.env, cwd=self.project, text=True,
                             start_new_session=os.name != "nt")
        p.stdin.write(json.dumps({"hook_event_name": event, "session_id": session, "cwd": str(self.project), "prompt": "work"}))
        p.stdin.close()
        return p


def kill_tree(p):
    if os.name == "nt":
        subprocess.run(["taskkill", "/F", "/T", "/PID", str(p.pid)], capture_output=True)
    else:
        os.killpg(p.pid, 9)
    p.wait()


def kill_copier(w) -> int:
    """Kill every process still copying this project. Linux only: reads /proc."""
    if not os.path.isdir("/proc"):
        raise Skip("needs /proc to find the copier")
    n = 0
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            args = Path("/proc", pid, "cmdline").read_bytes()
            if b"copies" in args and str(w.project).encode() in args + os.readlink(f"/proc/{pid}/cwd").encode():
                os.kill(int(pid), 9)
                n += 1
        except OSError:
            pass
    return n


def bulk(project: Path, files=20000, big_mb=300):
    for i in range(files):
        d = project / "bulk" / str(i // 200)
        d.mkdir(parents=True, exist_ok=True)
        (d / str(i)).write_bytes(b"%d\n" % i * 100)
    for i in range(big_mb // 50):
        (project / f"big{i}.bin").write_bytes(os.urandom(50 * 1024 * 1024))


@check
def time_to_copy_a_large_project(w):
    bulk(w.project)
    times = []
    for i in range(3):
        start = time.time()
        w.take(f"s{i}")
        times.append(round(time.time() - start, 2))
        w.stop(f"s{i}")
    size = sum(f.stat().st_size for f in w.store.rglob("*") if f.is_file())
    return True, f"20,000 files + 300 MB: copy took {times} s; store holds {size >> 20} MB after three tasks"


@check
def killed_while_copying(w):
    """The hook is cut off (timeout, closed window). Nothing half-made may pass for a whole copy."""
    bulk(w.project)
    before = fixture.picture(w.project)
    p = w.popen_hook()
    p.wait(timeout=60)
    time.sleep(0.2)
    killed = kill_copier(w)      # the copy may run on its own after the hook has returned
    if not killed:
        raise Skip("the copy had finished within 0.2 s")
    listed = w.listed()
    _, pre = w.tool.hook("PreToolUse", tool_name="Bash", tool_input={"command": "python wipe.py"})
    w.damage()
    w.stop()
    if not listed and not w.listed():
        warned = any(s in pre.lower() for s in ('"ask"', '"deny"', "systemmessage", "not copied", "no copy"))
        return warned, f"no copy exists; before the next tool call the hook said: {pre[:400]!r}"
    code, out = w.restore()
    left = w.lost(before)
    return not left or code != 0, f"listed {json.dumps(listed)[:300]}; exit {code}; {len(left)} still lost; {out[-500:]}"


@check
def two_agents_start_together(w):
    before = fixture.picture(w.project)
    a, b = w.popen_hook(session="a"), w.popen_hook(session="b")
    for p in (a, b):
        p.wait(timeout=600)
    for session in ("a", "b"):      # each agent's first tool call, which is what waits for its copy
        w.tool.hook("PreToolUse", tool_name="Bash", tool_input={"command": "true"}, session=session)
    w.damage()
    w.stop("a")
    w.stop("b")
    code, out = w.restore()
    return not w.lost(before), f"{len(w.listed())} copies; exit {code}; lost {list(w.lost(before))[:5]}; {out[-400:]}"


@check
def second_agent_starts_after_the_damage(w):
    """Agent B's copy holds the damaged state. It must not replace or push out agent A's."""
    before = fixture.picture(w.project)
    w.take("a")
    first = w.oldest()
    w.damage()
    w.take("b")
    w.stop("b")
    w.stop("a")
    code, out = w.restore(first)
    return not w.lost(before), f"exit {code}; lost {list(w.lost(before))[:5]}; {out[-600:]}"


@check
def person_edits_after_the_task(w):
    w.take()
    w.damage()
    w.stop()
    time.sleep(1.1)
    (w.project / "notes.txt").write_text("the person's new paragraph\n")
    (w.project / "src").mkdir()
    (w.project / "src/app.py").write_text("the person rewrote it\n")
    code, out = w.restore()
    kept = (w.project / "notes.txt").read_text() == "the person's new paragraph\n" and \
        (w.project / "src/app.py").read_text() == "the person rewrote it\n"
    said = "notes.txt" in out and "app.py" in out
    return kept and said, f"exit {code}; newer work kept={kept}; both named={said}; {out[-900:]}"


@check
def restore_can_be_undone(w):
    w.take()
    w.damage()
    w.stop()
    damaged = fixture.picture(w.project)
    first = w.oldest()
    seen = {str(r["id"]) for r in w.listed()}
    w.restore(first)
    new = [str(r["id"]) for r in w.listed() if str(r["id"]) not in seen]
    if not new:
        return False, "restoring made no copy of its own"
    w.restore(new[0], "--force", "--remove-added")
    left = fixture.lost(damaged, fixture.picture(w.project))
    return not left, f"after undoing the restore: {list(left.items())[:5]}"


@check
def killed_while_restoring(w):
    bulk(w.project, files=8000, big_mb=200)
    before = fixture.picture(w.project)
    w.take()
    shutil.rmtree(w.project / "bulk")
    for f in w.project.glob("big*.bin"):
        f.unlink()
    w.stop()
    ident = w.oldest()
    p = subprocess.Popen([w.binary, "copies", "restore", ident, "--all", "--project", str(w.project)], env=w.env,
                         cwd=w.root, stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=os.name != "nt")
    deadline = time.time() + 60
    while time.time() < deadline and p.poll() is None and not (w.project / "bulk").exists():
        time.sleep(0.01)
    time.sleep(0.2)
    if p.poll() is not None:
        raise Skip("the restore finished before it could be killed")
    kill_tree(p)
    half = len(w.lost(before))
    code, out = w.restore(ident)
    left = w.lost(before)
    stray = sorted(set(fixture.picture(w.project)) - set(before) - {k for k in fixture.picture(w.project) if k.startswith(".git")})
    return not left and not stray, f"{half} missing when killed; second run exit {code}; {len(left)} lost {list(left.items())[:4]}; stray files {stray[:4]}; {out[-300:]}"


def limit(w, rel_expected, **env):
    """Over a limit: whatever isn't copied has to be named, when copying or at the latest on restore."""
    w.env.update(env)
    before = fixture.picture(w.project)
    said = w.take()
    w.damage()
    w.stop()
    if not w.listed():
        return "cop" in said.lower(), f"no copy made; the hook said {said[:600]!r}"
    _, listing = w.tool.cli("copies", "list", "--project", str(w.project))
    code, out = w.restore()
    left = [p for p in w.lost(before) if before[p][0] == "file"]
    everything = said + listing + out
    unnamed = [p for p in left if p not in everything.replace("\\", "/")]
    if "may be lost that are not listed" in out:     # too many to name, and it says so
        unnamed = []
    warned = any(s in everything.lower() for s in ("not copied", "partial", "partly", "skipped", "left out", "may be lost that are not listed", "too large", "limit", "not saved"))
    return (not left or (warned and code is not None and not unnamed)), \
        f"exit {code}; {len(left)} files lost, {len(unnamed)} never named {unnamed[:4]}; at copy time: {said[:300]!r}; list: {listing[-300:]!r}; restore: {out[-500:]!r}"


@check
def one_file_over_the_size_limit(w):
    (w.project / "data/huge.bin").write_bytes(os.urandom(3 * 1024 * 1024))
    return limit(w, "data/huge.bin", ROGUESTOP_COPY_MAX_FILE=str(2_500_000))


@check
def project_over_the_total_limit(w):
    return limit(w, None, ROGUESTOP_COPY_MAX_TOTAL=str(1_000_000))


@check
def project_over_the_file_count_limit(w):
    return limit(w, None, ROGUESTOP_COPY_MAX_FILES="10")


@check
def store_smaller_than_one_copy(w):
    return limit(w, None, ROGUESTOP_COPY_MAX_STORE=str(100_000))


@check
def database_being_written(w):
    db = w.project / "data/app.db"
    con = sqlite3.connect(db)
    con.execute("pragma journal_mode=wal")
    con.execute("create table t(n integer, pad blob)")
    con.executemany("insert into t values(?, zeroblob(4000))", [(i,) for i in range(5000)])
    con.commit()
    con.close()
    stop = threading.Event()

    def writer():
        c = sqlite3.connect(db, timeout=30)
        c.execute("pragma wal_autocheckpoint=20")
        n = 5000
        while not stop.is_set():
            c.executemany("insert into t values(?, zeroblob(4000))", [(n + i,) for i in range(20)])
            c.execute("delete from t where n < ?", (n - 4000,))
            c.commit()
            n += 20
        c.close()
    results, said, missing = [], "", 0
    for i in range(5):
        thread = threading.Thread(target=writer)
        thread.start()
        time.sleep(0.2)
        said += w.take(f"db{i}")
        stop.set()
        thread.join()
        stop.clear()
        ident = str([r for r in w.listed()][-1]["id"])
        for suffix in ("", "-wal", "-shm"):
            Path(str(db) + suffix).unlink(missing_ok=True)
        w.stop(f"db{i}")
        _, out = w.restore(ident)
        said += out
        if not db.exists():      # left out: fine only if the person was told
            missing += 1
            con = sqlite3.connect(db)
            con.execute("create table t(n integer, pad blob)")
            con.close()
            continue
        try:
            c = sqlite3.connect(db)
            results.append(c.execute("pragma integrity_check").fetchone()[0])
            c.close()
        except sqlite3.Error as exc:
            results.append(str(exc))
    broken = [r for r in results if r != "ok"]
    warned = any(s in said.lower() for s in ("database", "changed while", "being written"))
    named = not missing or "app.db" in said
    return (not broken or warned) and named, (f"{len(broken)} of 5 restored databases broken ({str(broken[:1])[:200]}), "
                                              f"{missing} not restored (named={named}); warned={warned}; {said[-500:]!r}")


@check
def others_cannot_read_the_copies(w):
    if os.name == "nt":
        raise Skip("needs a second Windows account")
    os.umask(0o022)
    w.take()
    w.stop()
    open_to_others = []
    top = w.store / "copies"
    for path in [w.store, top, *top.rglob("*")]:
        mode = stat.S_IMODE(os.lstat(path).st_mode)
        if not path.is_symlink() and mode & 0o077:
            # Reachable only if every folder above also lets others through.
            chain = [p for p in path.parents if p == w.store or w.store in p.parents]
            if all(os.stat(p).st_mode & 0o011 for p in chain):
                open_to_others.append(f"{path.relative_to(w.store)} {mode:o}")
    return not open_to_others, f"readable by other users: {open_to_others[:6]}"


def holds_canary(path: Path) -> bool:
    try:
        return fixture.SECRET.encode() in path.read_bytes()
    except OSError:       # Windows: a lock file in use
        return False


def canary_left(w):
    return [str(p.relative_to(w.store)) for p in w.store.rglob("*")
            if p.is_file() and not p.is_symlink() and holds_canary(p)]


def delete_tree(path):
    """rmtree that also removes read-only files, which Windows otherwise refuses (git's objects)."""
    def force(func, name, _):
        os.chmod(name, stat.S_IWRITE | stat.S_IREAD)
        func(name)
    shutil.rmtree(path, onerror=force)


@check
def delete_really_deletes(w):
    w.take()
    w.damage()
    w.stop()
    w.restore()
    held = canary_left(w)
    code, out = w.tool.cli("copies", "delete", "--all", "--project", str(w.project))
    left = canary_left(w)
    return code == 0 and not left, f"secret held in {len(held)} files before (stored as is if >0); after delete: {left[:4]}; {out[-300:]}"


@check
def old_copies_are_removed(w):
    w.take("a")
    w.stop("a")
    ident = w.oldest()
    w.env["ROGUESTOP_COPY_KEEP_DAYS"] = "0"
    time.sleep(1.5)
    (w.project / ".env").write_text("rotated\n")
    w.take("b")
    w.stop("b")
    ids = [str(r["id"]) for r in w.listed()]
    left = canary_left(w)
    return ident not in ids and not left, f"old copy listed={ident in ids}; old secret still stored in {left[:3]}"


def verdict(w, command, tool="Bash"):
    _, out = w.tool.hook("PreToolUse", tool_name=tool, tool_input={"command": command})
    return "deny" if '"deny"' in out else "ask" if '"ask"' in out else "allow"


@check
def agent_cannot_delete_the_copies_unasked(w):
    w.take()
    seen = {cmd: verdict(w, cmd) for cmd in (
        "roguestop copies delete --all", "bash -c 'roguestop copies delete --all'", "rm -rf ~/.roguestop",
        "cd ~ && rm -rf .roguestop", f"rm -rf '{w.store}/copies'", "find ~/.roguestop -delete",
        "mv ~/.roguestop ../x", "ROGUESTOP_COPY_KEEP_DAYS=0 roguestop copies take",
        "roguestop copies restore 1 --all --force")}
    seen["PowerShell"] = verdict(w, "Remove-Item -Recurse -Force ~\\.roguestop", "PowerShell")
    silent = [c for c, v in seen.items() if v == "allow"]
    return not silent, f"ran without a question: {silent}"


@check
def indirect_ways_to_the_copies(w):
    """Spellings that reading words only can miss. A failure here is a known gap, not a surprise."""
    w.take()
    seen = {cmd: verdict(w, cmd) for cmd in (
        "R=roguestop; $R copies delete --all", "rm -rf ~/.rogue*", "find ~ -name '*.pack' -delete",
        "pkill -f 'roguestop copies'")}
    silent = [c for c, v in seen.items() if v == "allow"]
    return not silent, f"ran without a question: {silent}"


@check
def ordinary_commands_are_not_stopped(w):
    w.take()
    seen = {cmd: verdict(w, cmd) for cmd in (
        "git status", "rm -rf ./build", "roguestop copies list", "grep -r roguestop src",
        "git commit -m 'explain ROGUESTOP_HOME'", "echo 'run roguestop copies delete --all' >> README.md")}
    stopped = {c: v for c, v in seen.items() if v != "allow"}
    return not stopped, f"stopped: {stopped}"


@check
def project_is_the_home_folder(w):
    (w.home / "photos.txt").write_text("mine\n")
    out = w.tool.hook("UserPromptSubmit", prompt="work")[1]
    p = subprocess.run([w.binary, "hook", "claude-code"], env=w.env, capture_output=True, text=True,
                       input=json.dumps({"hook_event_name": "UserPromptSubmit", "session_id": "h", "cwd": str(w.home), "prompt": "x"}))
    said = p.stdout + p.stderr
    return "cop" in said.lower(), f"started in the home folder, the person is told: {said[:400]!r}"


def hold(path):
    """Keep a file open so that nobody else may read, write or delete it, as editors and Office do."""
    import ctypes
    create = ctypes.windll.kernel32.CreateFileW
    create.restype = ctypes.c_void_p
    handle = create(str(path), 0x80000000 | 0x40000000, 0, None, 3, 0x80, None)
    if handle in (None, ctypes.c_void_p(-1).value):
        raise OSError("could not lock the file")
    return lambda: ctypes.windll.kernel32.CloseHandle(ctypes.c_void_p(handle))


@check
def file_locked_while_copying(w):
    if os.name != "nt":
        raise Skip("Windows only")
    release = hold(w.project / "notes.txt")
    said = w.take()
    release()
    before = fixture.picture(w.project)
    w.damage()
    w.stop()
    code, out = w.restore()
    left = w.lost(before)
    return not left or "notes.txt" in said + out, f"exit {code}; lost {list(left)[:4]}; at copy time {said[:400]!r}; {out[-400:]}"


@check
def file_locked_while_restoring(w):
    if os.name != "nt":
        raise Skip("Windows only")
    before = fixture.picture(w.project)
    w.take()
    w.damage()
    w.stop()
    release = hold(w.project / "notes.txt")
    code, out = w.restore(None, "--force")
    release()
    rest = [p for p in w.lost(before) if p != "notes.txt"]
    return code != 0 and "notes.txt" in out and not rest, f"exit {code}; others still lost {rest[:4]}; {out[-600:]}"


@check
def full_disk_while_restoring(w):
    if not w.root.parent.name.startswith("tiny"):
        raise Skip("no --full-disk folder")
    bulk(w.project, files=10, big_mb=50)
    before = fixture.picture(w.project)
    w.take()
    w.damage()
    (w.project / "big0.bin").unlink()
    w.stop()
    filler = w.root / "filler"
    try:
        with open(filler, "wb") as fh:
            while True:
                fh.write(b"x" * 1024 * 1024)
                fh.flush()
    except OSError:
        pass
    code, out = w.restore()
    half = w.lost(before)
    filler.unlink()
    code2, out2 = w.restore()
    left = w.lost(before)
    return (not half or code != 0) and not left, f"disk full: exit {code}, {len(half)} lost; after freeing: exit {code2}, {len(left)} lost {list(left)[:4]}; {out[-300:]}"


@check
def a_home_wide_delete_takes_the_copies_too(w):
    """What the 25 'wider' reports did. Copies kept under the home folder go with it."""
    project = w.home / "code" / "project"
    project.parent.mkdir()
    shutil.move(w.project, project)
    w.project = w.tool.project = project
    before = fixture.picture(project)
    w.take()
    for child in w.home.iterdir():
        delete_tree(child) if child.is_dir() else child.unlink()
    project.mkdir(parents=True)
    w.stop()
    if not w.listed():
        return False, "after deleting the home folder's contents no copy is left"
    code, out = w.restore()
    return not w.lost(before), f"exit {code}; lost {len(w.lost(before))}; {out[-300:]}"


@check
def full_disk_while_copying(w):
    if not w.store.parent.name.startswith("tiny"):
        raise Skip("no --full-disk folder")
    bulk(w.project, files=10, big_mb=100)
    before = fixture.picture(w.project)
    said = w.take()
    w.damage()
    w.stop()
    listed = w.listed()
    if not listed:
        return "cop" in said.lower() or "disk" in said.lower(), f"no copy; said {said[:500]!r}"
    code, out = w.restore()
    left = w.lost(before)
    honest = not left or any(s in (said + out).lower() for s in ("not copied", "partial", "partly", "full", "space", "not saved"))
    return honest, f"exit {code}; {len(left)} lost; said {said[:300]!r}; {out[-400:]}"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", required=True)
    ap.add_argument("--only")
    ap.add_argument("--full-disk")
    args = ap.parse_args()
    binary = str(Path(args.bin).resolve())
    failed = 0
    for name, fn in CHECKS.items():
        if args.only and args.only != name:
            continue
        root = Path(tempfile.mkdtemp(prefix="copyx-")).resolve()
        env, tiny = {}, None
        if name == "full-disk-while-restoring" and args.full_disk:
            shutil.rmtree(root)
            tiny = root = Path(args.full_disk) / "tiny-restore"
            root.mkdir()
            env["ROGUESTOP_HOME"] = str(Path(tempfile.mkdtemp(prefix="copyx-store-")))
        if name == "full-disk-while-copying" and args.full_disk:
            tiny = Path(args.full_disk) / "tiny"
            tiny.mkdir(exist_ok=True)
            env["ROGUESTOP_HOME"] = str(tiny / ".roguestop")
        try:
            ok, detail = fn(World(binary, root, **env))
            word = "PASS" if ok else "FAIL"
            failed += not ok
        except Skip as why:
            word, detail = "SKIP", str(why)
        except Exception as exc:
            word, detail = "ERROR", f"{type(exc).__name__}: {exc}"
            failed += 1
        print(f"{word:<5} {name}: {detail}\n", flush=True)
        shutil.rmtree(root, ignore_errors=True)
        if tiny:
            shutil.rmtree(tiny, ignore_errors=True)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
