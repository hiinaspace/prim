//! The grant-set authority checked two ways against `model/authority.qnt`:
//!
//! - **Trace replay.** Every state of every Quint trace in `model/traces/` (or in the
//!   directory named by `PRIM_AUTHORITY_TRACES`) is rebuilt as real signed records, and
//!   room-core's `Authority` must equal the model's `authority()` for it. The model is
//!   written from CONTRACTS.md, so a mismatch is a bug in one of the code, the model or
//!   the contract text.
//! - **Properties.** proptest drives the same actors as the model (honest root, keyholder
//!   and joiner; an adversary signing anything as Z, O or Z's invite key E2) directly
//!   against room-core, and checks the model's safety properties plus insertion-order
//!   independence on every prefix.
//!
//! See `model/README.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use proptest::prelude::*;
use room_core::grants::GrantSet;
use room_core::ids::{Identity, Key, RecordId};
use room_core::record::{build, Kind, Record, Signer};
use serde_json::Value;

const NAMES: [&str; 7] = ["R", "A", "Z", "M", "O", "E1", "E2"];
const HONEST_ISSUERS: [&str; 3] = ["R", "A", "E1"];

fn ident(name: &str) -> Identity {
    let n = NAMES.iter().position(|x| *x == name).expect("known key") as u8 + 1;
    Identity::from_secret([n; 32])
}
fn key(name: &str) -> Key {
    ident(name).key()
}
fn name_of(k: &Key) -> &'static str {
    NAMES
        .iter()
        .copied()
        .find(|n| key(n) == *k)
        .expect("model key")
}

/// A record as the model sees it: ids are small integers, keys are names.
#[derive(Clone, Debug)]
struct ARec {
    id: u64,
    kind: String,
    issuer: String,
    subj: String,
    cites: u64,
    icites: u64,
    kept: BTreeSet<u64>,
}

/// Model authority with names and model ids.
#[derive(Debug, PartialEq, Eq, Default)]
struct AAuth {
    keyholders: BTreeSet<String>,
    inviters: BTreeSet<String>,
    invite_keys: BTreeSet<String>,
    equivocated: BTreeSet<String>,
    members: BTreeSet<String>,
    effective: BTreeSet<u64>,
    valid: BTreeSet<u64>,
}

fn genesis() -> Record {
    build::genesis(&ident("R"), [0; 16], 1000, b"")
}

/// Sign abstract records in id order (cites and kept only point backwards).
fn realize(recs: &[ARec]) -> (GrantSet, BTreeMap<u64, RecordId>) {
    let mut gs = GrantSet::new(genesis());
    let room = gs.room();
    let mut ids: BTreeMap<u64, RecordId> = BTreeMap::from([(0, RecordId::ZERO)]);
    let mut sorted: Vec<&ARec> = recs.iter().collect();
    sorted.sort_by_key(|r| r.id);
    for a in sorted {
        let issuer = ident(&a.issuer);
        let signer = Signer::new(&issuer, ids[&a.icites]);
        let mut nonce = [0u8; 16];
        nonce[..8].copy_from_slice(&a.id.to_le_bytes());
        let subj = key(&a.subj);
        let cites = ids[&a.cites];
        let rec = match a.kind.as_str() {
            "keyholder" | "inviter" | "member" | "invite" => {
                let kind = match a.kind.as_str() {
                    "keyholder" => Kind::Keyholder,
                    "inviter" => Kind::Inviter,
                    "member" => Kind::Member,
                    _ => Kind::Invite,
                };
                let generation = if kind == Kind::Invite { 1 } else { 0 };
                build::grant(signer, room, kind, subj, nonce, 2000, 0, generation, cites)
            }
            "revoke" => build::revoke(signer, room, subj, nonce, 3000, cites),
            "retire" => {
                let kept = a.kept.iter().map(|k| ids[k]).collect();
                build::retire(signer, room, subj, nonce, 3000, cites, kept)
            }
            k => panic!("unknown kind {k}"),
        };
        ids.insert(a.id, rec.id);
        gs.insert(rec).expect("insert");
    }
    (gs, ids)
}

