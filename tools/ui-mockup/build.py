#!/usr/bin/env python3
"""Inline react, the css, the engine, the app, fixtures and the wasm (base64) into one html file."""
import argparse, base64, glob, json, os, re, urllib.request, hashlib

here = os.path.dirname(os.path.abspath(__file__))
root = os.path.abspath(os.path.join(here, "..", ".."))
ap = argparse.ArgumentParser()
ap.add_argument("--wasm", required=True)
ap.add_argument("--out", default=os.path.join(here, "dist", "prim-menu-mockup.html"))
a = ap.parse_args()

CDN = "https://cdnjs.cloudflare.com/ajax/libs"
LIBS = [f"{CDN}/react/18.3.1/umd/react.production.min.js", f"{CDN}/react-dom/18.3.1/umd/react-dom.production.min.js"]
cache = os.path.join(os.environ.get("XDG_CACHE_HOME", os.path.expanduser("~/.cache")), "prim-ui-mockup")
os.makedirs(cache, exist_ok=True)
open(os.path.join(cache, "CACHEDIR.TAG"), "w").write("Signature: 8a477f597d28d172789f06886806bc55\n")

def fetch(u):
    p = os.path.join(cache, hashlib.sha1(u.encode()).hexdigest() + ".js")
    if not os.path.exists(p):
        open(p, "wb").write(urllib.request.urlopen(u, timeout=60).read())
    return open(p, encoding="utf-8").read()

rd = lambda *p: open(os.path.join(here, "src", *p), encoding="utf-8").read()
engine = re.sub(r"^export\s+", "", rd("engine.js"), flags=re.M)
fixtures = [json.load(open(f)) for f in sorted(glob.glob(os.path.join(root, "crates/prim-view/fixtures/*.json")))]
wasm = base64.b64encode(open(a.wasm, "rb").read()).decode()
scripts = "\n".join(f"<script>{fetch(u).replace('</script', '<\\/script')}</script>" for u in LIBS)
html = f"""<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Prim voice panel</title>
<style>{rd("style.css")}</style></head>
<body><div id="root"></div>
{scripts}
<script>window.__WASM_B64="{wasm}";window.__FIXTURES={json.dumps(fixtures, separators=(",", ":"))};</script>
<script>{engine}</script>
<script>{rd("app.js")}</script>
<script>
(function(){{ const b=atob(window.__WASM_B64), u=new Uint8Array(b.length); for(let i=0;i<b.length;i++)u[i]=b.charCodeAt(i);
PrimMock.start(()=>loadEngine(u), window.__FIXTURES).catch(e=>{{document.body.textContent='failed to start: '+e;}}); }})();
</script></body></html>"""
os.makedirs(os.path.dirname(a.out), exist_ok=True)
open(a.out, "w", encoding="utf-8").write(html)
print(a.out, len(html) // 1024, "KiB")
