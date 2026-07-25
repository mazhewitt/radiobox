# Proposal: nightly automated voice-turn audit

## Why

The 2026-07-24 audit (`.scratch/archive/voice-turn-failures-2026-07-24/`, 58%
command success) was entirely manual: pull clips from the NAS by hand,
whisper-large them for ground truth, join each `turn_id` against Loki, and
hand-classify. Issues 01-05 of the voice-reliability programme just shipped
fixes for several of that day's failure clusters (fuzzy wake-prefix strip,
salvaged-state-change announce/undo, spotify search fallback ladder, ...),
but there is still no turn-success metric at all — reliability is measured
by user frustration, and the programme's own pivot tripwire ("plateau
<90%") has no number behind it. This issue automates the audit end to end:
nightly NAS clip pull, mlx-whisper ground truth, Loki span join,
non-command/success/failure classification, a daily Loki metric next to the
existing wake-confidence dashboard, and a full dated report (NDJSON +
markdown, including transcripts) kept off Grafana per the household-speech
privacy posture.

## What Changes

- New capability `turn-audit`: a nightly (and backfillable) job that scores
  every wake-triggered voice turn from the day before as non-command,
  success, or a bucketed failure, and makes both an aggregate daily metric
  and a full per-turn report available.
- New Python package `tools/turn_audit/` (uv-managed, satellite-style flat
  `src/` + `py-modules` manifest): NAS clip pull (tar-over-ssh, matching the
  NAS's broken-scp workaround every other tool in this repo uses),
  mlx-whisper ground truth (Python API only — the CLI breaks on the
  `_c<confidence>` wake-clip filename suffix), a parser for both
  `radiobox.span/v1` line shapes (bare-JSON satellite/resolver spans vs.
  the orchestrator's tracing-line-embedded JSON) plus the two non-span
  orchestrator log lines the classifier needs, a turn_id join, the
  heuristic classifier, NDJSON+markdown report emission, a Loki metrics
  push, and a `--date`/`--backfill` CLI.
- New Ansible role `deploy/ansible/roles/macstudio_turn_audit/` (installs
  the package + uv venv on the Mac Studio, templates a
  `co.radiobox.turn-audit` LaunchDaemon running nightly at 06:30,
  `RunAtLoad=false`), wired into `deploy/ansible/macstudio.yml` as a
  **second, independent play** (not appended to the existing
  `macstudio_asr_server` role list — see "Ansible wiring" below).
- `deploy/test-all.sh`: `tools/turn_audit`'s pytest suite added to
  `run_local()`, same style as the satellite block.

## Capabilities

### Added Capabilities

- `turn-audit`: nightly + backfillable voice-turn success audit, taxonomy,
  metrics stream, and report storage. See
  `specs/turn-audit/spec.md` for the full requirement set.

## Design notes

### Classifier heuristics (v1, no LLM judge)

Per the issue's explicit direction, misroute/success detection is
keyword-and-span heuristics, not an LLM judge — deferred as future work
(see "Future work" below). Order of checks (first match wins):

1. **non-command** — a courtesy phrase ("thank you"/"thanks"), a
   post-ASR transcript that strips down to nothing (wake-phrase-only), or
   a turn_id with no orchestrator activity at all (satellite fired
   `wake.capture` but the orchestrator's `/listen` was never called —
   this happens when both capture windows bail on no-speech and nothing
   downstream ever runs).
2. **failure:vad-bail** — `vad_no_speech_bailed=true` on both
   `wake.capture` and `wake.capture_after_boop`, but the mlx-whisper
   ground truth of the clip (which for a both-bailed turn is the *only*
   audio evidence there is — no ASR ever ran) shows real speech.
3. **failure:asr-divergence** — ground truth materially disagrees with
   prod's own ASR transcript of the same audio (stemmed token-set overlap
   below 0.5). Two guards keep this from over-firing:
   - Only checked when window 1 (not window 2) supplied the audio prod
     actually transcribed — the wake clip holds preroll + window 1 only,
     so a bail-then-recapture turn's ground truth is audio from a
     *different* capture than what prod transcribed, and a mismatch there
     is meaningless (see turn `4daae538`/F4 below).
   - Only checked when the turn did **not** otherwise complete cleanly
     (`orch.recv` not `ok=true`-with-no-outcome). Turn `a24b3580` from the
     backfill is the concrete case: large-v3's clip transcript ("job is
     playing with your phone.") and small.en's own transcript ("good job,
     it was a play radio 4.") disagree completely, yet the turn played
     Radio 4 successfully — a clean `ok=true` recv is stronger evidence
     than a clip-vs-prod ASR mismatch.
4. **failure:misroute** — an unambiguous single-skill command keyword
   (stop/pause/resume/volume/louder/quieter/mute/forward/rewind/seek/skip
   → `playback-control`; timer/alarm/reminder → `timer`; spotify →
   `spotify`; weather → `weather`) appears in the real ASR text (prod
   transcript, falling back to ground truth) but the turn routed to a
   different skill.
5. **failure:skill-error** — `orch.recv`'s `outcome` attr is a known
   app-level error (`unknown_entity`, `validation`, `no_speech`,
   `not_found`, `unreachable`, `internal`, `timeout`).
6. **failure:tts-error** — an `orch.tts.error` span with `ok=false` and no
   clearer upstream cause.
7. **success** — none of the above; `orch.recv` completed `ok=true`.

Courtesy/wake-phrase-only detection also has to account for the
bail-then-recapture case: if window 1 bailed but window 2 recaptured
successfully, the clip's ground truth is preroll + window-1 noise, not
what the orchestrator actually processed, so the courtesy check uses
prod's own transcript there instead of the clip (this is exactly what
turn `4daae538`/F4 needed — its clip transcript is "Thank you, Jarvis."
but the real command was "forward wine, 25 minutes.").