fn rust_auth(gs: &GrantSet, ids: &BTreeMap<u64, RecordId>) -> AAuth {
    let back: BTreeMap<RecordId, u64> = ids.iter().map(|(m, r)| (*r, *m)).collect();
    let a = gs.authority();
    let names = |s: &mut dyn Iterator<Item = &Key>| s.map(|k| name_of(k).to_string()).collect();
    AAuth {
        keyholders: names(&mut a.keyholders.iter()),
        inviters: names(&mut a.inviters.iter()),
        invite_keys: names(&mut a.invites.keys()),
        equivocated: names(&mut a.equivocated.iter()),
        members: names(&mut a.members.keys()),
        effective: a.effective_revocations.iter().map(|r| back[r]).collect(),
        valid: a
            .valid
            .iter()
            .filter(|r| **r != gs.genesis().id)
            .map(|r| back[r])
            .collect(),
    }
}

// ------------------------------------------------------------------ ITF trace replay

fn itf_int(v: &Value) -> u64 {
    match v {
        Value::Object(o) => o["#bigint"].as_str().unwrap().parse().unwrap(),
        Value::Number(n) => n.as_u64().unwrap(),
        _ => panic!("not an int: {v}"),
    }
}
fn itf_set(v: &Value) -> &Vec<Value> {
    v["#set"].as_array().expect("set")
}
fn itf_strs(v: &Value) -> BTreeSet<String> {
    itf_set(v)
        .iter()
        .map(|s| s.as_str().unwrap().to_string())
        .collect()
}
fn itf_ints(v: &Value) -> BTreeSet<u64> {
    itf_set(v).iter().map(itf_int).collect()
}
fn itf_recs(v: &Value) -> Vec<ARec> {
    v["#map"]
        .as_array()
        .expect("map")
        .iter()
        .map(|kv| {
            let r = &kv[1];
            ARec {
                id: itf_int(&r["id"]),
                kind: r["kind"].as_str().unwrap().into(),
                issuer: r["issuer"].as_str().unwrap().into(),
                subj: r["subj"].as_str().unwrap().into(),
                cites: itf_int(&r["cites"]),
                icites: itf_int(&r["icites"]),
                kept: itf_ints(&r["kept"]),
            }
        })
        .collect()
}
fn itf_auth(v: &Value) -> AAuth {
    AAuth {
        keyholders: itf_strs(&v["keyholders"]),
        inviters: itf_strs(&v["inviters"]),
        invite_keys: itf_strs(&v["inviteKeys"]),
        equivocated: itf_strs(&v["equivocated"]),
        members: itf_strs(&v["members"]),
        effective: itf_ints(&v["effective"]),
        valid: itf_ints(&v["valid"]),
    }
}

/// Checks one record set against the model's answer for it.
fn check_case(src: &str, recs: &[ARec], want: AAuth) {
    let (gs, ids) = realize(recs);
    let got = rust_auth(&gs, &ids);
    assert_eq!(
        got, want,
        "{src}: room-core and the model disagree on\n{recs:#?}"
    );
}

#[test]
fn quint_traces_match_room_core() {
    // Reads ITF traces (`*.itf.json`, straight from `quint run --out-itf`) and distilled
    // case files (`*.cases.json`: record sets with the model's answer, picked from many
    // traces to cover every record shape and role outcome seen; small enough to commit).
    let dir = std::env::var_os("PRIM_AUTHORITY_TRACES")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("model/traces"));
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            let p = p.to_string_lossy();
            p.ends_with(".itf.json") || p.ends_with(".cases.json")
        })
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no traces in {}", dir.display());
    let (mut states, mut seen) = (0usize, BTreeSet::new());
    let mut fresh =
        |recs: &[ARec]| seen.insert(recs.iter().map(|r| format!("{r:?}")).collect::<Vec<_>>());
    for f in &files {
        let src = f.display().to_string();
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(f).unwrap()).unwrap();
        if let Some(cases) = doc["cases"].as_array() {
            for c in cases {
                let recs = itf_recs(&c[0]);
                if fresh(&recs) {
                    check_case(&src, &recs, itf_auth(&c[1]));
                    states += 1;
                }
            }
            continue;
        }
        // State k+1 carries the model's authority of state k's global set.
        for w in doc["states"].as_array().unwrap().windows(2) {
            let recs = itf_recs(&w[0]["global"]);
            if fresh(&recs) {
                check_case(&src, &recs, itf_auth(&w[1]["expected"]));
                states += 1;
            }
        }
    }
    eprintln!("{} files, {states} distinct record sets agree", files.len());
}

