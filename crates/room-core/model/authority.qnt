// The room's grant-set authority (docs/room/CONTRACTS.md section 2), written from the
// contract text, not from room-core's code, so the two can be checked against each other.
//
// Scope: stages 1-6 (keyholders, effective revocations, inviters, invites, members,
// equivocation, masking, covers, kept). Not modelled: lifecycle and coordinator claims
// (stage 7), expiry and the invite generation binding (admission checks), signatures,
// the 4096-record cap.
//
// Actors: R is root. A is an honest key that may become a keyholder. M is an honest
// joiner, which root may also make a keyholder. E1 is an invite key that only honest
// actors mint and only M redeems. Z is the adversary: it may be made an inviter or
// member by honest actors, signs anything as itself, and mints invite key E2, which it
// may hand to M and may also misuse (equivocate). O is an outsider whom only Z can let in.
module authority {
  type Record = {
    id: int,
    kind: str,
    issuer: str,
    subj: str,
    cites: int,   // cites_revoke; 0 = none
    icites: int,  // issuer_cites; 0 = none
    kept: Set[int],
  }
  type RS = int -> Record

  type Auth = {
    keyholders: Set[str],
    inviters: Set[str],
    inviteKeys: Set[str],
    equivocated: Set[str],
    members: Set[str],
    effective: Set[int],
    valid: Set[int],
  }

  pure val ROOT = "R"
  pure val GRANTS = Set("keyholder", "inviter", "member", "invite")
  pure val REVS = Set("revoke", "retire")
  // Longest cites chain followed; records are few, so this is never the binding limit.
  pure val MAXCHAIN = 12

  pure def recs(rs: RS): Set[Record] = rs.keys().map(k => rs.get(k))
  pure def isRev(r: Record): bool = REVS.contains(r.kind)

  // covers(c, x): c == x, or c names a revoke or retire in the set whose cites covers x.
  pure def covers(rs: RS, c: int, x: int): bool =
    range(0, MAXCHAIN).foldl({ cur: c, res: false, done: false }, (acc, i) =>
      if (acc.done) acc
      else if (acc.cur == 0) { ...acc, done: true }
      else if (acc.cur == x) { ...acc, res: true, done: true }
      else if (rs.keys().contains(acc.cur) and isRev(rs.get(acc.cur)))
        { ...acc, cur: rs.get(acc.cur).cites }
      else { ...acc, done: true }
    ).res

  // Does revocation x mask record g? "Member grants issued by an invite key" is read as:
  // issued by a key that is the subject of some invite record in the set.
  pure def masks(rs: RS, x: Record, g: Record, ik: Set[str]): bool =
    if (x.id == g.id) false
    else {
      val k = x.subj
      val subjectSide =
        if (x.kind == "revoke") GRANTS.contains(g.kind) and g.subj == k
        else Set("keyholder", "inviter").contains(g.kind) and g.subj == k
      val subjectWaived =
        not(g.kind == "member" and ik.contains(g.issuer)) and covers(rs, g.cites, x.id)
      val issuerSide = g.issuer == k
      val issuerWaived =
        covers(rs, g.icites, x.id) or (x.kind == "retire" and x.kept.contains(g.id))
      (subjectSide and not(subjectWaived)) or (issuerSide and not(issuerWaived))
    }

  // g (issued by K) is kept: at least one retire of K in revs, every retire of K in revs
  // lists g, and K really held the authority g needs: an unrevoked root-issued keyholder
  // grant, or for invites a keyholder-issued inviter grant. Only revokes count here.
  pure def revokedBy(rs: RS, revs: Set[Record], r: Record, ik: Set[str]): bool =
    revs.exists(x => x.kind == "revoke" and masks(rs, x, r, ik))

  pure def maskedBy(rs: RS, revs: Set[Record], g: Record, ik: Set[str]): bool =
    revs.exists(x => masks(rs, x, g, ik))

