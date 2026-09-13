# Voice turn mix-up incident — 2026-07-08 ~05:12 UTC

Four issues extracted from one real prod session on the Pi (diagnosed from
Loki). The user issued "play radio 4" then "set volume 7" and experienced:
a 13s delay before playback, an interleaved ghost turn where the box
transcribed its own boop as "(beep)" and spoke an error, and the volume
command silently swallowed after a 30s timeout.

Turn IDs (for Loki `|= "<turn_id>"` replay):

- `a3578406-ffc7-471c-be50-b6cb0862fb10` — "play radio 4", slow resolve (13s)
- `6ca378f0-ea8a-4695-9b7d-7074770c8d76` — ghost turn, "(beep)" routed to bbc
- `2aae3544-6089-4327-bd6f-1ef1101ba352` — "set volume 7", silent 30s failure

Issues, in impact order:

1. `01-followup-wake-prefix-not-stripped.md` — follow-up transcripts keep
   "hey jarvis," → classifier mis-routes to llm_fallthrough —
   **FIXED 2026-07-11** (69522a4)
2. `02-non-speech-transcript-routed.md` — "(beep)" treated as a command —
   **FIXED 2026-07-11** (69522a4; satellite boop-tail suppression +
   self-trigger dashboard check still open in that file)
3. `03-aggregator-runs-to-satellite-timeout.md` — no orchestrator deadline
   → silent failure, no spoken error — **FIXED 2026-07-11** (5de4e08)
4. `04-mediaselector-selectionunavailable-latency.md` — transient BBC
   failure added 11s to /play — **OPEN, ready-for-human** (2026-09-13: the
   frequency data landed — 19 `selectionunavailable` warns in 30 days, all
   `bbc_radio_fourfm`/`pc`, most in a 04:30–06:00 UTC band; mitigation choice
   is the decision)

Fixes 1–3 verified via `make test-all` (incl. VM audio e2e) and deployed
to the dev VM 2026-07-12; Pi deploy same day. Related fixes from the
separate 2026-07-11 "Farming Today" incident (ranker transport retry
6d01639 + resolver relevance ordering 89cf7ac) shipped alongside — no
scratch file; they went straight to committed fixes.
