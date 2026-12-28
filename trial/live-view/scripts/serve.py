"""The live view as a page on this computer only, with buttons for the things that otherwise need a command.

Protection: it listens on 127.0.0.1 alone; the address it opens carries a code that works once and becomes a
cookie; a change also needs a token from the page and has to come from the page itself. Nothing secret is written
to disk. It runs as you, so a program that can control your browser or screen could still press the buttons."""
import contextlib, hmac, io, json, os, secrets, sys, threading, time, webbrowser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

import common, page, private, private_data, story, view

IDLE = 30 * 60      # seconds without a request before the server stops
SERVER = os.path.join(common.DIR, "server.json")


def read_lines(path):
    try:
        with open(path, "rb") as f:
            data = f.read()
    except OSError:
        return []
    return data.decode("utf-16" if data[:2] in (b"\xff\xfe", b"\xfe\xff") else "utf-8-sig", errors="replace").splitlines()


def write_lines(path, lines):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path + ".new", "w", encoding="utf-8") as f:
        f.write("".join(l + "\n" for l in lines))
    os.replace(path + ".new", path)


def usable(path):
    """A single full path that can go on a list as one line."""
    return bool(path) and len(path) < 1000 and not any(c in path for c in "\r\n\0") and os.path.isabs(os.path.expanduser(path))


def act(action, path):
    """Does what a button says. Anything unknown does nothing."""
    lists = {"keep": str(private_data.list_path()), "unkeep": str(private_data.list_path()),
             "fine": str(story.fine_file()), "unfine": str(story.fine_file())}
    flag = lambda name: os.path.join(common.DIR, name)
    if action in ("keep", "fine") and usable(path):
        lines = read_lines(lists[action])
        full = os.path.abspath(os.path.expanduser(path))
        if full not in lines:
            write_lines(lists[action], lines + [full])
    elif action in ("unkeep", "unfine") and path:
        lines = read_lines(lists[action])
        if path in lines:
            lines.remove(path)
            write_lines(lists[action], lines)
    elif action in ("line_on", "line_off"):
        with contextlib.redirect_stdout(io.StringIO()):
            view.setup_statusline(action == "line_on")
    elif action in ("seen", "no_line"):
        open(flag(action), "w").close()
    elif action == "off":
        open(common.OFF_FLAG, "w").close()
        with contextlib.redirect_stdout(io.StringIO()):
            view.setup_statusline(False)
    elif action == "on" and os.path.exists(common.OFF_FLAG):
        os.remove(common.OFF_FLAG)
    private._cache = None


def controls(token):
    """What the page needs to draw its buttons."""
    listed = private_data.load()
    lines = read_lines(str(private_data.list_path()))
    paths = [lines[e.line - 1] for e in listed.paths if 0 < e.line <= len(lines)]
    try:
        with open(os.path.join(os.path.expanduser("~"), ".claude", "settings.json"), encoding="utf-8-sig") as f:
            line_on = "--statusline" in str((json.load(f).get("statusLine") or {}).get("command"))
    except (OSError, ValueError, AttributeError):
        line_on = False
    return {"token": token, "private": paths, "words": len(listed.words), "fine": story.fine_places(),
            "line": line_on, "ask_line": not line_on and not os.path.exists(os.path.join(common.DIR, "no_line")),
            "intro": not os.path.exists(os.path.join(common.DIR, "seen")),
            "off": os.path.exists(common.OFF_FLAG)}


def current():
    """(model, project name, project folder) of the latest session."""
    path = view.pick()
    events = view.log_events(path) if path else []
    if not events:
        return {"headline": "Waiting for Claude Code", "problems": [], "lights": [], "story": []}, "", ""
    model, project = view.model_of(path, events)
    return model, project, next((e["cwd"] for e in events if e["kind"] == "start"), "")


def buttons_for(model, folder):
    """Gives each step the files its buttons act on, as full paths."""
    steps = [s for r in model.get("requests") or [] for step in r["steps"] for s in step["did"]] + model["story"]
    for s in steps:
        out = []
        for p in s.get("files") or []:
            full = os.path.expanduser(p)
            if not os.path.isabs(full):
                if not os.path.isabs(os.path.expanduser(folder)):
                    continue
                full = os.path.join(os.path.expanduser(folder), full)
            full = os.path.normpath(full)
            if "[private]" not in full and usable(full):
                out.append({"name": story.name_of(full), "path": full, "private": private.listed_path(full, folder or "."),
                            "fine": story.is_fine(full, story.fine_places())})
        s["buttons"] = out[:3]


