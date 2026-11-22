# turn-audit Specification

## Purpose
TBD - created by archiving change nightly-turn-audit. Update Purpose after archive.

## Requirements

### Requirement: Nightly and backfillable turn audit run

The system SHALL provide a `turn_audit` CLI (`tools/turn_audit`) that
scores every wake-triggered voice turn from a given date as
`non_command`, `success`, or a bucketed `failure`, invocable either for a
single date (`--date YYYY-MM-DD`) or an inclusive date range
(`--backfill START END`). Each run SHALL be idempotent: re-running an
already-audited date SHALL re-pull only clips missing from the local clip
cache, reuse the transcription cache for already-transcribed clips, and
re-derive the same classification from the same span/log data, so that a
missed night (or several) can be recovered by a plain backfill invocation
with no special-casing. A backfill covering multiple dates SHALL run
every date to completion even if an earlier date in the range fails: a
per-date failure SHALL be logged and SHALL NOT abort the remaining
dates, and the CLI SHALL exit non-zero with a summary of which dates
failed only after every date has been attempted.

An unusable environment is a distinct failure class from a per-date
failure and is exempt from the run-every-date rule. Before attempting any
date, the CLI SHALL verify that the external binaries the run depends on
are resolvable, and on a missing binary SHALL abort immediately with a
dedicated exit code, naming the binary and what requires it. This exists
because the dependency is transitive — `mlx-whisper` decodes every clip by
shelling out to `ffmpeg`, which nothing in the tool calls directly — so its
absence would otherwise surface as a bare `Errno 2` raised from inside the
first transcription, identifying neither the tool that wanted it nor the
reason.

The CLI SHALL also make its own failures visible in Loki, not only its
successes: whenever a date fails, or a preflight check aborts the run, it
SHALL push a line to the same stream the daily metrics line uses, labelled
so that a query over that job can distinguish "ran and found nothing" from
"never ran at all". That push SHALL be best-effort — a failure to emit it
SHALL NOT mask the original error, change the exit code, or abort the
remaining dates.

#### Scenario: Missing external binary aborts before any date is attempted

- **WHEN** the operator runs `radiobox-turn-audit --date 2026-08-01` on a
  host where `ffmpeg` is not installed
- **THEN** the CLI exits with its dedicated preflight exit code, distinct
  from both the per-date-failure code and the bad-invocation code
- **AND** no date is attempted — the run does not reach transcription
- **AND** the error names `ffmpeg` and states what requires it
- **AND** a failure line is pushed to Loki for each requested date, so the
  aborted run is visible to a query rather than silent

#### Scenario: A failed date is visible in Loki, not only on stderr

- **WHEN** a date's run raises and metrics pushing is enabled
- **THEN** a failure line is pushed to the metrics stream identifying the
  date and the error
- **AND** the daily metrics line for a successful date is unchanged
- **WHEN** pushing that failure line itself fails
- **THEN** the original error is still reported, the exit code is
  unchanged, and any remaining dates are still attempted

#### Scenario: Single-date run

- **WHEN** the operator runs `radiobox-turn-audit --date 2026-07-24`
- **THEN** the tool pulls `date=2026-07-24` wake clips from the NAS
  (skipping the pull if the local clip cache already has that date's
  clips), transcribes any clips missing from the transcripts cache,
  joins each turn_id against Loki, classifies every turn, writes a dated
  report, and pushes one daily metrics line to Loki

#### Scenario: Backfill run recovers a gap with no special-casing

- **WHEN** the operator runs `radiobox-turn-audit --backfill 2026-07-20 2026-07-24`
- **THEN** the tool runs the single-date flow once per date in the
  inclusive range, in order

#### Scenario: A failing date does not abort the rest of a backfill

- **WHEN** a backfill covers three dates and the middle date's run raises
  (e.g. a transient NAS/Loki failure)
- **THEN** the tool still attempts the third date
- **AND** the CLI exits non-zero
- **AND** the failure output names which date(s) failed

### Requirement: NAS clip pull via tar-over-ssh

