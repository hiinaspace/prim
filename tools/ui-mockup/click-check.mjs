// Real-click check for the mockup page, over the DevTools protocol (a headless Chrome):
//   node tools/ui-mockup/click-check.mjs <chrome-binary> <page.html>
//
// A press that lands has to survive the pointer being held: pointerdown, wait 120 ms, pointerup,
// and the control must still be the same DOM node, the browser must deliver a native `click` to
// it, and its effect must show. This is the check that catches a component defined inside a
// render function (a new component type every render: React unmounts and remounts the element,
// the press is on a node that no longer exists by the time the pointer comes up, and the click
// never lands). It presses every kind of control: a toggle, a tab, the pager, a slider step, a
// select arrow. tools/ui-mockup/click-red.sh builds the page with that bug put back and requires
// this check to FAIL on it (red before green).
import { spawn } from 'node:child_process';

const args = process.argv.slice(2).filter((a) => !a.startsWith('--'));
const [chrome, html] = args;
const port = 9300 + Math.floor(Math.random() * 400);
const p = spawn(chrome, ['--no-sandbox', '--disable-gpu', `--remote-debugging-port=${port}`, '--window-size=900,1500', '--user-data-dir=/tmp/click-check-' + port, 'about:blank'], { stdio: 'ignore' });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let tabs;
for (let i = 0; i < 40 && !tabs; i++) { try { tabs = await (await fetch(`http://127.0.0.1:${port}/json`)).json(); } catch { await sleep(250); } }
if (!tabs) { console.error('no devtools'); p.kill(); process.exit(2); }
const ws = new WebSocket(tabs.find((t) => t.type === 'page').webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let id = 0; const pend = {};
ws.onmessage = (e) => { const m = JSON.parse(e.data); if (m.id && pend[m.id]) pend[m.id](m.result); };
const send = (method, params = {}) => new Promise((r) => { pend[++id] = r; ws.send(JSON.stringify({ id, method, params })); });
const ev = async (x) => (await send('Runtime.evaluate', { expression: x, returnByValue: true, awaitPromise: true })).result.value;

let bad = 0;
const check = (ok, what, detail = '') => { console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}${detail ? ': ' + detail : ''}`); if (!ok) bad++; };

await send('Page.enable');
await send('Page.navigate', { url: 'file://' + html });
for (let i = 0; i < 60 && !(await ev('!!window.__mock')); i++) await sleep(250);
if (!(await ev('!!window.__mock'))) { console.error('page did not start'); p.kill(); process.exit(2); }
await send('Page.addScriptToEvaluateOnNewDocument', { source: '' });
await ev(`window.__clicks = []; document.addEventListener('click', (e) => { const t = e.target.closest && e.target.closest('[data-hit]'); window.__clicks.push(t ? t.dataset.hit : '-'); }, true); true`);
const where = (sel) => ev(`(() => { const e = document.querySelector('${sel}'); if (!e) return null; const r = e.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; })()`);
const mouse = (type, x, y) => send('Input.dispatchMouseEvent', { type, x, y, button: 'left', clickCount: 1 });

async function press(sel, what, effect) {
  const pos = await where(sel);
  if (!pos) return check(false, `${what}: control is on the page`, sel);
  await ev(`window.__clicks.length = 0; window.__node = document.querySelector('${sel}'); true`);
  await mouse('mouseMoved', pos[0], pos[1]);
  await mouse('mousePressed', pos[0], pos[1]);
  await sleep(120);
  await mouse('mouseReleased', pos[0], pos[1]);
  await sleep(350);
  const same = await ev(`window.__node === document.querySelector('${sel}') && window.__node.isConnected`);
  const clicks = await ev('window.__clicks.slice()');
  check(same, `${what}: the pressed control is still the same DOM node after 120 ms held`);
  check(clicks.includes(sel.match(/data-hit="([^"]+)"/)[1]), `${what}: the browser delivered a click to it`, JSON.stringify(clicks));
  if (effect) check(await ev(effect[0]), `${what}: ${effect[1]}`);
}

const tab = () => ev('document.querySelector(".panel").dataset.tab');
await press('[data-hit="a|voice.mic"]', 'mute button', [`window.__mock.sim.log.some((l) => l.includes('set_mic'))`, 'the panel asked for the microphone to change']);
await sleep(600);
await press('[data-hit="a|tab.volumes"]', 'Volumes tab', [`document.querySelector(".panel").dataset.tab === 'volumes'`, 'the Volumes tab is showing']);
await press('[data-hit="d|volume.media|-5"]', 'media volume step', [`window.__mock.sim.log.some((l) => l.includes('set_media_volume'))`, 'the volume change reached the host']);
await ev(`window.__mock.sim.people = 9; true`);
await sleep(200);
const pages = await ev('+document.querySelector(".panel").dataset.pages');
if (pages > 1) await press('[data-hit="a|pager.next"]', 'Next page', [`document.querySelector(".panel").dataset.page === '1'`, 'page 2 is showing']);
else check(false, 'with 9 people the Volumes tab has more than one page', String(pages));
await press('[data-hit="a|tab.own"]', 'Your voice tab', [`document.querySelector(".panel").dataset.tab === 'own'`, 'the first tab is showing']);
await press('[data-hit="n|voice.input|1"]', 'device arrow');

ws.close(); p.kill();
console.log(bad ? `RESULT FAIL (${bad})` : 'RESULT PASS');
process.exit(bad ? 1 : 0);
