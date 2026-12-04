// Prim voice panel mockup. Everything the panel decides (what is enabled, pending, live, withdrawn)
// comes from the Rust view/update in prim_view.wasm; this file only draws the tree and plays the
// part of the owner (a fake session/voice) so the clicks have something to answer them.
(function () {
  'use strict';
  const { createElement: h, useState, useEffect, useRef, useLayoutEffect } = React;
  const cx = (...a) => a.filter(Boolean).join(' ');
  const clamp = (v, a, b) => Math.max(a, Math.min(b, v));
  const rad = (d) => (d * Math.PI) / 180;
  const INTERNAL_W = 600;
  const FRAMES = {
    desktop: { name: 'Desktop popup' },
    wrist: { name: 'Wrist panel', widthCm: 30, distCm: 40, note: '30 cm wide, seen at 40 cm' },
    world: { name: 'Worldspace panel', widthCm: 120, distCm: 200, note: '1.2 m wide, seen at 2 m' },
  };
  const LAYOUTS = { A: 'Settings page', B: 'Quick menu', C: 'Two tabs' };
  const PEOPLE = [['ana', 'Ana'], ['bo', 'Bo'], ['chen', 'Chen'], ['dee', 'Dee'], ['eli', 'Eli']];
  const DEVICES = {
    inputs: [{ id: 'usb', name: 'USB headset microphone' }, { id: 'built-in', name: 'Built-in microphone' }, { id: 'cam', name: 'Webcam microphone' }],
    outputs: [{ id: 'hp', name: 'Headphones (USB)' }, { id: 'spk', name: 'Speakers' }, { id: 'hdmi', name: 'HDMI monitor' }],
  };

  // ---------------------------------------------------------------- the fake owner and its clock
  class Sim {
    constructor(engine, fixtures) {
      this.engine = engine; this.fixtures = fixtures;
      this.fault = 'normal'; this.people = 3;
      this.reset();
    }
    reset() {
      this.t = 0;
      this.ui = {};
      this.log = [];
      this.replies = [];
      this.frozen = false;
      this.playing = null; // {fixture, start}
      this.fixture = null; this.frameIdx = 0;
      this.v = { running: true, wanted: true, mic: false, deaf: false, state: 'running', detail: '', pid: 4242, starts: 1, audio_open: true, audio_error: '' };
      this.dev = { input: 'usb', output: 'hp' };
      this.reopenUntil = 0;
      this.test = { phase: 'idle', start: 0, failed: '' };
      this.nextReport = 0; this.nextLevel = 0;
      this.reports = { now_ms: 0, voice: null, voice_at_ms: null, mic_level: null, mic_level_at_ms: null, mic_test: { state: 'idle' }, devices: this.devices(), people: this.peopleList() };
      this.postVoice();
    }
    devices() { return { inputs: DEVICES.inputs, outputs: DEVICES.outputs, input: this.dev.input, output: this.dev.output }; }
    peopleList() { return PEOPLE.slice(0, this.people).map(([id, name]) => ({ id, name, speaking: false })); }
    say(s) { this.log.unshift(`${(this.t / 1000).toFixed(1).padStart(5)}s  ${s}`); this.log.length = Math.min(this.log.length, 14); }
    ownerVoice() {
      const v = { ...this.v };
      if (this.t < this.reopenUntil && v.running) { v.audio_open = false; v.audio_error = 'opening the audio devices'; }
      return v;
    }
    postVoice() { this.reports.voice = this.ownerVoice(); this.reports.voice_at_ms = Math.floor(this.t); }
    capturing() { return !this.frozen && this.v.running && this.v.audio_open && this.t >= this.reopenUntil && (this.v.mic || this.test.phase === 'recording'); }

    step(dt) {
      this.t += dt;
      const now = Math.floor(this.t);
      const r = this.reports;
      r.now_ms = now;
      if (this.playing) this.stepPlayback(now);
      else this.stepOwner(now);
      for (const rp of this.replies.filter((x) => x.at <= now)) { this.replies.splice(this.replies.indexOf(rp), 1); rp.run(); }
      this.dispatch({ t: 'tick', now_ms: now });
    }
    stepOwner(now) {
      const r = this.reports;
      if (!this.frozen && now >= this.nextReport) { this.postVoice(); this.nextReport = now + 500; }
      r.people = this.peopleList().map((p, i) => ({ ...p, speaking: !this.frozen && Math.sin(this.t / 1000 * (1.3 + i) + i * 2) > 0.55 }));
      r.devices = this.devices();
      const tt = this.test;
      if (!this.frozen) {
        if (tt.phase === 'recording' && now - tt.start >= 3000) { tt.phase = 'playing'; tt.start = now; this.say('test: playing back'); }
        else if (tt.phase === 'playing' && now - tt.start >= 3000) { tt.phase = 'idle'; this.say('test: done'); }
        r.mic_test = tt.phase === 'idle' ? { state: 'idle' } : tt.phase === 'failed' ? { state: 'failed', reason: tt.failed }
          : { state: tt.phase, elapsed_ms: Math.floor(now - tt.start), total_ms: 3000 };
      }
      if (now >= this.nextLevel) {
        this.nextLevel = now + 50;
        if (this.capturing()) {
          const s = this.t / 1000;
          const env = Math.abs(Math.sin(s * 9.7)) * Math.abs(Math.sin(s * 1.9 + 0.4)) ** 0.6;
          const rms = -54 + env * 34 + Math.sin(s * 31) * 1.5;
          r.mic_level = { rms_db: Math.round(rms * 10) / 10, peak_db: Math.min(-0.5, Math.round((rms + 7 + Math.abs(Math.sin(s * 17)) * 6) * 10) / 10) };
          r.mic_level_at_ms = now;
        } else if (!this.frozen) { r.mic_level = null; r.mic_level_at_ms = null; }
      }
    }
    stepPlayback(now) {
      const { fixture, start } = this.playing;
      const el = now - start, fr = fixture.frames;
      let i = 0;
      for (let k = 0; k < fr.length; k++) if (fr[k].t_ms <= el) i = k;
      this.frameIdx = i;
      const f = fr[i];
      if (f.ok && f.voice && (now % 250 < 60 || this.reports.voice_at_ms == null || this.reports.voice !== f.voice)) {
        this.reports.voice = f.voice; this.reports.voice_at_ms = now;
      }
      if (el > fr[fr.length - 1].t_ms + 600) this.endPlayback();
    }
    endPlayback() {
      const f = this.fixture.frames[this.fixture.frames.length - 1];
      this.playing = null; this.setFrame(this.fixture.frames.length - 1);
      this.say('recording ended; the fake owner continues from its last frame');
    }
    // ---- recorded states
    pickFixture(name) {
      const keep = this.people, fault = this.fault;
      this.reset(); this.people = keep; this.fault = fault; this.reports.people = this.peopleList();
      this.fixture = this.fixtures.find((f) => f.name === name) || null;
      if (this.fixture) this.setFrame(0);
    }
    setFrame(i) {
      const f = this.fixture.frames[i];
      this.frameIdx = i;
      if (f.ok && f.voice) { this.v = { ...f.voice }; this.frozen = false; this.reopenUntil = 0; this.postVoice(); }
      else { this.frozen = true; }
      this.nextReport = this.t + 500;
    }
    play() {
      if (!this.fixture) return;
      this.frozen = false; this.setFrame(0);
      this.playing = { fixture: this.fixture, start: Math.floor(this.t) };
      this.say('playing recording: ' + this.fixture.name);
    }
    setFault(f) { this.fault = f; this.frozen = f === 'vanish'; if (!this.frozen) { this.postVoice(); this.nextReport = this.t + 500; } this.say('owner: ' + f); }

    // ---- the panel talks, the owner answers
    dispatch(ev) {
      const { ui, intents } = this.engine.update(this.reports, this.ui, ev);
      this.ui = ui;
      for (const i of intents) this.intent(i);
    }
    intent(i) {
      this.say('intent ' + JSON.stringify(i).replace(/"/g, ''));
      const ctl = { set_mic: 'mic', set_deaf: 'deaf', set_input: 'input', set_output: 'output' }[i.t];
      if (ctl) {
        if (this.frozen || this.playing) return; // nobody home
        const delay = this.fault === 'slow' ? 1800 + Math.random() * 900 : 250 + Math.random() * 250;
        if (this.fault === 'vanish') { this.frozen = true; return; }
        this.replies.push({ at: Math.floor(this.t + delay), run: () => this.finish(ctl, i) });
      } else if (i.t === 'mic_test') {
        if (this.frozen || this.playing) return;
        if (i.action === 'cancel') { this.test.phase = 'idle'; return; }
        this.test = this.fault === 'refuse' ? { phase: 'failed', failed: 'the input device is busy' } : { phase: 'recording', start: Math.floor(this.t), failed: '' };
      }
    }
    finish(ctl, i) {
      if (this.fault === 'vanish' || this.frozen) return;
      const refuse = (why) => { this.say('owner refuses: ' + why); this.dispatch({ t: 'reply', control: ctl, seq: i.seq, outcome: 'refused', reason: why }); };
      if (this.fault === 'refuse') return refuse('voice refused the change');
      const v = this.v;
      if (ctl === 'mic') { if (i.on && !v.audio_open) return refuse('no input device'); v.mic = i.on; }
      if (ctl === 'deaf') { if (!i.on && !v.audio_open) return refuse('no output device'); v.deaf = i.on; }
      if (ctl === 'input') { this.dev.input = i.id; this.reopenUntil = Math.floor(this.t) + 900; }
      if (ctl === 'output') { this.dev.output = i.id; this.reopenUntil = Math.floor(this.t) + 900; }
      this.postVoice(); this.nextReport = this.t + 500;
      this.dispatch({ t: 'reply', control: ctl, seq: i.seq, outcome: 'confirmed', reason: null });
    }
  }

  // ---------------------------------------------------------------- drawing the tree
  const ICON = {
    mic: 'M12 14a3 3 0 0 0 3-3V6a3 3 0 0 0-6 0v5a3 3 0 0 0 3 3zm5-3a5 5 0 0 1-10 0H5a7 7 0 0 0 6 6.92V21h2v-3.08A7 7 0 0 0 19 11h-2z',
    ears: 'M12 3a9 9 0 0 0-9 9v7a2 2 0 0 0 2 2h2v-8H5v-1a7 7 0 0 1 14 0v1h-2v8h2a2 2 0 0 0 2-2v-7a9 9 0 0 0-9-9z',
    test: 'M8 5v14l11-7z',
    stop: 'M7 7h10v10H7z',
  };
  const Icon = ({ k, slash }) => h('svg', { viewBox: '0 0 24 24', 'aria-hidden': true }, h('path', { d: ICON[k] }),
    slash && h('path', { d: 'M3 4.5 4.5 3 21 19.5 19.5 21z', fill: 'currentColor', stroke: 'var(--p-ctl)', strokeWidth: 1.2 }));
  const Spin = ({ n }) => (n.pending ? h('i', { className: 'spin', title: '' }) : null);
  const dis = (n) => (n.enabled ? '' : 'disabled');

  const Notice = ({ n }) => h('div', { className: 'notice tone-' + n.tone, style: { '--lines': n.reserved_lines }, 'data-id': n.id }, n.text || ' ');
  const Switch = ({ n }) => {
    const on = n.value.t === 'bool' && n.value.v, unk = n.value.t === 'unknown';
    return h('div', { className: cx('row hit', dis(n)), 'data-hit': 'a|' + n.id },
      h('span', { className: 'lab' }, n.label), h('span', { className: 'state tone-' + n.tone }, n.text),
      h('span', { className: cx('sw', on && 'on', unk && 'unk') }, h('i')), h(Spin, { n }));
  };
  const Tile = ({ n, kind, slashWhenOff }) => {
    const on = n.value.t === 'bool' && n.value.v;
    return h('div', { className: cx('tile hit', n.tone === 'live' && 'live', !on && 'dim', dis(n)), 'data-hit': 'a|' + n.id },
      h(Icon, { k: kind, slash: slashWhenOff && !on }), h('b', null, n.label), h('small', null, n.text), h(Spin, { n }));
  };
  const TestBtn = ({ n, asTile }) => {
    const active = n.value.t === 'bool' && n.value.v;
    if (asTile) return h('div', { className: cx('tile hit', active && 'live', dis(n)), 'data-hit': 'a|' + n.id },
      h(Icon, { k: active ? 'stop' : 'test' }), h('b', null, n.label), h('small', null, active ? 'tap to stop' : 'record + play'));
    return h('div', { className: cx('btn hit', active && 'live', 'tone-' + n.tone, dis(n)), 'data-hit': 'a|' + n.id },
      n.label, n.secondary != null && h('i', { className: 'prog', style: { width: Math.round(n.secondary * 100) + '%' } }));
  };
  const Meter = ({ n }) => {
    const has = n.value.t === 'number';
    const frac = has ? clamp((n.value.v + 60) / 60, 0, 1) : 0, pk = has && n.secondary != null ? clamp((n.secondary + 60) / 60, 0, 1) : null;
    return h('div', { className: 'meter', 'data-id': n.id, 'aria-label': n.label },
      h('div', { className: 'zones' }),
      has && h('div', { className: 'fill', style: { width: frac * 100 + '%', '--full': (1 / Math.max(frac, 0.01)) * 100 + '%' } }),
      has && pk != null && h('div', { className: 'peak', style: { left: `calc(${pk * 100}% - 3px)` } }),
      has ? h('span', { className: 'val' }, n.text) : h('div', { className: 'msg' }, n.disabled_reason));
  };
  const Radios = ({ n }) => h('div', { className: cx('radios', dis(n)) },
    n.options.map((o) => {
      const sel = n.value.v === o.id, want = n.pending && n.target && n.target.v === o.id;
      return h('div', { key: o.id, className: cx('opt hit', sel && 'sel', want && 'want'), 'data-hit': `o|${n.id}|${o.id}` },
        h('span', { className: 'dot' }), h('span', null, o.label), want && !sel && h(Spin, { n }));
    }));
  const SelStepper = ({ n }) => {
    const i = Math.max(0, n.options.findIndex((o) => o.id === n.value.v));
    return h('div', { className: cx('stepper', dis(n)) },
      h('div', { className: 'arrow hit', 'data-hit': `n|${n.id}|-1` }, '◀'),
      h('div', { className: 'mid hit', 'data-hit': `n|${n.id}|1` }, h('small', null, n.label + ` ${i + 1}/${n.options.length}`), h('span', null, n.text), h(Spin, { n })),
      h('div', { className: 'arrow hit', 'data-hit': `n|${n.id}|1` }, '▶'));
  };
  const Slider = ({ n, ends }) => {
    const g = n.range, v = n.value.v, f = (v - g.min) / (g.max - g.min), boost = v > 100;
    return h('div', { className: cx('slider', dis(n)) },
      ends && h('div', { className: 'step hit', 'data-hit': `d|${n.id}|-10` }, '−'),
      h('div', { className: 'track hit', 'data-hit': 's|' + n.id },
        h('div', { className: cx('fillbar', boost && 'boost'), style: { width: f * 100 + '%' } }),
        g.notches.map((x) => h('i', { key: x, className: 'notch', style: { left: ((x - g.min) / (g.max - g.min)) * 100 + '%' } })),
        h('div', { className: 'thumb', style: { left: f * 100 + '%' } })),
      ends && h('div', { className: 'step hit', 'data-hit': `d|${n.id}|10` }, '+'),
      h('span', { className: 'val' }, n.text));
  };
  const SlStepper = ({ n, name }) => h('div', { className: cx('stepper', dis(n)) },
    h('div', { className: 'arrow hit', 'data-hit': `d|${n.id}|-10` }, '−'),
    h('div', { className: 'mid' }, h('small', null, name || n.label), h('span', null, n.text)),
    h('div', { className: 'arrow hit', 'data-hit': `d|${n.id}|10` }, '+'));
  const MutePill = ({ n }) => h('div', { className: cx('mutebtn hit', n.value.v && 'on', dis(n)), 'data-hit': 'a|' + n.id }, n.value.v ? 'Muted' : 'Mute');
  const Person = ({ p, mode }) => {
    const [vol, mute] = p.children;
    return h('div', { className: 'person', 'data-id': p.id },
      h('div', { className: 'nm' }, p.tone === 'live' && h('i', { className: 'talk' }), p.label, h(MutePill, { n: mute })),
      mode === 'stepper' ? h(SlStepper, { n: vol, name: 'Volume' }) : h(Slider, { n: vol, ends: mode === 'ends' }));
  };

  function Panel({ tree, alt, vr, local, setLocal }) {
    const by = {};
    (function walk(n) { by[n.id] = n; n.children.forEach(walk); })(tree.root);
    const g = (id) => by[id];
    const people = by['voice.people'].children.filter((c) => c.id.startsWith('person.'));
    const status = [h(Notice, { key: 1, n: g('notice.voice') }), h(Notice, { key: 2, n: g('notice.action') })];
    const cls = cx('panel', vr ? 'vr' : 'desk', 'alt' + alt);
    if (alt === 'A') return h('div', { className: cls }, status,
      h('h3', null, 'Microphone and ears'), h(Switch, { n: g('voice.mic') }), h(Switch, { n: g('voice.deaf') }),
      h('h3', null, 'Level'), h(Meter, { n: g('voice.meter') }), h('div', { style: { height: 8 } }), h(TestBtn, { n: g('voice.test') }), h(Notice, { n: g('voice.test.note') }),
      h('h3', null, 'Devices'), h('div', { className: 'cap' }, 'Microphone'), h(Radios, { n: g('voice.input') }), h('div', { className: 'cap' }, 'Speakers'), h(Radios, { n: g('voice.output') }),
      h('h3', null, 'Volume'), h('div', { className: 'sl-head' }, g('volume.film').label), h(Slider, { n: g('volume.film') }), h('div', { className: 'sl-head' }, g('volume.voice').label), h(Slider, { n: g('volume.voice') }),
      h('h3', null, 'People'), h(Notice, { n: g('people.note') }), people.map((p) => h(Person, { key: p.id, p, mode: 'slider' })));
    if (alt === 'B') {
      const per = 3, pages = Math.max(1, Math.ceil(people.length / per)), pg = Math.min(local.page, pages - 1);
      return h('div', { className: cls }, status,
        h('div', { className: 'tiles' }, h(Tile, { n: g('voice.mic'), kind: 'mic', slashWhenOff: true }), h(Tile, { n: g('voice.deaf'), kind: 'ears', slashWhenOff: false }), h(TestBtn, { n: g('voice.test'), asTile: true })),
        h(Meter, { n: g('voice.meter') }), h(Notice, { n: g('voice.test.note') }),
        h(SelStepper, { n: g('voice.input') }), h(SelStepper, { n: g('voice.output') }),
        h(SlStepper, { n: g('volume.film') }), h(SlStepper, { n: g('volume.voice') }),
        h(Notice, { n: g('people.note') }),
        people.slice(pg * per, pg * per + per).map((p) => h(Person, { key: p.id, p, mode: 'stepper' })),
        h('div', { className: 'pager' }, h('span', { className: 'pg hit', 'data-hit': 'page||-1' }, '▲'), h('span', null, `People ${pg + 1}/${pages}`), h('span', { className: 'pg hit', 'data-hit': 'page||1' }, '▼')));
    }
    const me = local.tab === 'me';
    return h('div', { className: cls }, status,
      h('div', { className: 'tabs' }, [['me', 'Me'], ['room', 'Room volume']].map(([k, t]) => h('div', { key: k, className: cx('tab hit', local.tab === k && 'sel'), 'data-hit': 'tab||' + k }, t))),
      h('div', { style: { minHeight: vr ? 700 : 520 } }, me ? [
        h(Switch, { key: 'm', n: g('voice.mic') }), h(Switch, { key: 'd', n: g('voice.deaf') }),
        h('h3', { key: 'h' }, 'Level'), h(Meter, { key: 'me', n: g('voice.meter') }), h('div', { key: 's', style: { height: 8 } }), h(TestBtn, { key: 't', n: g('voice.test') }), h(Notice, { key: 'tn', n: g('voice.test.note') }),
        h(SelStepper, { key: 'i', n: g('voice.input') }), h(SelStepper, { key: 'o', n: g('voice.output') }),
      ] : [
        h('div', { key: 'f', className: 'sl-head' }, g('volume.film').label), h(Slider, { key: 'fs', n: g('volume.film'), ends: true }),
        h('div', { key: 'v', className: 'sl-head' }, g('volume.voice').label), h(Slider, { key: 'vs', n: g('volume.voice'), ends: true }),
        h('h3', { key: 'ph' }, 'People'), h(Notice, { key: 'pn', n: g('people.note') }),
        people.map((p) => h(Person, { key: p.id, p, mode: 'ends' })),
      ]));
  }

  // ---------------------------------------------------------------- the page
  function App({ engine, fixtures }) {
    const q = new URLSearchParams(location.search);
    const [sim] = useState(() => new Sim(engine, fixtures));
    const [, setTick] = useState(0);
    const [frame, setFrame] = useState(q.get('frame') || 'desktop');
    const [alt, setAlt] = useState(q.get('alt') || 'A');
    const [local, setLocalS] = useState({ tab: 'me', page: 0 });
    const [jitter, setJitter] = useState(q.get('jitter') === '1');
    const [showT, setShowT] = useState(q.get('targets') === '1');
    const [minDeg, setMinDeg] = useState(2.5);
    const [zoom, setZoom] = useState(1.4);
    const [people, setPeople] = useState(3);
    const [fixName, setFixName] = useState('');
    const [fault, setFaultS] = useState('normal');
    const [W, setW] = useState(700);
    const [ph, setPh] = useState(600);
    const [targets, setTargets] = useState([]);
    const [shifts, setShifts] = useState(0);
    const [misses, setMisses] = useState([]);
    const stageRef = useRef(null), panelRef = useRef(null), mouse = useRef({ x: 0, y: 0, in: false }), drag = useRef(null);
    const treeRef = useRef(null), baseline = useRef({ key: '', h: null }), geom = useRef({});
    const setLocal = (p) => setLocalS((l) => ({ ...l, ...p }));
    const vr = frame !== 'desktop';

    useEffect(() => {
      let last = performance.now();
      const id = setInterval(() => { const n = performance.now(); sim.step(Math.min(200, n - last)); last = n; setTick((x) => x + 1); }, 50);
      return () => clearInterval(id);
    }, [sim]);
    useEffect(() => {
      const ro = new ResizeObserver(() => stageRef.current && setW(Math.min(760, stageRef.current.parentElement.clientWidth)));
      ro.observe(stageRef.current.parentElement); return () => ro.disconnect();
    }, []);
    useEffect(() => {
      if (q.get('fixture')) { sim.pickFixture(q.get('fixture')); setFixName(q.get('fixture')); }
      if (q.get('fault')) { sim.setFault(q.get('fault')); setFaultS(q.get('fault')); }
      if (q.get('people')) { setPeople(+q.get('people')); }
    }, []);
    useEffect(() => { sim.people = people; sim.reports.people = sim.peopleList(); }, [people]);

    const tree = engine.view(sim.reports, sim.ui);
    treeRef.current = tree;

    // geometry: how big the panel is on screen and what a pixel of it is in the world
    const F = FRAMES[frame];
    const angW = vr ? (2 * Math.atan(F.widthCm / 2 / F.distCm) * 180) / Math.PI : 0;
    const ppd = W / 90; // the stage shows a 90 degree wide view
    const zEff = vr ? Math.min(zoom, (W - 24) / (angW * ppd)) : 1;
    const scale = vr ? (angW * ppd * zEff) / INTERNAL_W : 1;
    const cmPerPx = vr ? F.widthCm / INTERNAL_W : 0;
    const wobPx = vr ? (F.distCm * Math.tan(rad(1))) / cmPerPx : 0; // 1 degree of laser wobble, in panel pixels
    const minPx = vr ? (2 * F.distCm * Math.tan(rad(minDeg / 2))) / cmPerPx : 24;
    const panelW = vr ? INTERNAL_W : Math.min(380, W - 4);
    geom.current = { scale, vr, wobPx, jitter };

    useLayoutEffect(() => {
      const el = panelRef.current; if (!el) return;
      const hgt = el.offsetHeight;
      if (hgt !== ph) setPh(hgt);
      const key = [frame, alt, local.tab, local.page, people, W].join('|');
      if (baseline.current.key !== key) { baseline.current = { key, h: hgt }; setShifts(0); }
      else if (baseline.current.h !== hgt) { baseline.current.h = hgt; setShifts((s) => s + 1); }
      const base = el.getBoundingClientRect();
      const s = scale || 1;
      const list = [...el.querySelectorAll('[data-hit]')].filter((e) => !/^(tab|page)\|/.test(e.dataset.hit)).map((e) => {
        const r = e.getBoundingClientRect();
        const w = r.width / s, hh = r.height / s;
        return { x: Math.round((r.left - base.left) / s), y: Math.round((r.top - base.top) / s), w: Math.round(w), h: Math.round(hh), ok: Math.min(w, hh) >= minPx };
      });
      if (JSON.stringify(list) !== JSON.stringify(targets)) setTargets(list);
    });

    // ---- pointer: one pipeline for all three frames; the laser frames add wobble
    const wobble = () => {
      if (!geom.current.vr || !geom.current.jitter) return { x: 0, y: 0 };
      const t = performance.now() / 1000, A = geom.current.wobPx * geom.current.scale;
      return { x: A * (Math.sin(6.28 * 1.3 * t) + 0.5 * Math.sin(6.28 * 2.9 * t + 1)) / 1.5, y: A * (Math.sin(6.28 * 1.7 * t + 2) + 0.5 * Math.sin(6.28 * 3.1 * t)) / 1.5 };
    };
    const effective = () => { const w = wobble(); return { x: mouse.current.x + w.x, y: mouse.current.y + w.y }; };
    const hitAt = (p) => {
      for (const el of document.elementsFromPoint(p.x, p.y)) {
        if (el.dataset && el.dataset.hit && panelRef.current && panelRef.current.contains(el)) return el;
      }
      return null;
    };
    const slide = (el, p) => {
      const [, id] = el.dataset.hit.split('|'), r = el.getBoundingClientRect();
      const n = treeRef.current && findNode(treeRef.current.root, id);
      if (!n) return;
      const v = n.range.min + clamp((p.x - r.left) / r.width, 0, 1) * (n.range.max - n.range.min);
      sim.dispatch({ t: 'set_value', id, value: v });
    };
    const act = (el) => {
      const [kind, id, arg] = el.dataset.hit.split('|');
      el.classList.add('flash'); setTimeout(() => el.classList.remove('flash'), 160);
      const n = id && findNode(treeRef.current.root, id);
      if (kind === 'a') sim.dispatch({ t: 'activate', id });
      else if (kind === 'o') sim.dispatch({ t: 'select', id, option: arg });
      else if (kind === 'n') { const i = n.options.findIndex((o) => o.id === n.value.v); const o = n.options[(i + +arg + n.options.length) % n.options.length]; sim.dispatch({ t: 'select', id, option: o.id }); }
      else if (kind === 'd') sim.dispatch({ t: 'set_value', id, value: n.value.v + +arg });
      else if (kind === 'tab') setLocal({ tab: arg });
      else if (kind === 'page') setLocal({ page: Math.max(0, local.page + +arg) });
    };
    const rel = (e) => { const r = stageRef.current.getBoundingClientRect(); return { x: e.clientX, y: e.clientY, rx: e.clientX - r.left, ry: e.clientY - r.top }; };
    const onMove = (e) => {
      const p = rel(e); mouse.current = { x: p.x, y: p.y, in: true };
      if (drag.current) slide(drag.current, effective());
    };
    const onDown = (e) => {
      const p = rel(e); mouse.current = { x: p.x, y: p.y, in: true };
      const eff = effective();
      const el = hitAt(eff);
      if (!el) {
        if (vr) { const r = stageRef.current.getBoundingClientRect(); setMisses((m) => [...m.slice(-3), { id: performance.now(), x: eff.x - r.left, y: eff.y - r.top }]); }
        return;
      }
      if (el.dataset.hit.startsWith('s|')) { drag.current = el; slide(el, eff); } else act(el);
    };
    useEffect(() => { const up = () => { drag.current = null; }; window.addEventListener('pointerup', up); return () => window.removeEventListener('pointerup', up); }, []);
    useEffect(() => { if (misses.length) { const t = setTimeout(() => setMisses((m) => m.slice(1)), 650); return () => clearTimeout(t); } }, [misses]);

    // ---- chrome around the stage
    const small = targets.filter((t) => !t.ok).length;
    const fx = sim.fixture, fr = fx && fx.frames[sim.frameIdx];
    const stageH = vr ? Math.max(Math.round(W * 0.62), ph * scale + 40) : undefined;
    const rect = stageRef.current ? stageRef.current.getBoundingClientRect() : { left: 0, top: 0 };
    const w = wobble();
    const Seg = ({ value, set, items }) => h('div', { className: 'seg' }, Object.entries(items).map(([k, t]) => h('button', { key: k, 'aria-pressed': value === k, onClick: () => set(k) }, t)));

    const panel = h(Panel, { tree, alt, vr, local, setLocal });
    window.__mock = { sim, engine, tree, targets, shifts };

    return h('main', null,
      h('h1', null, 'Prim voice panel mockup'),
      h('p', { className: 'sub' }, 'Every state, label and enabled flag below is computed by the same Rust view function the Godot client will use. The owner is faked here.'),
      h('div', { className: 'bar' },
        h('label', null, 'Frame', h(Seg, { value: frame, set: setFrame, items: { desktop: 'Desktop popup', wrist: 'Wrist panel', world: 'World panel' } })),
        h('label', null, 'Layout', h(Seg, { value: alt, set: setAlt, items: { A: 'A Settings page', B: 'B Quick menu', C: 'C Two tabs' } }))),
      h('div', { className: 'bar' },
        h('label', null, 'Recorded state (real session captures)', h('select', { value: fixName, onChange: (e) => { setFixName(e.target.value); sim.pickFixture(e.target.value); } },
          h('option', { value: '' }, 'Live fake owner (healthy)'), fixtures.map((f) => h('option', { key: f.name, value: f.name }, f.title)))),
        h('label', null, 'Owner behaviour', h('select', { value: fault, onChange: (e) => { setFaultS(e.target.value); sim.setFault(e.target.value); } },
          [['normal', 'Normal (answers in ~0.4 s)'], ['slow', 'Slow (answers in ~2.2 s)'], ['refuse', 'Refuses changes'], ['vanish', 'Vanishes (stops answering)']].map(([k, t]) => h('option', { key: k, value: k }, t)))),
        h('label', null, 'People in room', h('select', { value: people, onChange: (e) => setPeople(+e.target.value) }, [0, 1, 3, 5].map((n) => h('option', { key: n, value: n }, n))))),
      fx && h('div', { className: 'bar' },
        h('label', { style: { flex: '1 1 260px' } }, `Frame ${sim.frameIdx + 1} of ${fx.frames.length}: ${fr.t_ms / 1000}s${fr.ok ? '' : ' (status call failed)'}`,
          h('input', { type: 'range', min: 0, max: fx.frames.length - 1, value: sim.frameIdx, disabled: !!sim.playing, onChange: (e) => sim.setFrame(+e.target.value) })),
        h('button', { className: 'plain', onClick: () => (sim.playing ? sim.endPlayback() : sim.play()) }, sim.playing ? 'Stop' : 'Play recording')),
      vr && h('div', { className: 'bar' },
        h('label', { className: 'chk' }, h('input', { type: 'checkbox', checked: jitter, onChange: (e) => setJitter(e.target.checked) }), 'Laser wobble 1°'),
        h('label', { className: 'chk' }, h('input', { type: 'checkbox', checked: showT, onChange: (e) => setShowT(e.target.checked) }), 'Show target sizes'),
        h('label', null, 'Minimum target (°)', h('input', { type: 'number', min: 1, max: 6, step: 0.5, value: minDeg, style: { width: 80 }, onChange: (e) => setMinDeg(+e.target.value || 2.5) })),
        h('label', null, 'Page zoom', h('input', { type: 'range', min: 1, max: 2.2, step: 0.1, value: zoom, onChange: (e) => setZoom(+e.target.value) }))),
      h('div', { className: 'chips' },
        h('span', { className: 'chip' }, 'phase: ' + tree.phase),
        h('span', { className: cx('chip', shifts ? 'bad' : 'good') }, `layout shifts: ${shifts} (panel ${ph} px tall)`),
        showT && h('span', { className: cx('chip', small ? 'bad' : 'good') }, `${small} of ${targets.length} targets under ${vr ? minDeg + '°' : '24 px'}`)),
      h('div', { className: cx('stage', vr && 'vr'), ref: stageRef, style: { height: stageH, maxWidth: W }, onPointerMove: onMove, onPointerDown: onDown, onPointerLeave: () => { mouse.current.in = false; } },
        frame === 'world' && h('div', { className: 'screen', style: { left: '20%', right: '20%', top: 10, height: Math.round(W * 0.1) } }, 'film screen'),
        vr
          ? h('div', { className: 'panelwrap', style: { width: INTERNAL_W, left: Math.round((W - INTERNAL_W * scale) / 2), top: frame === 'world' ? Math.round(W * 0.1) + 28 : 20, transform: `scale(${scale})` } },
            h('div', { ref: panelRef }, panel),
            showT && targets.map((t, i) => h('div', { key: i, className: 'tgtbox ' + (t.ok ? 'ok' : 'small'), style: { left: t.x, top: t.y, width: t.w, height: t.h } })))
          : h('div', { className: 'window', style: { width: panelW } },
            h('div', { className: 'tb' }, h('span', null, 'Prim — Voice and audio'), h('span', null, '✕')),
            h('div', { style: { position: 'relative' } }, h('div', { ref: panelRef }, panel),
              showT && targets.map((t, i) => h('div', { key: i, className: 'tgtbox ' + (t.ok ? 'ok' : 'small'), style: { left: t.x, top: t.y, width: t.w, height: t.h } })))),
        vr && jitter && mouse.current.in && h('div', { className: 'reticle', style: { left: mouse.current.x - rect.left + w.x, top: mouse.current.y - rect.top + w.y } }),
        vr && jitter && mouse.current.in && h('div', { className: 'wobblering', style: { left: mouse.current.x - rect.left - wobPx * scale, top: mouse.current.y - rect.top - wobPx * scale, width: wobPx * scale * 2, height: wobPx * scale * 2 } }),
        misses.map((m) => h('div', { key: m.id, className: 'miss', style: { left: m.x, top: m.y } }))),
      h('p', { className: 'note' }, vr
        ? `${F.name}: ${F.note}, so ${angW.toFixed(1)}° across; 1 panel pixel = ${(cmPerPx * 10).toFixed(2)} mm. A 1° laser wobble is ${(F.distCm * Math.tan(rad(1))).toFixed(1)} cm = ${wobPx.toFixed(0)} px here. Minimum target ${minDeg}° = ${(2 * F.distCm * Math.tan(rad(minDeg / 2))).toFixed(1)} cm = ${minPx.toFixed(0)} px. No hover state carries information: a disabled control explains itself when pressed.`
        : 'Desktop popup: mouse, hover only brightens, nothing is shown on hover. Pressing a disabled control shows its reason in the notice.'),
      h('details', null, h('summary', null, 'Intents and answers (what the panel asked, what the fake owner did)'), h('div', { className: 'log' }, sim.log.join('\n') || ' ')));
  }

  function findNode(n, id) { if (n.id === id) return n; for (const c of n.children) { const r = findNode(c, id); if (r) return r; } return null; }

  window.PrimMock = { start: async function (engineFactory, fixtures) {
    const engine = await engineFactory();
    ReactDOM.createRoot(document.getElementById('root')).render(h(App, { engine, fixtures }));
  } };
})();
