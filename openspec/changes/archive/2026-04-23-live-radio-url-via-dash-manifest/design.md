## Context

Phase 2 is the point in the roadmap where the daily-driver radio path has to be stable before the VM reshaping work starts. Today the orchestrator resolves live radio in `crates/radiobox-orchestrator/src/resolve.rs` by mapping a human station name to a canonical BBC station ID via `radiobox-common::stations`, then calling `crates/radiobox-orchestrator/src/tier2_api.rs::resolve_live_radio`, which already builds a deterministic HLS manifest URL (`https://a.files.bbci.co.uk/media/live/manifesto/audio/simulcast/hls/uk/sbr_high/ak/{station_id}.m3u8`). MediaSelector is not involved on the live path; it is only used for on-demand programmes via `resolve_media_url`.

Two things about that current path need to change. First, the deterministic HLS URL it produces is not the manifest the BBC web player uses for live radio — the web player uses a DASH manifest URL — and the DASH pattern is what validates end-to-end through the SOCKS+UK path. Second, `resolve_live_radio` in `resolve.rs` calls `check_vm_health` before attempting Tier 2 on every request, which adds an avoidable vm-service RTT to the Tier 2 success path even though health is only needed if Tier 3 has to run.

The affected code stays inside the Rust orchestrator and its tests; `vm-service`, `radiobox-voice`, and the browser runtime are not part of this change. No new external dependencies are required.

## Goals / Non-Goals

**Goals:**
- Restore a reliable `radiobox play radio4` path using the BBC DASH live-radio URL pattern instead of MediaSelector.
- Keep `radiobox-common::stations` as the single source of truth for station aliases and canonical BBC IDs.
- Preserve existing on-demand and podcast behavior, including the current Tier 3 browser fallback for live radio when the direct path is unavailable.
- Update tests so they describe the new live-radio contract rather than the broken MediaSelector path.

**Non-Goals:**
- No changes to `vm-service` browser automation, VPN setup, or deployment layout.
- No new content tiers, config flags, or station mappings.
- No changes to the voice pipeline or MCP surface.
- No attempt to solve broader BBC URL discovery; this change only fixes the known live-radio path.

## Decisions

### Switch the live-radio URL builder from HLS to DASH

`tier2_api::resolve_live_radio` should keep its shape as a deterministic URL builder for live stations, but swap the HLS manifest pattern it currently emits for the DASH manifest pattern the BBC web player uses for the same canonical station IDs.
This stays cheap (no extra network call), keeps the station ID as the only input, and aligns the daily-driver path with the URL shape that has actually been validated end-to-end through the SOCKS+UK setup.

Alternatives considered: emit both HLS and DASH and let the player pick, or move live-radio URL discovery into the browser service. Both were rejected — the first adds a variant to the `ResolvedContent` shape for no current benefit, and the second reintroduces a dependency on vm-service readiness for a path that otherwise needs none.

### Keep station identity in `radiobox-common`

The orchestrator should continue to rely on `radiobox-common::stations::resolve_station` and `all_stations()` for live-radio aliases and help text.
That avoids duplicating the station mapping in the orchestrator or encoding station IDs in multiple places.

Alternatives considered: embed a live-radio mapping in `tier2_api.rs` or add a new config file. Those options would increase drift risk without adding any capability.

### Move the vm-service health probe behind the Tier 3 fallback

The existing Tier 3 browser path in `resolve.rs` should remain available as a safety valve, but the `check_vm_health` RTT that runs before Tier 2 today should move into the Tier 3 branch.
Tier 2 success already does not require vm-service health — `resolve.rs` returns from the Tier 2 arm regardless of the probed `(vpn, browser)` state — so probing health on every live-radio call is wasted latency on the happy path. Health only needs to be known when Tier 3 is actually about to run.

Alternatives considered: keep the upfront probe for logging visibility, or run it concurrently with Tier 2 so it's warm if Tier 3 is needed. The first keeps a per-call RTT for a low-value log line; the second adds concurrency cost for a fallback that should be rare once DASH is proven — a lazy probe in the fallback branch is simpler.

### Preserve the current resolved-content shape

The live-radio result should still be reported as BBC-originated content (`Tier::BbcApi` in the current model) so the rest of the playback and logging stack does not need to learn a new tier.
Only the URL construction changes; the consumer-facing content type and playback contract stay the same.

