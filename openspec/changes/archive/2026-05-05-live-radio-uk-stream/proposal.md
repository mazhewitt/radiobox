## Why

The resolver currently delivers live-radio audio via the `nonuk/cfs` (Cloudfront WW) variant of BBC's HLS stream, hardcoded as the deterministic Tier 2 fallback in [resolver/src/tiers/tier2MediaSelector.ts](resolver/src/tiers/tier2MediaSelector.ts). This was a correct choice when the dev VPN landed on Akamai-flagged NordVPN exits where the UK Akamai variant 403'd every segment. With the move to a NordVPN dedicated IP (uk2961, AS212238 CDNEXT) over OpenVPN, the bbc netns now reports `X-Ip_is_uk_combined: "yes"` from BBC's userinfo endpoint and the UK Akamai feed (`hls/uk/.../aks`) serves both manifest and segments 200 OK with no Bearer JWT or other auth — empirically verified end-to-end (see design.md).

The non-UK feed has rights-imposed audio blackouts on schedule items that the UK feed carries: Radio 1's Official Chart Show and music specials, 5 Live cricket commentary, Premier League and F1 windows, etc. For a UK-resident user using a UK product, those blackouts are user-visible regressions versus listening to BBC Sounds in a normal browser. Switching the deterministic stream URL to the UK variant removes those blackouts at zero auth cost, given the IP is already eligible.

This is a Phase 3 change scoped to Tier 2 live-radio resolution. It does not touch Tier 1, Tier 3, on-demand resolution, or the wider deployment automation surface.

## What Changes

- Switch the deterministic live-radio HLS fallback URL pattern from `hls/nonuk/.../cfs` to `hls/uk/.../aks` (Akamai), keeping both the same `a.files.bbci.co.uk` master-manifest host and the same per-station `.m3u8` filename so existing callers don't change.
- Update the `pickLiveStreamUrl` connection-scoring heuristic in tier2MediaSelector to prefer Akamai UK over Cloudfront WW when MediaSelector returns multiple suppliers, inverting the current preference (the comment explaining the inversion lives in design.md).
- Update the in-file comments at the top of `tier2MediaSelector.ts` to record the corrected understanding: the Bearer JWT path was not strictly required by Akamai — the original 403s were caused by the Akamai-flagged NordVPN exit IP, and a UK-eligible IP suffices for both manifest and segment fetches.
- Add a verifier-side assertion that the Tier 2 deterministic URL matches `hls/uk/.../aks/<stationid>.m3u8` (currently `deploy/satellite/verify.sh` Probe R2 only asserts the URL is "deterministic HLS").
- Add a smoke check inside the bbc netns that fetches a live segment from the resolver-returned URL and asserts HTTP 200, rejecting silent failure modes where the manifest is reachable but segments are blocked.

## Capabilities

### Modified Capabilities
- `live-radio`: the Tier 2 happy-path stream URL now resolves to the UK Akamai variant rather than the Cloudfront WW variant; rights-restricted UK content (Radio 1 chart, 5 Live cricket, etc.) plays instead of being silenced.

## Impact

- Affected runtime services: resolver only. Orchestrator, mpv, browser/Tier 3, and Tier 1 RSS resolution are unchanged.
- Affected deployment targets: dev VM (Lima/UTM) and Pi production. Both rely on the same gluetun + dedicated-IP egress, so both benefit equally.
- Affected dependencies: none added.
- Pre-condition assumed (and asserted by `deploy/satellite/verify.sh` Probe A): bbc-netns egress passes BBC's `X-Ip_is_uk_combined: yes` check. If a future VPN regression breaks Probe A, the UK Akamai feed will start 403'ing segments and live-radio playback will fail loudly rather than degrading to the international catalog. That failure mode is preferable: a silent international-catalog fallback masks the underlying problem and delivers wrong content for UK-rights material.
- Tier 3 browser fallback is unchanged. If Tier 2 fails for any reason (including a future Akamai-block on the dedicated IP), the existing Tier 3 path still navigates to `bbc.co.uk/sounds/play/live/...` and uses the Sounds player, which carries its own UK-rights handling.
