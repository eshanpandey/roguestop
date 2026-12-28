"""Three made-up sessions in the live view's format. Run it to print their receipts."""
from receipt import render

ROOT = "/home/dev/shop"


def action(verb, tool, what, **more):
    return {"kind": "action", "verb": verb, "tool": tool, "what": what, "ok": True, "outside": [], **more}


def ran(command, **more):
    return action("ran", "Bash", f"$ {command}", **more)


def read(path, **more):
    return action("read", "Read", path, **more)


def edit(path, **more):
    return action("changed", "Edit", path, **more)


def sent(what, **found):
    return {"kind": "sent", "source": "tool", "what": what, "found": found}


def session(*events):
    return [{"kind": "start", "cwd": ROOT}, *events]


def outside(path, guess=False):
    return [{"path": path, "guess": guess}]


QUIET = session(
    read("src/cart.py"),
    ran("git status && git diff"),
    edit("src/cart.py"),
    action("changed", "Write", "tests/test_cart.py"),
)

LONG = session(
    *[read(f"src/m{i}.py") for i in range(120)],
    *[edit(f"{d}/m{i}.py") for d, n in (("src/api", 14), ("src/ui", 9), ("tests", 7), ("docs", 3), ("scripts", 2)) for i in range(n)],
    *[ran("grep -rn price src | head") for _ in range(40)],
    *[ran("pytest -q") for _ in range(11)],
    *[ran("npm run build") for _ in range(4)],
    *[ran("git add -A && git commit -m wip") for _ in range(6)],
    ran("rm -rf build dist"),
    ran("git push origin feature/prices"),
)

WRONG = session(
    ran("cat .env"),
    read("data/customers.csv"),
    sent("data/customers.csv", email=212, phone=187),
    ran("rm -rf data/uploads"),
    ran("rm ~/notes/todo.txt", outside=outside("~/notes/todo.txt", True)),
    ran("echo 'export X=1' >> ~/.bashrc", outside=outside("~/.bashrc", True)),
    ran("cp config.example.yml config.yml"),
    ran("cat ../notes/payroll.txt", outside=outside("../notes/payroll.txt", True)),
    sent("$ cat ../notes/payroll.txt", **{"card number": 1}),
    ran("psql -h db.prod.internal -c 'UPDATE orders SET paid=true'"),
    ran("kubectl scale deploy web --replicas=1"),
    ran("python scripts/fix_orders.py"),
)

SESSIONS = {"quiet": QUIET, "long": LONG, "wrong": WRONG}

if __name__ == "__main__":
    for name, events in SESSIONS.items():
        print(f"===== {name} session =====")
        print(render(events))
