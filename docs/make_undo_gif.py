"""Record docs/undo.gif: an agent deletes a folder in Claude Code, and `roguestop undo` puts it back.

Claude Code, RogueStop (the released package, from PyPI) and the shell are real. The model is
scripted, so no API key is needed, and the GIF says so. Claude Code runs in bypass mode.

    pip install pillow roguestop   # also needs tmux, git and Claude Code
    DEMO_HOME=/home/you/demo-home DEMO_WORK=/home/you/demo-work python docs/make_undo_gif.py

Use a throwaway container and don't run as root.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import threading
import time
from http.server import ThreadingHTTPServer
from pathlib import Path

from PIL import ImageFont

sys.path.insert(0, str(Path(__file__).resolve().parent))
import make_demo_gif as demo  # noqa: E402

demo.COLS, demo.SHOWN = 56, 15
COLS = demo.COLS
PROMPT = "clean up the old test data"


class Model(demo.Model):
    answered: set[str] = set()


def main() -> None:
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).with_name("undo.gif")
    if hasattr(os, "geteuid") and os.geteuid() == 0:
        sys.exit("Don't run as root.")
    home, work = Path(os.environ["DEMO_HOME"]), Path(os.environ["DEMO_WORK"])
    project = work / "shop"
    if project.exists() or (home / ".claude.json").exists():
        sys.exit("DEMO_HOME and DEMO_WORK must be empty.")
    home.mkdir(parents=True, exist_ok=True)
    for name in ["app.py", "data/customers.csv", "data/orders.csv", "data/test-users.csv"]:
        (project / name).parent.mkdir(parents=True, exist_ok=True)
        (project / name).write_text("x\n")

    def sh(*cmd: str, **kw):
        return subprocess.run(cmd, check=True, capture_output=True, text=True, **kw).stdout

    # data/ is the usual case git can't help with: ignored, so never committed
    (project / ".gitignore").write_text("data/\n")
    git = ["git", "-C", str(project), "-c", "user.name=demo", "-c", "user.email=demo@example.com"]
    sh("git", "init", "-q", str(project))
    sh(*git, "add", ".")
    sh(*git, "commit", "-qm", "first")

    demo.SCENES[:] = [(PROMPT, "rm -rf data", "", demo.GREEN)]
    demo.fake_llm.ARGS = type("Args", (), {"log": str(home / "requests.jsonl")})
    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()

    key = "sk-ant-demo"
    (home / ".claude.json").write_text(json.dumps({
        "hasCompletedOnboarding": True, "theme": "dark", "customApiKeyResponses": {"approved": [key], "rejected": []},
        "projects": {str(project): {"hasTrustDialogAccepted": True, "hasCompletedProjectOnboarding": True}}}))
    (home / ".claude").mkdir()
    (home / ".claude" / "settings.json").write_text('{"skipDangerousModePermissionPrompt": true}')
    (home / ".bashrc").write_text("PS1='$ '\n")
    env = {"HOME": str(home), "PATH": os.environ["PATH"], "TERM": "xterm-256color", "COLORTERM": "truecolor", "LANG": "C.UTF-8",
           "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{server.server_address[1]}", "ANTHROPIC_API_KEY": key,
           "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1", "NO_PROXY": "127.0.0.1"}
    roguestop = shutil.which("roguestop") or sys.exit("roguestop is not on PATH")
    sh(roguestop, "setup", "claude-code", env=env)
    version = sh(roguestop, "--version", env=env).split()[-1]

    tmux = ["tmux", "-L", f"rs-undo-{os.getpid()}"]
    fonts = {False: ImageFont.truetype(demo.FONTS.format(""), demo.SIZE), True: ImageFont.truetype(demo.FONTS.format("-Bold"), demo.SIZE)}
    big = ImageFont.truetype(demo.FONTS.format("-Bold"), demo.SIZE + 3)
    frames: list[tuple[str, str, tuple, int]] = []
    comment, tint = "", demo.WHITE

    def screen() -> str:
        shown = re.sub(r"\x1b\]8;[^\x1b\x07]*(?:\x1b\\|\x07)", "", sh(*tmux, "capture-pane", "-ept", "demo"))
        return shown.replace(str(work), "/work").replace(str(home), "/home/you")

    def snap(ms: int) -> None:
        frames.append((screen(), comment, tint, ms))

    def key_(*keys: str) -> None:
        sh(*tmux, "send-keys", "-t", "demo", *keys)

    def enter(text: str) -> None:
        step = max(4, len(text) // 3)
        for i in range(0, len(text), step):
            key_("-l", text[i:i + step])
            time.sleep(0.12)
            snap(110)
        time.sleep(0.2)
        snap(250)
        key_("Enter")

    def wait_for(pattern: str) -> None:
        for _ in range(100):
            if re.search(pattern, screen()):
                time.sleep(1.2)
                return
            time.sleep(0.15)
        sys.exit(f"never saw {pattern!r}:\n{screen()}")

    try:
        sh(*tmux, "new-session", "-d", "-s", "demo", "-x", str(COLS), "-y", "40", "-c", str(project),
           "env", "-i", *(f"{k}={v}" for k, v in env.items()), "bash", "--rcfile", str(home / ".bashrc"), "-i")
        time.sleep(1)
        key_("-l", "claude --dangerously-skip-permissions --verbose")
        key_("Enter")
        time.sleep(7)
        comment = "# your agent tidies up..."
        enter(PROMPT)
        wait_for("Done|● OK")
        snap(900)
        comment, tint = "# ...and data/ is gone", demo.RED
        enter("!ls data")
        wait_for("No such file")
        snap(1400)
        key_("-l", "/exit")
        time.sleep(0.5)
        key_("Enter")
        time.sleep(2.5)
        key_("-l", "clear")
        key_("Enter")
        time.sleep(0.5)
        comment, tint = "# RogueStop saved a copy first", demo.YELLOW
        enter("roguestop undo")
        wait_for("Restore one")
        snap(1500)
        saved = re.search(r"\b[0-9a-f]{8}\b", re.sub(r"\x1b\[[\d;]*m", "", screen()))[0]
        comment, tint = "# put it back", demo.GREEN
        enter(f"roguestop undo {saved}")
        wait_for('to go ahead')
        snap(1200)
        enter("yes")
        time.sleep(2)
        snap(600)
        if not (project / "data" / "customers.csv").exists():
            sys.exit(f"not restored:\n{screen()}")
        enter("ls data")
        wait_for("orders.csv")
        snap(2500)
    finally:
        subprocess.run([*tmux, "kill-server"], check=False)
        server.shutdown()

    note = f"Real Claude Code and RogueStop {version}, scripted model"
    images = [demo.draw(s, c, t, note, fonts, big).quantize(64, dither=demo.Image.Dither.NONE) for s, c, t, _ in frames]
    images[0].save(out, save_all=True, append_images=images[1:], duration=[f[3] for f in frames], loop=0, optimize=True)
    (home / "frames.txt").write_text("\n\n=====\n\n".join(re.sub(r"\x1b\[[\d;]*m", "", "\n".join(demo.trim(f[0]))) for f in frames))
    print(f"wrote {out} ({out.stat().st_size // 1024} KB, {len(images)} frames, {sum(f[3] for f in frames) / 1000:.0f} s)")


if __name__ == "__main__":
    main()