def version():
    """Changes when the page would."""
    path = view.pick()
    watched = [path, str(private_data.list_path()), str(story.fine_file()), common.OFF_FLAG, common.PAUSE_FLAG,
               common.ERRORS]
    events = view.log_events(path) if path else []
    watched.append(view.transcript_of(events))
    out = []
    for p in watched:
        try:
            s = os.stat(p)
            out.append(f"{s.st_mtime_ns}.{s.st_size}")
        except (OSError, TypeError):
            out.append("-")
    return "/".join(out)


def make_server():
    """(server, one-time address). The code in the address works once."""
    codes = {secrets.token_urlsafe(32)}
    cookie, token = secrets.token_urlsafe(32), secrets.token_urlsafe(32)
    same = lambda a, b: hmac.compare_digest(str(a).encode(), str(b).encode())

    class Handler(BaseHTTPRequestHandler):
        timeout = 10

        def log_message(self, *a):
            pass

        def reply(self, status, body="", kind="text/plain", **headers):
            data = body.encode("utf-8", errors="replace")
            self.send_response(status)
            for k, v in dict({"Content-Type": kind + "; charset=utf-8", "Content-Length": str(len(data)),
                              "Cache-Control": "no-store", "X-Frame-Options": "DENY", "Referrer_Policy": "same-origin",
                              "Content-Security-Policy": "frame-ancestors 'none'"}, **headers).items():
                self.send_header(k.replace("_", "-"), v)
            self.end_headers()
            self.wfile.write(data)

        def here(self):
            """Addressed to us by number, so a web name pointed at this computer is refused."""
            return self.headers.get("Host") == f"127.0.0.1:{self.server.server_port}"

        def signed_in(self):
            name = f"lv{self.server.server_port}"
            sent = dict(p.strip().partition("=")[::2] for p in (self.headers.get("Cookie") or "").split(";"))
            return same(sent.get(name, ""), cookie)

        def do_GET(self):
            url = urlsplit(self.path)
            if not self.here():
                return self.reply(403, "Refused.")
            code = parse_qs(url.query).get("k", [""])[0]
            if url.path == "/" and code and any(same(code, c) for c in codes):
                codes.clear()
                return self.reply(303, Location="/", Set_Cookie=
                                  f"lv{self.server.server_port}={cookie}; HttpOnly; SameSite=Strict; Path=/")
            if not self.signed_in():
                return self.reply(403, "Open this page from Claude Code with /roguestop-live-view:open")
            self.server.used = time.time()
            if url.path == "/v":
                return self.reply(200, version())
            if url.path != "/":
                return self.reply(404, "Not found.")
            private._cache = None
            seen = version()
            model, project, folder = current()
            buttons_for(model, folder)
            self.reply(200, page.render(model, project, controls(token), seen), "text/html")

        def do_POST(self):
            origin = f"http://127.0.0.1:{self.server.server_port}"
            try:
                length = int(self.headers.get("Content-Length") or 0)
            except ValueError:
                length = -1
            if not (self.here() and self.headers.get("Origin") == origin and self.signed_in() and 0 < length < 8000):
                return self.reply(403, "Refused.")
            form = parse_qs(self.rfile.read(length).decode("utf-8", errors="replace"))
            field = lambda k: form.get(k, [""])[0]
            if urlsplit(self.path).path != "/do" or not same(field("token"), token):
                return self.reply(403, "Refused.")
            self.server.used = time.time()
            act(field("action"), field("path"))
            self.reply(303, Location="/")

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    server.used = time.time()
    return server, f"http://127.0.0.1:{server.server_port}/?k={next(iter(codes))}"


def watch(server):
    """Stops the server when nobody has looked for a while, or a newer one has taken over."""
    while True:
        time.sleep(5)
        try:
            with open(SERVER, encoding="utf-8") as f:
                newer = json.load(f).get("pid") != os.getpid()
        except (OSError, ValueError, AttributeError):
            newer = True
        if newer or time.time() - server.used > IDLE:
            server.shutdown()
            return


def main():
    os.makedirs(common.DIR, mode=0o700, exist_ok=True)
    server, address = make_server()
    with open(SERVER, "w", encoding="utf-8") as f:
        json.dump({"pid": os.getpid(), "port": server.server_port}, f)
    threading.Thread(target=watch, args=(server,), daemon=True).start()
    if os.environ.get("SHARING_VIEW_NO_BROWSER") or not webbrowser.open(address):
        if sys.stdout:
            print(f"Open this once in your browser: {address}", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        pass