  pure def kept(rs: RS, revs: Set[Record], g: Record, kh: Set[str], ik: Set[str]): bool = {
    val k = g.issuer
    val retires = revs.filter(x => x.kind == "retire" and x.subj == k)
    val heldKh = recs(rs).exists(r =>
      r.kind == "keyholder" and r.subj == k and r.issuer == ROOT and not(revokedBy(rs, revs, r, ik)))
    val heldInv = g.kind == "invite" and recs(rs).exists(r =>
      r.kind == "inviter" and r.subj == k and kh.contains(r.issuer) and not(revokedBy(rs, revs, r, ik)))
    retires.size() > 0 and retires.forall(x => x.kept.contains(g.id)) and (heldKh or heldInv)
  }

  pure def authority(rs: RS): Auth = {
    val rset = recs(rs)
    val revs = rset.filter(r => isRev(r))
    // The invite-key waiver exclusion only concerns member grants resting on invite authority
    // (stage 6); every other judgement passes the empty set.
    val ik0: Set[str] = Set()
    // 1. Root and self revocations; never against root.
    val stage1 = revs.filter(x => x.subj != ROOT and (x.issuer == ROOT or x.issuer == x.subj))
    // 2. Keyholders.
    val khGrants = rset.filter(r => r.kind == "keyholder" and r.issuer == ROOT)
    val keyholders = Set(ROOT).union(
      khGrants.filter(g => not(stage1.exists(x => masks(rs, x, g, ik0)))).map(g => g.subj))
    // 3. Keyholder revocations (and ones kept by every stage-1 retire of their issuer).
    val stage3 = revs.filter(x =>
      not(stage1.contains(x))
      and x.subj != ROOT
      and not(keyholders.contains(x.subj))
      and ((keyholders.contains(x.issuer) and x.issuer != ROOT) or kept(rs, stage1, x, keyholders, ik0))
      and not(stage1.exists(s => masks(rs, s, x, ik0))))
    val eff = stage1.union(stage3)
    // 4. Inviters: issued by keyholders only.
    val invGrants = rset.filter(g =>
      g.kind == "inviter" and (keyholders.contains(g.issuer) or kept(rs, eff, g, keyholders, ik0)) and not(maskedBy(rs, eff, g, ik0)))
    val inviters = invGrants.map(g => g.subj)
    // 5. Invites.
    val inviteGrants = rset.filter(g =>
      g.kind == "invite"
      and (keyholders.contains(g.issuer) or inviters.contains(g.issuer) or kept(rs, eff, g, keyholders, ik0))
      and not(maskedBy(rs, eff, g, ik0)))
    val inviteKeys = inviteGrants.map(g => g.subj)
    // 6. Members; an invite key may issue one member grant ever.
    val memberRecs = rset.filter(r => r.kind == "member")
    val equivocated = inviteKeys.filter(k => memberRecs.filter(r => r.issuer == k).size() > 1)
    // A member grant stands on keyholder authority (its issuer is a keyholder, or it is
    // kept by a valid retirement), or on invite authority (its issuer is a valid,
    // un-equivocated invite key). On keyholder authority the issuer's cite waiver applies
    // whatever invites name its key. On invite authority alone the waiver is withheld,
    // because whoever holds the token chooses the cite.
    val memGrants = memberRecs.filter(g =>
      if (keyholders.contains(g.issuer) or kept(rs, eff, g, keyholders, ik0))
        not(maskedBy(rs, eff, g, ik0))
      else
        inviteKeys.contains(g.issuer) and not(equivocated.contains(g.issuer))
        and not(maskedBy(rs, eff, g, inviteKeys)))
    val khValid = khGrants.filter(g => keyholders.contains(g.subj) and not(maskedBy(rs, eff, g, ik0)))
    {
      keyholders: keyholders,
      inviters: inviters,
      inviteKeys: inviteKeys,
      equivocated: equivocated,
      members: keyholders.union(memGrants.map(g => g.subj)),
      effective: eff.map(x => x.id),
      valid: eff.union(khValid).union(invGrants).union(inviteGrants).union(memGrants).map(r => r.id),
    }
  }

