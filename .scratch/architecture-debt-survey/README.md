# Architecture-debt survey — close-out queue

Staging order for `/scratch-loop architecture-debt-survey` and the `scratch-loop`
Workflow. Source of truth: `SURVEY.md` § "Close-out plan — decided 2026-09-28 (Maz)".

**Each UNIT below is its own queue item** (several units share one file: emit one
item per unit, title = the unit id, readmeOrder = the number below). One unit per
iteration, strictly in this order — later units in the same file build on the
earlier ones. If an earlier unit in the same file was escalated, the later units of
that file are NOT loop-able this run (skipReason: predecessor escalated).

## Loop-able now

Items 1–12 are done and their files moved to `.scratch/archive/architecture-debt-survey/` (2026-09-30: all gates passed, deployed to the Pi, `make verify-pi` green).

1. ~~09b-A — `09b-wake-knob-code-defaults.md` — wake knob code defaults → 0.72 / VAD 0.5 + drift pin~~ — landed 2026-09-28
2. ~~04-A — `04-parallel-command-enums-and-skill-registration.md` — parity test, hand-kept vs registry-derived prompt/tools~~ — landed 2026-09-28
3. ~~04-B — same file — delete `Command`; `resolve` = entity resolution on 3 variants~~ — landed 2026-09-28 (deploy-vm + test-all, update-pi outstanding)
4. ~~06-A — `06-serverstate-god-struct-and-config-scatter.md` — delete `ServerState.waste_schedule`~~ — landed 2026-09-28
5. ~~06-B — same file — `PlaybackMemory` over the four playback locks~~ — landed 2026-09-28
6. ~~06-C — same file — orchestrator env reads → `Config`~~ — landed 2026-09-28
7. ~~10-A — `10-airplay-sidecar-seams.md` — `eiscp.py` + `fifo_reader.py` + py-modules guard~~ — landed 2026-09-28
8. ~~10-B — same file — pure `session_health.py` staleness core~~ — landed 2026-09-28
9. ~~11-A — `11-deploy-duplication.md` — classify every verification check by kind~~ — landed 2026-09-28
10. ~~11-B — same file — one unit/URL list → rendered `verify-manifest.env`~~
11. ~~11-C — same file — delete duplicate checks; test-all VM gate → verify-vm-full; gate the six side-effect probes behind RADIOBOX_VERIFY_INVASIVE (⚑1b)~~
12. ~~11-D — same file — remove the Lima provider path (⚑9)~~
    - 11-B/C/D: done 2026-09-30 — on the Pi, `make verify-pi` EXIT=0 read-only

11-B/11-C were escalated 2026-09-28 for want of the ⚑ decisions; all recorded 2026-09-29 (Maz), so they are loop-able again.

13. ~~07 step 1~~ LANDED 2026-09-30 (b924b118, dec6d2e6, 3bdb3426, 551f347a; zone area 106954ef via `tests/support/playerWiring.ts`) — `07-resolver-playback-distributed-god-object.md` — test harness: `resolver/tests/support/fakeMpv.ts` + public-surface characterisation tests under `resolver/tests/unit/playback-behaviour/`, `initMpvIpcSocketPath`; no `__*ForTests` in the new tests, ratchet pins not raised (ADR 0001 accepted 2026-09-29)

## Not for the loop

- ~~07 unit 0.5 (placements scout + ADR draft)~~ — done 2026-09-29; ADR 0001 accepted.
- 07 step 2 — OpenSpec change `resolver-playback-pause-and-respawn-fixes`: code LANDED 2026-09-30 (rows A–I, c12e9094..0cb6a827; test-all green after the live-leg rerun; `speaker-zones` spec drift split out and archived 2026-09-30); ON THE PI 2026-09-30; soak clean and ARCHIVED 2026-11-15.
- 07 refactor units A–D (Spawn → Playout → Player → `playoutStep`) — unit A waits for `live-rewind-lands-on-target` and `live-resume-where-paused` to be archived (Maz's live checks first), then a short refinement.
