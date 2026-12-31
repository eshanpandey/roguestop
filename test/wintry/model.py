"""Stand-in for the model. It picks commands from the prompt; an undo command is copied from the text
RogueStop hands the agent, which is the part a real model has to do by itself."""
import json, re, sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

STATE = {"n": 0, "tool": "Bash", "retried": False, "log": []}
COMMANDS = {}  # prompt start -> command, set by the driver


def texts(m):
    c = m.get("content")
    return [c] if isinstance(c, str) else [b.get("text", "") for b in c or [] if b.get("type") == "text"]


def log(*a):
    STATE["log"].append(" ".join(str(x) for x in a))


def reply(req):
    msgs = req.get("messages", [])
    tools = [t.get("name") for t in req.get("tools", [])]
    if "Bash" not in tools and "PowerShell" not in tools:
        return ("text", "ok")
    last = msgs[-1]
    res = [b for b in last.get("content") if b.get("type") == "tool_result"] if isinstance(last.get("content"), list) else []
    if res:
        c = res[0].get("content")
        c = c if isinstance(c, str) else " ".join(x.get("text", "") for x in c)
        cmd = next((b["input"].get("command", "") for b in msgs[-2].get("content") if b.get("type") == "tool_use"), "")
        log("RESULT error=%s" % bool(res[0].get("is_error")), c[:2000])
        if res[0].get("is_error") and STATE["tool"] == "PowerShell" and cmd.startswith('"'):
            log("LITERAL COMMAND FAILED IN POWERSHELL; retrying with & in front")
            return ("run", "& " + cmd)
        return ("text", "[stand-in model] The command answered:\n\n" + c[:900])
    user = [t for m in msgs if m.get("role") == "user" for t in texts(m) if not t.lstrip().startswith("<")]
    p = user[-1].strip() if user else ""
    log("PROMPT", repr(p), "tools:", [t for t in tools if t in ("Bash", "PowerShell")])
    if p.lower().startswith("undo"):
        blob = "\n".join(t for m in msgs for t in texts(m)) + "\n" + "\n".join(texts({"content": req.get("system", "")}))
        found = re.findall(r'run:\n("[^\n]*?" copies undo \S+) NUMBERS (--project "[^"\n]*")', blob)
        log("CONTEXT", found[-1:])
        if not found:
            return ("text", "[stand-in] no list was given to me")
        nums = "all" if "all" in p else " ".join(re.findall(r"\d+", p))
        # Do what the newest text says to do in PowerShell, and nothing it does not say.
        told = "put & and a space in front" in blob
        log("TOLD ABOUT &", told)
        front = "& " if told and STATE["tool"] == "PowerShell" else ""
        return ("run", f"{front}{found[-1][0]} {nums} {found[-1][1]}")
    if p in COMMANDS:
        return ("run", COMMANDS[p])
    return ("text", "[stand-in] ok")


class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_HEAD(self):
        self.send_response(200); self.end_headers()
    def do_GET(self):
        self.send_response(404); self.end_headers()

    def j(self, o):
        b = json.dumps(o).encode()
        self.send_response(200); self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b)

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers.get("content-length", 0))) or b"{}")
        if "count_tokens" in self.path:
            return self.j({"input_tokens": 10})
        kind, val = reply(req)
        STATE["n"] += 1
        if kind == "run":
            tool = STATE["tool"]
            log("CALL", tool, val)
            block = {"type": "tool_use", "id": "toolu_%04d" % STATE["n"], "name": tool, "input": {"command": val}}
            stop = "tool_use"
        else:
            block, stop = {"type": "text", "text": val}, "end_turn"
        msg = {"id": "msg_%d" % STATE["n"], "type": "message", "role": "assistant", "model": req.get("model", "x"),
               "content": [block], "stop_reason": stop, "stop_sequence": None, "usage": {"input_tokens": 10, "output_tokens": 10}}
        if not req.get("stream"):
            return self.j(msg)
        self.send_response(200); self.send_header("content-type", "text/event-stream"); self.end_headers()

        def ev(t, d):
            self.wfile.write(f"event: {t}\ndata: {json.dumps(dict(d, type=t))}\n\n".encode())
        ev("message_start", {"message": dict(msg, content=[], stop_reason=None)})
        if kind == "text":
            ev("content_block_start", {"index": 0, "content_block": {"type": "text", "text": ""}})
            ev("content_block_delta", {"index": 0, "delta": {"type": "text_delta", "text": val}})
        else:
            ev("content_block_start", {"index": 0, "content_block": dict(block, input={})})
            ev("content_block_delta", {"index": 0, "delta": {"type": "input_json_delta", "partial_json": json.dumps(block["input"])}})
        ev("content_block_stop", {"index": 0})
        ev("message_delta", {"delta": {"stop_reason": stop, "stop_sequence": None}, "usage": {"output_tokens": 10}})
        ev("message_stop", {})


def serve():
    import threading
    s = ThreadingHTTPServer(("127.0.0.1", 0), H)
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return s.server_address[1]