  // latest_revocation_of: an effective revocation of k covering all others; else the
  // lowest id; else none.
  pure def latestRev(rs: RS, k: str): int = {
    val a = authority(rs)
    val cands = recs(rs).filter(r => isRev(r) and r.subj == k and a.effective.contains(r.id))
    val top = cands.filter(c => cands.forall(x => covers(rs, c.id, x.id)))
    if (top.size() > 0) top.fold(1000, (m, r) => if (r.id < m) r.id else m)
    else if (cands.size() > 0) cands.fold(1000, (m, r) => if (r.id < m) r.id else m)
    else 0
  }

  // ---------------------------------------------------------------- state machine

  pure val HONEST_ISSUERS = Set("R", "A", "E1")
  pure val ADV_ISSUERS = Set("Z", "O", "E2")
  pure val MAX_RECORDS = 6
  // SYNCED = true makes every honest actor act on the full set and drops per-replica
  // views and gossip. The state space then fits exhaustive checking with TLC; the
  // default (stale views) is explored by random simulation.
  pure val SYNCED = false

  var global: RS
  var viewR: RS
  var viewA: RS
  var nextId: int
  // authority(global) of the previous state, recorded so a trace carries the model's
  // answer for every set it reaches (the Rust replay test compares against it).
  var expected: Auth

  action init = all {
    global' = Map(),
    viewR' = Map(),
    viewA' = Map(),
    nextId' = 1,
    expected' = authority(Map()),
  }

  def viewOf(k: str): RS = if (SYNCED) global else if (k == "R") viewR else viewA

  // An honest issuer signs into its own view and the global set. issuer_cites is the
  // latest effective revocation of its own key it knows.
  action honestAdd(issuer: str, kind: str, subj: str, cites: int, kept: Set[int]): bool = {
    val v = viewOf(issuer)
    val r = { id: nextId, kind: kind, issuer: issuer, subj: subj, cites: cites,
              icites: latestRev(v, issuer), kept: kept }
    all {
      nextId <= MAX_RECORDS,
      global' = global.put(nextId, r),
      viewR' = if (issuer == "R" and not(SYNCED)) viewR.put(nextId, r) else viewR,
      viewA' = if (issuer == "A" and not(SYNCED)) viewA.put(nextId, r) else viewA,
      nextId' = nextId + 1,
    }
  }

  // Root makes A (or the honest member M) a keyholder.
  action rootMakesKeyholder = {
    nondet s = Set("A", "M").oneOf()
    honestAdd("R", "keyholder", s, latestRev(viewR, s), Set())
  }

  action keyholderGrants = {
    nondet k = Set("R", "A").oneOf()
    nondet kind = Set("inviter", "member").oneOf()
    nondet s = Set("Z", "M").oneOf()
    all {
      authority(viewOf(k)).keyholders.contains(k),
      not(kind == "inviter" and s == "M"),
      honestAdd(k, kind, s, latestRev(viewOf(k), s), Set()),
    }
  }

  action keyholderMintsInvite = {
    nondet k = Set("R", "A").oneOf()
    all {
      authority(viewOf(k)).keyholders.contains(k),
      honestAdd(k, "invite", "E1", 0, Set()),
    }
  }

  // M redeems a token it holds (E1 from an honest keyholder, or E2 handed over by Z),
  // once per token. The redemption is signed by the token key.
  action memberRedeems = {
    nondet e = Set("E1", "E2").oneOf()
    val r = { id: nextId, kind: "member", issuer: e, subj: "M", cites: 0, icites: 0, kept: Set() }
    all {
      nextId <= MAX_RECORDS,
      recs(global).exists(x => x.kind == "invite" and x.subj == e),
      not(recs(global).exists(x => x.kind == "member" and x.issuer == e and x.subj == "M")),
      global' = global.put(nextId, r),
      viewR' = viewR, viewA' = viewA,
      nextId' = nextId + 1,
    }
  }

