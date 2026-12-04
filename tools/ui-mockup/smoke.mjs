// node tools/ui-mockup/smoke.mjs path/to/prim_view.wasm: the wasm answers like the native tests say it should.
import { readFileSync } from 'node:fs';
import { loadEngine } from './src/engine.js';
const e = await loadEngine(readFileSync(process.argv[2]));
const reports = { now_ms: 10000, voice_at_ms: 10000, voice: { running: true, state: 'running', audio_open: true, mic: false }, devices: { inputs: [{ id: 'a', name: 'A' }], outputs: [{ id: 'b', name: 'B' }] }, people: [] };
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
console.log('wasm smoke ok:', ids.length, 'nodes');
