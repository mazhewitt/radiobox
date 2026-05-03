# BBC Player internals

Observations from live diagnostics on 2026-04-18 against BBC Sounds live radio
(Radio 4, `https://www.bbc.co.uk/sounds/play/live:bbc_radio_fourfm`).

> Companion: [BBC_LIVE_RADIO.md](BBC_LIVE_RADIO.md) covers the **direct stream
> URL** path (MediaSelector, signed URLs, what mpv needs to play live radio
> without the browser).

## URL pattern

```
https://www.bbc.co.uk/sounds/play/live:<station-id>
# e.g. live:bbc_radio_fourfm, live:bbc_radio_two
```

After navigation the page redirects to the same URL without the `live:` prefix:
```
https://www.bbc.co.uk/sounds/play/live/bbc_radio_fourfm
```

Page title: `Radio 4 - Listen Live - BBC Sounds`

## Play button

Accessible via ARIA role/name — no CSS selector needed:

```http
POST /action  {"role":"button","name":"Play"}
```

## Shadow DOM structure

The BBC Standard Media Player (SMP) is rendered as nested Web Components.
The `video` element is two or three shadow-root levels deep:

```
document
  └─ smp-toucan-player          ← first shadow host (found on live pages 2026-04)
       └─ (shadowRoot)
            ├─ smp-playback      ← contains the video element (or deeper still)
            ├─ smp-audio-layout
            └─ smp-debug-menu
```

`bbc-media-player` was the observed tag in some earlier tests; `smp-toucan-player`
was the tag seen during 2026-04-18 live diagnostics. The structure may vary by
page/feature flag.

## Finding the video element from JavaScript

`document.querySelector("video")` returns null — the element is inside shadow roots.
Use a recursive shadow-DOM traversal:

```javascript
(function findVideo(root, d) {
  if (d > 5) return null;
  var v = root.querySelector("video");
  if (v) return {
    readyState: v.readyState,
    networkState: v.networkState,
    currentTime: v.currentTime,
    error: v.error ? v.error.code : null,
    src: v.currentSrc.slice(0, 60)
  };
  for (var e of root.querySelectorAll("*")) {
    if (e.shadowRoot) {
      var r = findVideo(e.shadowRoot, d + 1);
      if (r) return r;
    }
  }
  return null;
})(document, 0)
```

Pass as a string to `/evaluate` (not an arrow function) to avoid TypeScript
complaining about `document` in a Node context.

## Media element states

### Playback success (what we see with system Chromium + UK VPN)

| Field | Value | Meaning |
|---|---|---|
| `readyState` | 4 | HAVE_ENOUGH_DATA |
| `networkState` | 2 | NETWORK_LOADING |
| `error` | null | no error |
| `currentTime` | advancing | decoded frames playing |
| `currentSrc` | `blob:https://www.bbc.co.uk/...` | MSE source |

BBC live streams are delivered via **MSE (Media Source Extensions)** — the player
fetches HLS segments and feeds them into a `MediaSource`, producing a `blob:` URL
as `currentSrc`. You never see a raw `.m3u8` URL on the element itself.

`currentTime` on BBC live streams is Unix epoch seconds (not seconds-since-start),
so it will be a large number like `1776542098`.

### Playback failure (codec missing or geo-blocked)

| Field | Value | Meaning |
|---|---|---|
| `readyState` | 0 | HAVE_NOTHING |
| `networkState` | 3 | NETWORK_NO_SOURCE |
| `error.code` | 4 | MEDIA_ERR_SRC_NOT_SUPPORTED |
| `currentSrc` | HLS URL (`.m3u8`) | raw URL, MSE never initialised |

This is what Playwright's bundled `headless_shell` produces — it fetches the HLS
manifest fine (VPN is working) but cannot decode AAC-LC, so `MEDIA_ERR_SRC_NOT_SUPPORTED`.

## Codec requirements

The BBC live player requires the browser to support:

| Codec | `canPlayType` probe | Notes |
|---|---|---|
| AAC-LC audio | `audio/mp4; codecs="mp4a.40.2"` | must return `"probably"` |
| H.264 video | `video/mp4; codecs="avc1.42E01E"` | must return `"probably"` |
| HLS container | `application/vnd.apple.mpegurl` | must return at least `"maybe"` |

Playwright's bundled Chromium (both `chromium` and `headless_shell` builds) returns
`""` for all three on Linux arm64. Debian 13 trixie system Chromium at
`/usr/bin/chromium` returns `"probably"` for AAC and H.264, `"maybe"` for HLS.

## Authentication

BBC Sounds requires a logged-in BBC ID session for some live stations. The
resolver stores session cookies + localStorage in `bbc-storage-state.json` after
a `/login` call, and restores them on startup. Without authentication the player
may still work for some stations but the experience is degraded.

## Automation fingerprint

The BBC player checks `navigator.webdriver`. Playwright's bundled builds set this
to `true` regardless of `headless: false`, which triggers bot-detection on some
stations. System Chromium launched via Playwright with `executablePath` set to
`/usr/bin/chromium` reports `navigator.webdriver === false` and a normal
`Chrome/147.x` UA (not `HeadlessChrome`).
