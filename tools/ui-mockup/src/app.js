// Prim voice panel mockup. Everything the panel decides (what is enabled, pending, live, withdrawn)
// comes from the Rust view/update in prim_view.wasm; this file only draws the tree and plays the
// part of the owner (a fake session/voice) so the clicks have something to answer them.
(function () {
  'use strict';
  const { createElement: h, useState, useEffect, useRef, useLayoutEffect } = React;
  const cx = (...a) => a.filter(Boolean).join(' ');
  const clamp = (v, a, b) => Math.max(a, Math.min(b, v));
  const rad = (d) => (d * Math.PI) / 180;
  const FRAMES = {
    desktop: { name: 'Game menu (Esc)' },
    wrist: { name: 'Wrist panel', widthCm: 30, distCm: 40, note: '30 cm wide, seen at 40 cm' },
    world: { name: 'Worldspace panel', widthCm: 120, distCm: 200, note: '1.2 m wide, seen at 2 m' },
  };
  const PEOPLE = [['ana', 'Ana'], ['bo', 'Bo'], ['chen', 'Chen'], ['dee', 'Dee'], ['eli', 'Eli']];
  const DEVICES = {
    inputs: [{ id: 'usb', name: 'USB headset microphone', default: true }, { id: 'built-in', name: 'Built-in microphone' }, { id: 'cam', name: 'Webcam microphone' },
      { id: 'long', name: 'Razer Seiren Elite Professional Studio Condenser USB Microphone (Analog Stereo, Front Panel)' }],
    outputs: [{ id: 'hp', name: 'Headphones (USB)', default: true }, { id: 'spk', name: 'Speakers' }, { id: 'hdmi', name: 'HDMI monitor' },
      { id: 'bt', name: 'Bluetooth speaker (will not open)' }, { id: 'long', name: 'HDA NVidia HDMI/DisplayPort 3 Digital Surround 5.1 (HDMI) Output on the Left Monitor' }],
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
      this.ui = { tab: 'room' };
      this.log = [];
      this.talking = false; // the person is speaking into the microphone (the meter and the mute hint hear it)
      this.menuOpen = true; // the game menu is showing (Esc); the meter's lease follows it
      this.hudMonitor = false;
      this.room = { phase: 'choose', joining: false, lifecycle: '', attached: false, error: '', name: '', my_id: '', invite: '', members: [] };
      this.watch = { status: 'Nothing loaded.', spatial: false };
      this.hasVideo = true;
      this.replies = [];
      this.frozen = false;
      this.playing = null; // {fixture, start}
      this.fixture = null; this.frameIdx = 0;
      this.v = { running: true, wanted: true, mic: false, deaf: false, state: 'running', detail: '', pid: 4242, starts: 1, audio_open: true, audio_error: '', phase: 'ready' };
      this.monitor = false; // what the panel's tree says it wants held open (the meter lease)
      this.unwired = this.unwired || [];
      this.dev = { input: 'usb', output: 'hp' };
      // what voice publishes about devices and gains (selected null: follow the system default)
      this.audio = { input: null, output: null, voice_cdb: 0, people: {}, notice: '', seq: 0, lost: false };
      this.reopenUntil = 0;
      this.test = { phase: 'idle', start: 0, failed: '' };
      this.nextReport = 0; this.nextLevel = 0;
      this.coarse = null; // the session's 2 Hz copy of the level
      this.reports = { now_ms: 0, voice: null, voice_at_ms: null, level: null, level_at_ms: null, devices: this.devices(), people: this.peopleList(), unwired: this.unwired, room: this.room, watch: this.hasVideo ? this.watch : null };
      this.postVoice();
    }
    audioState() {
      const a = this.audio, name = (list, id) => (list.find((d) => d.id === id) || {}).name || '';
      const def = (list) => (list.find((d) => d.default) || list[0]).id;
      return {
        inputs: DEVICES.inputs, outputs: DEVICES.outputs,
        input: { selected: a.lost ? 'gone-headset' : a.input, active: name(DEVICES.inputs, a.input && !a.lost ? a.input : def(DEVICES.inputs)) },
        output: { selected: a.output, active: name(DEVICES.outputs, a.output || def(DEVICES.outputs)) },
        voice_cdb: a.voice_cdb, people: { ...a.people }, notice: a.lost ? 'Gone Headset Mic is not connected; using the system default microphone' : a.notice, seq: a.seq,
      };
    }
    devices() { return { inputs: DEVICES.inputs, outputs: DEVICES.outputs, input: this.dev.input, output: this.dev.output }; }
    peopleList() { return PEOPLE.slice(0, this.people).map(([id, name]) => ({ id, name, speaking: false })); }
    say(s) { this.log.unshift(`${(this.t / 1000).toFixed(1).padStart(5)}s  ${s}`); this.log.length = Math.min(this.log.length, 14); }
    ownerVoice() {
      const v = { ...this.v };
      if (this.t < this.reopenUntil && v.running) { v.audio_open = false; v.audio_error = 'opening the audio devices'; v.phase = 'starting'; }
      v.mic_level = this.coarse;
      v.audio = this.audioState();
      const tt = this.test;
      v.loopback = tt.phase === 'idle' ? { state: 'idle', t: 0, of: 0, reason: '', refused: '' }
        : tt.phase === 'failed' ? { state: 'failed', t: 0, of: 4, reason: tt.failed, refused: '' }
        : { state: tt.phase, t: Math.min(4, (this.t - tt.start) / 1000), of: 4, reason: '', refused: '' };
      return v;
    }
    postVoice() { this.reports.voice = this.ownerVoice(); this.reports.voice_at_ms = Math.floor(this.t); }
    capturing() { return !this.frozen && this.v.running && this.v.audio_open && this.t >= this.reopenUntil && (this.v.mic || this.monitor || this.hudMonitor || this.test.phase === 'recording'); }

    step(dt) {
      this.t += dt;
      const now = Math.floor(this.t);
      const r = this.reports;
      r.now_ms = now;
      const vt = this.engine.view(r, this.ui);
      this.monitor = !!vt.monitor && this.menuOpen;
      this.hudMonitor = !!vt.hud.monitor;
      r.room = this.room; r.watch = this.hasVideo ? this.watch : null;
      r.unwired = this.unwired;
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
        if (tt.phase === 'recording' && now - tt.start >= 4000) { tt.phase = 'playing'; tt.start = now; this.say('test: playing back'); }
        else if (tt.phase === 'playing' && now - tt.start >= 4000) { tt.phase = 'done'; this.say('test: done'); }
      }
      if (now >= this.nextLevel) {
        this.nextLevel = now + 50;
        if (this.capturing()) {
          const s = this.t / 1000;
          const env = Math.abs(Math.sin(s * 9.7)) * Math.abs(Math.sin(s * 1.9 + 0.4)) ** 0.6;
          const rms = this.talking ? -48 + env * 30 + Math.sin(s * 31) * 1.5 : -66 + Math.sin(s * 7) * 3; // speech, or room noise
          r.level = { rms_db: Math.round(rms * 10) / 10, peak_db: Math.min(-0.5, Math.round((rms + 7 + Math.abs(Math.sin(s * 17)) * 6) * 10) / 10) };
          r.level_at_ms = now;
          if (now >= this.nextReport - 450) this.coarse = r.level;
        } else if (!this.frozen) { r.level = null; r.level_at_ms = null; this.coarse = null; }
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
      if (f.ok && f.voice) { this.v = { phase: 'ready', ...f.voice }; this.frozen = false; this.reopenUntil = 0; this.postVoice(); }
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
      } else if (i.t === 'set_voice_volume' || i.t === 'set_person_volume') {
        if (this.frozen || this.playing) return;
        this.replies.push({ at: Math.floor(this.t + 120), run: () => {
          if (i.t === 'set_voice_volume') this.audio.voice_cdb = i.cdb;
          else if (i.cdb === 0) delete this.audio.people[i.id]; else this.audio.people[i.id] = i.cdb;
          this.postVoice();
        } });
      } else if (i.t === 'set_mute_hint') {
        this.say('the mute hint is ' + (i.on ? 'on' : 'off') + ': ' + (i.on ? 'the menu round\'s lease keeps the microphone open while muted' : 'the lease is released, capture closes while muted'));
      } else if (i.t.startsWith('room_')) {
        this.roomIntent(i);
      } else if (i.t.startsWith('watch_')) {
        this.say('theater: ' + i.t);
        if (i.t === 'watch_spatial') this.watch.spatial = i.on;
        if (i.t === 'watch_load') this.watch.status = i.source ? 'Loading ' + i.source : 'Nothing loaded.';
        if (i.t === 'watch_toggle') this.watch.status = this.watch.status.startsWith('Playing') ? 'Paused 00:12 / 10:00' : 'Playing 00:12 / 10:00';
      } else if (i.t === 'mic_test') {
        this.say('test lease: the requester ' + (i.action === 'cancel' ? 'cancels' : 'starts and keeps renewing'));
        if (this.frozen || this.playing) return;
        if (i.action === 'cancel') { this.test.phase = 'idle'; return; }
        this.test = this.fault === 'refuse' ? { phase: 'failed', start: 0, failed: 'the input device is busy' } : { phase: 'recording', start: Math.floor(this.t), failed: '' };
      }
    }
    // the fake room session: host or join takes a moment, then the room is open with the people
    roomIntent(i) {
      const R = this.room, at = (ms, f) => this.replies.push({ at: Math.floor(this.t + ms), run: f });
      const enter = () => {
        R.phase = 'in_room'; R.lifecycle = 'open'; R.my_id = 'ab12'; R.error = '';
        R.members = [{ id: 'ab12', name: R.name || 'You', me: true, online: true }, ...this.peopleList().map((p, k) => ({ id: p.id + k, name: p.name, me: false, online: k % 4 !== 3 }))];
      };
      if (i.name !== undefined && i.name) R.name = i.name;
      switch (i.t) {
        case 'room_set_name': R.name = i.name; if (R.phase === 'in_room') R.members[0].name = i.name || 'You'; break;
        case 'room_host': R.phase = 'pending'; R.joining = false; at(700, enter); break;
        case 'room_join':
          R.phase = 'pending'; R.joining = true;
          at(900, () => { if (R.phase !== 'pending') return; if (!/^prim1/.test(i.token)) { R.phase = 'choose'; R.error = 'That is not an invite: it should start with prim1.'; } else enter(); });
          break;
        case 'room_cancel': R.phase = 'choose'; break;
        case 'room_invite': at(300, () => { R.invite = 'prim1' + Math.random().toString(36).slice(2, 10).repeat(4); }); break;
        case 'room_copy_invite': this.say('copied to the clipboard'); this.dispatch({ t: 'note', text: 'Invite copied.' }); break;
        case 'room_paste': this.dispatch({ t: 'set_text', id: 'room.token', text: 'prim1' + 'q7x2m9k4'.repeat(4) }); break;
        case 'room_leave': R.phase = 'choose'; R.members = []; R.invite = ''; R.lifecycle = ''; break;
        case 'room_quit': this.say('quit: the client would exit here'); break;
      }
    }
    finish(ctl, i) {
      // phase follows the voice process, as prim-session's phase_of says it
      if (this.fault === 'vanish' || this.frozen) return;
      const refuse = (why) => { this.say('owner refuses: ' + why); this.dispatch({ t: 'reply', control: ctl, seq: i.seq, outcome: 'refused', reason: why }); };
      if (this.fault === 'refuse') return refuse('voice refused the change');
      const v = this.v;
      if (ctl === 'mic') { if (i.on && !v.audio_open) return refuse('no input device'); v.mic = i.on; }
      if (ctl === 'deaf') { if (!i.on && !v.audio_open) return refuse('no output device'); v.deaf = i.on; }
      if (ctl === 'input' || ctl === 'output') {
        // A device that will not open is put back: the old one keeps working, the reason is the notice.
        if (i.id === 'bt') {
          this.audio.notice = 'could not use the speakers Bluetooth speaker: the device did not open; kept the previous ones';
          this.audio.seq++; this.postVoice(); this.nextReport = this.t + 500;
          return refuse('the device did not open');
        }
        this.audio[ctl] = i.id === '' ? null : i.id; this.audio.notice = ''; this.audio.seq++;
        if (ctl === 'input') this.audio.lost = false;
        this.reopenUntil = Math.floor(this.t) + 900;
      }
      this.postVoice(); this.nextReport = this.t + 500;
      this.dispatch({ t: 'reply', control: ctl, seq: i.seq, outcome: 'confirmed', reason: null });
    }
  }

  // ---------------------------------------------------------------- drawing the tree
  // Every node is drawn at the rectangle the tree gives it (the Godot panel does the same): the
  // panel has one size, every slot keeps its rectangle in every state, nothing here lays out.
  // All components live at module level. A component defined inside a render function is a new
  // type on every render, so React unmounts and remounts it, and an element pressed between two
  // renders is gone before the pointer comes up (the click never lands). tools/ui-mockup/click-check.mjs
  // presses, waits 120 ms and releases to make sure that stays true.
  const ICON = {
    mic: 'M12 14a3 3 0 0 0 3-3V6a3 3 0 0 0-6 0v5a3 3 0 0 0 3 3zm5-3a5 5 0 0 1-10 0H5a7 7 0 0 0 6 6.92V21h2v-3.08A7 7 0 0 0 19 11h-2z',
    ears: 'M12 3a9 9 0 0 0-9 9v7a2 2 0 0 0 2 2h2v-8H5v-1a7 7 0 0 1 14 0v1h-2v8h2a2 2 0 0 0 2-2v-7a9 9 0 0 0-9-9z',
  };
  const Icon = ({ k, slash }) => h('svg', { viewBox: '0 0 24 24', 'aria-hidden': true }, h('path', { d: ICON[k] }),
    slash && h('path', { d: 'M3 4.5 4.5 3 21 19.5 19.5 21z', fill: 'currentColor', stroke: 'var(--p-ctl)', strokeWidth: 1.2 }));
  const dis = (n) => (n.enabled ? '' : 'disabled');
  const place = (n) => ({ left: n.rect.x, top: n.rect.y, width: n.rect.w, height: n.rect.h });
  const Spin = ({ n }) => (n.pending ? h('i', { className: 'spin' }) : null);

  const Notice = ({ n }) => h('div', { className: 'nd notice tone-' + n.tone, style: { ...place(n), '--lines': n.reserved_lines }, 'data-id': n.id }, n.text);
  const Label = ({ n }) => h('div', { className: cx('nd plabel', n.tone === 'live' && 'talk'), style: place(n), 'data-id': n.id }, n.text);
  const Btn = ({ n }) => h('div', { className: cx('nd btn hit', n.value.t === 'bool' && n.value.v && 'live', 'tone-' + n.tone, dis(n)), style: place(n), 'data-id': n.id, 'data-hit': 'a|' + n.id },
    n.label, n.secondary != null && h('i', { className: 'prog', style: { width: Math.round(n.secondary * 100) + '%' } }));
  const Tab = ({ n }) => h('div', { className: cx('nd tab hit', n.value.t === 'bool' && n.value.v && 'sel', dis(n)), style: place(n), 'data-id': n.id, 'data-hit': 'a|' + n.id }, n.label);
  const Toggle = ({ n }) => {
    const on = n.value.t === 'bool' && n.value.v, unk = n.value.t === 'unknown';
    return h('div', { className: cx('nd row hit', dis(n)), style: place(n), 'data-id': n.id, 'data-hit': 'a|' + n.id },
      h('span', { className: 'lab' }, n.label), h('span', { className: 'state tone-' + n.tone }, n.text),
      h('span', { className: cx('sw', on && 'on', unk && 'unk') }, h('i')), h(Spin, { n }));
  };
  const Meter = ({ n }) => {
    const has = n.value.t === 'number';
    const frac = has ? clamp((n.value.v + 60) / 60, 0, 1) : 0, pk = has && n.secondary != null ? clamp((n.secondary + 60) / 60, 0, 1) : null;
    return h('div', { className: 'nd meter', style: place(n), 'data-id': n.id, 'aria-label': n.label },
      h('div', { className: 'zones' }),
      has && h('div', { className: 'fill', style: { width: frac * 100 + '%', '--full': (1 / Math.max(frac, 0.01)) * 100 + '%' } }),
      has && pk != null && h('div', { className: 'peak', style: { left: `calc(${pk * 100}% - 3px)` } }),
      h('span', { className: 'cap' }, n.label), has ? h('span', { className: 'val' }, n.text) : h('div', { className: 'msg' }, n.disabled_reason));
  };
  const Select = ({ n }) => h('div', { className: cx('nd stepper', dis(n)), style: place(n), 'data-id': n.id },
    h('div', { className: 'mid' }, h('small', null, n.label), h('span', null, n.text)),
    h('div', { className: 'arrow hit', 'data-hit': `n|${n.id}|-1` }, '◀'),
    h('div', { className: 'arrow hit', 'data-hit': `n|${n.id}|1` }, '▶'),
    h(Spin, { n }));
  const Slider = ({ n }) => {
    const g = n.range, v = n.value.v, f = (v - g.min) / (g.max - g.min), boost = v > 100;
    return h('div', { className: cx('nd slider', dis(n)), style: place(n), 'data-id': n.id },
      h('div', { className: 'cap' }, n.label + ' ' + n.text),
      h('div', { className: 'ctl' },
        h('div', { className: 'step hit', 'data-hit': `d|${n.id}|-${g.step}` }, '−'),
        h('div', { className: 'track hit', 'data-hit': 's|' + n.id },
          h('div', { className: cx('fillbar', boost && 'boost'), style: { width: f * 100 + '%' } }),
          g.notches.map((x) => h('i', { key: x, className: 'notch', style: { left: ((x - g.min) / (g.max - g.min)) * 100 + '%' } })),
          h('div', { className: 'thumb', style: { left: f * 100 + '%' } })),
        h('div', { className: 'step hit', 'data-hit': `d|${n.id}|${g.step}` }, '+')));
  };
  const Field = ({ n, sim }) => {
    const ro = !n.actions.includes('set_text');
    return h('input', { className: cx('nd field', ro && 'ro'), style: place(n), 'data-id': n.id, type: 'text', value: n.value.t === 'text' ? n.value.v : '', placeholder: n.label, readOnly: ro, spellCheck: false,
      onChange: (e) => { if (sim) { sim.dispatch({ t: 'set_text', id: n.id, text: e.target.value }); sim.bump(); } } });
  };
  const NodeView = ({ n, sim }) => {
    switch (n.role) {
      case 'notice': return h(Notice, { n });
      case 'label': return h(Label, { n });
      case 'button': return h(Btn, { n });
      case 'tab': return h(Tab, { n });
      case 'toggle': return h(Toggle, { n });
      case 'meter': return h(Meter, { n });
      case 'select': return h(Select, { n });
      case 'slider': return h(Slider, { n });
      case 'field': return h(Field, { n, sim });
      default: return h(React.Fragment, null, n.children.map((c) => h(NodeView, { key: c.id, n: c, sim })));
    }
  };
  const Panel = ({ tree, vr, sim }) => h('div', { className: cx('panel', vr ? 'vr' : 'desk'), style: { width: tree.width, height: tree.height, opacity: 1, '--bg-alpha': tree.background }, 'data-tab': tree.tab, 'data-page': tree.page, 'data-pages': tree.pages, 'data-bg': tree.background },
    h(NodeView, { n: tree.root, sim }));
  // The mute hint: a pill drawn with the menu closed. It copies the tree's opacity; nothing animates here.
  const Hud = ({ hud }) => hud.opacity > 0 ? h('div', { className: cx('hudpill', hud.reason === 'unmuted' && 'on'), style: { opacity: hud.opacity }, 'data-hud': hud.reason }, h('i'), hud.text) : null;
  const Seg = ({ value, set, items }) => h('div', { className: 'seg' }, Object.entries(items).map(([k, t]) => h('button', { key: k, 'aria-pressed': value === k, onClick: () => set(k) }, t)));

  // ---------------------------------------------------------------- the page
  function App({ engine, fixtures }) {
    const q = new URLSearchParams(location.search);
    const [sim] = useState(() => new Sim(engine, fixtures));
    const [, setTick] = useState(0);
    sim.bump = () => setTick((x) => x + 1); // a typed key must re-render before the browser puts the old value back
    const [frame, setFrame] = useState(q.get('frame') || 'desktop');
    const [host, setHost] = useState(q.get('host') || 'full');
    const [jitter, setJitter] = useState(q.get('jitter') === '1');
    const [showT, setShowT] = useState(q.get('targets') === '1');
    const [minDeg, setMinDeg] = useState(2.5);
    const [zoom, setZoom] = useState(1.4);
    const [people, setPeople] = useState(+(q.get('people') || 3));
    const [fixName, setFixName] = useState('');
    const [fault, setFaultS] = useState('normal');
    const [W, setW] = useState(700);
    const [ph, setPh] = useState(600);
    const [targets, setTargets] = useState([]);
    const [shifts, setShifts] = useState(0);
    const [misses, setMisses] = useState([]);
    const stageRef = useRef(null), panelRef = useRef(null), mouse = useRef({ x: 0, y: 0, in: false }), drag = useRef(null);
    const treeRef = useRef(null), baseline = useRef({ key: '', h: null }), geom = useRef({});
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
    useEffect(() => { sim.unwired = []; sim.reports.unwired = sim.unwired; }, [host]);
    useEffect(() => { const t = q.get('tab'); if (t) sim.dispatch({ t: 'activate', id: 'tab.' + t }); }, []);
    const [open, setOpen] = useState(q.get('open') !== '0');
    useEffect(() => { sim.menuOpen = open; }, [open]);
    useEffect(() => { const k = (e) => { if (e.key === 'Escape') setOpen((o) => !o); }; window.addEventListener('keydown', k); return () => window.removeEventListener('keydown', k); }, []);
    const [talking, setTalking] = useState(q.get('talk') === '1');
    useEffect(() => { sim.talking = talking; }, [talking]);
    useEffect(() => { if (q.get('mute') === '1') sim.v.mic = false; if (q.get('live') === '1') { sim.v.mic = true; sim.postVoice(); } }, []);

    const tree = engine.view(sim.reports, sim.ui);
    treeRef.current = tree;

    // geometry: how big the panel is on screen and what a pixel of it is in the world
    const F = FRAMES[frame];
    const angW = vr ? (2 * Math.atan(F.widthCm / 2 / F.distCm) * 180) / Math.PI : 0;
    const IW = tree.width;
    const ppd = W / 90; // the stage shows a 90 degree wide view
    const zEff = vr ? Math.min(zoom, (W - 24) / (angW * ppd)) : 1;
    const scale = vr ? (angW * ppd * zEff) / IW : 1;
    const cmPerPx = vr ? F.widthCm / IW : 0;
    const wobPx = vr ? (F.distCm * Math.tan(rad(1))) / cmPerPx : 0; // 1 degree of laser wobble, in panel pixels
    const minPx = vr ? (2 * F.distCm * Math.tan(rad(minDeg / 2))) / cmPerPx : 24;
    const panelW = vr ? IW : IW;
    const dscale = vr ? 1 : Math.min(1, (W - 4) / IW);
    geom.current = { scale, vr, wobPx, jitter };

    useLayoutEffect(() => {
      const el = panelRef.current; if (!el) return;
      const hgt = el.offsetHeight;
      if (hgt !== ph) setPh(hgt);
      const key = [frame, tree.tab, tree.page, people, host, W, open].join('|');
      if (baseline.current.key !== key) { baseline.current = { key, h: hgt }; setShifts(0); }
      else if (baseline.current.h !== hgt) { baseline.current.h = hgt; setShifts((s) => s + 1); }
      const base = el.getBoundingClientRect();
      const s = (vr ? scale : dscale) || 1;
      const list = [...el.querySelectorAll('[data-hit]')].map((e) => {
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
      else if (kind === 'd') sim.dispatch({ t: 'set_value', id, value: clamp(n.value.v + +arg, n.range.min, n.range.max) });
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
    const stageH = vr ? Math.max(Math.round(W * 0.62), ph * scale + 40) : Math.max(Math.round(tree.height * dscale) + 64, Math.round(W * 0.62));
    const rect = stageRef.current ? stageRef.current.getBoundingClientRect() : { left: 0, top: 0 };
    const w = wobble();

    const panel = h(Panel, { tree, vr, sim });
    window.__mock = { sim, engine, tree, targets, shifts, open, setOpen, setTalking };

    return h('main', null,
      h('h1', null, 'Prim game menu mockup'),
      h('p', { className: 'sub' }, 'Every state, label, rectangle and enabled flag below is computed by the same Rust view function the Godot client runs. The owner is faked here. One window, centered and opaque, shown and hidden with Esc (press Esc here, or use the button). Pages are tabs: Room, Your voice, Volumes, and Theater when the client can play video. No scrolling; long lists turn pages. With the menu closed only a one-line hint and the mute hint remain.'),
      h('div', { className: 'bar' },
        h('label', null, 'Frame', h(Seg, { value: frame, set: setFrame, items: { desktop: 'Desktop popup', wrist: 'Wrist panel', world: 'World panel' } })),
                h('label', null, 'Video', h(Seg, { value: sim.hasVideo ? 'y' : 'n', set: (k) => { sim.hasVideo = k === 'y'; }, items: { y: 'Can play video', n: 'No video' } }))),
      h('div', { className: 'bar' },
        h('label', null, 'Recorded state (real session captures)', h('select', { value: fixName, onChange: (e) => { setFixName(e.target.value); sim.pickFixture(e.target.value); } },
          h('option', { value: '' }, 'Live fake owner (healthy)'), fixtures.map((f) => h('option', { key: f.name, value: f.name }, f.title)))),
        h('label', null, 'Owner behaviour', h('select', { value: fault, onChange: (e) => { setFaultS(e.target.value); sim.setFault(e.target.value); } },
          [['normal', 'Normal (answers in ~0.4 s)'], ['slow', 'Slow (answers in ~2.2 s)'], ['refuse', 'Refuses changes'], ['vanish', 'Vanishes (stops answering)']].map(([k, t]) => h('option', { key: k, value: k }, t)))),
        h('label', null, 'People in room', h('select', { value: people, onChange: (e) => setPeople(+e.target.value) }, [0, 1, 3, 5, 9, 15].map((n) => h('option', { key: n, value: n }, n))))),
      fx && h('div', { className: 'bar' },
        h('label', { style: { flex: '1 1 260px' } }, `Frame ${sim.frameIdx + 1} of ${fx.frames.length}: ${fr.t_ms / 1000}s${fr.ok ? '' : ' (status call failed)'}`,
          h('input', { type: 'range', min: 0, max: fx.frames.length - 1, value: sim.frameIdx, disabled: !!sim.playing, onChange: (e) => sim.setFrame(+e.target.value) })),
        h('button', { className: 'plain', onClick: () => (sim.playing ? sim.endPlayback() : sim.play()) }, sim.playing ? 'Stop' : 'Play recording')),
      h('div', { className: 'bar' },
        h('button', { className: 'plain', 'data-esc': '1', onClick: () => setOpen(!open) }, open ? 'Esc: hide the menu' : 'Esc: show the menu'),
        h('label', { className: 'chk' }, h('input', { type: 'checkbox', checked: talking, onChange: (e) => setTalking(e.target.checked) }), 'I am talking into the microphone'),
        h('label', { className: 'chk' }, h('input', { type: 'checkbox', checked: sim.audio.lost, onChange: (e) => { sim.audio.lost = e.target.checked; sim.postVoice(); sim.bump(); } }), 'my saved headset microphone is unplugged')),
      vr && h('div', { className: 'bar' },
        h('label', { className: 'chk' }, h('input', { type: 'checkbox', checked: jitter, onChange: (e) => setJitter(e.target.checked) }), 'Laser wobble 1°'),
        h('label', { className: 'chk' }, h('input', { type: 'checkbox', checked: showT, onChange: (e) => setShowT(e.target.checked) }), 'Show target sizes'),
        h('label', null, 'Minimum target (°)', h('input', { type: 'number', min: 1, max: 6, step: 0.5, value: minDeg, style: { width: 80 }, onChange: (e) => setMinDeg(+e.target.value || 2.5) })),
        h('label', null, 'Page zoom', h('input', { type: 'range', min: 1, max: 2.2, step: 0.1, value: zoom, onChange: (e) => setZoom(+e.target.value) }))),
      h('div', { className: 'chips' },
        h('span', { className: 'chip' }, 'phase: ' + tree.phase),
        h('span', { className: cx('chip', tree.monitor && open && 'good') }, tree.monitor && open ? 'meter lease held (menu open, voice page)' : 'no meter lease'),
        h('span', { className: cx('chip', tree.hud.monitor && 'good') }, tree.hud.monitor ? 'mute hint: microphone held open for its level (nothing sent)' : 'mute hint: no capture lease'),
        h('span', { className: cx('chip', tree.hud.visible && 'good') }, 'hint: ' + (tree.hud.visible ? tree.hud.reason + ' @ ' + tree.hud.opacity.toFixed(2) : 'hidden')),
        h('span', { className: 'chip' }, `${tree.tab} · page ${tree.page + 1} of ${tree.pages}`),
        h('span', { className: cx('chip', shifts ? 'bad' : 'good') }, `layout shifts: ${shifts} (panel ${ph} px tall)`),
        showT && h('span', { className: cx('chip', small ? 'bad' : 'good') }, `${small} of ${targets.length} targets under ${vr ? minDeg + '°' : '24 px'}`)),
      h('div', { className: cx('stage', vr && 'vr'), ref: stageRef, style: { height: stageH, maxWidth: W }, onPointerMove: onMove, onPointerDown: onDown, onPointerLeave: () => { mouse.current.in = false; } },
        frame === 'world' && h('div', { className: 'screen', style: { left: '20%', right: '20%', top: 10, height: Math.round(W * 0.1) } }, 'film screen'),
        vr
          ? h('div', { className: 'panelwrap', style: { width: IW, left: Math.round((W - IW * scale) / 2), top: frame === 'world' ? Math.round(W * 0.1) + 28 : 20, transform: `scale(${scale})` } },
            h('div', { ref: panelRef }, panel),
            showT && targets.map((t, i) => h('div', { key: i, className: 'tgtbox ' + (t.ok ? 'ok' : 'small'), style: { left: t.x, top: t.y, width: t.w, height: t.h } })))
          : h('div', { className: 'scene', 'data-open': open ? '1' : '0' },
            h('div', { className: 'floor' }), h('div', { className: 'ava a1' }), h('div', { className: 'ava a2' }), h('div', { className: 'ava a3' }), h('div', { className: 'wall' }, 'the room'),
            !open && h('div', { className: 'hintline' }, 'Esc  menu'),
            !open && h(Hud, { hud: tree.hud }),
            open && h('div', { className: 'shade' }),
            open && h('div', { className: 'window gm', style: { width: panelW, transform: `translate(-50%, -50%) scale(${dscale})`, background: 'var(--gm-bg)' } },
              h('div', { style: { position: 'relative' } }, h('div', { ref: panelRef }, panel),
                showT && targets.map((t, i) => h('div', { key: i, className: 'tgtbox ' + (t.ok ? 'ok' : 'small'), style: { left: t.x, top: t.y, width: t.w, height: t.h } }))))),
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