The system SHALL pull a day's wake clips from the NAS
(`/volume1/docker/radiobox-logs/wake-clips/date=<date>/`) using
tar-piped-over-ssh, not `scp` (the NAS's `scp` is broken). The pull
SHALL only be skipped as "already done" when a `.complete` sentinel file
is present in the local date directory, written only after the tar
extraction completes successfully — not merely because clip files exist
there, since a partial pull (network drop mid-stream, killed process)
also leaves clip files behind and must be retried, not trusted.

#### Scenario: Clip pull uses tar over ssh

- **WHEN** the tool needs `date=2026-07-24` clips and the local cache
  doesn't already have a `.complete` sentinel for that date
- **THEN** it runs `ssh <nas_host> "cd <wake-clips root> && tar cf -
  date=2026-07-24"` piped into a local `tar xf -`, landing the clips
  under the local clip-cache root, and writes the `.complete` sentinel
  only after that succeeds

#### Scenario: A partial prior pull is retried, not trusted

- **WHEN** the local date directory has some `*.wav` files but no
  `.complete` sentinel (e.g. a previous pull was interrupted)
- **THEN** the tool re-runs the tar-over-ssh pull rather than treating
  the existing files as a complete day

### Requirement: Ground-truth transcription via the mlx-whisper Python API

The system SHALL transcribe each wake clip's audio with `mlx-whisper`
large-v3 using the Python API (`mlx_whisper.transcribe`), not the CLI —
the CLI derives its output filename from the input filename and breaks on
wake clips' `_c<confidence>` suffix. Transcripts SHALL be cached by clip
filename in a JSON file that persists across runs, so a clip already
transcribed on a prior run (or supplied via a pre-seeded
`--transcripts-cache`) is never re-transcribed.

#### Scenario: Cache hit skips transcription

- **WHEN** a clip's filename is already a key in the transcripts cache
- **THEN** the tool uses the cached text and does not invoke mlx-whisper
  for that clip

#### Scenario: Cache miss transcribes and updates the cache

- **WHEN** a clip's filename is not in the transcripts cache
- **THEN** the tool transcribes it via `mlx_whisper.transcribe(path,
  path_or_hf_repo="mlx-community/whisper-large-v3-mlx", language="en")`
  (language pinned to English so short or noisy clips cannot be
  auto-detected as another language) and writes the result back into the
  cache file

### Requirement: Two-format span parsing

The system SHALL parse `radiobox.span/v1` log lines from both emission
shapes present in the Radiobox log corpus: bare JSON (satellite,
resolver) and JSON embedded after a line prefix (the orchestrator's
`tracing` output, which may additionally carry ANSI colour codes ahead of
the JSON in a raw terminal capture). Both shapes SHALL be handled by the
same parser: locate the first `{` in the line and parse from there;
lines with no embedded JSON object, or JSON that isn't a
`radiobox.span/v1` record, SHALL return no span rather than raise.

#### Scenario: Bare JSON span line parses

- **WHEN** a log line is `{"schema":"radiobox.span/v1","turn_id":"abc",...}`
- **THEN** the parser returns a span with `turn_id="abc"`

#### Scenario: Prefixed and ANSI-coded span line parses the same way

- **WHEN** a log line is `2026-07-24T18:06:05Z <ansi-colour-codes> INFO
  radiobox_orchestrator::http::listen: {"schema":"radiobox.span/v1",...}`
- **THEN** the parser strips everything before the first `{` (including
  the ANSI codes) and returns the same span it would from the bare-JSON
  form

#### Scenario: Non-span line returns no span

- **WHEN** a log line contains no `{` at all, or its embedded JSON's
  `schema` field isn't `radiobox.span/v1`
- **THEN** the parser returns nothing for that line, without raising

### Requirement: Turn_id join across clips, ground truth, and spans/logs

The system SHALL build one turn record per turn_id, joining: the wake
clip (if any) and its parsed filename fields (turn_id, timestamp, wake
confidence), the ground-truth transcript, every `radiobox.span/v1` span
carrying that turn_id, and — since the orchestrator's
`[listen] post-ASR transcript ready` and `[router] turn routed` log
lines don't carry turn_id — those two line types attached to whichever
turn's `voice.asr` (post-ASR line) or `voice.intent` (router line) span
started closest in time, within a bounded window.

#### Scenario: Text log line attaches to the nearest turn by span timestamp

- **WHEN** a `[listen] post-ASR transcript ready` line's Loki timestamp is
  within the join window of exactly one turn's `voice.asr` span start
- **THEN** that line's parsed fields are attached to that turn's record

#### Scenario: Text log line outside every turn's window attaches to nothing

- **WHEN** a text log line's timestamp is farther from every candidate
  turn's anchor span than the join window
- **THEN** it is not attached to any turn record

### Requirement: Turn taxonomy

The system SHALL classify every turn record into exactly one of:
`non_command`, `success`, or a `failure` with one of the sub-buckets
`vad-bail`, `asr-divergence`, `misroute`, `skill-error`, `tts-error`. The
buckets SHALL be checked in this order, first match wins:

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
join). A backfill run SHALL add an additional `source="backfill"` label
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

