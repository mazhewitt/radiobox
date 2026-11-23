# Rewinding a live station that has no rewind variant reports success and does not rewind

Status: needs-triage (2026-11-23 — the defect is confirmed in code; whether any station in use can hit it is not known, see "Not yet known")
Priority: medium (major in kind: the box would say it rewound when it did not)
Reported: 2026-11-23
Reporter: claude (test-gap lanes run 1, unit A102; workflow run `wf_ac7b5470-5d5`)

## Symptom

On a live station whose master playlist has no `.norewind.` variant (or whose
`.rewind.` variant does not load), "go back ten minutes" kills the live stream,
starts it again at the live edge, and the box says it has gone back ten
minutes.

## Cause

- A rewind from the master always swaps to the shim
  (`resolver/src/seek.ts:173` → `swapMasterToShimAndSeekBody`).
- For such a station the shim serves the master playlist unchanged
  (`resolver/src/liveShim.ts:132`), so mpv never reports a finite duration.
- After its 5 s wait the swap reports the distance that was asked for and
  answers `{ ok: true, rewoundS: positionS, swapped: true }`
  (`resolver/src/liveShimReopen.ts:193-203`). It never answers
  `seek_out_of_buffer`, so the orchestrator's refusal ("can't rewind that far
  on live radio") never runs.

## What the spec says (correct; do not edit it)

`openspec/specs/live-radio/spec.md`, scenario
`live-radio/station-has-no-rewind-variant-live-still-plays-rewind-refuses-gracefully`:
live plays forward-only, the shim serves the master unchanged, and any rewind
attempt returns `seek_out_of_buffer` so the orchestrator refuses gracefully.

## Not yet known

Whether any station in the registry lacks the rewind variant, or whether the
`.rewind.` playlist ever fails to load in practice (the degraded, non-UK feed is
the case to check first). If none can, this is a latent fault and the priority
drops to low. Check from the VM, which has the UK exit.

## What to build

The rewind is refused before the live stream is disturbed: when the shim has
no rewind variant for the station, `/seek` answers `seek_out_of_buffer` and the
master mpv keeps playing. `seek_out_of_buffer` is an existing error kind, so no
contract change is expected; if the response shape does change, regenerate the
contract fixtures (`CLAUDE.md`, "Resolver ↔ orchestrator contract").

## Test surface

`resolver/tests/unit/playback-behaviour/` (the live-shim and seek tests): a
master playlist without `.norewind.`, a rewind request, assert
`seek_out_of_buffer` and that the master mpv was not killed. Failing test
first; mutation-test it. Then an orchestrator test that the refusal phrase is
spoken, using the contract fixture for the error body.

When done, tag the tests with the scenario id, record them with
`python3 scripts/spec_trace.py apply` and `promote --method mutation`, and
remove the scenario's line from `.scratch/spec-traceability/SET-ASIDE.tsv`.

## Comments
