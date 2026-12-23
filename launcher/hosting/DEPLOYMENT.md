# Friends deployment

Maintainer operations and historical release evidence. Contributor builds use
[BUILDING.md](../../docs/BUILDING.md) and do not need this production host or key.
Local artifact paths below identify past evidence, not required checkout files.

Published 2026-09-19 UTC: **0.3.9 for Linux and Windows**.
Adds headset-facing wrist mic/deafen controls, tracked desktop yaw, peek stick
locomotion, Envision/Monado status lookup and above-WayVR compatibility ordering,
plus opt-in experimental SteamVR stereo peek. Room protocol remains 4.

Companion source is committed/pushed as `65f6df8`. Existing avatar-preview and
spring fixes are unchanged from the 0.3.8 release inventory and remain separate
working-tree work. The exact build inputs are recorded in
`.local/release-039/source-manifest.json`; game directories are
`dist/prim-0.3.9-{linux,windows}`. The separate source-publication audit is deferred.

User headset checks passed Linux SteamVR stereo/gesture/wrist interaction and
the final Monado wrist layout/dwell. Automated companion/menu/policy checks from
this work passed. Both packaged games passed desktop Vulkan startup (Windows
under Wine), and both final launchers passed 23 self-checks. On Ubuntu 26.04.1,
the final AppImage passed probe, self-checks, managed-file verification and an
AMD Radeon 780M Vulkan game smoke with `/nix` hidden. The isolation fixture emits
read-only font-cache and existing locale/XIM warnings; there were no game script
or extension-load errors. Native Windows overlay, other controller profiles,
friend-machine Arch composition and actual delta installation remain follow-ups.

Linux full/delta packages are approximately 397/61 MiB; Windows 304/9.3 MiB,
with deltas from 0.3.8. Both RSA-PSS feeds and new package hashes were checked
before upload. Staged SHA256 hashes matched remotely; publication used the
existing lock and installed immutable packages before signed feeds. Previous
bootstraps/feeds are under `/mnt/nvme/prim/.backup-before-0.3.9`. Evidence and
public verification results are in `.local/release-039/`. Public signed feeds,
all 26 referenced package ranges, the download page and full HTTPS SHA256
hashes of all three bootstraps were verified after publication.

Published 2026-09-19 UTC: **0.3.8 for Linux and Windows**.
Adds SteamVR background head/controller tracking and automatic ordinary OpenXR
scene handoff, with confirmed deliberate takeover, plus the tested Monado
companion overlay work. The Linux glibc 2.43 packaging fix is retained.
Room protocol remains 4.

Inputs are the tested `.local/steamvr-implementation/package-{linux,windows}`;
launcher output is `.local/launcher-production/{linux,windows}`. Source remains
the dirty main checkout at 434b3b3; `.local/release-038/source-manifest.json` records
the release-time source inventory. No source commit or push was made.

Linux SteamVR passed 35 live companion/remote-pose checks and the user headset
check. Monado companion (68), menu (75), gesture (22), ownership policy (19),
Linux helper portability, Windows cross-build and packaged Wine Vulkan startup
passed. Both final launchers passed 23 self-checks. Native Windows SteamVR
headset/eviction remains a friends-testing item.

Both feeds were signed with the existing key. Uploaded artifacts matched SHA256
before the publication lock was acquired; immutable packages were installed
first and signed feeds last. Previous bootstraps/feeds are retained at
`/mnt/nvme/prim/.backup-before-0.3.8`. Release evidence is in `.local/release-038/`.
Public page and signed-feed bytes matched; all 22 referenced package ranges and
cache headers passed. Full HTTPS downloads of the Linux AppImage, Windows
installer and portable ZIP matched the local SHA256 hashes.

