# prim-movie

The film's sound from the two speakers marked in the theater world. Each channel of a stereo
film is one point source at its speaker's position, rendered with
[prim-hrtf](https://github.com/hiinaspace/prim-hrtf) for the listener (local camera or XR head).
No Godot types here: `native/src/movie.rs` wraps this in an audio stream, and the oracles in
`tests/oracles.rs` run it straight.

`data/cipic_124.phrtf` is the one baked by prim-voice (`../prim-voice/data`), shared, so the film
and voice use one HRTF; its attribution (CIPIC, prim-hrtf's `NOTICE`) is in
`../prim-voice/README.md`.

Distance law: what 0.3.9 did by default (full level to 6 m, smoothstep to silence at 18 m,
`project/main.gd` `movie_near_radius` / `movie_far_radius`), at 100 %. Level: prim-hrtf
renders 4.7 dB louder than the Steam Audio path 0.3.9 used, so the same -4.7 dB as voice
(`prim_voice::mixer::LEVEL_MATCH_DB`; a test keeps the two equal) is applied and the film
is as loud as it was.

Faults for the oracles (`Fault`, env `PRIM_MOVIE_FAULT` in the client): `swap` (channels on the
wrong speakers), `freeze` (the listener never moves after the first block), `lowpass` (a dull
one-pole filter at 2 kHz).