  action honestRevokes = {
    nondet k = Set("R", "A").oneOf()
    nondet s = Set("A", "Z", "M").oneOf()
    val a = authority(viewOf(k))
    all {
      a.keyholders.contains(k),
      s != k,
      // A may try to revoke another keyholder; the rules say it doesn't count.
      honestAdd(k, "revoke", s, latestRev(viewOf(k), s), Set()),
    }
  }

  action rootRetiresA = {
    nondet keepAll = Set(true, false).oneOf()
    val ids = recs(viewR).filter(r => r.issuer == "A").map(r => r.id)
    honestAdd("R", "retire", "A", latestRev(viewR, "A"), if (keepAll) ids else Set())
  }

  // Root retires A again with the opposite kept list (two devices disagreeing).
  action rootRetiresAgain = {
    val prior = recs(viewR).filter(r => r.kind == "retire" and r.issuer == "R" and r.subj == "A")
    val ids = recs(viewR).filter(r => r.issuer == "A").map(r => r.id)
    all {
      prior.size() > 0,
      honestAdd("R", "retire", "A", latestRev(viewR, "A"),
                if (prior.exists(p => p.kept.size() > 0)) Set() else ids),
    }
  }

  action aRetiresSelf = {
    val ids = recs(viewA).filter(r => r.issuer == "A").map(r => r.id)
    all {
      authority(viewA).keyholders.contains("A"),
      honestAdd("A", "retire", "A", latestRev(viewA, "A"), ids),
    }
  }

  // The adversary signs anything as Z, O or E2: any kind, subject, cites and issuer_cites
  // (any revocation id or none), and a kept list of none, one, or all of that key's records.
  action adversary = {
    nondet issuer = ADV_ISSUERS.oneOf()
    nondet kind = GRANTS.union(REVS).oneOf()
    nondet subj = Set("Z", "O", "M", "A", "E2").oneOf()
    val revIds = Set(0).union(recs(global).filter(r => isRev(r)).map(r => r.id))
    nondet cites = revIds.oneOf()
    nondet icites = revIds.oneOf()
    val own = recs(global).filter(r => r.issuer == issuer).map(r => r.id)
    nondet keptChoice = Set(Set()).union(own.map(i => Set(i))).union(Set(own)).oneOf()
    val r = { id: nextId, kind: kind, issuer: issuer, subj: subj, cites: cites, icites: icites,
              kept: if (kind == "retire") keptChoice else Set() }
    all {
      nextId <= MAX_RECORDS,
      global' = global.put(nextId, r),
      viewR' = viewR, viewA' = viewA,
      nextId' = nextId + 1,
    }
  }

  // Targeted adversary moves. They are special cases of `adversary`, listed separately
  // only so random simulation reaches multi-step attacks often; exhaustive checking
  // explores them either way.
  action advAdd(issuer: str, kind: str, subj: str, cites: int, icites: int, kept: Set[int]): bool = {
    val r = { id: nextId, kind: kind, issuer: issuer, subj: subj, cites: cites, icites: icites,
              kept: kept }
    all {
      nextId <= MAX_RECORDS,
      global' = global.put(nextId, r),
      viewR' = viewR, viewA' = viewA,
      nextId' = nextId + 1,
    }
  }

  // Z mints an invite for E2, or for itself.
  action advInvite = {
    nondet e = Set("E2", "Z").oneOf()
    advAdd("Z", "invite", e, 0, latestRev(global, "Z"), Set())
  }

  // E2 (held by Z) admits O or Z; a second use is equivocation.
  action advRedeem = {
    nondet s = Set("O", "Z").oneOf()
    advAdd("E2", "member", s, 0, 0, Set())
  }

