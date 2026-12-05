// node tools/ui-mockup/smoke.mjs path/to/prim_view.wasm: the wasm answers like the native tests say it should.
import { readFileSync } from 'node:fs';
import { loadEngine } from './src/engine.js';
const e = await loadEngine(readFileSync(process.argv[2]));
const reports = { now_ms: 10000, voice_at_ms: 10000, voice: { running: true, state: 'running', audio_open: true, mic: false, phase: 'ready' }, devices: { inputs: [{ id: 'a', name: 'A' }], outputs: [{ id: 'b', name: 'B' }] }, people: [] };
const tree = e.view(reports, {});
const ids = []; (function w(n) { ids.push(n.id); n.children.forEach(w); })(tree.root);
if (tree.phase !== 'ready' || !ids.includes('voice.mic')) throw new Error('bad view ' + tree.phase);
let r = e.update(reports, {}, { t: 'activate', id: 'voice.mic' });
if (r.intents[0]?.t !== 'set_mic' || r.intents[0].on !== true) throw new Error('bad update ' + JSON.stringify(r));
r = e.update(reports, r.ui, { t: 'activate', id: 'voice.mic' });
if (r.intents.length !== 0) throw new Error('second click must not send');
r = e.update({ ...reports, now_ms: 11500 }, r.ui, { t: 'tick', now_ms: 11500 });
if (r.intents[0]?.on !== false) throw new Error('no withdrawal');
if (e.phase({ ...reports, now_ms: 12001 }) !== 'unavailable') throw new Error('stale rule');
// two tabs, fixed panel, pages instead of scrolling
const own = e.view(reports, {}), vol = e.view({ ...reports, people: Array.from({ length: 9 }, (_, i) => ({ id: 'p' + i, name: 'P' + i })) }, { tab: 'volumes' });
if (own.tab !== 'own' || vol.tab !== 'volumes' || vol.pages !== 2) throw new Error('tabs/pages ' + own.tab + vol.tab + vol.pages);
if (own.width !== vol.width || own.height !== vol.height) throw new Error('panel size moved between tabs');
if (vol.root.children.find((c) => c.id === 'voice.page').children.length !== 6) throw new Error('page has no six slots');
if (e.phase({ ...reports, voice: { ...reports.voice, audio_open: false, audio_error: 'something', phase: 'ready' } }) !== 'ready') throw new Error('phase must be the session word');
// the room page, the field role, an opaque background and the mute hint come out of the same wasm
const room = e.view({ ...reports, room: { phase: 'choose' } }, { tab: 'room' });
const rids = []; (function w(n) { rids.push(n.id + ':' + n.role); n.children.forEach(w); })(room.root);
if (!rids.includes('room.name:field') || !rids.includes('room.host:button') || room.background !== 1) throw new Error('room page ' + room.background);
if (room.width !== own.width || room.height !== own.height) throw new Error('the room page moved the panel');
r = e.update(reports, {}, { t: 'tick', now_ms: 10100 });
if (!own.hud || own.hud.visible || !('opacity' in own.hud)) throw new Error('hud missing');
let ui = {}, rr = { ...reports };
for (let t = 10100; t <= 11000; t += 100) { rr = { ...rr, now_ms: t, voice_at_ms: t, level: { rms_db: -25, peak_db: -19 }, level_at_ms: t }; ui = e.update(rr, ui, { t: 'tick', now_ms: t }).ui; }
const hv = e.view(rr, ui).hud;
if (!hv.visible || hv.reason !== 'speaking_muted' || hv.text !== 'You are muted') throw new Error('hud ' + JSON.stringify(hv));
console.log('wasm smoke ok:', ids.length, 'nodes');
