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
section{border-top:1px solid #8884;padding-top:.2rem}h3{font-size:1.05rem;margin:.8rem 0 .3rem}
.said{margin:.7rem 0 .2rem;border-left:.2rem solid #8886;padding-left:.7rem}
section ul{margin:.2rem 0 .2rem .9rem}.unsaid{font-weight:600;color:#a15c00}
@media (prefers-color-scheme:dark){.unsaid{color:#ffb224}}
ul{list-style:none;padding:0}li{margin:.5rem 0}
time{opacity:.85;margin-right:.6rem}
summary{cursor:pointer;opacity:.85;font-size:.85rem}
pre{white-space:pre-wrap;overflow-wrap:anywhere;font-size:.8rem;background:#8881;padding:.5rem;border-radius:.4rem}
"""


def render(model, project=""):
    e = lambda s: html.escape(str(s), quote=True)
    digest = base64.b64encode(hashlib.sha256(SCRIPT.encode()).digest()).decode()
    out = ["<!DOCTYPE html><html lang='en'><head><meta charset='utf-8'>",
           "<meta http-equiv='Content-Security-Policy' content=\"default-src 'none'; style-src 'unsafe-inline'; "
           f"script-src 'sha256-{digest}'; base-uri 'none'; form-action 'none'\">",
           "<meta name='referrer' content='no-referrer'><meta name='viewport' content='width=device-width'>",
           f"<title>{e(model['headline'])}</title><style>{STYLE}</style></head>",
           f"<body data-made='{int(time.time() * 1000)}'>",
           "<p class='warn' id='stale' hidden><b>This page has stopped updating.</b> The view program is not running, "
           "so what you see here is old.</p>",
           f"<h1>{e(model['headline'])}</h1>", f"<p>{e(project)}</p>" if project else ""]
    out += [f"<p class='warn'>{e(p)}</p>" for p in model["problems"]]
    out.append("<div id='lights'>")
    for l in model["lights"]:
        out.append(f"<div class='light {l['state']}'><span class='badge'>{e(story.MARK[l['state']])} "
                   f"{e(story.WORD[l['state']])}</span><span><b>{e(l['title'])}</b>{e(l['text']).replace('--list', '<span class="flag">--list</span>')}</span></div>")
    out.append("</div>")
    count = [0]

    def item(s):
        count[0] += 1
        times = f" ({s['n']} times)" if s["n"] > 1 else ""
        out.append(f"<li><time>{e(story.clock(s['t']))}</time>{e(s['text'])}{e(times)}")
        if s.get("unsaid"):
            out.append(f"<div class='unsaid'>{e(s['unsaid'])}</div>")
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
    out.append(f"<script>{SCRIPT}</script></body></html>")
    return "".join(out)
