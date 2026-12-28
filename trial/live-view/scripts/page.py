"""The browser page: a local file that reloads itself. No server, nothing sent anywhere. All text is escaped,
because file names and commands are untrusted."""
import base64, hashlib, html, time

import story
import why

SCRIPT = """
var open = JSON.parse(sessionStorage.getItem('open') || '[]');
document.querySelectorAll('details').forEach(function (d) {
  d.open = open.indexOf(d.id) >= 0;
  d.addEventListener('toggle', function () {
    sessionStorage.setItem('open', JSON.stringify([].map.call(document.querySelectorAll('details[open]'), function (x) { return x.id; })));
  });
});
var made = Number(document.body.getAttribute('data-made'));
if (Date.now() - made > 15000) { document.getElementById('stale').hidden = false; document.getElementById('lights').className = 'old'; }
setTimeout(function () { location.reload(); }, 3000);
"""
STYLE = """
:root{color-scheme:light dark}
body{font:17px/1.5 system-ui,Segoe UI,sans-serif;max-width:40rem;margin:2rem auto;padding:0 1rem}
h1{font-size:1.7rem;margin:0 0 1rem}
.light{display:flex;gap:.9rem;border:1px solid #8884;border-left-width:.6rem;border-radius:.6rem;padding:.8rem 1rem;margin:.6rem 0}
.light b{display:block}
.badge{font-weight:700;min-width:7.6rem;white-space:nowrap;flex-shrink:0}
.ok{border-left-color:#2e8b57}.ok .badge{color:#2e8b57}
.look{border-left-color:#c77700}.look .badge{color:#c77700}
.bad{border-left-color:#c62828}.bad .badge{color:#c62828}
.unknown,.off{border-left-color:#1565c0}.unknown .badge,.off .badge{color:#1565c0}
@media (prefers-color-scheme:dark){.unknown .badge,.off .badge{color:#79c0ff}.ok .badge{color:#5fd38d}.look .badge{color:#ffb224}.bad .badge{color:#ff7b72}}
.warn{background:#c6282822;padding:.6rem 1rem;border-radius:.5rem}
.old{opacity:.4}
.flag{white-space:nowrap}
form{display:inline-block;margin:.15rem .4rem .15rem 0}
button{font:inherit;font-size:.85rem;padding:.2rem .7rem;border-radius:.4rem;border:1px solid #8888;background:#8881;color:inherit;cursor:pointer}
input[type=text]{font:inherit;font-size:.9rem;padding:.2rem .5rem;width:18rem;max-width:100%;margin-right:.4rem}
.danger{border-color:#c62828!important}
.intro{border:2px solid #1565c0;border-radius:.6rem;padding:0 1rem .6rem;margin:0 0 1rem}
.list li{display:flex;justify-content:space-between;gap:1rem;overflow-wrap:anywhere}
.help{font-size:.85rem;opacity:.85;margin:.2rem 0}
section{border-top:1px solid #8884;padding-top:.2rem}h3{font-size:1.05rem;margin:.8rem 0 .3rem}
.said{margin:.7rem 0 .2rem;border-left:.2rem solid #8886;padding-left:.7rem}
section ul{margin:.2rem 0 .2rem .9rem}.unsaid{font-weight:600;color:#a15c00}
@media (prefers-color-scheme:dark){.unsaid{color:#ffb224}}
ul{list-style:none;padding:0}li{margin:.5rem 0}
time{opacity:.85;margin-right:.6rem}
summary{cursor:pointer;opacity:.85;font-size:.85rem}
pre{white-space:pre-wrap;overflow-wrap:anywhere;font-size:.8rem;background:#8881;padding:.5rem;border-radius:.4rem}
"""


