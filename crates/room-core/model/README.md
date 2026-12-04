# Room authority model

`authority.qnt` is a [Quint](https://quint-lang.org) model of the grant-set rules in
`docs/room/CONTRACTS.md` section 2: keyholders, effective revocations, inviters, invites,
members, equivocation, masking with `cites_revoke` / `issuer_cites`, and `kept` lists on
retires. It was written from the contract text, not from `src/grants.rs`, so the two are
independent readings of the same rules and can be checked against each other.

This is exploratory. It commits nothing about the design; if a property here is wrong
for Prim, change the property.

## What it checks

Six safety properties, each over the full record set and over each honest replica's
partial view (records arrive out of order):

- **Root supreme.** Root is always a keyholder and a member.
- **No escalation.** The adversary Z and the outsider O never become keyholders; O never
  becomes an inviter; Z is an inviter only through a valid grant from an honest keyholder.
- **Non-interference.** Removing every record the adversary signed never takes away an
  honest key's membership or changes who is a keyholder.
- **No laundering.** Once an honest keyholder's revocation of Z is effective and no
  honest grant re-admits Z, Z is not a member or inviter, and nothing Z (or its invite
  key E2) signs counts, except Z revoking itself.
- **Invites inert.** With every invite dropped as the baseline, everything valid there
  stays valid with the invites, roles are unchanged, and any member the invites add is
  admitted by a valid, un-equivocated invite key. It compares the validity of each
  record, not just who is a member, so an invite that voids one particular re-admission
  or kept grant is caught even when another grant still admits the same person.
- **Inviter grant keeps members.** Granting a valid inviter role to any key (for
  instance one that already redeemed an invite) never invalidates a member grant that
  was valid without it.

The adversary signs anything as Z, O or E2: any kind, subject, `cites_revoke`,
`issuer_cites` and `kept` list. A few multi-step attacks (Z inviting itself, E2 admitting
O, citing the newest revocation, re-admitting a revoked Z through E2) are also listed as
separate moves so random simulation reaches them often. So are the invite-subject
attacks: Z, or a keyholder, signing an invite that names root's or a keyholder's key
(`advInviteNamesRole`, `keyholderInvitesKeyholder`), a keyholder re-admitting M
(`keyholderReadmits`), root retiring A keeping its grants, and promoting the invite key
E1 to inviter or keyholder. `seedScenario` starts a run from one of three small
histories (a kept re-admission by a retired keyholder, the same without the retirement,
a redeemed invite) so the few records left go on the attack. A 20,000-sample run of the model before the first invite-key fix
found no violation, because nothing in it reached that attack; each such rule needs a
targeted move.

Not modelled: lifecycle records and coordinator claims (stage 7), expiry, the invite
generation binding, signatures, and the 4096-record cap.

## Running it

Quint 0.35 needs its Rust evaluator for usable speed. `quint` normally downloads it on
first use; if that fails (it did in a sandbox without GitHub API access), put the
release binary at `~/.quint/rust-evaluator-v0.8.0/quint_evaluator` by hand.

```sh
cd crates/room-core/model
quint run authority.qnt \
  --invariants invRootSupreme invNoEscalation invNonInterference invNoLaundering \
  invInvitesInert invInviterGrantKeeps \
  --max-samples 3000 --max-steps 14 --seed 21
```

To see that the model can reach the interesting states at all, check a witness and
expect a counterexample, for example `--invariant noMemberViaZ` (O gets in through a
token Z minted) or `--invariant noReadmission`.

### Checking against room-core

`tests/authority_model.rs` has three tests:

- `quint_traces_match_room_core` replays Quint traces. Each state's record set is rebuilt
  as real signed records and room-core's `authority()` must equal the model's. It reads
  `model/traces/` by default, or any directory in `PRIM_AUTHORITY_TRACES`:

  ```sh
  quint run authority.qnt --max-samples 600 --max-steps 14 --seed 12 \
    --out-itf "/tmp/itf/t_{seq}.itf.json" --n-traces 600
  PRIM_AUTHORITY_TRACES=/tmp/itf cargo test -p room-core --test authority_model -- --nocapture
  ```

- `model_properties_hold` is a proptest that drives the same moves directly against
  room-core and checks the six properties after every step.
- `order_independent` checks that insertion order and batching never change the result.

`model/traces/sample.cases.json` is a committed sample (about 200 KB, 381 record sets)
so the replay runs in CI without Quint. It was distilled from 3,000 traces: sets that
cover every record shape and role outcome seen, plus a few that expose each mutant below.

## What each kind of test catches

Eight hand-planted bugs in `src/grants.rs`, each run against room-core's existing unit
tests (`--lib`, `grants`, `golden`, `sim`), the proptest, and replay of 3,000 traces:

| Planted bug | Unit tests | Proptest | Model replay |
|---|---|---|---|
| invite-key member grants may waive their subject's revocation | caught | missed | caught |
| `kept` honoured without the issuer having held authority | caught | caught | caught |
| `kept` by any retire instead of every retire | caught | missed | caught |
| a keyholder's revocation of another keyholder counts | missed | missed | caught |
| inviters may mint inviters | caught | caught | caught |
| no equivocation check | caught | missed | caught |
| `covers` doesn't follow cite chains | missed | missed | caught |
| `issuer_cites` ignored | caught | missed | caught |

The proptest checks the four properties, which are deliberately weaker than "equals the
spec", so it misses bugs that are wrong but not unsafe. Replay compares the whole
authority result, so it catches any divergence the traces reach. Two of the bugs were
exposed by just one of the 12,307 distinct record sets the 3,000 traces produced, even
after targeted moves were added for them: random simulation reaches these corners
rarely, so each new rule wants a targeted move. The sample file keeps those sets.

## Exhaustive checking

`quint verify --backend tlc` works but the state space grows too fast to finish even
with three records; Apalache stalled at depth 2. The results here come from random
simulation (about 5,600 traces of up to 14 steps, all four invariants checked) plus
targeted moves, not from an exhaustive search. TLC was useful for finding witnesses: it
found the three-record path by which O becomes a member through Z.

## Something to look at

Any keyholder can re-admit a member that root revoked, by issuing a new member grant
whose `cites_revoke` covers the revocation. The properties here allow it (re-admission
by an honest keyholder is not laundering), and CONTRACTS.md seems to intend it, but it
means root's revocation of a member is only as final as every keyholder agrees.

