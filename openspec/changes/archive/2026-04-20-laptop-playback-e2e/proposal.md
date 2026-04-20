## Why

Today the orchestrator hardcodes playback to `ssh <vm> mpv <url>`, so the developer laptop cannot play anything locally and every change that touches the voice → intent → resolve → playback pipeline has to be verified by ear on the Mac Studio VM. Two things hurt right now: (1) there is no audio feedback loop on the laptop, which blocks iteration on slices 2–5 of the journey in `TODO.md`; and (2) there is no CI-grade regression test covering the pipeline end-to-end, so regressions in voice understanding or stream resolution are caught only when a human listens. This change introduces a selectable playback target — local mpv on the dev laptop for hearing results, and a dry-run target for tests — and a golden-WAV regression test that gates CI. This is Phase 3 work (voice pipeline) graduating to a laptop-first daily-driver posture, per `TODO.md`'s slice 1.

## What Changes

- Introduce a selectable playback target in the orchestrator: `LocalMpv`, `VmMpv`, `DryRun`. Default remains `VmMpv` so existing flows are unaffected; developers opt in via `RADIOBOX_PLAYBACK_TARGET=local`.
- Add laptop-local mpv invocation: spawn `mpv --no-video <url>` on the host. Document a 30-second pre-flight spike (HEAD the resolved URL) that determines whether `--http-proxy=<socks>` is required; if required, reuse the existing `SOCKS_PROXY` env var.
- Add a CI regression test (`cargo test -p radiobox-orchestrator --test level4_e2e`) that takes ~5 golden WAVs from `sounds/` and asserts, with the `DryRun` target, that each produces the expected `ResolvedCommand` and a reachable stream URL (HEAD 200/403). No audio hardware required.
- Keep `VmMpv` working — slice 4 of `TODO.md` retires it, not this slice.
- Small documentation touch in `DESIGN.md` / deploy docs naming the new env var and the playback-target seam.

## Capabilities

### New Capabilities
- `playback`: orchestrator-side capability for delivering a resolved stream to a configurable target (local mpv, VM mpv, or dry-run), including the env-var contract and the proxy-or-direct decision for UK-geo content.

### Modified Capabilities
- `live-radio`: the "Tier 2 happy path" and "Tier 3 fallback" scenarios currently assert "starts playback of the stream in the VM". These become target-agnostic, with the playback capability owning target selection.
- `content-resolution`: no requirement changes, but the CI test introduced here is the regression harness for tier ordering going forward — proposal calls this out in Impact rather than as a spec delta.

## Impact

- **Code**: [`crates/radiobox-orchestrator/src/playback.rs`](../../../crates/radiobox-orchestrator/src/playback.rs) refactored to dispatch on a `PlaybackTarget` enum; new submodule `playback::local_mpv` for the laptop path; [`crates/radiobox-orchestrator/src/config.rs`](../../../crates/radiobox-orchestrator/src/config.rs) gains a `playback_target` field parsed from `RADIOBOX_PLAYBACK_TARGET`.
- **Tests**: new `crates/radiobox-orchestrator/tests/level4_e2e.rs` driving WAV → intent → resolved → dry-run playback + HEAD check against ~5 golden samples from `sounds/`. Existing tests updated if they assume `VmMpv` directly; none is expected to be removed.
- **Fixtures**: reuses existing `sounds/*.wav` corpus — one WAV per tier-relevant intent (live radio Tier 2, podcast Tier 1, on-demand Tier 2, a refusal, a search query).
- **Deploy / docs**: add `RADIOBOX_PLAYBACK_TARGET` to env var documentation; note the pre-flight spike command in `TODO.md`'s slice 1 section (already there) and in any README that currently implies VM is the only playback site.
- **Dependencies**: requires `mpv` installed on the laptop (Homebrew: `brew install mpv`). Document in dev setup.
- **Out of scope**: removing the VM audio path (slice 4), wake-word / mic capture on the laptop (slice 5), any Tier 3 browser behaviour (slices 2–3).
- **Consumers**: no production consumers; single developer flow. Dry-run target becomes the CI seam that every subsequent slice tests against.