Published 2026-09-19 UTC: **Linux 0.3.7; Windows remains 0.3.6**.
Linux-only packaging hotfix for Envision/Monado requiring `GLIBC_2.43` from
libm. The game uses a coherent glibc 2.43 set built by
`build-support/linux-glibc.nix`; the ordinary Linux packager now installs it.
No engine, PCK, native extension, avatar, or room-protocol changes are included.

Built in `/home/s/code/prim-linux-monado-glibc`, branch
`codex/linux-monado-glibc`, independently of the concurrent main-checkout work.
All 269 base game files matched the shipped 0.3.6 AppImage content manifest
before applying the runtime-only update. Input copy: `dist/prim-0.3.7-linux`;
output: `.local/launcher-production/linux`; evidence: `.local/release-037/`.
Full package is 394.2 MiB; delta from 0.3.6 is 2.3 MiB.

Validation: a dlopen fixture requiring `atanhf@GLIBC_2.43` fails with the old
bundle and succeeds with the new one. The final AppImage passed probe, all 23
launcher checks, managed-file verification, and a 90-frame Vulkan desktop smoke
on Ubuntu 26.04.1 with `/nix` hidden (AMD Radeon 780M, exit 0; Steam Audio and
libmpv initialized). Existing locale/XIM warnings remain; CUDA is unavailable
on that AMD host. A follow-up delta-install test could not be staged because
the test host ran out of disk space; its incomplete test copy was removed.
Actual friend headset/Monado validation remains pending.

Uploaded artifacts were SHA256-verified, packages installed before the signed
feed, and previous Linux bootstraps/feeds/page saved in
`/mnt/nvme/prim/.backup-before-0.3.7`. The public signed feed, complete AppImage
and delta hashes, page, and all referenced Linux/Windows package ranges passed.
The Windows channel still advertises 0.3.6. Do not reuse version 0.3.7.

Published 2026-09-17: https://prim.hiina.space/ — **0.3.6 for Linux and Windows**.
Includes desktop/VR session switching, participant file sharing, subtitles,
reorganized desktop/VR menus, point-source spatial audio and live-stream playback.
Everyone must update together (room protocol 4). The user accepted the Linux
single-client headset/menu/audio/live checks before this release.

Inputs: `dist/prim-0.3.6-{linux,windows}`; output:
`.local/launcher-production/{linux,windows}`. Both Windows engine lifecycle
patches and the point-source Steam Audio patch were rebuilt. Source is the dirty
`main` checkout based on `015ce98`, with its release-time source hash inventory
at `.local/release-036/source-manifest.json`; this publication did not commit or
push source changes. New full/delta packages are approximately Linux 394/101 MiB
and Windows 303/17 MiB. Previous feeds/bootstraps are retained on the home server in
`/mnt/nvme/prim/.backup-before-0.3.6`. Uploaded SHA256 hashes were verified before
publication; signed feeds were replaced last. Public feeds/page, all referenced
package ranges/cache headers and full Windows-installer/Linux-AppImage hashes
match the local release.

An isolated Ubuntu 0.3.5 installation authenticated the public feed, applied the
0.3.6 delta, restarted into 0.3.6 and passed managed-file verification with `/nix`
hidden. The first isolation run made `/var/tmp` read-only, so delta extraction
failed and the updater successfully fell back to the full package; a repeat
with writable temporary directories verified the delta itself. Both logs are
retained (`laptop-update.log`, `laptop-delta-update.log` and their verify logs).

Evidence under `.local/release-036/`: 9 native checks (public DHT test skipped),
23 launcher self-checks on Linux and Windows/Wine, 29 packaged Windows playback
checks, Linux packaged desktop startup/clean exit, and a three-client Linux plus
two Windows/Wine participant-sharing session. The Ubuntu launcher passes probe,
self-checks and file verification with `/nix` hidden. Wine's minimal endpoint
advertised no addresses, so the mixed test enables normal networking for its
explicitly addressed Windows clients and explicitly approves synthetic fixture
relay traffic. It waits for actual convergence instead of a one-second decode
delay. No shipping-code workaround was needed. Native Windows installation,
SteamVR/WiVRn and longer Internet friend sessions remain human gates.

