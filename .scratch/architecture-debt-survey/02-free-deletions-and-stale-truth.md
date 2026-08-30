# Free deletions: dead modules, stale spike, and a "source of truth" that isn't

Status: needs-triage
Reported: 2026-08-30
Reporter: architecture-debt survey (Claude, improve-codebase-architecture skill)
Severity: high signal-to-effort — every item here passes the deletion test (removing it removes complexity without it reappearing anywhere)

## 1. `deploy/satellite/quadlets/` — stale copies still claim to be canonical

Verified live: the directory still holds 6 `.container` files, every one opening
with `# Source of truth: deploy/satellite/quadlets/<name>.container`, and
`deploy/satellite/README.md:84` repeats the claim — directly contradicted by
`design/DESIGN.md:289` (canonical units are
`deploy/ansible/roles/quadlet_install/templates/*.j2` since Slice 5). Nothing in
Ansible or the Makefile reads this directory. Drift is substantial:
`radiobox-wakeword.container` is missing the whole PipeWire cutover, the
wake-clips spool mount, and the self-healing watchdog block, and still uses dead
`__WAKEWORD_IMAGE_TAG__` sed placeholders. This is the exact landmine already
recorded in memory/CLAUDE.md — an agent or human editing the "source of truth"
ships nothing.

**Direction:** delete the directory; fix `deploy/satellite/README.md:84`.

## 2. `crates/radiobox-orchestrator/src/voice_bridge.rs` — 205 lines fully dead

Verified: only reference in the repo is `pub mod voice_bridge;` in
`lib.rs:28`. `main.rs` uses `client::OrchestratorClient` instead. 12 of its 20
`ResolvedPlayable` arms are `bail!(…)` — a third dispatch demux that must be
edited every time a command variant is added, purely to add another `bail!`.

**Direction:** delete module + the `lib.rs` line.

## 3. `crates/radiobox-voice/spike/router_race` — archived spike still in the workspace

Verified: `Cargo.toml:12` still lists it as a workspace member (976-line
`main.rs`), while the owning change is archived
(`openspec/changes/archive/2026-05-09-utility-domains-spike`). The workspace
comment itself says it should be removed at archive time. Compiles on every
`cargo build --workspace`.

**Direction:** remove member + directory.

## 4. Smaller confirmed dead/stale items

- `SkillManifest::claims_via_regex` (`radiobox-voice/src/skill.rs:243-252`) —
  write-only field; doc comment admits nothing branches on it. Read only by a
  test assertion.
- `resolve/legacy.rs` (orchestrator, 119 lines, no tests) — wraps the old
  `/resolve` endpoint; run the deletion test.
- Resolver unused exports: `src/span.ts` `currentOrigin`, `src/vpn.ts`
  `clearVpnCache`, `src/tiers/tier2MediaSelector.ts` `liveShimUrl` (see also
  survey issue 08 §live-shim URLs).
- `resolver/src/browser.ts:111-112` — duplicated `console.error` in
  `markBrowserCrashed`: every crash logs twice, polluting Loki queries.
- `resolver/src/index.ts:311` — leftover "8.6 deploy canary: no-op source
  change" comment.
- `deploy/ansible/migrate_legacy_env.py` (13-line sys.path shim over
  `deploy/_lib/migrate_legacy_env.py`) — nothing in Makefile/playbooks
  references it.
- `skills/spotify/search.rs:33-88` — 10 `#[allow(dead_code)]` fields on
  deserialisation structs; response model wider than anything consumed.
- Duplicate test file names: `resolver/tests/unit/tier2MediaSelector.test.ts`
  vs `tests/tiers/tier2MediaSelector.test.ts`, overlapping cases, both run by
  `npm run test:offline`.
