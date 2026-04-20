## Context

The orchestrator's playback surface lives in [`crates/radiobox-orchestrator/src/playback.rs`](../../../crates/radiobox-orchestrator/src/playback.rs) as a single hardcoded path: for Tier 1/2 it shells out to `ssh $VM_SSH mpv --no-video $url`; for Tier 3 it relies on the vm-service having already started in-browser playback. Every other module (`resolve`, `tier1_rss`, `tier2_api`, `tier3_browser`, `voice_bridge`) is target-agnostic and completes just fine on the dev laptop — it's only the final hop that depends on the VM.

There is already an audio-in corpus under [`sounds/`](../../../sounds/) with a manifest at [`sounds/manifest.toml`](../../../sounds/manifest.toml) that drives the voice eval in [`crates/radiobox-voice/src/eval.rs`](../../../crates/radiobox-voice/src/eval.rs). That eval covers the utterance → `ResolvedCommand` half of the pipeline. Nothing currently covers the `ResolvedCommand` → stream URL → playback half without human listening.

`TODO.md` slice 1 (`laptop-playback-e2e`) frames this as the foundation every subsequent slice builds on: a pluggable playback target, laptop-local audio for the developer, and a dry-run target that CI exercises. `DESIGN.md`'s end state is Pi-as-single-box with direct local audio, so the shape introduced here (`LocalMpv`) is the one the Pi will inherit in slice 7.

## Goals / Non-Goals

**Goals:**
- Playback target is selectable at runtime via a single env var, defaulting to current behaviour so nothing in the Mac Studio VM flow breaks.
- The developer can hear BBC Radio 4 (and other Tier 1/2 content) on laptop speakers from `radiobox play …` and `radiobox listen …`.
- CI can prove WAV → intent → resolved stream URL → "would play" without audio hardware, across ~5 golden samples that cover the tier-relevant intents (Tier 2 live radio, Tier 1 podcast, Tier 2 on-demand, a refusal, a negative lookup).
- The test fails loudly if voice understanding regresses *or* if the resolved URL becomes unreachable (e.g. BBC changes the MediaSelector response shape).
- The `LocalMpv` path cleanly inherits into the slice-7 Pi image — no macOS-specific code, no special config for the Pi beyond `RADIOBOX_PLAYBACK_TARGET=local` in the systemd unit.

**Non-Goals:**
- Removing the `VmMpv` path — that is slice 4's job. This slice keeps both paths alive behind the target enum.
- Fixing the VM Chromium codec bug or altering anything on the Tier 3 browser side (slices 2–3).
- Wake word, mic capture, daily-driver loop — slice 5.
- Voice output / Piper TTS — deferred in `TODO.md`.
- Playback control verbs (pause / resume / volume) at the new target seam — today's pipeline only needs `play`; control verbs stay where they are (vm-service `/playback/*`) and get revisited when a voice command actually exercises them on the laptop.

## Decisions

### Decision 1: Target enum and env var

Introduce `PlaybackTarget` in `playback.rs`:

```
pub enum PlaybackTarget {
    LocalMpv,   // spawn `mpv` on the host
    VmMpv,      // current behaviour: ssh <vm> mpv
    DryRun,     // log + HEAD-check the URL; never play
}
```

`Config::from_env` parses `RADIOBOX_PLAYBACK_TARGET` with values `local` | `vm` | `dry_run`. Default is `vm` so the Mac Studio VM flow is unchanged. The CLI `.env` on the laptop will set `local`; tests set `dry_run` explicitly rather than relying on env.

**Alternative considered — implicit target based on config presence** (e.g. "if `VM_SSH` is set, use VM; else local"). Rejected: it conflates "can I?" with "should I?". The developer frequently has `VM_SSH` set for other reasons (SOCKS, diagnostics) and still wants audio on the laptop.

### Decision 2: Local mpv invocation and proxy handling

`LocalMpv` spawns `mpv --no-video <url>` via `tokio::process::Command`. If `SOCKS_PROXY` is set in the environment *and* the pre-flight HEAD check shows the URL needs UK geo (non-200), pass `--http-proxy=$SOCKS_PROXY`. Otherwise hit the URL directly — BBC live HLS has historically been open to any IP at the CDN edge, and avoiding the proxy on the happy path is faster and simpler.

**Implementation note:** do the HEAD check once, at `play` time, and cache the decision per-URL within a single invocation. We are not building a long-running daemon in this slice; each `radiobox play …` is a fresh process.

**Alternative considered — always route through SOCKS when available.** Rejected as premature pessimisation; the pre-flight spike in `TODO.md` determines empirically which URLs need proxying, and baking "always proxy" in would slow every playback.

