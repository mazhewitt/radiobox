## MODIFIED Requirements

### Requirement: Turn_id join across clips, ground truth, and spans/logs

The system SHALL build one turn record per turn_id that has a wake clip
or a satellite capture span (`wake.capture` / `wake.capture_after_boop`),
joining: the wake clip (if any) and its parsed filename fields (turn_id, timestamp, wake
confidence), the ground-truth transcript, every `radiobox.span/v1` span
carrying that turn_id, and — since the orchestrator's
`[listen] post-ASR transcript ready` and `[router] turn routed` log
lines don't carry turn_id — those two line types attached to whichever
turn's `voice.asr` (post-ASR line) or `voice.intent` (router line) span
started closest in time, within a bounded window. A turn_id seen only on
other components' spans (orchestrator/resolver; a turn_id propagation
phantom, not a wake event) SHALL NOT produce a turn record, and SHALL be
dropped before the text-line proximity join so it cannot capture a real
turn's post-ASR or router line.

#### Scenario: Text log line attaches to the nearest turn by span timestamp

- **WHEN** a `[listen] post-ASR transcript ready` line's Loki timestamp is
  within the join window of exactly one turn's `voice.asr` span start
- **THEN** that line's parsed fields are attached to that turn's record

#### Scenario: Text log line outside every turn's window attaches to nothing

- **WHEN** a text log line's timestamp is farther from every candidate
  turn's anchor span than the join window
- **THEN** it is not attached to any turn record

#### Scenario: Span-only turn_id with no clip and no wake.capture span produces no turn record

- **WHEN** a turn_id appears only on `orch.*` / `voice.*` / `resolver.*`
  spans, with no wake clip and no `wake.capture*` span
- **THEN** no turn record is built for it, and it is counted only in the
  daily metrics' `orphan_span_turn_ids`

#### Scenario: A satellite capture span alone is enough to make a turn

- **WHEN** a turn_id has a `wake.capture` or `wake.capture_after_boop`
  span but no wake clip
- **THEN** a turn record is built for it

### Requirement: Turn taxonomy

The system SHALL classify every turn record into exactly one of:
`unobserved`, `non_command`, `success`, or a `failure` with one of the
sub-buckets `vad-bail`, `asr-divergence`, `misroute`, `skill-error`,
`tts-error`. The buckets SHALL be checked in this order, first match wins:

0. **unobserved** — the turn has a wake clip but zero spans from any
   component (no logs shipped for it: a Loki gap), reason "no logs
   shipped for this turn (Loki gap)". It is listed in the report and
   excluded from the success-rate denominator.
