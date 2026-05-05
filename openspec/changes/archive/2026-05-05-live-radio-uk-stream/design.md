## Background

When live-radio Tier 2 was first wired up, the dev VPN was vanilla NordVPN UK over WireGuard (gluetun), which reaches NordVPN's commercial datacenter pool. BBC's Akamai feed flags those subnets as not-UK for content rights — `https://www.bbc.co.uk/userinfo` returns `X-Ip_is_uk_combined: "no"` even though `X-Country: "gb"`. With that classification:

- Akamai's UK live HLS endpoint (`hls/uk/.../aks`) returns 403 on every segment fetch even though the master manifest at `a.files.bbci.co.uk` succeeds. Without an inline Bearer JWT in the request, the segment server has no way to override the IP-based denial.
- BBC Sounds' web player avoids this by minting a short-lived Bearer JWT after authenticated login and including it on segment requests. The token signs over the user's session, not the IP, so a flagged IP still gets segments because the token says "this user has rights."

Reproducing the JWT mint server-side is non-trivial: the token endpoint is protected by the SPA's auth flow and the token is bound to a session that the resolver's headless Chromium creates but doesn't easily extract.

The Cloudfront WW (`hls/nonuk/.../cfs`) endpoint serves the same audio bytes for most of the schedule with no Bearer required and no IP gating. The Tier 2 deterministic fallback was set there as the cheap reliable path. The trade-off — that some UK-only embargoed content is silenced on the WW feed — was understood but treated as acceptable for a dev environment that was already on a dirty VPN exit.

## What changed in 2026-05-05

The dev stack moved gluetun from "any NordVPN UK WireGuard server" to a NordVPN **dedicated IP** (uk2961.nordvpn.com → 84.233.178.20, observed-egress 89.18.217.81 on AS212238 CDNEXT Manchester) over OpenVPN-TCP. AS212238 is not on Akamai's commercial-VPN flag list. The bbc netns now reports `X-Ip_is_uk_combined: "yes"`.

Empirical verification from inside the bbc netns:

```
curl -sI https://a.files.bbci.co.uk/ms6/live/{guid}/audio/simulcast/hls/uk/pc_hd_abr_v2/aks/bbc_radio_one.m3u8
→ HTTP/2 200, S3-served master manifest pointing at as-hls-uk-live.akamaized.net

curl -sI 'https://as-hls-uk-live.akamaized.net/pool_01505109/live/uk/.../bbc_radio_one-audio=320000.norewind.m3u8'
→ HTTP/1.1 200, segment list

curl -sI '{...}/bbc_radio_one-audio=320000-277811572.ts'
→ HTTP/1.1 200, Content-Length: 268088, Content-Type: video/MP2T
```

Manifest, sub-manifest, and segment all return 200 with no Authorization header, no Bearer cookie, no signed URL parameters. The IP eligibility alone is sufficient. The "Bearer JWT required" comment in `tier2MediaSelector.ts` was a correct workaround for the prior IP-flagging condition but described the wrong root cause.

## Why this matters product-wise

BBC's rights regime applies to the *audio*, not the *manifest URL*. On the WW feed, when a rights-restricted programme is on air the audio is replaced by a silent or world-service-substituted stream. So the resolver appears to play "Radio 1" successfully while the user actually hears silence during a chart show, or the World Service in place of 5 Live cricket. There is no error to log — the playback contract reports `playing` and the segment HTTP 200s are real. This is the worst kind of regression because it silently degrades user-perceived quality with nothing in the resolver telemetry to flag it.

Switching to the UK feed makes the rights-restricted slots play correctly while making any future regression of the IP-eligibility check (`X-Ip_is_uk_combined` flips back to `no`) loudly visible: the UK Akamai feed will start 403'ing segments and mpv will exit non-zero. That's preferable to silent content substitution.

## Why a clean swap, not a feature flag

The resolver and Pi share a single `bbc` netns, and that netns is provisioned exclusively through gluetun's dedicated-IP OpenVPN config. There is no second egress path that would need to fall back to the WW feed. If a future operator wants to test resolver behaviour without the dedicated IP (e.g., a regression test for the Bearer-JWT path), they can override `RADIOBOX_LIVE_HLS_BASE_URL` in env, which already exists in `tier2MediaSelector.ts`.

A feature flag would carry both code paths indefinitely and the dead branch would bit-rot.

## Risks and mitigations

- **Risk:** the dedicated IP gets re-flagged by Akamai. **Mitigation:** Probe A (`bbc.co.uk/userinfo`) already runs in `deploy/satellite/verify.sh` and the resolver's `/health` reads the same signal — both will report the regression before any user-visible playback failure. The recovery path (request a new dedicated IP from NordVPN, or switch provider) is documented in `project_nordvpn_bbc_block.md` memory.
- **Risk:** Akamai begins requiring a Bearer JWT for the UK feed regardless of IP eligibility. **Mitigation:** the existing Tier 3 browser fallback uses the BBC Sounds SPA which handles its own JWT minting, so live-radio playback degrades to the (slower) browser path rather than failing outright.
- **Risk:** the master-manifest host or path changes. **Mitigation:** the `RADIOBOX_LIVE_HLS_BASE_URL` env override and a single source-of-truth constant in tier2MediaSelector keep this a one-line config update if the URL pattern shifts.