  // E2 re-admits a revoked Z, citing Z's revocation as if it were a keyholder.
  action advRedeemCiting = advAdd("E2", "member", "Z", latestRev(global, "Z"), 0, Set())

  // Z signs under a forged issuer cite: the newest revocation of anyone.
  action advCiteNewest = {
    nondet kind = Set("invite", "member", "inviter", "revoke").oneOf()
    nondet subj = Set("E2", "O", "Z", "M").oneOf()
    val revIds = recs(global).filter(r => isRev(r)).map(r => r.id)
    val newest = revIds.fold(0, (m, i) => if (i > m) i else m)
    advAdd("Z", kind, subj, newest, newest, Set())
  }

  // Z retires itself keeping everything it signed.
  action advSelfRetireKeepAll =
    advAdd("Z", "retire", "Z", latestRev(global, "Z"), latestRev(global, "Z"),
           recs(global).filter(r => r.issuer == "Z").map(r => r.id))

  // Z, whatever its standing, signs an invite naming the key of root or of keyholder A.
  // Covers both an ordinary member doing so (not a valid invite) and a granted inviter
  // doing so (valid signer, but nothing shows it controls the named key).
  action advInviteNamesRole = {
    nondet s = Set("R", "A").oneOf()
    advAdd("Z", "invite", s, 0, latestRev(global, "Z"), Set())
  }

  // An honest keyholder signs an invite naming the other keyholder's key.
  action keyholderInvitesKeyholder = {
    nondet k = Set("R", "A").oneOf()
    nondet s = Set("R", "A").oneOf()
    all {
      authority(viewOf(k)).keyholders.contains(k),
      s != k,
      honestAdd(k, "invite", s, 0, Set()),
    }
  }

  // A keyholder re-admits M, citing the latest revocation of M it knows.
  action keyholderReadmits = {
    nondet k = Set("R", "A").oneOf()
    all {
      authority(viewOf(k)).keyholders.contains(k),
      latestRev(viewOf(k), "M") != 0,
      honestAdd(k, "member", "M", latestRev(viewOf(k), "M"), Set()),
    }
  }

  // A keyholder makes the invite key E1 an inviter, or root makes it a keyholder: a key that
  // may already have redeemed its invite gains a role.
  action promoteInviteKey = {
    nondet k = Set("R", "A").oneOf()
    nondet kind = Set("inviter", "keyholder").oneOf()
    all {
      authority(viewOf(k)).keyholders.contains(k),
      kind == "inviter" or k == "R",
      honestAdd(k, kind, "E1", 0, Set()),
    }
  }

  // Root retires A, keeping every member grant A signed (root has seen them by now).
  action rootRetiresAKeepingReadmission = {
    val ids = recs(global).filter(r => r.issuer == "A" and r.kind == "member").map(r => r.id)
    all {
      ids.size() > 0,
      honestAdd("R", "retire", "A", latestRev(viewR, "A"), ids),
    }
  }

  // Seed state: start from one of three small histories instead of the empty set, so
  // random simulation spends its few records on the attack rather than on the setup.
  // R, A and E1 have already signed; every honest view has seen them. 0: root revoked
  // M, keyholder A re-admitted it and root retired A keeping that grant. 1: the same
  // without the retirement. 2: A minted an invite for E1 and E1 admitted M.
  def rec0(id: int, kind: str, issuer: str, subj: str, cites: int, kept: Set[int]): Record =
    { id: id, kind: kind, issuer: issuer, subj: subj, cites: cites, icites: 0, kept: kept }
  def seedSet(i: int): RS = {
    val khA = rec0(1, "keyholder", "R", "A", 0, Set())
    if (i == 2)
      Map(1 -> khA, 2 -> rec0(2, "invite", "A", "E1", 0, Set()),
          3 -> rec0(3, "member", "E1", "M", 0, Set()))
    else {
      val base = Map(1 -> khA, 2 -> rec0(2, "revoke", "R", "M", 0, Set()),
                     3 -> rec0(3, "member", "A", "M", 2, Set()))
      if (i == 0) base.put(4, rec0(4, "retire", "R", "A", 0, Set(3))) else base
    }
  }
  action seedScenario = {
    nondet i = Set(0, 1, 2).oneOf()
    all {
      nextId == 1,
      global' = seedSet(i),
      viewR' = seedSet(i),
      viewA' = seedSet(i),
      nextId' = seedSet(i).keys().fold(0, (m, k) => if (k > m) k else m) + 1,
    }
  }

