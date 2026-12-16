# viseme-eval: do Prim's visemes hold up, and do they match Basis?

Repeatable evaluation of the mouth chain (`crates/prim-viseme` -> `PrimMouth` -> `expressions.gd`) on varied voices
and conditions. No audio is stored in the repository: clips are fetched by script, with pinned hashes, into
`.local/viseme-eval/` (ignored, backup-excluded).

| tool | what |
|---|---|
| `fetch_corpus.py` | 36 clips (5-15 s, mono s16 48 kHz) and 4 DEMAND noise beds; `corpus.json` lists rows, licences, SHA-256 of each clip's native-rate PCM. |
| `ref_runner.py` | the Basis OpenLipSync pipeline in Python (resampler, mel, ONNX Runtime streaming model, sigmoid, `VisemeSmoother`), line-cited to the Basis source. |
| `matrix.py` | every clip x condition (levels, noise at SNRs, band limits, Opus, resampling paths, reverb, DC, clipping) through Prim's Rust evaluator (`examples/eval`), optionally the reference (`--ref`) with per-hop parity. |
| `report.py` | the table: one row per condition, medians over clips, "weak" counts. |
| `quick.py` | the small always-on subset with pass/fail bounds (6 clips x 7 cells); `--fault level-gate` is its seeded red. |
| `live.py`, `live_all.sh` | the real `prim voice` process on a PRIVATE PulseAudio server, a virtual microphone fed in real time, the VIS1 file read at 90 Hz like `PrimMouth`: chunking, holes, drift, 44.1 kHz, stereo, CPU load. |
| `../test-mouth-stills.py` | stills of Alicia at chosen viseme weights and the blend shape values behind them. |

Opt-in full run (heavy: about 20 minutes on 3 cores; run through `local-job` on a build host):

    cargo build --release -p prim-viseme --example eval
    tools/viseme-eval/fetch_corpus.py
    local-job --cpus 3 -- tools/viseme-eval/matrix.py --eval target/release/examples/eval --ref --conds level-25,noise-living-snr10
    local-job --cpus 3 -- tools/viseme-eval/matrix.py --eval target/release/examples/eval            # the whole matrix (1500+ cells)
    tools/viseme-eval/report.py .local/viseme-eval/matrix/results.jsonl

Quick subset (CI-sized, a minute): `tools/viseme-eval/quick.py --eval target/release/examples/eval`.

Definitions: "speech hops" are the 10 ms hops whose clean-clip RMS is within 30 dB of the clip's p95 hop level (an energy
mask; it includes breaths and pauses in spontaneous speech, so absolute fractions for meeting speech read low).
"Opening" is `prim_viseme::mouth_open` of the weights after `expressions.gd`'s one-pole smoothing at 90 Hz (rise 45/s,
fall 35/s). "Visible" is opening above 0.2. "Weak" is a clip whose p50 opening is under half its own clean p50 and under 0.2.
