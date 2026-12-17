# kache spike

Measures what a warm [kache](https://github.com/kunobi-ninja/kache) 2.5.1 cache does to prim's CI build
(`cargo nextest run --workspace --no-run` + `cargo build -p prim -p prim_native`, CI env: `CARGO_INCREMENTAL=0`,
`CARGO_PROFILE_DEV_DEBUG=line-tables-only`, 7 jobs).

`run.sh MODE` runs inside a cc-job pod (source in /w; image = the prim flake's pod image; `--cpu 7 --cpu-limit 7
--mem 16Gi --disk 40Gi --net world`), one `cc-job run --detach --out out --name kspike-MODE -- bash
/w/tools/kache-spike/run.sh MODE`. Modes:

- `baseline`: no kache, cold build, then the CI test run.
- `kache`: first version (phases B..G); it ran with no daemon (see below), so only its local-cache numbers are valid.
- `v2`: cold build with the shared-filesystem remote, a new path (C), the same path (H0/H1/H2), remote-only (F1/F2), tests.
- `micro`, `micro2`: only the opus cmake build script (`-p audiopus_sys`) under different path/mtime/target conditions.
- `ci`: steady state of a runner (fixed checkout path and target dir, fresh file mtimes each run).

`analyze.py OUTDIR PHASE...` summarises per-phase hits and misses from `events-<phase>.jsonl` snapshots.

Gotcha: the pod's HOME was not writable, so the kache daemon socket path became `/dev/null/d.sock` and no daemon
ran (builds still worked through the in-process engine, but nothing uploaded to the remote). Set `HOME` and
`KACHE_RUNTIME_DIR` to writable directories. `kache stats --root` did not match events (they carry the target
dir's parent as root), so per-phase numbers come from `events.jsonl`.
