"""pytest plugin: ask the Rust build the same question whenever the Python tests ask 0.5.1."""
import json, os, subprocess, collections, time
BIN = os.environ["RUST_COMPARE"]; OUT = os.environ["ANSWERS"] + "/log"
proc = None; seen = collections.Counter(); last_env = {}
def ask(q):
    global proc, last_env
    if proc is None or proc.poll() is not None:
        proc = subprocess.Popen([BIN], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True); last_env = dict(os.environ)
    env = dict(os.environ); env["HOME"] = os.path.expanduser("~"); q["env"] = {k: env.get(k) for k in set(env)|set(last_env) if env.get(k) != last_env.get(k)}; last_env = env
    try: q["here"] = os.getcwd()
    except OSError: pass
    try:
        proc.stdin.write(json.dumps(q) + "\n"); proc.stdin.flush(); line = proc.stdout.readline()
        return json.loads(line) if line else {"died": True}
    except (BrokenPipeError, ValueError) as e: return {"died": repr(e)}
def log(kind, q, py, rs):
    with open(OUT + "." + str(os.getpid()), "a") as f:
        f.write(json.dumps({"kind": kind, "test": os.environ.get("PYTEST_CURRENT_TEST"), "q": {k: v for k, v in q.items() if k != "env"}, "py": py, "rs": rs}) + "\n")
def pytest_configure(config):
    import roguestop.shell as shell, roguestop.detectors as d
    real_analyse = shell.analyse; busy = [False]
    def analyse(command, workspace, cwd, powershell=False, downloads=(), own=frozenset(), written=None):
        w = dict(written or {}); w.update(dict(own))
        q = {"kind": "analyse", "command": command, "workspace": workspace, "cwd": cwd, "powershell": powershell,
             "state": {"downloads": list(downloads), "written": w, "clean": [p for p, _ in own]}}
        t = time.perf_counter(); a = real_analyse(command, workspace, cwd, powershell, downloads, own, written); ms = (time.perf_counter() - t) * 1000
        try: rs = ask(q)
        except Exception as e: rs = {"plugin": repr(e)}
        log("analyse", q, {"hits": [[h.severity, h.message, h.rule, h.guess] for h in a.hits], "complete": a.complete, "read_only": a.read_only, "downloads": a.downloads,
             "ran": a.ran_downloads, "created": a.created, "changes": len(a.changes), "over": len(a.over), "ms": ms}, rs)
        return a
    shell.analyse = analyse; d.analyse = analyse
    def compared(name):
        real_rule = d.REGISTRY[name]
        def rule(ctx):
            found = real_rule(ctx); c = ctx.call
            q = {"kind": "rule", "rule": name, "meta": c.meta, "tool": c.tool, "args": c.args, "cwd": c.cwd, "workspace": ctx.policy.workspace,
                 "state": {"downloads": ctx.state.downloads, "written": ctx.state.written, "clean": ctx.state.clean}}
            try: rs = ask(q)
            except Exception as e: rs = {"plugin": repr(e)}
            log(name, q, {"findings": [[f.severity.value if isinstance(f.severity.value,str) else f.severity.name.lower(), f.message] for f in found]}, rs)
            return found
        d.REGISTRY[name] = rule
    for name in ("destructive_command", "scope_violation"):
        compared(name)