1. **non_command** — the turn's ground truth (or, when window 1 of the
   wake capture bailed on no-speech and window 2 recaptured
   successfully, the turn's own prod ASR transcript instead of the
   unreliable clip ground truth) is a courtesy phrase ("thank
   you"/"thanks"); OR the post-ASR line's stripped transcript has no
   content tokens left (wake-phrase-only); OR the turn's window 1 and
   window 2 did not both bail on no-speech AND the orchestrator has no
   recorded activity (no `orch.recv` span) for the turn_id at all.
2. **failure:vad-bail** — `vad_no_speech_bailed=true` on both
   `wake.capture` and `wake.capture_after_boop`, AND the ground-truth
   transcript of the clip (window 1's audio, the only audio evidence
   available for a both-bailed turn) has content tokens beyond wake-word
   noise.
3. **failure:asr-divergence** — checked only when window 1 did not bail
   (so the clip's ground truth and prod's transcript are of the same
   audio) and the turn did not otherwise complete cleanly (`orch.recv`
   is absent, `ok=false`, or carries an `outcome`); a stemmed
   token-overlap ratio between ground truth and the prod transcript
   below 0.5 flags this bucket.
4. **failure:misroute** — an unambiguous single-skill command keyword
   present in the real ASR text (prod transcript, or ground truth when
   no prod transcript is available) implies a different skill than the
   one the turn actually routed to.
5. **failure:skill-error** — the `orch.recv` span's `outcome` attribute
   is a known application-level error value.
6. **failure:tts-error** — an `orch.tts.error` span with `ok=false` is
   present and no clearer upstream cause (asr-divergence, misroute,
   skill-error) was found.
7. **success** — none of the above matched, and `orch.recv` completed
   `ok=true`.

#### Scenario: VAD-bail failure requires audible speech in the clip

- **WHEN** both `wake.capture` and `wake.capture_after_boop` report
  `vad_no_speech_bailed=true`
- **AND** the clip's ground-truth transcript has content beyond wake-word
  noise (e.g. "Jarvis stop")
- **THEN** the turn is classified `failure:vad-bail`

#### Scenario: Both-windows bail with no audible speech is a non-command

- **WHEN** both capture windows bail on no-speech
- **AND** the clip's ground-truth transcript has no content tokens at all
- **THEN** the turn is classified `non_command`, not `failure:vad-bail`

#### Scenario: ASR-divergence is not checked across a bail-then-recapture boundary

- **WHEN** window 1 bailed on no-speech and window 2 recaptured the
  actual command
- **THEN** the classifier does not compare the clip's (window-1-only)
  ground truth against prod's (window-2) transcript for the
  asr-divergence bucket, since they are transcripts of different audio

#### Scenario: A clean routed outcome overrides an ASR-divergence signal

- **WHEN** the clip's ground truth and prod's transcript disagree
  materially
- **AND** the turn's `orch.recv` span is `ok=true` with no `outcome`
  attribute set
- **THEN** the turn is not classified `failure:asr-divergence` (it falls
  through to `success`, absent any other failure signal)

#### Scenario: Misroute flags a keyword/skill mismatch

- **WHEN** the real ASR text contains an unambiguous command keyword
  (e.g. "volume")
- **AND** the turn routed to a skill other than that keyword's expected
  skill (e.g. `bbc` instead of `playback-control`)
- **THEN** the turn is classified `failure:misroute`

#### Scenario: Clip with zero spans from any component is unobserved, not non_command

- **WHEN** a turn has a wake clip but no span from any component
- **THEN** it is classified `unobserved` with reason "no logs shipped for
  this turn (Loki gap)", not `non_command`

#### Scenario: A clip with satellite spans but no orchestrator activity is still a non-command

- **WHEN** a turn has a wake clip and a `wake.capture` span that did not
  bail, but no `orch.recv` span
- **THEN** it is classified `non_command`

### Requirement: Daily metrics pushed to Loki

The system SHALL push one Loki log line per audited date to a stream
labelled `job="radiobox-turn-audit"` (distinct from
`job="systemd-journal"`, so it cannot collide with real journal streams),
containing a JSON object with: `date`, `turns` (total wake events),
`non_commands`, `unobserved` (count of `unobserved` turns; included in
`turns`), `commands` (`turns - non_commands - unobserved`), `successes`,
`failures`, `success_rate` (`successes / commands`, `0.0` when
`commands` is `0`), `failure_buckets` (per-sub-bucket counts),
`salvaged_state_changes` (count of turns whose `voice.intent` span has
`state_change.salvaged=true`), `fuzzy_wake_strips` (count of turns whose
post-ASR line has `stripped_fuzzy=true`), and `loki_truncated` (boolean;
`true` when the day's Loki query hit the `query_range` entry cap, so
every other count in the record may be an undercount from an incomplete
join), and `orphan_span_turn_ids` (count of span-only turn_ids dropped by
the turn_id join; not turns, so not included in `turns`). A backfill run SHALL add an additional `source="backfill"` label
on the pushed line so dashboards/queries can distinguish backfilled
metrics from the nightly job's own pushes without the label.

#### Scenario: Daily metrics line shape

- **WHEN** a date's audit completes with 30 turns, 6 non-commands, 14
  successes, and 10 failures (4 vad-bail, 3 misroute, 3 skill-error)
- **THEN** the pushed line's JSON includes `"turns": 30, "non_commands":
  6, "commands": 24, "successes": 14, "failures": 10, "success_rate":
  0.5833, "failure_buckets": {"vad-bail": 4, "misroute": 3, "skill-error":
  3, "asr-divergence": 0, "tts-error": 0}`

#### Scenario: Zero commands does not divide by zero

- **WHEN** a date has turns but every one of them is a non-command
- **THEN** `commands` is `0` and `success_rate` is `0.0`, not an error

#### Scenario: Backfill runs are labelled distinctly from nightly runs

- **WHEN** the operator runs a backfill with `--source-label backfill`
- **THEN** the pushed metrics line carries `source="backfill"` in
  addition to the standard `job`/`date` labels

#### Scenario: A truncated Loki query is flagged, not silently trusted

- **WHEN** a date's Loki query returns exactly the `query_range` entry
  cap's worth of lines
- **THEN** the tool logs a warning to stderr
- **AND** the pushed metrics line's `loki_truncated` field is `true`

#### Scenario: Unobserved turns are counted but kept out of the success rate

- **WHEN** a date has 5 turns: 1 non-command, 1 success, 1 misroute
  failure and 2 unobserved
- **THEN** the pushed line's JSON includes `"turns": 5, "unobserved": 2,
  "commands": 2, "failures": 1, "success_rate": 0.5`