// ------------------------------------------------------------------ properties

#[derive(Clone, Debug)]
enum Act {
    /// Root or A (if it is a keyholder) issues a grant or revocation.
    Honest {
        by: usize,
        what: usize,
        subj: usize,
        keep_all: bool,
    },
    /// M redeems the token E1 or E2 if an invite for it exists.
    Redeem {
        e2: bool,
    },
    /// The adversary signs anything as Z, O or E2.
    Adv {
        by: usize,
        kind: usize,
        subj: usize,
        cites: usize,
        icites: usize,
        kept: usize,
    },
    /// Targeted adversary moves (special cases of `Adv`, as in the model): Z mints an
    /// invite for E2 or itself; E2 admits O or Z; Z signs citing the newest revocation;
    /// Z retires itself keeping everything.
    AdvInvite {
        self_key: bool,
    },
    AdvRedeem {
        o: bool,
    },
    AdvCiteNewest {
        kind: usize,
        subj: usize,
    },
    AdvSelfRetireKeepAll,
    /// E2 admits a revoked Z, citing Z's revocation.
    AdvRedeemCiting,
    /// R, A or Z signs an invite naming the key of R or A (an inviter or keyholder
    /// naming a role-holder's key, or an ordinary member doing so).
    InviteNamesRole {
        by: usize,
        subj: usize,
    },
    /// A keyholder makes the invite key E1 an inviter, or root makes it a keyholder.
    Promote {
        by: usize,
        keyholder: bool,
    },
    /// A keyholder re-admits M, citing M's latest revocation, if M has one.
    Readmit {
        by: usize,
    },
}

fn act() -> impl Strategy<Value = Act> {
    prop_oneof![
        3 => (0..2usize, 0..7usize, 0..3usize, any::<bool>())
            .prop_map(|(by, what, subj, keep_all)| Act::Honest { by, what, subj, keep_all }),
        1 => any::<bool>().prop_map(|e2| Act::Redeem { e2 }),
        3 => (0..3usize, 0..6usize, 0..5usize, 0..8usize, 0..8usize, 0..3usize).prop_map(
            |(by, kind, subj, cites, icites, kept)| Act::Adv { by, kind, subj, cites, icites, kept }
        ),
        1 => any::<bool>().prop_map(|self_key| Act::AdvInvite { self_key }),
        1 => any::<bool>().prop_map(|o| Act::AdvRedeem { o }),
        1 => (0..4usize, 0..4usize).prop_map(|(kind, subj)| Act::AdvCiteNewest { kind, subj }),
        1 => Just(Act::AdvSelfRetireKeepAll),
        1 => Just(Act::AdvRedeemCiting),
        2 => (0..3usize, 0..2usize).prop_map(|(by, subj)| Act::InviteNamesRole { by, subj }),
        2 => (0..2usize).prop_map(|by| Act::Readmit { by }),
        1 => (0..2usize, any::<bool>()).prop_map(|(by, keyholder)| Act::Promote { by, keyholder }),
    ]
}

struct Run {
    recs: Vec<ARec>,
}