Alternatives considered: introduce a new tier for DASH or change the live-radio output shape. Neither is needed for this fix and both would widen the change set.

### Test the new contract at two levels

Unit coverage should assert that the live-radio helper returns a DASH-style URL that includes the canonical station ID.
The higher-level regression should verify `radiobox play radio4` produces a URL that can be HEADed successfully through the SOCKS+UK path used for playback validation.

Alternatives considered: keep the existing MediaSelector browser test as the live-radio contract, or only test the helper in isolation. The first would preserve the broken behavior; the second would miss the end-to-end regression that matters for the daily driver.

## Risks / Trade-offs

- The BBC DASH URL pattern could change upstream -> keep the URL-construction logic isolated in one helper and cover it with a live HEAD smoke test.
- Some stations may not fit a single deterministic live URL pattern -> retain the Tier 3 browser fallback so unsupported cases still have a path.
- Switching live radio from HLS to DASH changes the media container reaching mpv; existing playback-target behavior may need verification -> validate with `RADIOBOX_PLAYBACK_TARGET=local` on the dev host and through the VM target before merging.
- The deterministic path may surface playback problems later in the pipeline instead of at resolution time -> validate with the existing playback target and SOCKS HEAD check before merging.
- Moving the health probe into the fallback branch removes an upfront log line that today reports vm-service state on every request -> rely on the existing Tier 3 error path and on vm-service-side logging; do not reintroduce the probe just for observability.

## Migration Plan

1. Update the live-radio helper in `crates/radiobox-orchestrator/src/tier2_api.rs` to build the DASH manifest URL from the canonical station ID, replacing the current HLS pattern (`…/hls/uk/sbr_high/ak/{station_id}.m3u8`).
2. Move the `check_vm_health` call in `crates/radiobox-orchestrator/src/resolve.rs` from before Tier 2 into the Tier 3 fallback branch.
3. Update the live-radio unit tests in `crates/radiobox-orchestrator/tests/level2_tier2_live.rs` (currently asserting the HLS `.m3u8` shape) and the end-to-end regression harness that exercises `radiobox play radio4`.
4. Validate with the host-local playback target and the SOCKS+UK HEAD check used in the daily-driver workflow.
5. Roll back by reverting the orchestrator change if the DASH path proves unstable; no data migration or deployment reshaping is involved.

## Open Questions

- **Blocking — resolved by Task 1.3 in `tasks.md`.** Tier 2 should emit the direct BBC MPD pattern:
  `https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/dash/uk/pc_hd_abr_v2/aks/{station_id}.mpd`
  where `{station_id}` is the canonical BBC station ID from `radiobox-common::stations` (for example `bbc_radio_fourfm` or `bbc_radio_two`).
  - _Validation evidence:_ direct `HEAD` returns `200` for both `bbc_radio_fourfm` and `bbc_radio_two`; the authenticated BBC Sounds player then resolves that MPD to geo-gated secondary DASH URLs such as `https://as-dash-uk-live.akamaized.net/pool_55057080/live/uk/bbc_radio_fourfm/bbc_radio_fourfm.isml/dash/bbc_radio_fourfm-audio=320000.dash` and `https://as-dash-uk-live.akamaized.net/pool_74208725/live/uk/bbc_radio_two/bbc_radio_two.isml/dash/bbc_radio_two-audio=320000.dash`, each of which returns `200` through the laptop VM's SOCKS+UK path.
  - _Resolution note:_ host-local `mpv` playback now works against the laptop VM SOCKS tunnel, but not by handing the MPD directly to the local ffmpeg/mpv network stack. The final working path streams the BBC live init segment plus current `.m4s` audio fragments through SOCKS and feeds them into `mpv` via stdin, which avoids the missing DASH demux support in the local Homebrew ffmpeg build while preserving the DASH MPD as the Tier 2 resolution contract.
- Should the browser fallback stay available for all live stations indefinitely, or be narrowed once the DASH path is proven across the common stations?
- Do we need any station-specific exceptions if BBC varies the live DASH path by station family, or is one pattern sufficient for the current catalog?
- The Mac Studio VM host is currently unavailable (accidental deletion, no backup); this change validates against a laptop-hosted Ubuntu 24.04 Multipass VM using `deploy/vm/`. Is the laptop VM a temporary validation host for this change only, or does the deployment target shift semi-permanently until the Mac Studio VM is rebuilt?