Previous release, 2026-09-13: https://prim.hiina.space/ — 0.3.5 for both launcher channels, combining host-file
streaming, voice-driven visemes, and the existing Linux portability fixes.
Game inputs: `dist/prim-0.3.5-{linux,windows}`. Signed package output:
`.local/launcher-production-035/{linux,windows}` in the streaming worktree.
0.3.4 drafts were never published; keep them outside production feeds.
The verified production output is also retained under the main checkout's
`.local/launcher-production`, so later releases can generate deltas from 0.3.5.

Source: Prim `0022fcf` on GitHub main, including merged visemes `31ff698`;
public GNA `d9b61bc`. Previous bootstraps/feeds are backed up on the home server at
`/mnt/nvme/prim/.backup-before-0.3.5`. Upload hashes were verified before feeds
were replaced. Public signature checks, range/cache headers, bootstrap checksums
and a full Windows-package download hash passed. An isolated Ubuntu launcher
updated from 0.3.3 to 0.3.5 through the public feed, restarted and verified its
files with `/nix` hidden. That run used the full package because the isolated
installation had no cached base; delta packages are available but their
application was not retested for this release.


The checks for this release are in `docs/TESTING.md`. Everyone must update because
the room hello is now version 3. Packaging Windows requires `--runtime-directory`
pointing to the MinGW mcfgthread runtime; missing compiler DLLs now fail packaging.

Previous live deployment: Linux 0.3.3, Windows 0.3.2; same VRM game/protocol.

Linux 0.3.3 fixes the Nix-specific .NET runtime/apphost packs, libmpv's absolute
mujs dependency, and host graphics-library discovery. Its game input is
`dist/prim-avatar-portable-linux`, a copy of 0.3.2 with only the wrapper and libmpv
dependency reference repaired. The reusable game packaging fix is in
`tools/package-linux.py`; avatars/PCK/native source revisions are unchanged.
Pre-release drafts remain in `.local/launcher-drafts`, not served. The previous
Linux bootstrap/feed/page is backed up on the home server at
`/mnt/nvme/prim/.backup-linux-0.3.2-before-0.3.3`.

Validated on the laptop (Ubuntu 26.04.1) with `/nix` hidden using bubblewrap: CLI,
23 self-checks, file verification, GUI smoke, and 90-frame desktop game smoke with
Vulkan/llvmpipe, Steam Audio and libmpv initialization; exit 0. The same game smoke
passed on NixOS. The old 0.3.2 launcher fails the isolated startup test. This does
not validate the laptop's headset behavior or hardware video decoding.

The actual 0.3.1 → 0.3.2 VRM delta applied on the laptop with no full fallback and
restarted into 0.3.2. Linux: 38.11 MiB delta vs 373.71 MiB full. Windows package
sizes: 29.33 MiB delta vs 283.32 MiB full (~90% savings). A subsequent update through
the public feed also applied the 0.3.2 → 0.3.3 fix and restarted successfully.

Release 0.3.2 packages use `dist/prim-avatar-linux` and `dist/prim-avatar-windows`.
Avatar source commit: `0f6345c` on `codex/prim-mvp`. Both signed feeds retain
0.3.1 full packages and provide 0.3.2 full/delta packages. Uploaded bytes were
SHA256-verified before publication; feeds were replaced after packages. Previous
feeds/bootstraps are retained in `/mnt/nvme/prim/.backup-0.3.1-before-0.3.2`.
The user tested single-player headset use successfully; scaled-foot log spam
and preview mirroring fixes have automated regression coverage.

- Host: the home server; root: `/mnt/nvme/prim` (separate from the miscellaneous file site).
  Releases are still published there.
