# Studio ollama serve wedged → Pi "cannot understand speech" (2026-07-26)

Status: needs-info (re-triaged 2026-11-11) — follow-up 1 is **covered without a new rule**:
`ranker-probe-degraded.yml` (2026-09-20) already fires within ~15 min of the Studio Ollama not
answering, and delivery (self-hosted ntfy on the NAS) is now `ready-for-agent` in
[[../pi-wifi-dropoff-and-silence-alert]] ("Refined 2026-11-11"). Only follow-up 2 (why serve
wedged) stays open, pending a recurrence. Close this once that issue's fire drill passes, if
no wedge has recurred — was: needs-info (downgraded 2026-08-03 from ready-for-agent: ntfy
mechanism undecided).
Reported: 2026-07-26
Reporter: mazda (symptom) / agent (diagnosis + fix)

## Symptom

Pi stopped understanding speech. Initial hypothesis "ASR not up on the
Mac Studio" was WRONG — ASR :8645 accepted connections throughout.

## Root cause

`ollama serve` on the Mac Studio (0.30.9, the deliberate pin —
auto-update off, gemma4 immune to the 0.30.9 MLX regression) was
**wedged**: pid held the `*:11434` LISTEN socket but never answered a
request, even `curl localhost:11434/api/version` (hung, code 000).
Alongside it sat an **orphaned model runner 4d23h old** while serve
itself was only 13h14m old — i.e. serve had restarted ~07:00 BST
2026-07-26 without cleaning up the previous runner, and the fresh serve
hung. Every Pi turn then died at intent extraction (aggregator
`ollama::chat`), which presents to the user as "didn't understand".

Pi's own `/health` had it exactly right the whole time:
`ollama.reachable=false, reason="error sending request"`. Nothing
surfaced it — the household found out by talking to the box.

## Fix applied (2026-07-26 ~21:20 BST)

`pkill` the Ollama Electron app + serve, `kill -9` the stale runner,
`open -a Ollama`. Verified: `/api/version` answers, gemma4 tool-call
smoke 1/1 (`start_timer(duration_secs=300)`), Pi `/health` ollama
reachable=true, end-to-end `POST /say "how long left on the timer"` →
`query_timer` + canned TTS. (Recipe caveat from the pin memory: quitting
the app alone is not enough — the Electron supervisor respawns serve;
kill both.)

## Follow-ups

1. **Alerting gap** (the real lesson, same theme as the bug-storm
   assessment's "alive-but-dead" gaps): `ollama.reachable=false` on the
   Pi's /health should page/notify (WhatsApp control group? Grafana
   alert off the NAS Loki stack?) instead of waiting for a human to
   notice failed turns. ~13 h of silent outage.
   **Decision (mazda, 2026-08-01): ntfy push.** Add a Grafana webhook contact
   point on the NAS Loki stack pointing at ntfy, and a companion alert rule for
   `ollama.reachable=false` on the Pi's /health alongside the existing
   `pi-log-silence.yml`. The WhatsApp control group was rejected: the bridge
   runs on the Pi, so it cannot report the Pi's own death, and it inherits the
   bridge's silent-logout failure mode. Shared with
   [[pi-wifi-dropoff-and-silence-alert]] — the contact point is one piece of
   work serving both, so do them together.
   **2026-11-12: companion rule DROPPED; contact point landed.** No separate
   `ollama.reachable=false` rule is provisioned: `ranker-probe-degraded.yml`
   already fires within ~15 min of Studio Ollama not answering. The ntfy
   contact point + default policy (`contact-point-ntfy.yml`, compose service
   `ntfy`) now delivers it with every other rule. Remaining human steps
   (NAS import, `.env`, phone, fire drill) live on
   [[pi-wifi-dropoff-and-silence-alert]].

2. **Why did serve wedge?** Unknown. serve restarted ~07:00 (what
   triggered it — crash? macOS update? memory pressure?) and the new
   instance deadlocked with a stale runner holding the model. Check
   Studio system logs around 07:00 BST 2026-07-26 if it recurs; if it
   does, consider a launchd watchdog that curls /api/version and
   kickstarts the app.

Laptop-side note: after the restart, `curl 192.168.1.117:11434` from the
laptop still failed while the Pi + Studio-local checks succeeded —
possibly macOS application-firewall prompt for the freshly spawned
binary, or laptop network path. Didn't investigate further since prod
path (Pi→Studio) is what matters.
