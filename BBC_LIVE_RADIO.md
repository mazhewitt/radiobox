# BBC live radio — direct stream URL playback

How the resolver fetches BBC Sounds live radio (Radio 1, 2, 3, 4, …) directly,
without driving the browser SMP. This is the tier‑2 / mpv path used by the
voice pipeline. Companion to [BBC_PLAYER.md](BBC_PLAYER.md), which covers the
browser-driven path.

Captured 2026-05-02 against `bbc_radio_one` from a UK and a non-UK exit.

---

## What the BBC web player actually does

Calling `https://www.bbc.co.uk/sounds/play/live/<station>` from a logged-in
browser triggers, in order:

1. `GET https://www.bbc.co.uk/userinfo` — confirms session, returns user JSON.
2. `GET https://open.live.bbc.co.uk/mediaselector/6/select/version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid:<station>/format/json/cors/1`
   - **The CVID is one path segment**, joined with **colons**:
     `urn:bbc:pips:pid:bbc_radio_one`. Joining with `/` returns
     `selectionunavailable`.
   - From a **UK** exit IP this request must include
     `Authorization: Bearer <jwt>` minted by BBC Sounds (`iss=uk.co.bbc_sounds`,
     `aud=bbcradio`, ES256, `kid=9`). Without the Bearer token the response is
     `HTTP 404 {"result":"selectionunavailable"}`.
   - From a **non-UK** exit, the same endpoint succeeds **without any
     Authorization header** and returns the WW connection set.
3. The SMP picks one `connection` from the response and fetches the manifest,
   then the segments.

We have not yet reverse-engineered the JWT-issuing endpoint. The ES256
signature requires a server-side key we don't have, and we couldn't locate the
mint endpoint in the SMP bootstrap traffic — possible candidates are inside
`https://r.bbci.co.uk/p/av/0/-/smp-toucan/...` or buried in the page's
`__INITIAL_DATA__` blob, but neither was confirmed.

## MediaSelector response shape

Each `media[i].connection[j]` carries:

| Field           | Values observed                                  |
| --------------- | ------------------------------------------------ |
| `dpw`           | always `50` for live radio                       |
| `protocol`      | `http`, `https`                                  |
| `transferFormat`| `hls`, `dash`                                    |
| `supplier`      | `akamai_audio_live_uk`, `cloudfront_audio_live_uk` |
| `href`          | full manifest URL                                |

A typical UK response has 8 connections: 2 protocols × 2 formats × 2 suppliers.

## Manifest URL anatomy

```
https://a.files.bbci.co.uk/ms6/live/<MASTER-UUID>/audio/simulcast/
        <format>/<region>/pc_hd_abr_v2/<supplier-tag>/<station>.<ext>
```

| Token        | Meaning                                                                 |
| ------------ | ----------------------------------------------------------------------- |
| `MASTER-UUID`| `3441A116-B12E-4D2F-ACA8-C1984642FA4B` for current live radio masters   |
| `format`     | `hls` or `dash`                                                         |
| `region`     | `uk` (BBC infers from request IP) or `nonuk`                            |
| `supplier-tag` | `ak` (Akamai http), `aks` (Akamai https), `cf` (Cloudfront http), `cfs` (Cloudfront https) |
| `ext`        | `.m3u8` (HLS) or `.mpd` (DASH)                                          |

The master UUID is a redirector: `a.files.bbci.co.uk` is BBC's S3-fronted
master that 302/206-serves the actual manifest from the supplier CDN named in
the path. The manifest's `<BaseURL>` then points segments at:

- `as-dash-uk-live.akamaized.net` for `dash/uk/.../aks/`
- `as-dash-ww.live.cf.md.bbci.co.uk` for `dash/nonuk/.../cfs/`
- `as-hls-uk-live.akamaized.net` for `hls/uk/.../aks/`
- `as-hls-ww.live.cf.md.bbci.co.uk` for `hls/nonuk/.../cfs/`

## What works without auth

| Path                              | Manifest | Segments | Notes                                       |
| --------------------------------- | -------- | -------- | ------------------------------------------- |
| `dash/uk/.../aks/<s>.mpd`         | 200      | **403**  | Akamai requires Bearer JWT on segments      |
| `hls/uk/.../aks/<s>.m3u8`         | 200      | **403**  | Same                                        |
| `dash/uk/.../cf.../<s>.mpd`       | 200      | unverified | Cloudfront UK; not confirmed unauthenticated |
| `dash/nonuk/.../cfs/<s>.mpd`      | 200      | **200**  | Cloudfront WW; works from any IP            |
| `hls/nonuk/.../cfs/<s>.m3u8`      | 200      | **200**  | Cloudfront WW; works from any IP            |

The non-UK paths serve the same Radio 1 audio bytes. The trade-off is that
BBC may omit a small set of UK-only embargoed programmes from the WW feed —
this matters for on-demand and some sport, but doesn't affect live national
radio.