### Requirement: Full reports stay off Grafana, on the NAS/Studio

The system SHALL write a full per-date report — NDJSON (one record per
turn, including transcripts) and a markdown summary — to a local dated
directory, then push both files to the NAS
(`/volume1/docker/radiobox-logs/turn-audit-reports/date=<date>/`) via the
same tar-over-ssh transport used for the clip pull. Household-speech
transcripts SHALL NEVER be sent to Loki/Grafana — only the aggregate
daily metrics line (which carries no transcript text) goes there, per the
existing wake-clip-corpus and span-archive privacy posture.

#### Scenario: Report files land under a dated NAS directory

- **WHEN** a date's audit completes
- **THEN** `turns.ndjson` and `report.md` exist locally under
  `<report_root>/date=<date>/` and are pushed to
  `/volume1/docker/radiobox-logs/turn-audit-reports/date=<date>/` on the
  NAS

#### Scenario: No transcript text reaches the Loki metrics stream

- **WHEN** the daily metrics line is built
- **THEN** its JSON contains only aggregate counts/rates — no
  `ground_truth`, `raw_transcript`, or other free-text field from any
  turn

### Requirement: Nightly LaunchDaemon on the Mac Studio

The system SHALL provide an Ansible role
(`deploy/ansible/roles/macstudio_turn_audit/`) that installs the
`turn_audit` package and its uv-managed virtual environment on the Mac
Studio and manages a `co.radiobox.turn-audit` LaunchDaemon running the
audit for "yesterday" nightly at a configured time
(`radiobox_turn_audit_hour`/`_minute`, defaulting to 06:30), with
`RunAtLoad=false` (it must not run immediately on every deploy) and
`StandardOutPath`/`StandardErrorPath` under `/usr/local/var/log/`. The
LaunchDaemon SHALL run as the same human macOS account Ansible connects
as (not root), so file ownership under the install/clip-cache/report
directories matches that account. This does NOT by itself give the
LaunchDaemon the NAS tar-over-ssh transport's ssh access: launchd
daemons/agents get no interactive ssh-agent forwarding, so the transport
only works in production if that account has a passphrase-free ssh key
on disk (readable without an agent prompt) that the NAS accepts, and
`HOME` resolves correctly under launchd for `~/.ssh/known_hosts` to be
found. This SHALL be verified explicitly at deploy time (kickstart the
LaunchDaemon once via `launchctl kickstart -k system/<label>` and
confirm the NAS pull/push actually succeeds end-to-end, not just that
the process starts) — it is not exercised by this change, which lands
the role but does not run it.

#### Scenario: LaunchDaemon plist shape

- **WHEN** the role templates the plist
- **THEN** it sets `RunAtLoad` to `false`, a `StartCalendarInterval` with
  the configured hour/minute, a `UserName` matching the configured
  operator account, `--transcripts-cache` pointed at the persistent
  cache path so nightly runs don't re-transcribe already-seen clips, and
  log paths under `/usr/local/var/log/`

#### Scenario: ssh access is verified at deploy time, not assumed

- **WHEN** the role is deployed to the Mac Studio
- **THEN** the operator kickstarts the LaunchDaemon once and confirms
  the NAS clip pull and report push both succeed, since `UserName`
  alone does not guarantee the account has usable non-interactive ssh
  access under launchd

#### Scenario: Role is idempotent

- **WHEN** the role runs twice with no source or config changes
- **THEN** the second run reports no changes and does not bootout/
  bootstrap the LaunchDaemon

### Requirement: Span-stamped courtesy turns are non_command

In addition to the transcript-based courtesy test in the turn taxonomy's `non_command` bucket, a turn whose `orch.recv` span carries `attrs.outcome = "courtesy"` SHALL be classified `non_command` (reason "courtesy phrase (orchestrator pre-claim)") before the text heuristic, the `misroute`/`skill-error` buckets and the ASR-divergence check are evaluated. This trusts the orchestrator's deterministic exact-match verdict for that turn; the transcript-based test remains for turns recorded before the pre-claim shipped.

#### Scenario: A courtesy outcome is a non-command even when the text heuristic misses

- **WHEN** a turn's `orch.recv` span is `ok=true` with `attrs.outcome = "courtesy"`
- **AND** the ground-truth transcript ("cheers") is not matched by the classifier's courtesy text heuristic
- **THEN** the turn is classified `non_command`
- **AND** it is not counted in any failure bucket
