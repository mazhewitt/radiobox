# AirPlay sidecar: four concerns in one file; the staleness predicate is a buried decision core

Status: ready-for-human (triaged 2026-09-13) — a refactor programme, not a bug: needs a go/no-go and a sequencing call against `SURVEY.md` before any of it is dispatched. Note 03 is now half-done and loop-able; the survey's cross-cutting observation (pure decision core + thin driver) is the pattern the `bbc-episode-*` changes used for `decide_episode_play` / `episode_step` / `episode_topic`, so 05 has fresh in-repo precedent.
Reported: 2026-08-30
Reporter: architecture-debt survey (Claude, improve-codebase-architecture skill)
Severity: medium-high (known hot file, 788 lines, churn rank #4)

## Problem

`airplay/src/airplay_sidecar.py` holds four separable concerns:
1. eISCP receiver control (L135-237) — packet framing + sockets, no pyatv
   dependency. Natural module.
2. `_FifoWavReader` (L239-364) — WAV/FIFO/silence-padding, already
   independently tested. Natural module.
3. `AirplaySession` (L367-690) — the god class: FIVE orthogonal state machines
   behind one object (connection, volume cache, receiver input/power
   lifecycle, staleness latching, retry/establishment loop); ten instance
   attributes, two locks. The `PWR01` + `SLI<input>` sequence is duplicated
   between `_begin_onkyo` and the retry re-drive in `_stream_loop:735-742`.
4. HTTP contract (L692-748) — thin, fine.

Sharpest seam: **staleness**. `_is_stale` / `_note_audio` / `_mark_stale` /
`_stale_latched` + two monotonic stamps form a pure predicate over
(last-audio, session-start, now, latch) — same shape as turn_policy, a
decision core buried in an I/O class, currently testable only through the
whole session. Given the A10 signal-sense/warm-up history, this predicate is
exactly the part you want table-testable.

Also: `_retry_delay` (L84) is a third hand-rolled backoff (cf.
`satellite/src/capture.py:43-44`, gluetun restart backoff).

## Direction

Extract `eiscp.py`, `fifo_reader.py`, and a pure `session_health.py`
(staleness predicate); leave AirplaySession as connection + stream loop.
Shrink-on-touch compatible — do it the next time the sidecar is edited.
