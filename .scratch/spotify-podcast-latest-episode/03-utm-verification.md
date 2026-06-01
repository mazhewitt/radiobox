# UTM verification — add-spotify-podcast-latest (task 6.3)

Status: PASSED
Verified: 2026-06-01
Branch: spotify-podcast-latest-episode @ 6ea2613
Deploy: `make deploy-utm` (SHA-tagged build, all 5 services healthy)

## What was tested

The original bug (`01-add-latest-override.md`): "play the podcast Hard Fork"
dispatched `{"context_uri": "spotify:show:<id>"}` and Spotify Connect's
resume heuristic picked the 2022 intro episode "What's a Hard Fork?" on a
never-played account.

## Result

Drove the full path via the orchestrator MCP endpoint (no audio needed —
exercises search → expand_show_to_latest_episode → play_context):

```
POST http://192.168.64.5:8080/mcp/tools/play_spotify
  {"show":"Hard Fork","heard_text":"play the latest hard fork podcast"}
→ {
    "ok": true,
    "tool": "play_spotify",
    "result": {
      "context_type": "episode",                                 ← NOT "show"
      "context_uri": "spotify:episode:2GlihpS4mM2Hbu5Rq4R8GS",   ← episode URI
      "context_name": "Interesting Times: Why Are We Still Driving?",
      "device_name": "Radiobox",
      "state": "playing"
    }
  }
```

Key assertions:
- `context_type == "episode"` (was `"show"`) — the show→latest-episode
  expansion fired and `play_context` used the `{"uris":[...]}` body.
- A real `spotify:episode:<id>` URI was dispatched and started playing on
  the librespot "Radiobox" device.
- NOT the 2022 intro.

## On the episode title

"Interesting Times: Why Are We Still Driving?" looks off for Hard Fork at
first glance, but it is genuinely Hard Fork's most-recent feed item:
Hard Fork is on break (prepping their SF live show) and cross-posted a
2026-05-29 episode of Ross Douthat's "Interesting Times". So `position 0`
of `/v1/shows/{hardfork_id}/episodes` is exactly this episode — which is
the accepted "latest = Spotify position 0" contract (issue open-question
#3). Confirmed via public episode listings, not by touching the on-disk
Spotify refresh token (see memory `feedback_spotify_no_manual_refresh`).

## Not separately re-verified

- The lookup-failure → show `context_uri` fallback (covered by the
  `expand_show_falls_back_*` wiremock unit tests).
- The "latest"/"newest"/"the" filler-strip on the `show` field at the LLM
  layer (covered by prompt-parity unit tests; here `show` was passed
  directly to the MCP tool, bypassing the scoped LLM).
