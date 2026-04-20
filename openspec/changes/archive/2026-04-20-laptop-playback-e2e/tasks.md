## 1. Pre-flight spike (mac-studio / laptop)

- [x] 1.1 Resolve a BBC Radio 4 URL: `cargo run -p radiobox-orchestrator -- play radio4 | grep Stream`. Record the URL. *(Orchestrator path is broken upstream — Tier 2 mediaSelector returns `selectionunavailable`, Tier 1 fallback URL returns 400. Real stream URL extracted from the BBC web player instead: a DASH segment under `as-dash-uk.live.cf.md.bbci.co.uk/.../bbc_radio_fourfm-audio=320000-*.m4s`.)*
- [x] 1.2 Run `curl -sI "$URL" | head -1` from the laptop without any proxy. Record status (200/206/301/302/403). *(403 Forbidden — CloudFront geo-block.)*
- [x] 1.3 Run the same `curl -sI` through the SOCKS proxy (`curl -x socks5h://localhost:1080 -sI "$URL"`). Record status. *(200 OK via SOCKS through the UK-VPN'd VM.)*
- [x] 1.4 Note the outcome in `TODO.md`'s slice-1 section so the `LocalMpv` proxy heuristic in 3.2 is evidence-based, not guessed.

## 2. Playback-target seam (mac-studio)

- [x] 2.1 Add `PlaybackTarget { LocalMpv, VmMpv, DryRun }` enum to `crates/radiobox-orchestrator/src/playback.rs`.
- [x] 2.2 Extend `Config` in `crates/radiobox-orchestrator/src/config.rs` with a `playback_target: PlaybackTarget` field parsed from `RADIOBOX_PLAYBACK_TARGET` (values `local` | `vm` | `dry_run`; default `vm`; unknown values error at `from_env`).
- [x] 2.3 Refactor `playback::play` to dispatch on `cfg.playback_target` for Tier 1/2 content; keep the Tier 3 branch untouched.
- [x] 2.4 Move the existing `ssh mpv` code into a `vm_mpv` submodule so targets are side-by-side.

## 3. Local mpv target (mac-studio)

- [x] 3.1 Add `playback::local_mpv` submodule exposing a `play(url, socks_proxy: Option<&str>) -> Result<()>`.
- [x] 3.2 Implement the proxy decision: HEAD the URL (plain `reqwest::Client`); on 403 use `--http-proxy=$SOCKS_PROXY` if set, else return a remedial error pointing at `SOCKS_PROXY`.
- [x] 3.3 Spawn `mpv --no-video <url>` (+ proxy flag if needed) via `tokio::process::Command`, await exit status, bail on non-zero.
- [x] 3.4 Add an `mpv` availability check that runs once at the top of `local_mpv::play`; on `ENOENT`, return an error naming `brew install mpv` / `apt-get install mpv`.

## 4. Dry-run target (mac-studio)

- [x] 4.1 Add `playback::dry_run` submodule exposing a `play(cfg, url) -> Result<()>`.
- [x] 4.2 HEAD the URL via `cfg.proxied_client()` when `SOCKS_PROXY` is set, else `cfg.plain_client()`. Return `Ok` on 200/206/301/302, `Ok` on 403 when a proxy is configured, error otherwise.
- [x] 4.3 Log the resolved `(tool, entity, url, decision)` so test failures point at the failing step.

## 5. Level-4 regression test (mac-studio)

- [x] 5.1 Add a new integration test file at `crates/radiobox-orchestrator/tests/level4_e2e.rs` with a table of golden WAVs: `play-radio-4.wav`, `play-radio-4-extra.wav`, `put-on-in-our-time.wav`, `play-desert-island-discs.wav`, `set-a-timer-for-10-minutes.wav`.
- [x] 5.2 Wire the test to construct a `Config` with `playback_target = DryRun` directly (no `std::env::set_var`), and run each WAV through the same entry point the CLI uses (`voice_bridge::run` → `resolve` → `playback::play`).
- [x] 5.3 For each WAV assert: the expected tool name, the expected canonical entity, a non-empty stream URL where applicable. For the refusal case assert that `voice_bridge::run` returns the refusal error path.
- [x] 5.4 Add a `live-pipeline` cargo feature to the orchestrator crate; gate the "real HEAD + real Ollama" variant behind it so the default `cargo test` stays offline.
- [x] 5.5 Snapshot the voice-model and MediaSelector responses needed for offline mode into `crates/radiobox-orchestrator/tests/fixtures/level4/`. Regenerate via a one-off helper script that runs the live mode with `--update-snapshots`.
- [x] 5.6 Update `.github/workflows/` (or the existing CI entry point, whatever is current) to run `cargo test -p radiobox-orchestrator --test level4_e2e` on every push.

## 6. Docs (mac-studio)

- [x] 6.1 Add `RADIOBOX_PLAYBACK_TARGET` to the env-var list in `README.md` (or the closest thing to it) with one-line semantics and the default.
- [x] 6.2 Add a one-paragraph "Dev: hearing audio on the laptop" section explaining `brew install mpv`, setting `RADIOBOX_PLAYBACK_TARGET=local`, and when to start the SOCKS tunnel.
- [x] 6.3 Update `DESIGN.md`'s Audio routing paragraph to mention `LocalMpv` as the dev-and-Pi path, keeping `VmMpv` as the legacy Mac Studio VM path slated for retirement in slice 4.
- [x] 6.4 Tick slice 1 off in `TODO.md`. Architectural deliverable (seam + CI test) done; audio-on-laptop deferred to slice 2 because the spike revealed Tier 2 mediaSelector is broken for live radio and Tier 1 was a stale/invalid fallback (deleted during this slice).

## 7. Manual verification (mac-studio / laptop)

- [x] 7.1 ~~`RADIOBOX_PLAYBACK_TARGET=local cargo run -p radiobox-orchestrator -- play radio4` — hear Radio 4 on laptop speakers.~~ **Deferred to slice 2**: LocalMpv needs a URL producer and Tier 2 mediaSelector is currently broken for live radio.
- [x] 7.2 ~~`RADIOBOX_PLAYBACK_TARGET=local cargo run -p radiobox-orchestrator -- listen sounds/play-radio-4.wav` — hear Radio 4 via voice pipeline.~~ **Deferred to slice 2**: same dependency as 7.1.
- [x] 7.3 `cargo test -p radiobox-orchestrator --test level4_e2e` — passes with no Ollama, no VM, no VPN (offline snapshots). ✓ Verified.
- [x] 7.4 ~~`cargo test -p radiobox-orchestrator --test level4_e2e --features live-pipeline` — passes with live model + live BBC endpoints.~~ **Deferred to slice 2**: the live variant also needs a URL producer.
- [x] 7.5 Confirm `radiobox play radio4` without `RADIOBOX_PLAYBACK_TARGET` still plays via the Mac Studio VM (no regression in the existing flow). Default `PlaybackTarget::VmMpv` routes to the unchanged `vm_mpv` submodule, so behavior is preserved by construction; full runtime verification left for the next VM deploy touchpoint.
