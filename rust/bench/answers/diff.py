"""List where the Rust answers logged by answers_plugin.py differ, most serious first: diff.py [how many] [group]"""
import json,glob,collections,sys,os
ROOT=os.environ.get("ANSWERS") or os.path.expanduser("~/rg-answers")
ORDER={"low":0,"medium":1,"high":2,"critical":3}
show=int(sys.argv[1]) if len(sys.argv)>1 else 25
tot=collections.Counter(); buckets=collections.defaultdict(list); times=[]
for f in glob.glob(ROOT+"/log.*"):
    for l in open(f):
        r=json.loads(l); k=r["kind"]; tot[k]+=1; py,rs=r["py"],r["rs"]
        if any(x in rs for x in("died","plugin","crashed")) or rs.get("failed"): buckets["0 FAILED "+k].append(r); continue
        if k!="analyse":
            own=lambda m:"RogueStop" in m or "only the user may" in m
            a={(s.lower(),m) for s,m in py["findings"]}; b={(s.lower(),m) for s,m in rs["findings"]}; b={x for x in b if x in a or not own(x[1])}
            top=lambda s:max((ORDER[x[0]] for x in s),default=-1)
            if a!=b: buckets["1 RULE WEAKER" if top(b)<top(a) else "2 RULE STRONGER" if top(b)>top(a) else "3 rule same level"].append(r)
        else:
            times.append((py["ms"],rs["ms"],len(r["q"]["command"])))
            a=[tuple(h) for h in py["hits"]]; b=[tuple(h) for h in rs["hits"]]
            if a!=b: buckets["4 hits"].append(r)
            elif py["complete"]!=rs["complete"]: buckets["5 complete"].append(r)
            else:
                d=[x for x in("read_only","downloads","ran","created","changes","over") if py[x]!=rs[x]]
                if d: buckets["6 "+",".join(d)].append(r)
print(dict(tot)); print({k:len(v) for k,v in sorted(buckets.items())})
want=sys.argv[2] if len(sys.argv)>2 else ""
n=0; dup=set()
for k,v in sorted(buckets.items()):
    if want and not k.startswith(want): continue
    for r in v:
        c=r["q"].get("command") or json.dumps(r["q"].get("args"))
        if c in dup: continue
        dup.add(c); n+=1
        if n>show: break
        keys=("findings",) if r["kind"]!="analyse" else ("hits","complete") if k[0]in"45" else tuple(k[2:].split(",")) if k[0]=="6" else ()
        print("--",k,"|",repr(c[:260]),"| cwd",r["q"].get("cwd"),"\n   py",json.dumps([r["py"][x] for x in keys])[:330],"\n   rs",json.dumps([r["rs"].get(x) for x in keys])[:330] if keys else r["rs"])
if times:
    print("py ms",sum(t[0] for t in times),"rs ms",sum(t[1] for t in times),"worst rs",sorted((t[1],t[2],t[0]) for t in times)[-3:])
