## MODIFIED Requirements

### Requirement: Daily metrics pushed to Loki

The system SHALL push one Loki log line per audited date to a stream
labelled `job="radiobox-turn-audit"` (distinct from
`job="systemd-journal"`, so it cannot collide with real journal streams),
containing a JSON object with: `date`, `turns` (total wake events),
`non_commands`, `commands` (`turns - non_commands`), `successes`,
`failures`, `success_rate` (`successes / commands`, `0.0` when
`commands` is `0`), `failure_buckets` (per-sub-bucket counts),
`salvaged_state_changes` (count of turns whose `voice.intent` span has
`state_change.salvaged=true`), `fuzzy_wake_strips` (count of turns whose
post-ASR line has `stripped_fuzzy=true`), and `loki_truncated` (boolean;
`true` when the day's Loki query hit the `query_range` entry cap, so
every other count in the record may be an undercount from an incomplete
join). The object SHALL also contain `wake_to_confirm_ms` and
`wake_to_first_audio_ms`, each an object keyed by dispatch path
(`window1`, `after_boop`, `empty_strip`, `other`, derived as in the
latency-observability offline collector) whose values are `{n, p50,
p95}` in integer milliseconds (`p50`/`p95` `null` when `n` is `0`), plus
a `missing` count of turns lacking the wake or end span for that number;
such turns SHALL NOT be dropped silently. A backfill run SHALL add an additional `source="backfill"` label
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

#### Scenario: Per-path wake latency in the metrics line

- **WHEN** a date has five first-window turns with confirmations, three after-boop turns with confirmations, and one turn with no confirmation span
- **THEN** `wake_to_confirm_ms.window1.n` is `5`, `wake_to_confirm_ms.after_boop.n` is `3`, and `wake_to_confirm_ms.missing` is `1`
- **AND** p50/p95 are nearest-rank percentiles of each path's wake → confirm durations

#### Scenario: Quiet day carries empty per-path blocks

- **WHEN** a date has no turns
- **THEN** `wake_to_confirm_ms` and `wake_to_first_audio_ms` are present, every path is `{"n": 0, "p50": null, "p95": null}` and `missing` is `0`