  action gossip = {
    nondet dest = Set("R", "A").oneOf()
    nondet i = global.keys().oneOf()
    all {
      not(SYNCED),
      not(viewOf(dest).keys().contains(i)),
      viewR' = if (dest == "R") viewR.put(i, global.get(i)) else viewR,
      viewA' = if (dest == "A") viewA.put(i, global.get(i)) else viewA,
      global' = global, nextId' = nextId,
    }
  }

  action step = all {
    expected' = authority(global),
    any {
      rootMakesKeyholder, keyholderGrants, keyholderMintsInvite, memberRedeems,
      honestRevokes, rootRetiresA, rootRetiresAgain, aRetiresSelf, adversary, gossip,
      advInvite, advRedeem, advCiteNewest, advSelfRetireKeepAll,
      advRedeemCiting, advInviteNamesRole, keyholderInvitesKeyholder, keyholderReadmits,
      promoteInviteKey, seedScenario, seedScenario, rootRetiresAKeepingReadmission, rootRetiresAKeepingReadmission,
    },
  }

  // ---------------------------------------------------------------- properties
  // Each holds for every set a replica can hold: the full set and each honest view.

  pure def honestOnly(rs: RS): RS =
    rs.keys().filter(k => HONEST_ISSUERS.contains(rs.get(k).issuer)).mapBy(k => rs.get(k))

  // Root is always a keyholder and a member.
  pure def rootSupreme(rs: RS): bool = {
    val a = authority(rs)
    a.keyholders.contains(ROOT) and a.members.contains(ROOT)
  }

  // Authority never comes from the adversary's own signatures: Z and O never become
  // keyholders, O never becomes an inviter, and Z is an inviter only through a valid
  // honest inviter grant.
  pure def noEscalation(rs: RS): bool = {
    val a = authority(rs)
    not(a.keyholders.contains("Z")) and not(a.keyholders.contains("O"))
    and not(a.inviters.contains("O"))
    and (a.inviters.contains("Z") implies recs(rs).exists(g =>
      g.kind == "inviter" and g.subj == "Z" and HONEST_ISSUERS.contains(g.issuer)
      and a.valid.contains(g.id)))
  }

  // The adversary cannot remove or demote an honest key: every role an honest key holds
  // over the honest records alone, it still holds with the adversary's records added.
  pure def nonInterference(rs: RS): bool = {
    val full = authority(rs)
    val hon = authority(honestOnly(rs))
    Set("R", "A", "M").forall(k =>
      (hon.members.contains(k) implies full.members.contains(k))
      and (hon.keyholders.contains(k) iff full.keyholders.contains(k)))
  }

  // Once an honest keyholder's revocation of Z takes effect, and no honest grant to Z
  // re-admits it, nothing Z or Z's invite key signed counts any more, whatever it cites
  // or keeps (a key revoking itself aside), and Z is out.
  pure def noLaundering(rs: RS): bool = {
    val a = authority(rs)
    val honestRevOfZ = recs(rs).filter(x =>
      isRev(x) and x.subj == "Z" and Set("R", "A").contains(x.issuer) and a.effective.contains(x.id))
    honestRevOfZ.exists(x => not(recs(rs).exists(g =>
      GRANTS.contains(g.kind) and g.subj == "Z" and HONEST_ISSUERS.contains(g.issuer)
      and covers(rs, g.cites, x.id)))) implies (
      not(a.members.contains("Z")) and not(a.inviters.contains("Z"))
      and recs(rs).forall(r =>
        (Set("Z", "E2").contains(r.issuer) and not(isRev(r) and r.subj == r.issuer))
          implies not(a.valid.contains(r.id))))
  }