NO_LIST = "A private list keeps things away from Claude. To make one, use the box under \u201cKept private from Claude\u201d below."
LIVE = """
var seen = document.body.getAttribute('data-version');
var open = JSON.parse(sessionStorage.getItem('open') || '[]');
open.forEach(function (id) { var d = document.getElementById(id); if (d) d.open = true; });
document.addEventListener('toggle', function (e) {
  sessionStorage.setItem('open', JSON.stringify(Array.from(document.querySelectorAll('details[open]')).map(function (d) { return d.id; })));
}, true);
setInterval(function () {
  fetch('/v', {cache: 'no-store'}).then(function (r) { if (!r.ok) throw 0; return r.text(); }).then(function (v) {
    var box = document.activeElement;
    if (v !== seen && !(box && box.type === 'text' && box.value)) location.reload();
  }).catch(function () { document.getElementById('stale').hidden = false; document.getElementById('lights').className = 'old'; });
}, 3000);
"""


def button(c, action, label, path="", extra=""):
    e = lambda s: html.escape(str(s), quote=True)
    return (f"<form method='post' action='/do'><input type='hidden' name='token' value='{e(c['token'])}'>"
            f"<input type='hidden' name='action' value='{e(action)}'><input type='hidden' name='path' value='{e(path)}'>"
            f"{extra}<button>{e(label)}</button></form>")


def settings(c):
    """The private list, the always-fine places and the off switch."""
    e = lambda s: html.escape(str(s), quote=True)
    out = []
    for title, key, add, remove, help_ in (
            ("Kept private from Claude", "private", "keep", "unkeep", "Claude is refused when it tries to open these."),
            ("Always fine to read", "fine", "fine", "unfine", "Reading these does not raise a warning.")):
        out.append(f"<h2>{title}</h2><p class='help'>{help_}</p><ul class='list'>")
        out += [f"<li><span>{e(p)}</span>{button(c, remove, 'Remove', p)}</li>" for p in c[key]]
        if key == "private" and c["words"]:
            out.append(f"<li><span>and {c['words']} word(s) or phrase(s), kept in your list file</span></li>")
        if not c[key] and not (key == "private" and c["words"]):
            out.append("<li><span>Nothing yet.</span></li>")
        hint = "A file name, a word, or a full path" if key == "private" else "Full path of a folder or file"
        box = f"<input type='text' name='path' placeholder='{hint}' aria-label='{hint}'>"
        out.append("</ul>" + button(c, add, "Add", extra=box).replace("<input type='hidden' name='path' value=''>", ""))
    out.append("<h2>Settings</h2>")
    out.append(button(c, "line_off" if c["line"] else "line_on",
                      "Remove the line under Claude Code's prompt" if c["line"] else "Show a line under Claude Code's prompt"))
    out.append(button(c, "ask_off", "Turn everything off"))
    out.append("<p class='help'>Off means nothing is recorded and your private list is not kept back.</p>")
    return out


