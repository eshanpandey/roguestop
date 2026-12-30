#!/usr/bin/env python3
"""Time and disk use of automatic project copies, on made-up projects of several sizes.

    python bench/copies.py target/release/roguestop [small medium large huge]
"""
import json
import os
import platform
import random
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

# name: (files, megabytes)
SIZES = {"small": (300, 5), "medium": (5_000, 100), "large": (40_000, 800), "huge": (150_000, 3_000)}


def build(root, files, megabytes):
    """Source-like text, which compresses, with a few large files that don't, in nested folders."""
    rng = random.Random(files)
    words = [("".join(rng.choice("abcdefghijklmnopqrstuvwxyz_") for _ in range(rng.randint(2, 11)))) for _ in range(4000)]
    text = " ".join(rng.choice(words) for _ in range(400_000)).encode()
    total = megabytes * 1_000_000
    big = max(2, files // 500)                      # 40% of the bytes, incompressible
    sizes = [int(total * 0.4 / big)] * big
    weights = [rng.lognormvariate(0, 1.2) for _ in range(files - big)]
    scale = total * 0.6 / sum(weights)
    sizes += [max(20, int(w * scale)) for w in weights]
    paths = []
    for i, size in enumerate(sizes):
        folder = os.path.join(root, f"m{i % 37}", f"p{i % 11}") if files > 1000 else os.path.join(root, f"m{i % 7}")
        os.makedirs(folder, exist_ok=True)
        path = os.path.join(folder, f"f{i}.txt")
        with open(path, "wb") as out:
            if i < big:
                out.write(rng.randbytes(size))
            else:
                start = rng.randrange(len(text) // 2)
                head = f"// file {i}\n".encode()
                body = text[start:start + size]
                while len(body) < size:
                    body += text[:size - len(body)]
                out.write(head + body)
        paths.append(path)
    return paths


def main():
    exe = os.path.abspath(sys.argv[1])
    names = sys.argv[2:] or ["small", "medium", "large", "huge"]
    rows = []
    for name in names:
        files, megabytes = SIZES[name]
        base = os.path.realpath(tempfile.mkdtemp(prefix="rs-copies-"))
        home, root = os.path.join(base, "home"), os.path.join(base, "project")
        env = dict(os.environ, ROGUESTOP_HOME=home, HOME=base, USERPROFILE=base)
        env.pop("CLAUDE_PROJECT_DIR", None)
        os.makedirs(root)
        paths = build(root, files, megabytes)
        if hasattr(os, "sync"):
            os.sync()
        time.sleep(3)  # past the window in which a just-written file is read again

        def run(*args):
            start = time.perf_counter()
            done = subprocess.run([exe, "copies", *args, "--project", root, "--json"], env=env, capture_output=True, check=True)
            return time.perf_counter() - start, json.loads(done.stdout)

        def hook(event):
            payload = {"hook_event_name": event, "session_id": "bench", "cwd": root, "prompt": "go",
                       "tool_name": "Bash", "tool_input": {"command": "echo hi"}}
            start = time.perf_counter()
            done = subprocess.run([exe, "hook", "claude-code"], input=json.dumps(payload).encode(), env=env, capture_output=True, check=True)
            return time.perf_counter() - start, done.stdout.decode()

        first, result = run("take")
        first_disk = run("list")[1]["bytes_on_disk"]
        again = statistics.median(run("take")[0] for _ in range(3))
        rng = random.Random(1)
        for path in rng.sample(paths[2:], max(10, files // 200)):
            with open(path, "ab") as out:
                out.write(b"edited\n")
        changed, result = run("take")
        # As Claude Code would: the prompt hook, then the first command, which waits for the copy.
        prompt = hook("UserPromptSubmit")[0]
        wait, said = hook("PreToolUse")
        copy_id = result["copy"]["id"]
        doomed = os.path.join(root, "m1")
        shutil.rmtree(doomed)
        listing = run("changes", copy_id)[0]
        restoring, outcome = run("restore", copy_id, "--all")
        assert not outcome["skipped"] or all("edited" in s["why"] or "see that task" in s["why"] for s in outcome["skipped"]), outcome["skipped"][:3]
        rows.append((name, f"{files:,}", f"{megabytes} MB", f"{first:.2f} s", f"{first_disk / 1e6:.0f} MB", f"{again:.2f} s",
                     f"{changed:.2f} s", f"{prompt * 1000:.0f} ms", f"{wait:.2f} s" + (" (gave up)" if "not finished" in said else ""),
                     f"{listing:.2f} s", f"{restoring:.2f} s ({len(outcome['restored']):,})"))
        shutil.rmtree(base, ignore_errors=True)
        print(rows[-1], file=sys.stderr, flush=True)

    head = ("project", "files", "size", "first copy", "disk", "later, no change", "later, 0.5% changed",
            "prompt hook", "first command waits", "list changes", "restore a deleted folder (files)")
    print(f"\n### Project copies on {platform.system()} {platform.machine()}, {os.cpu_count()} CPUs\n")
    for row in (head, ("---",) * len(head), *rows):
        print("| " + " | ".join(row) + " |")


if __name__ == "__main__":
    main()