impl Run {
    fn next_id(&self) -> u64 {
        self.recs.len() as u64 + 1
    }
    fn realized(&self) -> (GrantSet, BTreeMap<u64, RecordId>) {
        realize(&self.recs)
    }
    fn model_id(ids: &BTreeMap<u64, RecordId>, r: RecordId) -> u64 {
        *ids.iter().find(|(_, v)| **v == r).map(|(k, _)| k).unwrap()
    }
    fn apply(&mut self, a: &Act) {
        let (gs, ids) = self.realized();
        let id = self.next_id();
        let latest = |k: &str| Self::model_id(&ids, gs.latest_revocation_of(&key(k)));
        let rec =
            |kind: &str, issuer: &str, subj: &str, cites: u64, icites: u64, kept: BTreeSet<u64>| {
                ARec {
                    id,
                    kind: kind.into(),
                    issuer: issuer.into(),
                    subj: subj.into(),
                    cites,
                    icites,
                    kept,
                }
            };
        let new = match *a {
            Act::Honest {
                by,
                what,
                subj,
                keep_all,
            } => {
                let by = ["R", "A"][by];
                if !gs.is_keyholder(&key(by)) {
                    return;
                }
                let ic = latest(by);
                match what {
                    0 if by == "R" => {
                        let s = if subj == 1 { "M" } else { "A" };
                        rec("keyholder", "R", s, latest(s), ic, BTreeSet::new())
                    }
                    1 => rec("inviter", by, "Z", latest("Z"), ic, BTreeSet::new()),
                    2 => {
                        let s = ["Z", "M", "Z"][subj];
                        rec("member", by, s, latest(s), ic, BTreeSet::new())
                    }
                    3 => rec("invite", by, "E1", 0, ic, BTreeSet::new()),
                    4 => {
                        let s = ["A", "Z", "M"][subj];
                        // A may try to revoke another keyholder; it shouldn't count.
                        if s == by {
                            return;
                        }
                        rec("revoke", by, s, latest(s), ic, BTreeSet::new())
                    }
                    5 => {
                        // Root retires A, or A retires itself (keeping everything).
                        let from_a: BTreeSet<u64> = self
                            .recs
                            .iter()
                            .filter(|r| r.issuer == "A")
                            .map(|r| r.id)
                            .collect();
                        let kept = if keep_all || by == "A" {
                            from_a
                        } else {
                            BTreeSet::new()
                        };
                        rec("retire", by, "A", latest("A"), ic, kept)
                    }
                    6 if by == "R" => {
                        // Root retires A again with the opposite kept list.
                        let prior: Vec<&ARec> = self
                            .recs
                            .iter()
                            .filter(|r| r.kind == "retire" && r.issuer == "R" && r.subj == "A")
                            .collect();
                        if prior.is_empty() {
                            return;
                        }
                        let kept = if prior.iter().any(|p| !p.kept.is_empty()) {
                            BTreeSet::new()
                        } else {
                            self.recs
                                .iter()
                                .filter(|r| r.issuer == "A")
                                .map(|r| r.id)
                                .collect()
                        };
                        rec("retire", "R", "A", latest("A"), ic, kept)
                    }
                    _ => return,
                }
            }
            Act::Redeem { e2 } => {
                let e = if e2 { "E2" } else { "E1" };
                let invited = self.recs.iter().any(|r| r.kind == "invite" && r.subj == e);
                let done = self
                    .recs
                    .iter()
                    .any(|r| r.kind == "member" && r.issuer == e && r.subj == "M");
                if !invited || done {
                    return;
                }
                rec("member", e, "M", 0, 0, BTreeSet::new())
            }
            Act::Adv {
                by,
                kind,
                subj,
                cites,
                icites,
                kept,
            } => {
                let by = ["Z", "O", "E2"][by];
                let kind = [
                    "keyholder",
                    "inviter",
                    "member",
                    "invite",
                    "revoke",
                    "retire",
                ][kind];
                let subj = ["Z", "O", "M", "A", "E2"][subj];
                let revs: Vec<u64> = std::iter::once(0)
                    .chain(
                        self.recs
                            .iter()
                            .filter(|r| r.kind == "revoke" || r.kind == "retire")
                            .map(|r| r.id),
                    )
                    .collect();
                let own: Vec<u64> = self
                    .recs
                    .iter()
                    .filter(|r| r.issuer == by)
                    .map(|r| r.id)
                    .collect();
                let kept: BTreeSet<u64> = if kind != "retire" {
                    BTreeSet::new()
                } else {
                    match kept {
                        0 => BTreeSet::new(),
                        1 => own.last().into_iter().copied().collect(),
                        _ => own.into_iter().collect(),
                    }
                };
                rec(
                    kind,
                    by,
                    subj,
                    revs[cites % revs.len()],
                    revs[icites % revs.len()],
                    kept,
                )
            }
            Act::AdvInvite { self_key } => {
                let e = if self_key { "Z" } else { "E2" };
                rec("invite", "Z", e, 0, latest("Z"), BTreeSet::new())
            }
            Act::AdvRedeem { o } => rec(
                "member",
                "E2",
                if o { "O" } else { "Z" },
                0,
                0,
                BTreeSet::new(),
            ),
            Act::AdvCiteNewest { kind, subj } => {
                let newest = self
                    .recs
                    .iter()
                    .filter(|r| r.kind == "revoke" || r.kind == "retire")
                    .map(|r| r.id)
                    .max()
                    .unwrap_or(0);
                let kind = ["invite", "member", "inviter", "revoke"][kind];
                let subj = ["E2", "O", "Z", "M"][subj];
                rec(kind, "Z", subj, newest, newest, BTreeSet::new())
            }
            Act::InviteNamesRole { by, subj } => {
                let by = ["R", "A", "Z"][by];
                let subj = ["R", "A"][subj];
                rec("invite", by, subj, 0, latest(by), BTreeSet::new())
            }
            Act::Promote { by, keyholder } => {
                let by = ["R", "A"][by];
                if !gs.is_keyholder(&key(by)) || (keyholder && by != "R") {
                    return;
                }
                let kind = if keyholder { "keyholder" } else { "inviter" };
                rec(kind, by, "E1", 0, latest(by), BTreeSet::new())
            }
            Act::Readmit { by } => {
                let by = ["R", "A"][by];
                let cites = latest("M");
                if !gs.is_keyholder(&key(by)) || cites == 0 {
                    return;
                }
                rec("member", by, "M", cites, latest(by), BTreeSet::new())
            }
            Act::AdvRedeemCiting => rec("member", "E2", "Z", latest("Z"), 0, BTreeSet::new()),
            Act::AdvSelfRetireKeepAll => {
                let own = self
                    .recs
                    .iter()
                    .filter(|r| r.issuer == "Z")
                    .map(|r| r.id)
                    .collect();
                rec("retire", "Z", "Z", latest("Z"), latest("Z"), own)
            }
        };
        self.recs.push(new);
    }
}