- Serving (since 2026-12-20): the home cluster's public edge terminates TLS for
  prim.hiina.space with its own certificate and serves the same directory read-only
  over NFS, with the same headers. The home server's own vhost and certificate are
  retired; `prim.hiina.space.conf` beside this document is the historical source
  of those headers. Serving config lives in the (private) homelab infrastructure repo.
- DNS already resolved to the home server's public address; no DNS change or Cloudflare
  reverse proxy was needed.
- Feed base: `https://prim.hiina.space/downloads`; channels `friends-linux` and
  `friends-windows`. Signed manifests use no-store; versioned nupkgs are immutable.
- Local production packages: `.local/launcher-production/{linux,windows}`.
- **Persistent release signing key:** selected locally through
  `PRIM_RELEASE_SIGNING_KEY` (private, outside the build cache). Keep and back up
  the existing key; do not generate a new one per release.
  It was not uploaded to the webserver. This is update-feed signing, not Authenticode.

## Next release

Build sequentially from the repository root inside `nix-shell launcher/shell.nix`,
using a fresh version number and the appropriate staged game folder. Set
`PRIM_RELEASE_SIGNING_KEY` to the existing private signing-key file first:

```sh
python3 tools/pack-launcher.py \
  --platform linux --version NEXT_VERSION \
  --game-dir PATH_TO_TESTED_LINUX_BUILD \
  --feed-url https://prim.hiina.space/downloads \
  --key "$PRIM_RELEASE_SIGNING_KEY" \
  --notes launcher/releases/NEXT_VERSION.md \
  --output .local/launcher-production --fhs
```

Repeat for Windows with its staged game directory. Retain the previous production
full nupkgs locally so vpk can create deltas. Never mix the localhost evaluation
output into this production directory or rebuild the same release version.

Upload new immutable nupkgs to a hidden staging directory on the home server, verify SHA256
against the local build, then rename them into `downloads/linux` or
`downloads/windows`. Replace bootstrap files from staging with same-filesystem
renames. Replace each signed manifest **last**, after every referenced package is
available. Serialize publication; retain old packages referenced by the feed.
Update `index.html` and public `SHA256SUMS` to match. Nothing needs a reload for a
content-only release.

**Prune old full packages at the next release.** As of 0.3.9 the signed feeds still
list every full nupkg back to 0.3.1 (about 4.1 GB on the server). An updating
launcher only needs the newest full package plus the delta chain, so when signing
the next feeds, drop the old *full* entries (keep the deltas, which friends on older
versions update through). Only after the new signed manifests are live, delete those
full nupkgs from `downloads/{linux,windows}`. Check first that the launcher tolerates a
feed without the old full entries (a 0.3.x client applying a delta, and a repair).
The `.backup-before-*` and `.staging-*` directories from 0.3.1–0.3.9 were deleted on
2026-12-20; the per-release backup of the previous bootstraps/feeds is still worth
making, and can be removed once the release is verified.

Configuration changes (headers, TLS) now go through the homelab infrastructure repo,
not the home server's nginx.

## Verified after deployment

- HTTPS certificate validation, HTTP redirect, page bytes, all four download links,
  byte-range responses, and manifest/package cache headers.
- Every uploaded file matched its local SHA256; the complete public Windows
  installer was also fetched and hashed independently.
- Linux production launcher authenticated the live feed, downloaded and applied a
  full repair over HTTPS, then restarted into 0.3.1.
- Hosted Nix expression evaluates to the same tested FHS runtime store path.
- Hidden staging and directory browsing are unavailable. The site has no login;
  robots/noindex headers discourage indexing but do not provide access control.

The older localhost launchers need a one-time download from this site. They cannot
discover the new origin themselves. Friend testing of native Windows installation
and both VR paths remains useful; this deployment adds no new claim about those.

Host driver SONAME discovery follows the [Khronos loader documentation](https://github.com/KhronosGroup/Vulkan-Loader/blob/main/docs/LoaderDriverInterface.md); the wrapper keeps bundled libraries first and adds host library directories for drivers.