  pure def withoutIds(rs: RS, drop: Set[int]): RS =
    rs.keys().filter(k => not(drop.contains(k))).mapBy(k => rs.get(k))

  // Invites never take anything away and never add a member on their own. The set with
  // every invite dropped is the baseline (member grants then rest on keyholder authority
  // alone): everything valid there stays valid with the invites, roles are unchanged, and
  // any member the invites add is admitted by a valid, un-equivocated invite key. This
  // compares the validity of each record, not just who is a member, so it catches an
  // invite (valid or not, naming a current or a retired key) that voids one particular
  // re-admission or kept grant while another grant still admits the same person.
  pure def invitesInert(rs: RS): bool = {
    val full = authority(rs)
    val base = authority(withoutIds(rs, recs(rs).filter(r => r.kind == "invite").map(r => r.id)))
    base.valid.subseteq(full.valid)
    and base.members.subseteq(full.members)
    and base.keyholders == full.keyholders and base.inviters == full.inviters
    and full.members.forall(m => base.members.contains(m) or recs(rs).exists(g =>
      g.kind == "member" and g.subj == m and full.valid.contains(g.id)
      and full.inviteKeys.contains(g.issuer) and not(full.equivocated.contains(g.issuer))))
  }

  // Granting a valid inviter role to any key (for instance one that already redeemed an
  // invite) never invalidates a member grant that was valid without that role grant.
  pure def inviterGrantKeeps(rs: RS): bool = {
    val full = authority(rs)
    recs(rs).filter(r => r.kind == "inviter" and full.valid.contains(r.id)).forall(r =>
      authority(withoutIds(rs, Set(r.id))).valid.filter(i => rs.get(i).kind == "member")
        .subseteq(full.valid))
  }

  pure def props(rs: RS): bool =
    rootSupreme(rs) and noEscalation(rs) and nonInterference(rs) and noLaundering(rs)
    and invitesInert(rs) and inviterGrantKeeps(rs)

  val invRootSupreme = rootSupreme(global) and rootSupreme(viewR) and rootSupreme(viewA)
  val invNoEscalation = noEscalation(global) and noEscalation(viewR) and noEscalation(viewA)
  val invNonInterference =
    nonInterference(global) and nonInterference(viewR) and nonInterference(viewA)
  val invNoLaundering = noLaundering(global) and noLaundering(viewR) and noLaundering(viewA)
  val invInvitesInert = invitesInert(global) and invitesInert(viewR) and invitesInert(viewA)
  val invInviterGrantKeeps =
    inviterGrantKeeps(global) and inviterGrantKeeps(viewR) and inviterGrantKeeps(viewA)
  val safety = props(global) and props(viewR) and props(viewA)

  // ---------------------------------------------------------------- witnesses
  // Negations used with `quint run --invariant` to show the interesting states are reached
  // (a property that holds only because nothing happens proves nothing).
  val noMemberViaZ = not(authority(global).members.contains("O"))
  val noZRevokedAfterInviting = not(
    recs(global).exists(r => r.issuer == "E2" and r.kind == "member") and
    recs(global).exists(x => x.kind == "revoke" and x.subj == "Z" and x.issuer == "A"))
  val noReadmission = not(
    recs(global).exists(x => x.kind == "revoke" and x.subj == "M" and authority(global).effective.contains(x.id))
    and authority(global).members.contains("M")
    and recs(global).filter(r => r.kind == "member" and r.subj == "M").forall(r => r.issuer == "R"))
}
