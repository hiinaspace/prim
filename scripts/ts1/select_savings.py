#!/usr/bin/env python3
"""How much test time would per-package selection (or a binary-hash result cache) save on recent commits?
Reads workspace path-deps from Cargo.toml files (no cargo needed), per-binary seconds from a nextest log."""
import json, re, subprocess, sys, tomllib, collections
from pathlib import Path
root = Path(subprocess.run(["git","rev-parse","--show-toplevel"],capture_output=True,text=True).stdout.strip())
N = int(sys.argv[2]) if len(sys.argv) > 2 else 80
log = Path(sys.argv[1])
ws = tomllib.load(open(root/"Cargo.toml","rb"))["workspace"]["members"]
pk = {}
for m in ws:
    t = tomllib.load(open(root/m/"Cargo.toml","rb"))
    pk[t["package"]["name"]] = (m, t)
deps = {}
for n,(m,t) in pk.items():
    d=set()
    for sec in ("dependencies","dev-dependencies","build-dependencies"):
        for k,v in t.get(sec,{}).items():
            if isinstance(v,dict) and "path" in v and k in pk: d.add(k)
    for tg in t.get("target",{}).values():
        for sec in ("dependencies","dev-dependencies"):
            for k,v in tg.get(sec,{}).items():
                if isinstance(v,dict) and "path" in v and k in pk: d.add(k)
    deps[n]=d
def rdeps(s):
    out=set(s); ch=True
    while ch:
        ch=False
        for n,d in deps.items():
            if n not in out and d & out: out.add(n); ch=True
    return out
pat=re.compile(r'^\s+PASS\s+\[\s*([\d.]+)s\]\s+\(\s*\d+/\d+\)\s+(\S+)')
bt=collections.Counter()
for l in open(log):
    m=pat.match(l)
    if m: bt[m.group(2)]+=float(m.group(1))
def crate_of(b):  # binary id -> package name
    p=b.split("::")[0]; return p
total=sum(bt.values())
# the package names in nextest binary ids use the package name
commits=subprocess.run(["git","log","--no-merges",f"-{N}","--format=%H"],capture_output=True,text=True,cwd=root).stdout.split()
FULLF=("Cargo.lock","Cargo.toml","flake.nix","flake.lock")
fr=[]; kinds=collections.Counter()
for c in commits:
    files=subprocess.run(["git","diff","--name-only",c+"~1",c],capture_output=True,text=True,cwd=root).stdout.split()
    if not files: continue
    if any(f in FULLF or f.startswith((".cargo/",".config/","dependencies/")) for f in files):
        sel=set(pk); kinds["all"]+=1
    else:
        ch=set()
        for f in files:
            for n,(m,_) in pk.items():
                if f.startswith(m+"/"): ch.add(n)
        if not ch: kinds["none"]+=1; fr.append(0.0); continue
        sel=rdeps(ch); kinds["rust"]+=1
    t=sum(s for b,s in bt.items() if crate_of(b) in sel)
    fr.append(t/total)
rust=[f for f in fr if f>0]
print("commits",len(commits),dict(kinds))
print("mean fraction of per-test seconds run, all commits: %.2f"%(sum(fr)/len(fr)))
print("mean fraction on commits that touch rust: %.2f ; median %.2f"%(sum(rust)/len(rust), sorted(rust)[len(rust)//2]))
print("share of rust commits selecting >=95%% of test seconds: %.2f"%(sum(1 for f in rust if f>=.95)/len(rust)))
