# plc-spike

A spike for the "PLC-format identity, publish nothing" option: Prim keeps its own
identity op log in did:plc's exact layout, so an identity made offline hashes to the same
DID that plc.directory would compute, and could be published there later without
re-keying. Nothing here talks to the network.

`src/lib.rs` (about 400 lines) has:

- a DAG-CBOR encoder for the subset PLC ops use, operation CIDs, and DID derivation;
- did:key parsing for P-256, secp256k1 and Ed25519;
- ECDSA verification with PLC's strict rules: 64-byte compact signatures, low-S,
  strict unpadded base64url;
- log replay with fork resolution by rotation-key priority, either with PLC's 72-hour
  window (`ForkRule::PlcWindow`) or without it (`ForkRule::PriorityOnly`), since peers
  have no shared clock to enforce a window with.

Not covered: legacy `create` genesis ops (skipped in replay; their DIDs still check),
and signing (the tests sign with `p256` directly).

## Tests

- `tests/vectors.rs` runs the interop vectors from did-method-plc (`tests/vectors/SOURCE`
  says which commit). Every CID and DID matches; every valid log replays with the same
  `nullified` marks; every invalid log is rejected at its last op, for the reason the
  vector names. Without the 72-hour window, only `nullification_too_slow` changes verdict.
- `tests/prim_genesis.rs` builds a Prim-shaped identity: a recovery key and a daily key
  (both P-256) as rotation keys, the install's Ed25519 key as the `prim` verification
  method, an iroh endpoint as a service. It moves the identity to a new device, lets a
  stolen daily key redirect it, and recovers with the recovery key.
- `tests/atproto_plc_compare.rs` runs the `atproto-plc` 0.2.0 crate on the same inputs.
  Its assertions record that version's behaviour; they are findings, not requirements:
  - its CIDs for genesis ops don't match the vectors (10 of 33 ops differ, exactly the
    genesis ops);
  - its builder derives the DID from serde_json bytes, so its DIDs aren't real PLC DIDs;
  - its chain validator never checks the genesis op's signature, so every one-op
    invalid-signature vector passes, and so does a garbage signature;
  - its verifier, asked directly, accepts a high-S P-256 signature (it does reject the
    DER, high-S secp256k1 and malformed base64url cases);
  - it accepts updates to nullified or tombstoned ops, and rejects two valid logs
    (duplicate rotation keys, and a plain nullification).

  So it isn't usable as a validator for Prim's purposes; the code here is small enough
  to own.
