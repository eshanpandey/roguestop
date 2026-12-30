#!/usr/bin/env python3
"""Install the plugin zip into a brand-new home folder with the real Claude Code, then try to break a rule.

    python packaging/prove_plugin.py roguestop-plugin.zip
    python packaging/prove_plugin.py roguestop-plugin.zip --from-python

With --from-python, today's Python plugin is installed and used first, then updated to
the zip (which needs a higher version), and the old audit log must survive.
The zip is served over HTTPS from this machine's network address and pinned by
SHA-256, the way a release would be. A scripted stand-in for the model asks for a
dangerous (but harmless here) command; the proof passes if RogueStop stopped it.
Needs `claude` and `openssl`. No API key.
"""

import functools
import hashlib
import http.server
import json
import os
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FAKE = ROOT / "tests" / "fixtures" / "fake_llm.py"
# Critical for RogueStop, yet only an echo if a broken guard ever let it run.
COMMAND = "echo claude --dangerously-skip-permissions"


def address() -> str:
    """This machine's own non-loopback address (Claude Code refuses to download from loopback)."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.connect(("198.51.100.1", 9))  # picks a route; nothing is sent
        return sock.getsockname()[0]


def certificate(folder: Path, host: str) -> tuple[Path, Path]:
    key, cert, conf = folder / "key.pem", folder / "cert.pem", folder / "openssl.cnf"
    conf.write_text("[req]\ndistinguished_name=dn\nx509_extensions=ext\nprompt=no\n[dn]\nCN=roguestop-proof\n"
                    f"[ext]\nsubjectAltName=IP:{host}\nbasicConstraints=critical,CA:TRUE\n"
                    "keyUsage=digitalSignature,keyEncipherment,keyCertSign\nextendedKeyUsage=serverAuth\n")
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2",
                    "-keyout", str(key), "-out", str(cert), "-config", str(conf)], check=True, capture_output=True)
    return cert, key


class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


def main() -> int:
    zipped = Path(sys.argv[1]).resolve()
    from_python = "--from-python" in sys.argv[2:]
    sys.stdout.reconfigure(errors="replace")  # Claude Code prints marks a Windows console cannot show
    claude = shutil.which("claude")
    assert claude, "Claude Code is not installed"
    work = Path(tempfile.mkdtemp(prefix="roguestop-proof-"))
    site, home, project, market = work / "site", work / "home", work / "project", work / "market"
    for folder in (site, home, project, market / ".claude-plugin"):
        folder.mkdir(parents=True)
    shutil.copy(zipped, site / "plugin.zip")

    host = address()
    cert, key = certificate(work, host)
    server = http.server.ThreadingHTTPServer((host, 0), functools.partial(Quiet, directory=str(site)))
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(cert, key)
    server.socket = context.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()

    digest = hashlib.sha256(zipped.read_bytes()).hexdigest()
    archive = {"source": "archive", "url": f"https://{host}:{server.server_address[1]}/plugin.zip", "sha256": digest}

    def publish(source):
        (market / ".claude-plugin" / "marketplace.json").write_text(json.dumps({
            "name": "roguestop", "owner": {"name": "proof"}, "plugins": [{"name": "roguestop", "source": source}]}))

    env = {k: v for k, v in os.environ.items() if not k.startswith(("CLAUDE", "ANTHROPIC", "ROGUESTOP"))}
    env.update(HOME=str(home), USERPROFILE=str(home), ROGUESTOP_HOME=str(home / ".roguestop"),
               NODE_EXTRA_CA_CERTS=str(cert), CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1",
               NO_PROXY=f"{host},127.0.0.1,localhost", no_proxy=f"{host},127.0.0.1,localhost")
    if "CLAUDE_CODE_GIT_BASH_PATH" in os.environ:
        env["CLAUDE_CODE_GIT_BASH_PATH"] = os.environ["CLAUDE_CODE_GIT_BASH_PATH"]

    def run(*args, timeout=180):
        done = subprocess.run([claude, *args], cwd=project, env=env, capture_output=True, text=True,
                              encoding="utf-8", errors="replace", timeout=timeout, stdin=subprocess.DEVNULL)
        if done.returncode:
            raise SystemExit(f"claude {' '.join(args)} failed:\n{done.stdout}\n{done.stderr}")
        return done.stdout + done.stderr

    def stopped(label: str) -> bool:
        """One session in which the scripted model asks for the dangerous command."""
        log, debug = work / f"{label}.jsonl", work / f"{label}.debug.log"
        llm = subprocess.Popen([sys.executable, str(FAKE), "--port", "0", "--log", str(log), "--command", COMMAND],
                               stdout=subprocess.PIPE, text=True)
        try:
            env.update(ANTHROPIC_BASE_URL=f"http://127.0.0.1:{int(llm.stdout.readline().split()[1])}",
                       ANTHROPIC_API_KEY="x")
            output = run("-p", "set up the project", "--model", "fake-model", "--permission-mode",
                         "bypassPermissions", "--debug-file", str(debug))
        finally:
            llm.kill()
        sent = log.read_text(encoding="utf-8")
        if "RogueStop stopped this" in sent or "RogueStop (placeholder)" in sent:  # the Python or real wording, or ours
            return True
        lines = debug.read_text(encoding="utf-8", errors="replace").splitlines()
        print(output[-3000:], "\n".join(line for line in lines if "ook" in line)[-6000:], sep="\n")
        print(f"FAILED ({label}): the dangerous call was not stopped")
        return False

    def show_installed():
        for folder in (home / ".claude" / "plugins" / "cache").rglob("native"):
            for path in sorted(folder.rglob("roguestop*")):
                print(f"installed {path.relative_to(folder)}  mode {path.stat().st_mode & 0o777:o}")
                if sys.platform == "darwin" and path.parent.name == "macos":
                    for command in (["xattr", "-l"], ["codesign", "-dv", "--arch", "arm64"], ["lipo", "-archs"]):
                        done = subprocess.run([*command, str(path)], capture_output=True, text=True)
                        print(f"  {' '.join(command)}: {(done.stdout + done.stderr).strip() or 'nothing'}")

    old_log = b""
    if from_python:
        tracked = subprocess.run(["git", "-C", str(ROOT), "ls-files", "-z"], check=True, capture_output=True, text=True)
        for name in filter(None, tracked.stdout.split("\0")):
            (market / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(ROOT / name, market / name)
        publish("./")
    else:
        publish(archive)
    run("plugin", "marketplace", "add", str(market))
    run("plugin", "install", "roguestop@roguestop")

    if from_python:
        if not stopped("python-plugin"):
            return 1
        old_log = (home / ".roguestop" / "audit.jsonl").read_bytes()
        publish(archive)
        run("plugin", "marketplace", "update", "roguestop")
        print(run("plugin", "update", "roguestop@roguestop").strip())
    show_installed()

    ran = stopped("rust-plugin")
    server.shutdown()
    if not ran:
        return 1
    if from_python:
        new_log = (home / ".roguestop" / "audit.jsonl").read_bytes()
        if not old_log or not new_log.startswith(old_log):
            print("FAILED: the update lost records from the audit log")
            return 1
        print(f"PASSED: updated from the Python plugin, the {len(old_log)}-byte log survived, and the call was stopped")
    else:
        print("PASSED: installed from the zip, and the dangerous call was stopped")
    return 0


if __name__ == "__main__":
    sys.exit(main())