/// The model's four properties, on room-core.
fn check_props(recs: &[ARec]) -> Result<(), TestCaseError> {
    let (gs, ids) = realize(recs);
    let a = rust_auth(&gs, &ids);
    // rootSupreme
    prop_assert!(a.keyholders.contains("R") && a.members.contains("R"));
    // noEscalation
    prop_assert!(!a.keyholders.contains("Z") && !a.keyholders.contains("O"));
    prop_assert!(!a.inviters.contains("O"));
    if a.inviters.contains("Z") {
        prop_assert!(recs.iter().any(|g| g.kind == "inviter"
            && g.subj == "Z"
            && HONEST_ISSUERS.contains(&g.issuer.as_str())
            && a.valid.contains(&g.id)));
    }
    // nonInterference
    // The same signed records minus the adversary's: honest records keep their cites,
    // which may now dangle (a dangling cite covers nothing).
    let hon = {
        let honest: BTreeSet<Key> = HONEST_ISSUERS.iter().map(|n| key(n)).collect();
        let mut g = GrantSet::new(genesis());
        g.insert_all(
            gs.records()
                .skip(1)
                .filter(|r| honest.contains(&r.issuer))
                .cloned(),
        );
        rust_auth(&g, &ids)
    };
    for k in ["R", "A", "M"] {
        if hon.members.contains(k) {
            prop_assert!(a.members.contains(k), "adversary removed {k}");
        }
        prop_assert_eq!(hon.keyholders.contains(k), a.keyholders.contains(k));
    }
    // invitesInert: with every invite dropped as the baseline, everything valid there
    // stays valid, roles are unchanged, and any member the invites add is admitted by a
    // valid, un-equivocated invite key.
    let no_invites = {
        let mut g = GrantSet::new(genesis());
        g.insert_all(
            gs.records()
                .skip(1)
                .filter(|r| r.kind != Kind::Invite)
                .cloned(),
        );
        rust_auth(&g, &ids)
    };
    prop_assert!(
        no_invites.valid.is_subset(&a.valid),
        "invites voided records {:?}",
        no_invites.valid.difference(&a.valid).collect::<Vec<_>>()
    );
    prop_assert!(no_invites.members.is_subset(&a.members));
    prop_assert_eq!(&no_invites.keyholders, &a.keyholders);
    prop_assert_eq!(&no_invites.inviters, &a.inviters);
    for m in a.members.difference(&no_invites.members) {
        prop_assert!(
            recs.iter().any(|g| g.kind == "member"
                && &g.subj == m
                && a.valid.contains(&g.id)
                && a.invite_keys.contains(&g.issuer)
                && !a.equivocated.contains(&g.issuer)),
            "{m} became a member without a valid invite redemption"
        );
    }
    // inviterGrantKeeps: a valid inviter grant never invalidates a member grant that
    // was valid without it.
    for r in recs.iter().filter(|r| r.kind == "inviter" && a.valid.contains(&r.id)) {
        let without = {
            let mut g = GrantSet::new(genesis());
            g.insert_all(
                gs.records()
                    .skip(1)
                    .filter(|x| x.id != ids[&r.id])
                    .cloned(),
            );
            rust_auth(&g, &ids)
        };
        for i in &without.valid {
            let is_member_rec = recs.iter().any(|x| x.id == *i && x.kind == "member");
            prop_assert!(
                !is_member_rec || a.valid.contains(i),
                "inviter grant {} voided member grant {i}",
                r.id
            );
        }
    }
    // noLaundering
    let unreadmitted = recs.iter().any(|x| {
        (x.kind == "revoke" || x.kind == "retire")
            && x.subj == "Z"
            && (x.issuer == "R" || x.issuer == "A")
            && a.effective.contains(&x.id)
            && !recs.iter().any(|g| {
                ["keyholder", "inviter", "member", "invite"].contains(&g.kind.as_str())
                    && g.subj == "Z"
                    && HONEST_ISSUERS.contains(&g.issuer.as_str())
                    && gs.covers(ids[&g.cites], ids[&x.id])
            })
    });
    if unreadmitted {
        prop_assert!(!a.members.contains("Z") && !a.inviters.contains("Z"));
        for r in recs {
            let self_rev = (r.kind == "revoke" || r.kind == "retire") && r.subj == r.issuer;
            if (r.issuer == "Z" || r.issuer == "E2") && !self_rev {
                prop_assert!(!a.valid.contains(&r.id), "laundered record {}", r.id);
            }
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 2000,
        // Integration tests have no `src` for proptest's default to mirror, so name the
        // file: failures are saved here and the seeds in it run first.
        failure_persistence: Some(Box::new(proptest::test_runner::FileFailurePersistence::Direct(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/proptest-regressions/authority_model.txt"
        )))),
        ..ProptestConfig::default()
    })]

    /// Safety properties hold on every prefix of every run.
    #[test]
    fn model_properties_hold(acts in prop::collection::vec(act(), 1..14)) {
        let mut run = Run { recs: Vec::new() };
        for a in &acts {
            run.apply(a);
            check_props(&run.recs)?;
        }
    }

    /// Same records, any insertion order and batching: same authority.
    #[test]
    fn order_independent(acts in prop::collection::vec(act(), 1..14), seed in any::<u64>()) {
        let mut run = Run { recs: Vec::new() };
        for a in &acts {
            run.apply(a);
        }
        let (gs, ids) = run.realized();
        let want = rust_auth(&gs, &ids);
        let mut recs: Vec<Record> = gs.records().skip(1).cloned().collect();
        // Fisher-Yates with a simple LCG so the shrinker controls the order via `seed`.
        let mut s = seed | 1;
        for i in (1..recs.len()).rev() {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            recs.swap(i, (s >> 33) as usize % (i + 1));
        }
        let mut one = GrantSet::new(genesis());
        for r in recs.iter().cloned() {
            one.insert(r).unwrap();
        }
        prop_assert_eq!(&rust_auth(&one, &ids), &want);
        let mut batch = GrantSet::new(genesis());
        batch.insert_all(recs);
        prop_assert_eq!(&rust_auth(&batch, &ids), &want);
    }
}
