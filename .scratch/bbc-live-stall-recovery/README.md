# BBC live radio: a short network blip means silence until someone says "resume"

Status: triaged 2026-09-23 (Maz) — 2026-09-30: 01, 03 and 04 done and moved to `.scratch/archive/bbc-live-stall-recovery/` (04 fixed as row A of `resolver-playback-pause-and-respawn-fixes`, on the Pi 2026-09-30); only 02 (deferred) remains here — 01 DONE (verified live 09-28 15:45–47: backoff respawn curve `consecutive` 1→2, no give-up) and 03 DONE (deployed; the timeout rule awaits its first live readiness timeout — reopen if a `resolver.tier2` span shows WW with `feed_basis: timeout_recent_gb` missing); both OpenSpec changes archived 2026-09-28; 02 deferred until the Wi-Fi fix settles; 04 moves to step 2 of `architecture-debt-survey/07` (row A of the draft OpenSpec change `resolver-playback-pause-and-respawn-fixes`, on the current shape, no longer waiting for the refactor; 2026-09-29, Maz review of ADR 0001) — was: 04 deferred to `architecture-debt-survey/07` unit 4 (Episode state machine), decided 2026-09-27
Reported: 2026-09-23
Reporter: mazda (symptom) / Claude (diagnosis)

## Incident (2026-09-23, Pi, times CEST)

mazda: "radiobox pi dropped out for ages while playing radio 4 — so long I
instructed it to resume."

| Time | Evidence (Pi journal) |
|---|---|
| 17:55:10 | `resolver.mpv.first_playing` ok. Radio 4 on the **UK** feed (`resolver.tier2 feed:uk degraded:false`) |
| 17:55 → 18:47:39 | Played without a break. `last_playback_time` 3135.7 s = wall clock minus the two 18:40 shopping-list pauses (8 s + 6 s), within about 1 s |
| 18:47:14 → 18:47:56 | Resolver `/health` climbs to 1.7 s and then 5.0 s. `vpn readiness connected:false reason:check_timeout` at 18:47:53 |
| 18:47:45 | `resolver.mpv.respawn reason:stall stall_ms:6006 consecutive:1 url_tier:tier2` |
| 18:48:02 | Wake: "resume" → `/pause`, then `/play` |
| 18:48:04 → 18:48:19 | Resume `/play` took 15.2 s: about 5 s waiting on VPN readiness, then **`feed:ww degraded:true`**, then `first_playing` ran into its 10 s timeout with `reason:no_playback_time_advance` |
| 18:48:19 | Audio back. Total silence about 40 s |

What stayed up:

- gluetun logged **nothing** after it connected at 15:14 (no reconnect, no
  AUTH_FAILED).
- WhatsApp, which goes straight out rather than through the VPN, kept getting
  normal replies at 18:47:31 and 18:47:58.

Root trigger is **marginal Pi Wi-Fi**: `Aduki-IOT`, 2.4 GHz channel 1, about
-60 dBm, 4512 retry-discards in `/proc/net/wireless`, and gateway RTT of
2.5/41/120 ms (min/avg/max) for a single LAN hop. mazda has noticed the
dropouts line up with the wine rack between the Pi and the AP being full. mazda
is handling the Wi-Fi physically, so that is **out of scope here**.

These issues cover why the software turns a lossy few seconds into an outage
that only a human can end:

- **01**: the stall watchdog respawns once, too early, and then stops trying
  (and can't see a respawn that never starts)
- **02**: the VPN is OpenVPN over **TCP**, which melts down on packet loss
- **03**: a single transient readiness timeout pins the whole session to the
  degraded WW feed
- **04**: (filed 2026-09-24, residual of 01) a wake during a booked backoff
  respawn doesn't duck it

Related: `.scratch/health-hangs-during-vpn-readiness-timeout/`. The 5 s
`/health` requests at 18:47 are the same symptom. See also
`.scratch/pi-wifi-dropoff-and-silence-alert/` (a different, total Wi-Fi loss)
and memory `pi-wifi-marginal-winerack`.
