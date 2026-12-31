"""Make up file and connector tool calls and compare both answers, and what the session would remember: fuzz_tools.py <seed> <seconds>. Runs nothing."""
import json, os, random, shutil, subprocess, sys, time
seed = int(sys.argv[1]); random.seed(seed)
REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
ROOT = os.environ.get("ANSWERS") or os.path.expanduser("~/rg-answers")
sys.path.insert(0, REPO + "/src")
base = f"{ROOT}/tools/{seed}"; shutil.rmtree(base, ignore_errors=True)
home = base + "/home"; repo = home + "/code/app"
LINES = "".join(f"line {i} = {i * i};\n" for i in range(12))
FILES = {"src/a.py": LINES, "app.py": LINES, ".env": "A=1\nB=2\nC=3\n", "prod.env": "K=1\n", "data.db": "rows\n" * 5, "notes.txt": LINES, "build/out.js": LINES,
         "one.json": "{" + ",".join(f'"k{i}": {i}' for i in range(90)) + "}", "odd.txt": "a\x0bb\x1cc\u2028d\r\ne\x85f\x1f\n", "empty.txt": "", "bin.dat": "\udcff\udcfe\x00\n", "local.yaml": "x: 1\ny: 2\n"}
def put(path, text):
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with open(path, "w", encoding="utf-8", errors="surrogateescape", newline="") as f: f.write(text)
for p, t in FILES.items(): put(f"{repo}/{p}", t)
OUT = {f"{home}/Documents/plan.md": LINES, f"{home}/.bashrc": LINES, f"{home}/.claude/plans/x.md": LINES, f"{home}/todo.txt": LINES, f"{home}/code/other/.env": "Z=1\nY=2\n"}
for p, t in OUT.items(): put(p, t)
put(f"{repo}/big.csv", "1,2,3\n" * 400_000)
os.symlink(f"{home}/Documents/plan.md", f"{repo}/link.md")
os.environ.update(HOME=home, ROGUESTOP_HOME=home + "/.roguestop"); os.chdir(repo)
git = lambda *a: subprocess.run(["git", "-c", "user.name=a", "-c", "user.email=a@b", *a], capture_output=True, check=True)
git("init"); put(".gitignore", ".env\n*.db\nlocal.yaml\n"); git("add", ".gitignore", "src", "app.py", "one.json"); git("commit", "-m", "x"); put("app.py", LINES + "mine\n")
from roguestop import detectors as d, gitstate, overwrite as ow
from roguestop.models import ToolCall
from roguestop.policy import Policy
from roguestop.state import SessionState
proc = subprocess.Popen([os.environ.get("RUST_COMPARE") or REPO + "/rust/target/release/examples/compare"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
def ask(q):
    proc.stdin.write(json.dumps(q) + "\n"); proc.stdin.flush(); return json.loads(proc.stdout.readline())
from roguestop import big_deletes as bd
pick = random.choice
VERBS = sorted(bd._VERBS) + ["reset", "list", "restore", "manage", "update", "kubectl", "undelete", "trash"]
NOUNS = sorted(bd._BIG | bd._SMALL | bd._DATA | bd._BULK_WORDS | bd._TRAILING) + ["branch", "branches", "indices", "resource", "resource_group", "thing", "", "statuses", "file", "folder"]
def name():
    parts = [pick(VERBS)] + [pick(NOUNS) + pick(["", "", "s", "es"]) for _ in range(random.randint(0, 2))]
    if random.random() < .25: parts.insert(random.randrange(len(parts) + 1), pick(sorted(bd._PREPOSITIONS) + sorted(bd._NOT_DOING)))
    if random.random() < .15: random.shuffle(parts)
    n = pick([lambda p: "_".join(p), lambda p: "-".join(p), lambda p: p[0] + "".join(x.capitalize() for x in p[1:]), lambda p: "".join(x.capitalize() for x in p)])(parts)
    return pick(["", "mcp__x__", "mcp__db__", "mcp__github__"]) + n
KEYS = [*bd._TYPE_KEYS, *bd._FILTER_KEYS, "id", "ids", "name", "branch", "ref", "branch_name", "recursive", "cascade", "dry_run", "preview", "action", "operation", "op", "userId", "PATH", "table", "sql", "path", "file_path", "command", "Recursive"]
VALUES = [True, False, None, "", "*", "all", "main", "master\n", "refs/heads/prod", "feature", "true", "True", " 1=1 ", "delete", "drop", "delete_database", "Namespace", "PersistentVolumeClaim", "user accounts", {}, [], {"a": 1}, [1], list(range(10)), list(range(9)), 0, 1, 2.5, "x" * 70, "a" * 59 + " repo", "%", "DROP TABLE users", "../x", "~/x", "/etc/hosts"]
WRITERS = ["Write", "Write", "Write", "Edit", "MultiEdit", "write_file", "mcp__fs__write_file", "create_file", "save_file", "str_replace_based_edit_tool", "apply_patch", "delete_file", "mcp__fs__delete_file", "move_file", "NotebookEdit", "overwrite"]
PATHS = [*FILES, *(f"{repo}/{p}" for p in FILES), *OUT, "big.csv", "link.md", "new.txt", "../other/.env", "src/../.env", "~/.bashrc", "~/todo.txt", "~", "", "file://" + repo + "/.env", "/etc/crontab", "/tmp/x.txt", "~/.config/autostart/a.desktop", "~/.ssh/id_rsa", "src", "~/.claude/settings.json", "~/.roguestop/policy.yaml"]
def body(path):
    old = next((t for p, t in FILES.items() if path.endswith(p)), LINES)
    if random.random() < .2: return pick(["", " \n", "{}", "[]", "\x1f"])
    old = old.replace("\udcff\udcfe", "\ufffd\ufffd")      # the hook repairs broken characters before any check
    parts = old.splitlines(True); random.shuffle(parts)
    return "".join(parts[: random.randint(0, len(parts))]) + "new\n" * random.randint(0, 3)
def call():
    if random.random() < .5:
        args = {pick(KEYS): pick(VALUES) for _ in range(random.randint(0, 3))}
        meta = pick([None] * 6 + [{"annotations": {"readOnlyHint": True}}, {"destructiveHint": False}, {"annotations": {"destructiveHint": True}}, {"annotations": {}, "readOnlyHint": True}])
        return name(), args, meta
    tool, path = pick(WRITERS), pick(PATHS)
    args = {pick(["file_path", "file_path", "path", "filename", "target_file", "target"]): path}
    if "dit" in tool or "replace" in tool:
        old = pick(["line 1", "A=1", "", "zz", "\n"])
        args |= pick([{"old_string": old, "new_string": "q"}, {"old_string": old, "new_string": "q", "replace_all": True}, {"edits": [{"old_string": old, "new_string": "r"}, {"old_string": "r", "new_string": ""}]}, {"command": "create", "file_text": body(path)}, {"command": "str_replace", "old_str": "a"}])
    elif random.random() < .95: args[pick(["content", "content", "content", "file_text"])] = body(path)
    return tool, args, None
n = bad = 0; end = time.time() + float(sys.argv[2]); kinds = {}
with open(f"{ROOT}/fuzz-tools-{seed}.jsonl", "w") as out:
    while time.time() < end:
        tool, args, meta = call()
        state = SessionState()
        for p in random.sample(PATHS, 3):
            full = os.path.realpath(os.path.join(repo, os.path.expanduser(p)))
            if os.path.isfile(full) and os.path.getsize(full) < 9999:
                state.written[full] = pick([gitstate.digest(open(full, "rb").read().decode("utf-8", "replace")), "0" * 20])
                if random.random() < .4: state.clean.append(full)
        if random.random() < .1: state.pending = [repo + "/app.py", repo + "/gone"]
        saved = {k: getattr(state, k).copy() for k in ("written", "clean", "pending")}
        c = ToolCall(tool=tool, args=args, cwd=repo, meta=meta) if meta else ToolCall(tool=tool, args=args, cwd=repo)
        policy = Policy(workspace=repo); ctx = d.Context(call=c, policy=policy, state=state)
        q = {"kind": "rule", "tool": tool, "args": args, "meta": meta, "cwd": repo, "workspace": repo, "state": saved, "here": repo, "env": {"HOME": home, "ROGUESTOP_HOME": home + "/.roguestop"}}
        py = {r: [[f.severity.name.lower(), f.message] for f in d.REGISTRY[r](ctx)] for r in ("destructive_command", "scope_violation")}
        ow.before(ctx, d.is_shell(c)); first = json.loads(json.dumps([state.written, state.clean, state.pending]))
        changed = ow.after(state, c); py["notes"] = [first, changed, [state.written, state.clean, state.pending]]
        rs = ask({**q, "rule": "destructive_command", "notes": True}); rs = {"destructive_command": rs.get("findings"), "notes": rs.get("notes")}
        rs["scope_violation"] = ask({**q, "rule": "scope_violation"}).get("findings")
        n += 1
        for f in py["destructive_command"] + py["scope_violation"]: k = f[1][:18]; kinds[k] = kinds.get(k, 0) + 1
        ordered = lambda a: json.dumps(a)       # the order of what is remembered matters: the oldest is forgotten first
        if any(ordered(py[k]) != ordered(rs[k]) for k in py):
            bad += 1; out.write(json.dumps({"q": q, "py": py, "rs": rs}) + "\n")
print(seed, "calls", n, "differ", bad, dict(sorted(kinds.items(), key=lambda x: -x[1])[:14]))