**Alternative considered — build proxy-routing into the Rust process itself** (i.e. fetch the stream bytes in Rust, stream to mpv's stdin). Rejected as out-of-scope over-engineering — mpv already knows how to talk SOCKS when told.

### Decision 3: DryRun target asserts URL reachability, not audio

`DryRun` does a `HEAD` on the resolved URL (through `cfg.proxied_client()` if `SOCKS_PROXY` is set, else plain) and returns `Ok(())` for 200/206/301/302, `Ok(())` for 403 *only* when a proxy is configured (403 without proxy is expected for UK-geo content from outside the UK and is the signal that `LocalMpv` should use the proxy), and an error otherwise. It also logs the resolved `(tool, entity, stream_url)` triple so a failure in the test points at which step broke.

**Alternative considered — have DryRun verify the first few bytes are valid HLS**. Rejected: the existing voice eval covers "did we find the right thing?" and a HEAD covers "is it reachable?"; fetching bytes adds CI flakiness (CDN warmup, rate limits) without commensurate signal.

### Decision 4: Regression test lives in `crates/radiobox-orchestrator/tests/`

New integration test at `crates/radiobox-orchestrator/tests/level4_e2e.rs`. Named `level4` to sit above the voice eval (which is level 3 — utterance → intent) and below a hypothetical level 5 that would involve real audio. Fixture set is a curated subset of `sounds/*.wav`:

| WAV | Tier | Expected resolution |
|-----|------|---------------------|
| `play-radio-4.wav` | 2 | live radio — `bbc_radio_fourfm` + HLS URL |
| `play-radio-4-extra.wav` | 2 | live radio (digital-only station) |
| `put-on-in-our-time.wav` | 1 | podcast — In Our Time RSS |
| `play-desert-island-discs.wav` | 2 | on-demand programme (will resolve to latest episode once slice 2 lands; for now asserts intent only) |
| `set-a-timer-for-10-minutes.wav` | — | refusal — no tool call, explicit error path |

The test sets `RADIOBOX_PLAYBACK_TARGET=dry_run` via per-test config override (not env mutation — `std::env::set_var` is flaky under test parallelism); invokes the same `voice_bridge::run` entry point the CLI uses; asserts on the `(tool, entity)` pair and, where a stream URL is expected, on HEAD reachability.

**Alternative considered — extending the existing voice eval** (`radiobox-voice/src/eval.rs`) to also hit playback. Rejected: the voice eval has a narrow, well-understood contract (utterance → tool call) and crossing the orchestrator boundary into `resolve` + `playback` would couple the `radiobox-voice` crate to the orchestrator. Keeping the level-4 test in the orchestrator crate preserves the dependency direction.

### Decision 5: Test runs offline by default; hits the network behind a feature flag

Default `cargo test` uses a recorded-fixtures mode: voice model responses and MediaSelector responses are stubbed from on-disk snapshots so the test passes on CI without Ollama, without the VM, and without the VPN. A `--features live-pipeline` flag re-runs the same test against the real model + real BBC endpoints — this is what the developer runs locally before pushing.

**Why this shape:** keeps CI fast and hermetic, and preserves a high-signal "does the real world still work?" manual gate. Both modes share the same assertions, so drift between them is a test failure.

**Alternative considered — live only**. Rejected: requires Ollama warm on CI, requires UK IP on CI, and ties test runtime to BBC CDN latency.

**Alternative considered — stubbed only**. Rejected: stubs rot; without a live mode we'd discover BBC shape changes only when a user hits them.

## Risks / Trade-offs

- **Risk:** mpv not installed on the laptop → `LocalMpv` spawn fails with a cryptic `ENOENT`.
  → **Mitigation:** `Config::from_env` does a `which mpv` check when target is `LocalMpv` and errors out with a one-line fix suggestion (`brew install mpv`). Pi satellite's setup script handles this via apt.

- **Risk:** Laptop is on home Wi-Fi, Tier 2 resolution needs SOCKS, and `SOCKS_PROXY` is unset → Tier 2 falls back to Tier 3 (existing behaviour), which in this slice still means VM browser → user hears nothing locally.
  → **Mitigation:** slice 2 fixes this by making Tier 3 on-demand a URL-extraction path instead of a browser-audio path. For slice 1, the pre-flight spike tells the developer whether they need the SOCKS tunnel; the CLI error on "tier 2 fail → tier 3 unavailable locally" names this explicitly.

- **Risk:** Stub snapshots drift from real BBC responses → CI passes, production breaks.
  → **Mitigation:** `--features live-pipeline` run documented as a pre-push check in the PR for this change. Consider a weekly cron in a later slice once the VPN path on CI infra is worth solving.

- **Trade-off:** Two playback paths (`LocalMpv` + `VmMpv`) live side by side until slice 4. Mild duplication in `playback.rs` — acceptable because both paths are small (~20 lines each) and slice 4 deletes `VmMpv` entirely.

- **Trade-off:** `DryRun` coverage of the refusal case relies on the voice model actually refusing `set-a-timer-for-10-minutes.wav`. If the model drifts and starts issuing a tool call, the test surfaces that as a failure — arguably a feature, since it catches voice-model regressions in the same harness.

## Migration Plan

No migration: one developer, no deployed consumers, no users. The change is additive and fully backwards-compatible for the current Mac Studio VM flow (default `RADIOBOX_PLAYBACK_TARGET=vm` preserves today's behaviour).

Rollback is a single `git revert` on the branch.