### Span/log join

Satellite and resolver emit `radiobox.span/v1` as bare JSON
(`{"schema":...`); the orchestrator's spans and the two non-span log lines
("[listen] post-ASR transcript ready ...", "[router] turn routed ...")
were expected to sometimes carry a `tracing`-prefix/ANSI-colour preamble
ahead of the JSON in a raw terminal capture, though every line actually
pulled from Loki during this work came through as bare JSON already
(journald appears to strip it). The parser handles both uniformly:
find the first `{` in the line and parse from there, so a prefix (with or
without ANSI) or no prefix at all both work. Spans carry `turn_id`
directly; the two text log lines don't, so they're attached to a turn by
timestamp proximity to that turn's `voice.asr`/`voice.intent` span
(10s window — generous enough to never miss a same-turn line, tight
enough that adjacent turns don't bleed into each other).

### Ansible wiring

`macstudio_asr_server`'s `reload_service.yml` uses
`ansible.builtin.meta: end_play` to skip the launchctl reload when
nothing changed. Appending `macstudio_turn_audit` to the *same* play's
role list would mean an unchanged asr-server role's `end_play` also
skips turn-audit's tasks (and vice versa) — the play, not just the role,
ends. `macstudio.yml` therefore gets a **second play** in the same file
(same target hosts, same become/pre_tasks shape) rather than a second
role in the existing play, so each role's own idempotency skip is
independent. Not run as part of this change — see "Empirical acceptance"
below; the Studio-side deploy is a later phase.

### NAS query limits discovered

The NAS Loki instance caps `query_range` at 5000 entries
(`max_entries_limit_per_query`); an unfiltered day of journal lines across
three units blows past that. The day query adds a `|~
"radiobox.span/v1|post-ASR transcript ready|turn routed"` line filter,
which brought 2026-07-24's query down to 240 matching lines. Also: Loki's
LogQL parser 400s on a backslash-escaped `.` in a regex label matcher
(`unit=~"...\.service"`) even though it's valid RE2 — an unescaped `.`
(any-char) is used instead, since it still matches the literal dot.

The cap can still be hit on a busier day than 2026-07-24's 240 lines, and
Loki's `limit` truncates silently rather than erroring — `cli.fetch_day_lines`
now detects `len(lines) >= MAX_QUERY_LIMIT`, warns on stderr, and threads
a `loki_truncated` flag through to the daily metrics line so a truncated
day is visible in Grafana rather than silently undercounted.

### Critic-review fixes (post-implementation, before this change landed)

A review pass on the first cut of this change found two blockers and
five should-fixes, all addressed before landing (full detail in
`tasks.md` §12):

- **Blocker — dev artifacts on the Studio.** `install_package.yml`
  originally used `ansible.builtin.copy` on the whole `tools/turn_audit/`
  tree, which would have shipped `.venv/` (absolute symlinks into the
  laptop's own Python), `.pytest_cache/`, `__pycache__/` (nested under
  both `src/` and `tests/`), and `*.egg-info` onto the Studio ahead of
  its own `uv sync`. `copy` has no exclude filter, so switched to
  `ansible.posix.synchronize` (rsync) with explicit `--exclude`s,
  `delegate_to: localhost` + `become: false` on the sync task (rsync
  shells out locally over ssh; the play's `become: true` must not apply
  to that local invocation), and a separate remote-side ownership-fixup
  task.
- **Blocker — nightly re-transcription.** The plist never passed
  `--transcripts-cache`, so every nightly run would re-transcribe the
  whole day from scratch. Added `radiobox_turn_audit_transcripts_cache`
  (global, not per-date — the cache is one JSON object keyed by clip
  filename, and filenames already embed their date) and wired it into
  `ProgramArguments`.
- **Should-fixes**: `loki_truncated` flagging (above); the backfill CLI
  loop now catches a per-date exception, logs, continues to the rest of
  the range, and exits non-zero with a summary rather than one bad date
  losing the whole backfill silently; `clips.pull_day_clips`'s
  skip-if-already-pulled check now gates on a `.complete` sentinel
  written only after a successful tar extraction, not on `any(*.wav)`
  (which a partial/interrupted pull also satisfies, and which would then
  never re-trigger); the plist comment, `tasks.md`, and this spec's
  LaunchDaemon requirement were reworded from "inherits ssh keys" (not
  true — launchd grants no ssh-agent) to an explicit deploy-time
  verification step; `classify.py`'s docstring now records that a
  salvaged-but-misrouted turn still buckets as `failure:misroute` (the
  taxonomy scores intent fulfilment, not whether the orchestrator
  recovered gracefully); `.gitignore` gained an entry for
  `tools/turn_audit/src/*.egg-info/`.

### Future work (explicitly deferred, per the issue's v1 scope)

- **No-actionable-intent detection beyond courtesy/wake-phrase-only.**
  Garbled utterances that still got a clean `ok=true` route (e.g. backfill
  turns `613149f3` "Chaco." → routed to skill `maths`, `7b0e8e83` "I am
  Gonzalo Caboto." → routed to skill `bbc`) are classified `success`
  today, though a human would call them non-commands / false wakes. An
  LLM judge (explicitly out of scope for v1 per the issue) or a
  closed-vocabulary "does this look like a real request" heuristic could
  close this gap.
- **Misroute keyword table is hand-maintained and single-skill only.**
  It doesn't cover ambiguous keywords ("play" can mean bbc, spotify, or
  now-playing) or skills without a distinctive keyword.
- Sharing the clip↔span join code with
  `.scratch/wake-false-activation-reduction/02-clip-corpus-labelling-and-eval.md`
  once that issue is unblocked (it's currently `needs-info`, blocked on
  corpus accumulation) — no shared module exists yet to extract into.

## Empirical acceptance — 2026-07-24 backfill vs. the manual audit

Run from the laptop (Apple silicon) against real Loki
(`http://192.168.1.9:3100`) and the locally-cached 2026-07-24 clip corpus +
transcripts cache (`--no-push-metrics` off, i.e. metrics *were* pushed,
labelled `source="backfill"`; report pushed to the NAS via the same
tar-over-ssh transport used for the clip pull):

```
uv run python -m cli --date 2026-07-24 \
  --clip-cache-root <local clip cache> \
  --report-root <local report root> \
  --transcripts-cache <cached transcripts.json> \
  --source-label backfill
```

| | Manual audit (2026-07-24) | Automated backfill |
|---|---|---|
| Wake events | 30 | 34 |
| Commands | 24 | 30 |
| Non-commands | 6 | 4 |
| Successes | 14 | 18 |
| Failures | 10 | 12 |

All 10 of the manual audit's named failures (F1-F10) appear in the
automated output, bucketed reasonably:

| Turn | Manual finding | Auto bucket |
|---|---|---|
| F1 `911ce25a` | VAD no-speech bail, "Jarvis resume" ignored | `vad-bail` ✓ |
| F2 `a647afb8` | ASR ate wake word → `unknown_entity` | `misroute` (keyword "resume" vs. routed skill `llm_fallthrough`) |
| F3 `8371d0e1` | "resume playing" answered as now-playing | `misroute` (keyword "resume" vs. routed skill `now-playing`) ✓ |
| F4 `4daae538` | "forward 25 minutes" started a timer | `misroute` (keyword "forward" vs. routed skill `timer`) ✓ |
| F5 `9b6bf646` | retry: timer intent error spoken | `skill-error` (`outcome=no_speech`) |
| F6 `9ab74a74` | spotify track → `unknown_entity` | `skill-error` (`outcome=unknown_entity`) ✓ |
| F7 `0b15e7a1` | "increase volume" misrouted to bbc | `misroute` (keyword "volume" vs. routed skill `bbc`) ✓ |
| F8 `0b112f9a` | phantom-timer "stop" ignored (VAD bail) | `vad-bail` ✓ |
| F9 `4acf1229` | "stop playing" ignored (VAD bail ×2) | `vad-bail` ✓ |
| F10 `46b8ec0c` | "play Spotify" → validation error | `skill-error` (`outcome=validation`) ✓ |

F2/F5 land in an adjacent bucket to the manual prose (misroute vs. the
manual's "ASR ate the wake word" framing for F2; skill-error vs. the
manual's "timer intent error" framing for F5) but are the same underlying
turn, correctly flagged as a failure — the taxonomy's buckets are
coarser than a human's free-text description by design.

**Explained deviations** (10/10 known failures matched; the counts above
differ for these reasons):

- **+4 wake events (34 vs. 30):** two are turn_ids visible in Loki spans
  with no corresponding clip at all (`4ac06b39`, `4da0e8f7`) — genuine
  wake-detector fires where `wake_clips.save()` had nothing to write
  (empty preroll+capture), invisible to a clip-folder-driven manual
  audit. Classified `non_command` (no orchestrator activity). The other
  two are the "Thank you." both-VAD-bailed turns (`4472e635`,
  `a25df7b3`) where large-v3 hallucinated courtesy text from
  near-silence — same non-command classification as the manual audit,
  just via the courtesy-phrase check on the (in this case reliable,
  since both windows bailed) clip ground truth.
- **+2 failures beyond the 10 (`0943d282` "and put" → `vad-bail`,
  `98ded363` "Thank you."/prod "- yes." → `skill-error`
  `outcome=no_speech`):** the manual audit called both non-commands on
  human judgement (garbled, clearly not a real request); the automated
  classifier trusts the span-level VAD-bail/error-outcome signal, which
  is present and real for both. This is the "no-actionable-intent
  detection" gap noted under Future work above.
- **+4 successes beyond the 14 (`a24b3580`, `f8c9b2e6`, `613149f3`,
  `7b0e8e83`):** `a24b3580`/`f8c9b2e6` are the `recv_looks_clean` guard
  working as intended (clip ground truth diverges from prod transcript,
  but the turn completed cleanly); `613149f3`/`7b0e8e83` are the same
  no-actionable-intent gap as above, on the success side instead of the
  failure side (garbled utterance, but the skill it landed on happened to
  return `ok=true`).

**Metrics push verified by querying it back**: the final backfill run
pushed (labels `job="radiobox-turn-audit", date="2026-07-24",
source="backfill"`):

```json
{"date": "2026-07-24", "turns": 34, "non_commands": 4, "commands": 30,
 "successes": 18, "failures": 12, "success_rate": 0.6,
 "failure_buckets": {"vad-bail": 4, "asr-divergence": 0, "misroute": 4,
                      "skill-error": 4, "tts-error": 0},
 "salvaged_state_changes": 0, "fuzzy_wake_strips": 0}
```

confirmed present via
`{job="radiobox-turn-audit", date="2026-07-24", source="backfill"}`
against the live NAS Loki. `salvaged_state_changes`/`fuzzy_wake_strips`
are both 0 for this date because it predates the issues 03/04 fixes that
introduced those signals (`stripped_fuzzy`/`state_change.salvaged`); the
classifier and metrics already read both fields, so a post-fix day will
populate them.

Report pushed to the NAS at
`/volume1/docker/radiobox-logs/turn-audit-reports/date=2026-07-24/`
(`report.md`, `turns.ndjson`) via the same tar-over-ssh transport as the
clip pull, confirmed present with an `ssh ... ls`.

## Impact

- **Code**: new `tools/turn_audit/` package (no production runtime
  dependency — reads Loki/NAS, doesn't touch the orchestrator/satellite
  code paths).
- **Infra**: new Mac Studio LaunchDaemon (`co.radiobox.turn-audit`), not
  yet deployed — this change lands the Ansible role and plist template
  only; the Studio-side `make deploy-macstudio` run is a later phase per
  the triage decision.
- **Privacy**: full reports (including household-speech transcripts) stay
  on the NAS/Studio, same posture as the wake-clip corpus and span
  archive; only the daily aggregate metric (no transcript text) goes to
  Loki/Grafana.
- **No changes to any existing capability** — this is purely additive
  observability tooling.
