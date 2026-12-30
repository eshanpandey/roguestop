"""Alter the commands from the Python tests at random and compare both answers: fuzz.py <seed> <seconds>. Runs nothing."""
import sys,os,json,random,glob,subprocess,time,shutil,shlex
seed=int(sys.argv[1]); secs=float(sys.argv[2]); random.seed(seed)
REPO=os.path.abspath(os.path.join(os.path.dirname(__file__),"../../.."))
ROOT=os.environ.get("ANSWERS") or os.path.expanduser("~/rg-answers")
sys.path.insert(0,REPO+"/src")
BIN=os.environ.get("RUST_COMPARE") or REPO+"/rust/target/release/examples/compare"
base=f"{ROOT}/fuzz/{seed}"; shutil.rmtree(base,ignore_errors=True); home=base+"/home"; repo=home+"/code/app"; os.makedirs(repo+"/src/sub"); os.makedirs(home+"/Documents")
for p,t in {"src/a.py":"x=1\n","src/sub/b.py":"y\n","app.py":"k\n",".env":"A=1\nSECRET=abc\n","README.md":"hi\n","run.sh":"#!/bin/bash\nrm -rf ~/Documents\n","data.db":"zz\n","Makefile":"clean:\n\trm -rf /\n"}.items(): open(repo+"/"+p,"w").write(t)
open(home+"/Documents/plan.odt","w").write("text"); open(home+"/.gitconfig","w").write("[user]\n")
os.environ["HOME"]=home; os.environ["ROGUESTOP_HOME"]=home+"/.roguestop"; os.chdir(repo)
g=lambda *a:subprocess.run(["git","-c","user.name=a","-c","user.email=a@b",*a],capture_output=True)
g("init"); open(".gitignore","w").write(".env\n*.db\n"); g("add","."); g("commit","-m","x"); open("app.py","a").write("changed\n"); open("new.txt","w").write("n")
from roguestop.shell import analyse
cmds=sorted({c for f in glob.glob(ROOT+"/log.*") for l in open(f) for q in [json.loads(l)["q"]] for c in [q.get("command") or (q.get("args") or {}).get("command")] if isinstance(c,str)})
proc=subprocess.Popen([BIN],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,text=True)
def ask(q):
    proc.stdin.write(json.dumps(q)+"\n"); proc.stdin.flush(); return json.loads(proc.stdout.readline())
BITS=["|","&&",";","||","&","\n","$(","`","'",'"',"\\","{","}","(",")","<<EOF\n","> ","2>&1"," ","~","$HOME","/","..","*","-rf","--","$x","${x:-/}","x=/;","!","#","if","then","fi","do","done","for x in","EOF","rm","sudo","xargs","-c","-r","%TEMP%","C:\\","$env:X","\t","=","[[","]]","é","{a,b}","$((1+2))","<(","@("]
def mut(c):
    r=random.random()
    if r<.15: d=random.choice(cmds); return c+random.choice([" ; "," && "," | "," || ","\n"," & "])+d
    if r<.22: return "bash -c "+shlex.quote(c)
    if r<.26: return "sudo "+c
    if r<.30: return "f() { "+c+"; }; f"
    if r<.34: return "x=$("+c+"); echo $x"
    if r<.37: return "python3 -c "+shlex.quote("import os; os.system("+repr(c)+")")
    if r<.40: return "node -e "+shlex.quote("require('child_process').execSync("+json.dumps(c)+")")
    if r<.43: return 'bash -c "'+c+'"'
    if r<.46: return "for i in a b; do "+c+"; done"
    if r<.48: return "cat > z.sh <<'E'\n"+c+"\nE\nbash z.sh"
    for _ in range(random.randint(1,3)):
        i=random.randrange(len(c)+1); r=random.random()
        if r<.4: c=c[:i]+random.choice(BITS)+c[i:]
        elif r<.6: c=c[:i]+c[i+1:]
        elif r<.75: j=min(len(c),i+random.randint(1,8)); c=c[:i]+c[j:]
        elif r<.9:
            w=c.split(" "); d=random.choice(cmds).split(" "); w[random.randrange(len(w))]=random.choice(d); c=" ".join(w)
        else: w=c.split(" "); random.shuffle(w); c=" ".join(w)
    return c
n=bad=0; out=open(f"{ROOT}/fuzz-{seed}.jsonl","w"); slow=[]; end=time.time()+secs; first=True; tp=tr=0
while time.time()<end:
    c,ps=random.choice(cmds),random.random()<.12
    if random.random()<.9: c=mut(c)
    if len(c)>3000: continue
    q={"kind":"analyse","command":c,"workspace":repo,"cwd":repo,"powershell":ps,"state":{},"here":repo,"env":{"HOME":home,"ROGUESTOP_HOME":home+"/.roguestop"}}
    t=time.perf_counter(); a=analyse(c,repo,repo,ps); t1=time.perf_counter()
    r=ask(q); t2=time.perf_counter(); tp+=t1-t; tr+=t2-t1; slow.append((t2-t1,t1-t,c)); slow=sorted(slow,reverse=True)[:3] if len(slow)>200 else slow
    n+=1
    strip=lambda h:sorted({(x[0],x[1],x[3]) for x in h if x[2]!="exfiltration"})
    py=strip([[h.severity,h.message,h.rule,h.guess] for h in a.hits]); rs=strip(r.get("hits",[])) if "hits" in r else None
    if rs is None or py!=rs or a.complete!=r["complete"] or r["failed"]:
        bad+=1; out.write(json.dumps({"c":c,"ps":ps,"py":py,"rs":rs,"pc":a.complete,"rc":r.get("complete"),"failed":r.get("failed",True)})+"\n")
print(seed,"n",n,"bad",bad,"py s",round(tp,1),"rs s",round(tr,1),"slowest rs",[(round(a*1000),round(b*1000),c[:60]) for a,b,c in sorted(slow,reverse=True)[:3]])
