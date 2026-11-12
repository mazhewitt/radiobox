## MODIFIED Requirements

### Requirement: Offline collector and waterfall report

The repository SHALL provide an offline collector script at `scripts/latency-waterfall.py` that reads JSON span lines from one or more sources, joins them by `turn_id`, and produces:

- A per-turn ASCII waterfall view showing each stage as a horizontal bar with name and duration.
- A summary table over the input window showing, per stage: count, p50 (ms), p95 (ms), success rate.
- A line for the two derived headline numbers per turn: `wake → confirmation TTS audible` and `wake → first audio byte`. Both are measured from the start of the turn's earliest live-capture span, `wake.capture` or `wake.capture_after_boop`.
- A summary grouped by dispatch path (`window1`, `after_boop`, `empty_strip`, `other`) showing, per path: count, p50 (ms) and p95 (ms) of `wake → confirmation TTS audible`, plus a count of turns missing the spans needed for that number.

The dispatch path SHALL be derived from existing spans with fixed precedence: `empty_strip` when the turn's `orch.recv` span has the boolean attribute `stripped_empty` set to `true`; otherwise `after_boop` when a `wake.capture_after_boop` span is present; otherwise `window1` when a `wake.capture` span is present; otherwise `other`. The collector's derivation and the turn audit's derivation SHALL both be tested against one shared vector file so they cannot drift.

The collector SHALL accept input via file paths or stdin, SHALL ignore non-span log lines without error, and SHALL use only Python's standard library (no third-party dependencies).

#### Scenario: Collector parses mixed log streams

- **WHEN** the collector is given an input stream containing both `radiobox.span/v1` JSON lines and unrelated log lines
- **THEN** the collector successfully extracts the span lines and ignores the rest
- **AND** does not raise an error on malformed or non-JSON lines

#### Scenario: Collector renders per-turn waterfall

- **WHEN** the collector is given spans for at least one complete turn
- **THEN** it prints a waterfall view labelled with the `turn_id` and each stage name
- **AND** total derived `wake → first audio byte` is shown for that turn

#### Scenario: Collector reports per-stage percentiles

- **WHEN** the collector is given spans for multiple turns
- **THEN** it prints a summary table with one row per stage showing count, p50, p95, and success rate
- **AND** percentiles are computed in milliseconds

#### Scenario: Collector groups wake → confirm by dispatch path

- **WHEN** the collector is given spans for first-window and after-boop turns, plus a turn with no `orch.tts.confirm`
- **THEN** it prints a per-path table with count, p50 and p95 of `wake → confirmation TTS audible` for each path
- **AND** the turn without a confirmation span is counted as missing, not in any path
- **AND** the per-stage summary table is still printed

#### Scenario: Empty-strip is keyed on the stripped_empty attribute

- **WHEN** a turn's `orch.recv` span carries `attrs.stripped_empty = true`
- **THEN** its dispatch path is `empty_strip`, even if it also has a live-capture span
- **AND** an `orch.recv` with `attrs.outcome = "stripped_empty"` but no `stripped_empty` attribute is not classified `empty_strip`
