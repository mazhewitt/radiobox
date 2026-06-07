## 1. Classification + EQ module (mac-studio)

- [x] 1.1 Add `EqProfile { Music, Voice }` and `classify_bbc` / `classify_spotify`
- [x] 1.2 Add `EqConfig` with `from_env()`, `active()`, `preset_for()` (off by default)
- [x] 1.3 Add `apply_eq` — `EQOn` then `EQLoad:<preset>`, HTTPS-first + HTTP fallback,
      self-signed cert accepted, best-effort (logs on failure, returns bool)
- [x] 1.4 Add `needs_apply` dedupe helper
- [x] 1.5 Unit tests: classification tables, percent-encoding, dedupe, active-gating,
      EQOn→EQLoad ordering (wiremock), unreachable host → false (no panic)

## 2. Wire into play paths (mac-studio)

- [x] 2.1 `ServerState`: add `eq_config` + `last_eq_profile`; add `apply_content_eq`
      (dedupe + spawned best-effort send)
- [x] 2.2 Hook BBC live/on-demand play (`skills/bbc.rs`), resolving station alias first
- [x] 2.3 Hook ranked on-demand (`on_demand.rs`) — always speech
- [x] 2.4 Hook Spotify play (`skills/spotify.rs`) — podcast → speech, else music

## 3. Configuration + deployment

- [x] 3.1 Render `RADIOBOX_A10_EQ_*` in `orchestrator.env.j2` (disabled by default)
- [x] 3.2 Enable on the Pi in `group_vars/pi.yml` (`audio-pro.aduki.co.uk`)

## 4. Validation

- [x] 4.1 `make test-local` green; `cargo clippy` clean on `eq.rs`
- [x] 4.2 Deploy to Pi; verify env live in container and container reaches speaker
- [x] 4.3 Live-verify on real plays: `A10 EQ applied scheme="https"` for Spoken Word
      (Radio 4) and Dance (Radio 1), confirmed in the AudioPro app
