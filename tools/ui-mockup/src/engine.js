// The Rust view/update, compiled to WebAssembly (crates/prim-view/src/ffi.rs), behind two functions.
// Works in a browser (bytes from base64) and in node (tools/ui-mockup/smoke.mjs).
export async function loadEngine(bytes) {
  const mod = await WebAssembly.compile(bytes);
  // wasm32-wasip1 modules import a few WASI functions the engine never reaches on its happy path;
  // give each a stub that reports success.
  const wasi = {};
  for (const i of WebAssembly.Module.imports(mod)) {
    if (i.kind === 'function') (wasi[i.module] ||= {})[i.name] = () => 0;
  }
  const inst = await WebAssembly.instantiate(mod, wasi);
  const x = inst.exports;
  if (x._initialize) x._initialize();
  const enc = new TextEncoder(), dec = new TextDecoder();
  function call(obj) {
    const body = enc.encode(JSON.stringify(obj));
    const p = x.pv_alloc(body.length);
    new Uint8Array(x.memory.buffer, p, body.length).set(body);
    const n = x.pv_call(p, body.length);
    x.pv_free(p, body.length);
    const out = dec.decode(new Uint8Array(x.memory.buffer, x.pv_result(), n).slice());
    const res = JSON.parse(out);
    if (res.error) throw new Error('prim-view: ' + res.error);
    return res;
  }
  return {
    view: (reports, ui) => call({ op: 'view', reports, ui }),
    update: (reports, ui, event) => call({ op: 'update', reports, ui, event }),
    phase: (reports) => call({ op: 'phase', reports }).phase,
  };
}
