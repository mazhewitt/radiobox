# Spec-trace run 2 report: `content-resolution`, `episode-navigation`, `spotify-playback`, `weather-forecast`, `light-control` (319 scenarios)

Date: 2026-11-22
Run files: `.scratch/spec-traceability/runs/run2-content-and-skills/`
Plan: `02-workflow-plan.md`. Rules for verdicts: `01-out-trade-adjudication.md`.

## Result

| | content-resolution | episode-navigation | spotify-playback | weather-forecast | light-control | Total |
|---|---|---|---|---|---|---|
| Scenarios | 79 | 73 | 64 | 54 | 49 | 319 |
| Linked to a test, confirmed by the audit | 31 | 50 | 9 | 15 | 14 | 119 |
| Test gap | 36 | 23 | 44 | 31 | 34 | 168 |
| Out-trade | 4 | 0 | 10 | 3 | 1 | 18 |
| Cannot be checked from the repo | 7 | 0 | 1 | 4 | 0 | 12 |
| Covered by an open change | 1 | 0 | 0 | 1 | 0 | 2 |

What happened to the 18 out-trades:

| Outcome | Count |
|---|---|
| Spec was wrong; corrected (commit `fe4f0fcc`) | 16, one of them major |
| Minor defect, ticketed | 1 |
| Minor, could not decide; parked | 1 |

## 1. Major defects

None.

## 2. Questions for Maz

None.

## 3. The one major out-trade, corrected

`light-control/missing-app-key-file-with-hue-zones-configured`. The spec said
the orchestrator fails to start when Hue zones are configured and the app key
file is missing. The code logs a warning, skips the Hue zones, keeps the other
light backends and boots. Maz approved that on 2026-06-05 as a gate-blocker fix
(`openspec/changes/archive/2026-06-05-generalise-container-healthchecks/tasks.md`,
task 3.2; commit `f80eb700`; two regression tests). The change carried no spec
delta, so the fail-fast text survived. The main session checked the task and
`crates/radiobox-orchestrator/src/skills/control_lights/init.rs` before
correcting the scenario and its requirement prose.

## 4. Test gaps

168, in `TEST-GAPS.md`. Work orders, all `ready-for-agent`:
`.scratch/spec-trace-followups/12` to `16`.

The classifier was told to grade a gap major only when the unproven part is
itself what someone would hear. It graded 16 major (run 1: 88 of 236). The 7
major scenarios with no test at all:

| Scenario | What is unproven |
|---|---|
| `light-control/kitchen-on` | The spoken confirmation for "kitchen lights on" |
| `light-control/colour-command-confirmation` | The spoken confirmation for a colour command |
| `light-control/two-of-three-shelly-relays-succeed` | A partial relay failure still counts as success (only a test double of the loop is exercised) |
| `light-control/all-kitchen-relays-unreachable` | A relay timeout ends in the spoken failure |
| `weather-forecast/gemma-timeout-falls-back-to-the-template` | The 4-second prose timeout falls back to the template forecast |
| `weather-forecast/skill-speaks-via-dispatch-confirmation-and-returns-confirmation-none` | The forecast is spoken exactly once |
| `spotify-playback/episode-selection-is-identical-on-the-aggregator-path` | Asking for a specific episode works the same through the aggregator |

## 5. Counts and where the detail is

- **16 spec corrections**, commit `fe4f0fcc`; the message lists each with its
  evidence. `spotify-playback` has 9: the librespot container's flags under
  PipeWire, first-boot pairing by OAuth and not a phone tap, where
  `make spotify-auth` writes the token, a stub client that no longer exists,
  and the " on Spotify" suffix on the no-results phrase. `content-resolution`
  has 3, including a second copy of the live-radio Tier 3 fallback that the
  pilot's correction missed, and a short-circuit condition that could never be
  true as written. `weather-forecast` has 3. Requirement prose was aligned in
  the same commit.
- **1 minor defect**: a failed Tier 3 search is swallowed without a log line
  (`.scratch/spec-trace-followups/11-resolver-tier3-search-failure-not-logged.md`).
- **1 parked**: whether the Spotify token is refreshed at boot or lazily
  (`PARKED.md`).
- **12 cannot be checked from the repo**, all minor: spike evidence and design
  statements in `content-resolution`, and live-model behaviour.
- **2 covered by open changes**: `tier1-empty-feed-brand-fallback` and
  `weather-non-swiss-model-fallback`, each rewriting the scenario itself.

## Left for a later pass

Found by the prose-alignment agent, outside what it was allowed to touch:

- `content-resolution`, "Single canonical candidate scorer": "the stop-word
  list SHALL be defined exactly once" is contradicted by
  `crates/radiobox-orchestrator/src/skills/episode_topic.rs:28`, which carries
  its own copy. Either the clause or the code should change.
- `content-resolution`, a span-observability scenario (near line 390) still
  says "Tier 2 succeeds with a deterministic DASH URL"; live radio is HLS.
- `spotify-playback`, "Spotify Connect receiver" prose still mentions the UTM
  dev mirror; the dev VM is on Fusion.
- `design/DESIGN.md:221` still describes librespot with `--ipc=host` and
  `/dev/snd`. Design docs are outside this pass.

## Method notes

- The audit rejected 23 of 142 links (16%).
- Two classifier instructions were tightened before this run: one contradicted
  clause makes a scenario an out-trade, and test gaps are graded on the
  unproven part only.
- No agent failed. 61 agents, about 9 minutes, 5.1M tokens: about 16,100
  tokens per scenario.

## State

| | Scenarios |
|---|---|
| Done (pilot, runs 1 and 2) | 774 of 1,671 |
| Verified links in the ledger | 236 |
| Claimed links (pilot, unaudited) | 12 |
| Test gaps listed | 422 |

Next: the remaining user-facing capabilities (`podcasts`, `voice-timers`,
`spoken-response`, `whatsapp-control`, `speaker-zones`, `audio-duck-on-wake`,
`maths-and-conversions`, `waste-collection-schedule`, and the smaller ones).
