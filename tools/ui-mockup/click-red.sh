#!/usr/bin/env bash
# Red before green for the click check: the page as built must pass it, and the same page with a
# component defined inside a render function (round 1's bug) must fail it.
#   tools/ui-mockup/click-red.sh <chrome-headless-shell> <prim_view.wasm>
set -u
cd "$(dirname "$0")/../.."
CHROME="$1"; WASM="$2"; D=tools/ui-mockup/dist
python3 tools/ui-mockup/build.py --wasm "$WASM" >/dev/null
python3 tools/ui-mockup/build.py --wasm "$WASM" --inline-component-bug --out "$D/bug.html" --publish-out "$D/bug.publish.html" >/dev/null
bad=0
if timeout 200 node tools/ui-mockup/click-check.mjs "$CHROME" "$PWD/$D/prim-menu-mockup.html" >/dev/null 2>&1; then echo "GREEN: the page passes the click check"; else echo "NOT GREEN: the page fails the click check"; bad=1; fi
if timeout 200 node tools/ui-mockup/click-check.mjs "$CHROME" "$PWD/$D/bug.html" >/dev/null 2>&1; then echo "NOT RED: a component defined in render still passes"; bad=1; else echo "RED: a component defined in render fails the click check"; fi
rm -f "$D/bug.html" "$D/bug.publish.html"
exit $bad
