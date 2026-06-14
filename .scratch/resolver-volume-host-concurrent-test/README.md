# Resolver `POST /volume/host` has no concurrent regression test

Status: resolved (2026-06-14) — added concurrent-delta regression test to `resolver/tests/unit/volumeHost.test.ts` (option 1: exec mocked, two parallel `setHostVolume(10)`, asserts two independent `10%+` sset shell-outs); `vitest run` green (21 passed)
Filed: 2026-05-17
Source: critic review of `openspec/changes/playback-control-skip-volume` §11

## What

`openspec/changes/playback-control-skip-volume/specs/playback/spec.md` requires:

> #### Scenario: Two rapid louder commands step host master twice
>
> - **WHEN** two rapid "louder" voice commands fire within 100ms
> - **AND** the orchestrator dispatches both as `delta_percent: +10` to the resolver
> - **THEN** the resolver's host volume rises by ~20%

No automated test covers this. The orchestrator-side concurrency test
(`spotify_concurrent_volume_up_cascades_40_to_60`) was deleted in §11 when
the volume mutex was removed (correctly — there's no read-modify-write race
to guard against). The resolver-side equivalent was never written.

## Why it matters

The correctness argument is "amixer takes a relative delta `10%+`, so two
concurrent calls compose naturally." That's true today. A regression — e.g.
someone caching the current value and writing absolute, or adding a
read-modify-write — would silently turn two `+10` into a single `+10` with
no automated gate.

## Where the test should go

`resolver/tests/unit/volumeHost.test.ts` or a new
`resolver/tests/playback.volume.concurrent.test.ts` mirroring the existing
`playback.concurrent.test.ts` pattern. The test needs to either:

1. Mock the `amixer` shell-out and fire two `POST /volume/host` requests
   in parallel, then assert the mock saw two calls with `+10` arguments
   each (not deduplicated, not serialised into a single call).
2. Run against a real `amixer` in CI (only viable on Linux with ALSA loop
   devices configured).

Option 1 is the right fit — the resolver's unit tests already mock the
mpv IPC; the same shape applies to amixer.

## Out of scope for §11

The §11 surgery was orchestrator-side. Adding resolver-side concurrency
tests touches a different codebase and a different concern (resolver
implementation correctness, not orchestrator routing). Filing here so
it isn't lost.