def render(model, project="", controls=None, version=""):
    e = lambda s: html.escape(str(s), quote=True)
    c = controls
    script = LIVE if c else SCRIPT
    digest = base64.b64encode(hashlib.sha256(script.encode()).digest()).decode()
    out = ["<!DOCTYPE html><html lang='en'><head><meta charset='utf-8'>",
           "<meta http-equiv='Content-Security-Policy' content=\"default-src 'none'; style-src 'unsafe-inline'; "
           f"script-src 'sha256-{digest}'; base-uri 'none'; "
           + ("connect-src 'self'; form-action 'self'\">" if c else "form-action 'none'\">"),
           f"<meta name='referrer' content='{'same-origin' if c else 'no-referrer'}'>"
           "<meta name='viewport' content='width=device-width'>",
           f"<title>{e(model['headline'])}</title><style>{STYLE}</style></head>",
           f"<body data-made='{int(time.time() * 1000)}' data-version='{e(version)}'>",
           "<p class='warn' id='stale' hidden><b>This page has stopped updating.</b> The view program is not running, "
           "so what you see here is old.</p>",
           ]
    if c and c["off"]:
        out.append("<h1>Everything is off</h1><p>Nothing is being recorded, and your private list is not being kept "
                   "back.</p>" + button(c, "on", "Turn back on") + "</body></html>")
        return "".join(out)
    if c and c.get("notice"):
        out.append(f"<div class='intro' role='status'><p>{e(c['notice'])}</p></div>")
    if c and c.get("confirm_off"):
        out.append("<div class='intro danger'><p><b>Turn everything off?</b><br>Files on your private list will be open "
                   "to Claude, and nothing will be recorded until you turn it back on.</p>"
                   + button(c, "off", "Yes, turn it off") + button(c, "keep_on", "No, keep it on") + "</div>")
    if c and c["intro"]:
        out.append("<div class='intro'><p>The lights say what Claude did with your files.<br>Green means nothing "
                   "worrying was seen, not proof that nothing happened.<br>Use the buttons to keep things private.</p>"
                   + button(c, "seen", "Got it") + "</div>")
    if c and c["ask_line"]:
        out.append("<div class='intro'><p>Show a one-line summary under Claude Code's prompt? This changes one "
                   "setting of Claude Code.</p>" + button(c, "line_on", "Yes, show it")
                   + button(c, "no_line", "No thanks") + "</div>")
    out += [f"<h1>{e(model['headline'])}</h1>", f"<p>{e(project)}</p>" if project else ""]
    out += [f"<p class='warn'>{e(p)}</p>" for p in model["problems"]]
    out.append("<div id='lights'>")
    for l in model["lights"]:
        out.append(f"<div class='light {l['state']}'><span class='badge'>{e(story.MARK[l['state']])} "
                   f"{e(story.WORD[l['state']])}</span><span><b>{e(l['title'])}</b>{e(NO_LIST if c and l['key'] == 'list' and l['state'] == story.OFF else l['text']).replace('--list', '<span class="flag">--list</span>')}</span></div>")
    out.append("</div>")
    count = [0]

    def item(s):
        count[0] += 1
        times = f" ({s['n']} times)" if s["n"] > 1 else ""
        out.append(f"<li><time>{e(story.clock(s['t']))}</time>{e(s['text'])}{e(times)}")
        if s.get("unsaid"):
            out.append(f"<div class='unsaid'>{e(s['unsaid'])}</div>")
        for b in s.get("buttons") or [] if c else []:
            offered = ""
            if not b["private"]:
                offered += button(c, "keep", "Keep this private", b["path"])
                if not b["fine"]:
                    offered += button(c, "fine", "This is always fine", b["path"])
            if offered:
                named = f"<span class='help'>{e(b['name'])}</span>" if len(s["buttons"]) > 1 else ""
                out.append(f"<div class='row'>{named}{offered}</div>")
        if s["detail"]:
            key = f"d{int(s['t'] * 1000)}-{e(s.get('id') or count[0])}-{len(s['detail'])}"
            out.append(f"<details id='{key}'><summary>show details</summary><pre>{e(chr(10).join(s['detail']))}</pre></details>")
        out.append("</li>")

    requests = model.get("requests") or []
    if requests:
        out.append("<h2>What you asked and what happened, latest request first</h2>")
        for r in requests[:30]:
            asked = f"You asked: \u201c{r['asked']}\u201d" if r["asked"] else "Before your first request"
            out.append(f"<section><h3>{e(asked)}</h3>")
            for step in r["steps"]:
                said = why.said_line(step["said"])
                if said:
                    out.append(f"<p class='said'>{e(said)}</p>")
                out.append("<ul>")
                for s in step["did"]:
                    item(s)
                out.append("</ul>")
            if r["after"]:
                out.append(f"<p class='said'>{e('Then Claude said: ' + chr(0x201c) + r['after'] + chr(0x201d))}</p>")
            out.append("</section>")
    else:
        out.append("<h2>What happened, newest first</h2><ul>")
        for s in model["story"][:100]:
            item(s)
        out.append("</ul>")
    if c:
        out += settings(c)
    out.append(f"<script>{script}</script></body></html>")
    return "".join(out)
