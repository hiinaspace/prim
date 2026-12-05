#!/usr/bin/env python3
"""Inline react, the css, the engine, the app, fixtures and the wasm (base64) into one html file."""
import argparse, base64, glob, json, os, re, urllib.request, hashlib

here = os.path.dirname(os.path.abspath(__file__))
root = os.path.abspath(os.path.join(here, "..", ".."))
ap = argparse.ArgumentParser()
ap.add_argument("--wasm", required=True)
ap.add_argument("--out", default=os.path.join(here, "dist", "prim-menu-mockup.html"))
ap.add_argument("--inline-component-bug", action="store_true", help="red check only: define a component inside App's render, as round 1 did with the frame switcher")
ap.add_argument("--publish-out", default=os.path.join(here, "dist", "prim-menu-mockup.publish.html"))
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
def app_js():
    src = rd("app.js")
    if a.inline_component_bug:
        old = "const panel = h(Panel, { tree, vr, sim });"
        assert old in src
        src = src.replace(old, "const Inline = (pr) => h(Panel, pr); const panel = h(Inline, { tree, vr, sim });")
    return src
engine = re.sub(r"^export\s+", "", rd("engine.js"), flags=re.M)
fixtures = [json.load(open(f)) for f in sorted(glob.glob(os.path.join(root, "crates/prim-view/fixtures/*.json")))]
wasm = base64.b64encode(open(a.wasm, "rb").read()).decode()
scripts = "\n".join(f"<script>{fetch(u).replace('</script', '<\\/script')}</script>" for u in LIBS)
body = f"""<div id="root"></div>
{scripts}
<script>window.__WASM_B64="{wasm}";window.__FIXTURES={json.dumps(fixtures, separators=(",", ":"))};</script>
<script>{engine}</script>
<script>{app_js()}</script>
<script>
(function(){{ const b=atob(window.__WASM_B64), u=new Uint8Array(b.length); for(let i=0;i<b.length;i++)u[i]=b.charCodeAt(i);
PrimMock.start(()=>loadEngine(u), window.__FIXTURES).catch(e=>{{document.body.textContent='failed to start: '+e;}}); }})();
</script>"""
style = rd("style.css")
# The standalone file: a whole document.
html = f"""<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Prim game menu</title>
<style>{style}</style></head>
<body>{body}</body></html>"""
# The publishable variant: only title, style, content and scripts (a host page wraps it in its own
# document, so no doctype, html, head or body tags). Its `html, body` rules still style the host's.
fragment = f"<title>Prim game menu</title>\n<style>{style}</style>\n{body}\n"
assert not re.search(r"<\s*(!doctype|html|head|body)\b", fragment, re.I), "the publishable fragment has a document tag"
os.makedirs(os.path.dirname(a.out), exist_ok=True)
open(a.out, "w", encoding="utf-8").write(html)
open(a.publish_out, "w", encoding="utf-8").write(fragment)
print(a.out, len(html) // 1024, "KiB;", a.publish_out, len(fragment) // 1024, "KiB")
