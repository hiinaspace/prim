#!/usr/bin/env python3
"""ONNX Runtime parity for crates/prim-viseme, on the tools/test-viseme-reference.py speech fixture.

Builds the ORT reference (per-layer taps for the first 8 steps, the LibriSpeech clip, 6000 random
steps) with tools/viseme-oracle.py, then runs the ignored oracle tests of prim-viseme and, with
--mutants, shows that a wrong dilation and a wrong cache shift fail them.
Needs: uv, cargo (run inside `nix develop` or a cc-job), and the fixture from
`python3 tools/fetch-viseme-fixture.py` (needs ffmpeg). ORT is used here only; the crate never links it.
"""
import argparse, os, subprocess, sys, tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
p = argparse.ArgumentParser(description=__doc__)
p.add_argument('--pcm', type=Path, default=ROOT / '.local/viseme/speech-16000.f32')
p.add_argument('--mutants', action='store_true')
a = p.parse_args()
if not a.pcm.is_file():
    sys.exit(f'missing {a.pcm}: run tools/fetch-viseme-fixture.py first')
with tempfile.TemporaryDirectory(prefix='viseme-oracle-') as out:
    subprocess.run(['uv', 'run', '--with', 'numpy', '--with', 'onnx', '--with', 'onnxruntime', '--with', 'safetensors',
                    'python', str(ROOT / 'tools/viseme-oracle.py'), 'oracle', '--pcm', str(a.pcm), '--out', out], check=True)
    env = dict(os.environ, PRIM_VISEME_ORACLE_DIR=out)
    cmd = ['cargo', 'test', '-p', 'prim-viseme', '--release', '--test', 'oracle', '--']
    subprocess.run(cmd + ['--ignored', '--nocapture', '--test-threads=1'], check=True, env=env, cwd=ROOT)
    if a.mutants:
        for m in ['mutant-wrong-dilation', 'mutant-wrong-cache-shift']:
            r = subprocess.run(['cargo', 'test', '-p', 'prim-viseme', '--release', '--features', m, '--test', 'oracle', '--',
                                '--ignored'], env=env, cwd=ROOT, capture_output=True, text=True)
            if r.returncode == 0:
                sys.exit(f'{m}: oracle tests passed with the mutant on (they must fail)')
            print(f'{m}: oracle tests fail as required')
