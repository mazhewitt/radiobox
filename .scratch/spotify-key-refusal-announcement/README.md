# Radiobox is silent when Spotify refuses to serve tracks

Status: ready-for-human (landed on main, tested locally; not run on the VM or deployed)
Change: `openspec/changes/announce-spotify-key-refusals/`

- 2026-12-24 12:25-12:53 CET: every track refused and skipped in silence (115
  refused tracks).
- librespot sends no player event for a refused track, so the orchestrator cannot
  detect this itself. The driftwatch reads it from the journal.
- Threshold: 3 in a row. The other refusals in the 30 days to 2026-12-26 were two
  single tracks (2026-11-27 and 2026-12-07).
- Replaying those 30 days through the new matcher on the Pi reports 2026-12-24
  12:25:51, 12:35:53 and 12:46:03, and nothing else.
- Not covered: Spotify playback is left running, so librespot keeps skipping
  through the queue while refused.
