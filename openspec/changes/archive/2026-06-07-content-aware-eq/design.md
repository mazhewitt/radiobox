## Context

The A10 plays our audio over its 3.5mm analog line-in (the `direct-48k` XVF DAC
feed), but its EQ is controlled out-of-band over the LinkPlay HTTP API
(`/httpapi.asp?command=...`). `EQLoad:<preset>` reports `source_name: auxIn`,
confirming the preset shapes the line-in we feed it — which is what makes this worth
doing. The orchestrator runs on the Pi, co-located with the speaker on the LAN.

## Decisions

- **Hook point:** a single best-effort call after the two play-recording sites
  (`skills/bbc.rs` + `on_demand.rs` for BBC, `skills/spotify.rs` for Spotify), where
  the content identity is already known (station id + live/on-demand kind; Spotify
  `ContextKind`). No new play path is introduced.
- **Self-contained config:** `EqConfig::from_env()` reads the env directly rather
  than threading four fields through the ~30-site `Config` struct literal surface.
  Held on `ServerState` alongside `last_eq_profile` for dedupe.
- **Fire-and-forget:** the LinkPlay call runs on a spawned task so a slow/offline
  speaker cannot add latency to the turn. The cached profile only advances on a
  successful send, so a transient outage is retried on the next play.
- **Transport:** the device runs `securemode=1` and serves the API consistently on
  HTTPS :443 (self-signed cert) while its HTTP :80 is only intermittently up, so the
  client tries HTTPS first then HTTP, on a dedicated TLS-permissive client (never the
  shared orchestrator client). Preset names are percent-encoded (they contain spaces
  and `&`, e.g. `Spoken Word`, `R&B`).

## Affected code

- New: `crates/radiobox-orchestrator/src/eq.rs` (`EqProfile`, `EqConfig`,
  `classify_bbc`, `classify_spotify`, `needs_apply`, `apply_eq`).
- `crates/radiobox-orchestrator/src/server.rs`: `eq_config`, `last_eq_profile`,
  `ServerState::apply_content_eq`.
- Hooks in `skills/bbc.rs`, `on_demand.rs`, `skills/spotify.rs`.
- New dependency: `percent-encoding`.
- Deploy: `roles/env_rendering/templates/orchestrator.env.j2`,
  `inventory/group_vars/pi.yml`.

## Out of scope

- Provider-named **resume** re-plays (`playback_ops/resume.rs`) go through a
  different path and do not re-apply EQ. Acceptable for now; a follow-up could add
  the same hook there.