## Why the resolver picks `hls/nonuk/.../cfs`

1. **No Bearer JWT.** Akamai signed-URL auth requires a JWT we can't mint
   server-side. Cloudfront WW serves segments to any IP without a token.
2. **HLS over DASH.** ffmpeg's HLS demuxer follows BBC's live segment
   timeline cleanly. ffmpeg's DASH demuxer mis-targets some live-edge
   fragment indices (404s on roughly 1 in 4 segments) and eventually trips a
   TLS error, killing mpv with exit code 2 even though the manifest itself
   loads fine. Same audio, but HLS plays end to end where DASH stutters
   itself out.
3. **`cfs` (Cloudfront secure).** Plain `cf` works too but `cfs` matches the
   BBC web player's choice and is consistent with the rest of our routes.

## ffmpeg / mpv gotchas

### "overlong headers"
`ffmpeg`'s HTTP client rejects requests whose total header bytes exceed an
internal limit (~8 KB). The full BBC cookie jar is ~10–11 KB, so when the
resolver attaches the cookie jar to a live-radio mpv invocation the request
never goes out and mpv exits before any audio reaches ALSA.

The fix lives in `playback.ts:shouldAttachCookieHeader` —
`cookieRequired === false` is now an explicit opt-out, and the live-radio
resolver path in `playRoute.ts` sets it because the nonuk Cloudfront URL
needs no cookies anyway.

### Live-edge DASH fragments
ffmpeg ≤ 5.1 occasionally requests DASH fragments by index that the current
live window doesn't have, getting 404 + "dash: Failed to open fragment of
playlist". The HLS path doesn't share this bug.

### `mpv` exit code 2
mpv exits 2 for any "loading failed (reason 4)" — manifest fetch error,
fragment fetch error, TLS abort mid-stream, or anything else that prevents
playback from starting cleanly. There's no finer-grained signal. To debug,
re-run the same URL outside the resolver with
`mpv --no-config --really-quiet=no --msg-level=ffmpeg=v` and inspect the
HTTP/HLS/DASH log lines directly.

### Resolver-only mpv flags that matter
The resolver invokes mpv with `--idle=once --ao=alsa --input-ipc-server=…`.
None of these block live-radio playback on their own; if mpv works
standalone with those flags but not under the resolver, the difference is
almost certainly a header or env attached by the resolver code path.

## Resolver code surface

| File                                                                                   | Role                                                            |
| -------------------------------------------------------------------------------------- | --------------------------------------------------------------- |
| [resolver/src/tiers/tier2MediaSelector.ts](resolver/src/tiers/tier2MediaSelector.ts)   | URL builder, MediaSelector caller, connection picker            |
| [resolver/src/playRoute.ts](resolver/src/playRoute.ts) `resolveLiveRadio`              | calls tier-2 with cookies, sets `cookieRequired: false`         |
| [resolver/src/playback.ts](resolver/src/playback.ts) `shouldAttachCookieHeader`        | honours explicit `cookieRequired: false` opt-out                |
| [resolver/src/cookieJar.ts](resolver/src/cookieJar.ts) `getCookieHeader`               | gathers cookies across `bbc.co.uk`, `account.bbc.com`, `session.bbc.co.uk`, `open.live.bbc.co.uk` |
| [resolver/src/auth.ts](resolver/src/auth.ts) `login` / `isLoginPage`                   | BBC ID sign-in flow; BBC's `/signin` now redirects to `account.bbc.com/auth?…` (matched in `isLoginPage`) and the email field is `#user-identifier-input` |

## Env overrides

- `RADIOBOX_LIVE_HLS_BASE_URL` (or legacy `RADIOBOX_LIVE_DASH_BASE_URL`) —
  swap the deterministic manifest base for the live-radio path. Useful if
  BBC retires the current master UUID.

## Open questions / future work

1. **JWT mint.** If we can identify the BBC Sounds endpoint that issues the
   `aud=bbcradio` JWT, we could resolve the UK Akamai path natively and stop
   relying on the WW Cloudfront fallback. Capture target: a logged-in
   browser refreshing a live-radio page; look for any request whose response
   body contains `eyJhYWY` (the JWT prefix that base64-decodes to
   `{"aaf":true,"iss":"uk.co.bbc_sounds",…}`).
2. **MediaSelector when authenticated.** If we ever solve the JWT, the
   resolver should switch the live-radio path to call MediaSelector with
   `Authorization: Bearer …` and pick a connection via
   `pickLiveStreamUrl` (already implemented). MediaSelector is the right
   long-term resolver — it gives BBC the real geo signal and rotates
   suppliers — and the deterministic URL should become the fallback only.
3. **UK-only embargoes.** No live-radio station has hit this so far; it
   would matter for on-demand `play_programme`. Document specific embargoed
   programmes if/when one is observed via the WW path.
