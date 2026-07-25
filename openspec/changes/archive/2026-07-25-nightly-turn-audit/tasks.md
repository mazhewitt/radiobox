## 1. Span/log parsing (TDD)

- [x] 1.1 `tools/turn_audit/tests/test_span_parse.py`: bare-JSON satellite
      span, bare-JSON orchestrator span, a tracing-prefixed + ANSI-coded
      span line, non-span lines, `[listen] post-ASR transcript ready`
      (plain and with `stripped_fuzzy`/`fuzzy_removed`), `[router] turn
      routed`.
- [x] 1.2 `tools/turn_audit/src/span_parse.py`: `parse_span_line`,
      `parse_post_asr_line`, `parse_router_line`.
- [x] 1.3 `uv run pytest tests/test_span_parse.py -q` green.

## 2. Clip parsing + NAS transport (TDD)

- [x] 2.1 `tools/turn_audit/tests/test_clips.py` +
      `tests/test_nas_transport.py`: clip filename parsing, `list_clips`
      sort/filter, and tar-over-ssh pull/push against a fake local `ssh`
      script (no real network in unit tests).
- [x] 2.2 `tools/turn_audit/src/clips.py`, `src/nas_transport.py`.
- [x] 2.3 `uv run pytest tests/test_clips.py tests/test_nas_transport.py -q`
      green.

## 3. mlx-whisper transcription + cache (TDD)

- [x] 3.1 `tools/turn_audit/tests/test_transcribe.py`: cache hit/miss,
      cache update, no-cache-path always-transcribe, malformed/missing
      cache file. Injected `transcribe_fn` so no real mlx_whisper import
      is needed in unit tests.
- [x] 3.2 `tools/turn_audit/src/transcribe.py`: `mlx_whisper` import
      deferred to first use (optional `transcribe` extra, Apple-silicon
      only) so the package imports cleanly everywhere else.
- [x] 3.3 `uv run pytest tests/test_transcribe.py -q` green.

## 4. Loki client (TDD)

- [x] 4.1 `tools/turn_audit/tests/test_loki_client.py`: `query_range`
      flattening/sorting against a fake session, `push_line` stream body
      shape.
- [x] 4.2 `tools/turn_audit/src/loki_client.py`.
- [x] 4.3 `uv run pytest tests/test_loki_client.py -q` green.

## 5. Turn join (TDD)

- [x] 5.1 `tools/turn_audit/tests/test_turns.py`: clip+span+text-line
      join by turn_id, text-line timestamp-proximity attach (in-window,
      out-of-window, nearest-of-several-turns).
- [x] 5.2 `tools/turn_audit/src/turns.py`: `TurnRecord`,
      `build_turn_records`.
- [x] 5.3 `uv run pytest tests/test_turns.py -q` green.

## 6. Classifier (TDD)

- [x] 6.1 `tools/turn_audit/tests/test_classify.py`: courtesy,
      wake-phrase-only, no-activity, vad-bail (with/without audible
      speech), asr-divergence (checked/not-checked when window 1 bailed;
      not flagged when the turn cleanly succeeded; tolerant of minor
      word-form variance via stemming), misroute (keyword vs. skill
      mismatch, including a seek-routed-to-timer case), skill-error,
      tts-error, success, `state_change.salvaged` visible on the record.
- [x] 6.2 `tools/turn_audit/src/classify.py`: `classify_turn` and the
      ordered check pipeline described in `proposal.md`.
- [x] 6.3 `uv run pytest tests/test_classify.py -q` green.

## 7. Metrics + report (TDD)

- [x] 7.1 `tools/turn_audit/tests/test_metrics.py`: shape, success-rate
      divide-by-zero guard, empty day.
- [x] 7.2 `tools/turn_audit/tests/test_report.py`: NDJSON record shape,
      one-line-per-record NDJSON, markdown summary+failures+non-commands,
      dated subdir layout.
- [x] 7.3 `tools/turn_audit/src/metrics.py`, `src/report.py`.
- [x] 7.4 `uv run pytest tests/test_metrics.py tests/test_report.py -q`
      green.

## 8. CLI + packaging manifest guard

- [x] 8.1 `tools/turn_audit/src/cli.py`: `--date`/`--backfill`, wires
      clips → transcribe → Loki fetch/join → classify → report → NAS
      push → Loki metrics push. Day query uses a line filter (`|~
      "radiobox.span/v1|post-ASR transcript ready|turn routed"`) to stay
      under the NAS Loki instance's 5000-entry `query_range` cap.
- [x] 8.2 `tools/turn_audit/tests/test_packaging_manifest.py`: same
      py-modules guard as `satellite/tests/test_packaging_manifest.py`.
- [x] 8.3 `tools/turn_audit/pyproject.toml`: `radiobox-turn-audit`
      package, satellite-style flat `src/` + `py-modules`, `transcribe`
      optional extra for `mlx-whisper`.
- [x] 8.4 `uv sync && uv run pytest tests/ -q` green (49 tests).

## 9. Empirical backfill acceptance (mandatory, run from the laptop)

- [x] 9.1 Backfill 2026-07-24 against real Loki
      (`http://192.168.1.9:3100`) + the locally-cached clip corpus and
      transcripts cache.
- [x] 9.2 Compare against `.scratch/archive/voice-turn-failures-2026-07-24/`:
      all 10 named failures (F1-F10) present with defensible buckets;
      deviations in wake-event/command/non-command/success counts
      explained in `proposal.md`'s "Empirical acceptance" section.
- [x] 9.3 Fixed two real bugs the backfill surfaced: `KEYWORD_EXPECTED_SKILL`
      used `playback_control` (underscore) against the real skill id
      `playback-control` (hyphen), inflating misroute false positives
      12x; the courtesy/non-command check used the clip's ground truth
      even when window 1 bailed and window 2 recaptured the real command
      from different audio, misclassifying turn `4daae538`/F4 as a
      non-command.
- [x] 9.4 Pushed the backfill metrics line with `source="backfill"` label
      and verified by querying it back from Loki.
- [x] 9.5 Pushed the report (NDJSON + markdown) to the NAS via
      tar-over-ssh and verified the files landed with `ssh ... ls`.

## 10. Ansible role + wiring (NOT run — Studio-side deploy is a later phase)

- [x] 10.1 `deploy/ansible/roles/macstudio_turn_audit/`: install_package
      (uv presence check, `ansible.posix.synchronize` (rsync) of package
      source excluding `.venv`/`.pytest_cache`/`__pycache__`/`*.egg-info`
      — see task 12.1, `uv sync --extra transcribe`, idempotency fact),
      install_plist (template), reload_service (bootout/bootstrap,
      skip-when-unchanged), mirroring `macstudio_asr_server`'s structure.
- [x] 10.2 `templates/co.radiobox.turn-audit.plist.j2`: LaunchDaemon,
      `UserName` = the Ansible-connecting human user (not root, so
      file ownership under the install/clip-cache/report dirs matches —
      see task 12.4 for what this does and does NOT imply about ssh),
      `StartCalendarInterval` 06:30, `RunAtLoad=false`, logs to
      `/usr/local/var/log/`.
- [x] 10.3 `deploy/ansible/macstudio.yml`: wired as a **second play** (not
      appended to `macstudio_asr_server`'s role list) — that role's
      `reload_service.yml` uses `meta: end_play` to skip its own
      launchctl reload when unchanged, which would also skip a role
      listed after it in the same play. Documented in `proposal.md`.
- [x] 10.4 `deploy/ansible/inventory/group_vars/mac_studios.yml`: new
      `radiobox_turn_audit_*` vars, including
      `radiobox_turn_audit_transcripts_cache` (task 12.2) (value-only
      group_vars addition — no `test-from-scratch-deployment` run
      required per repo convention).
- [x] 10.5 `ansible-playbook --syntax-check` and `--list-tasks` against
      `macstudio.yml` confirm both plays resolve correctly and
      independently. **Not deployed** (`make deploy-macstudio` not run)
      — explicitly out of scope for this change per the triage decision.

## 11. Test-all wiring + verification

- [x] 11.1 `deploy/test-all.sh`: `run_local()` runs
      `tools/turn_audit`'s pytest suite, same style as the satellite
      block.
- [x] 11.2 `make test-local` exit 0.
- [x] 11.3 `openspec validate nightly-turn-audit --strict`.

## 12. Critic-review fixes (post-implementation, before this change lands)

- [x] 12.1 **Blocker**: `install_package.yml`'s `ansible.builtin.copy` of
      the whole `tools/turn_audit/` tree would have shipped the laptop's
      dev artifacts (`.venv/` with absolute symlinks into the laptop's
      own Python, `.pytest_cache/`, `__pycache__/` nested under both
      `src/` and `tests/`, `*.egg-info`) onto the Studio ahead of `uv
      sync`. `copy` has no exclude filter, so restricting to an explicit
      fileset wasn't enough on its own (the nested `__pycache__`/
      `egg-info` live *inside* `src/`/`tests/`) — switched to
      `ansible.posix.synchronize` (rsync, already available:
      `ansible-galaxy collection list` confirmed `ansible.posix 2.2.0`)
      with `--exclude` for all four, `delegate_to: localhost` +
      `become: false` on the sync task itself (rsync shells out locally
      over ssh; inheriting the play's `become: true` would try to sudo
      the *local* rsync invocation), and a separate `become: true`
      ownership-fixup task for the remote side. Re-verified with
      `--syntax-check` + `--list-tasks` only, not run.
- [x] 12.2 **Blocker**: the plist never passed `--transcripts-cache`, so
      the deployed nightly job would re-transcribe the whole day's clips
      on every run, defeating the cache-hit idempotency
      `tools/turn_audit/src/transcribe.py` already has. Confirmed the
      cache is a single JSON object keyed by clip filename (not
      per-date — filenames already embed their date via the leading
      timestamp), so a global persistent path is correct. Added
      `radiobox_turn_audit_transcripts_cache` group_var
      (`{{ clip_cache_root }}/transcripts-cache.json`) and threaded it
      into the plist's `ProgramArguments`.
- [x] 12.3 **Should-fix**: Loki's `query_range` `limit` silently
      truncates rather than erroring when a day has more matching lines
      than the cap. `cli.fetch_day_lines` now detects
      `len(lines) >= MAX_QUERY_LIMIT`, logs a stderr warning, and
      returns a `truncated` flag threaded through to the daily metrics
      line as `loki_truncated` (so a truncated day is visibly flagged in
      Grafana, not silently undercounted). Tests:
      `tests/test_cli.py::test_fetch_day_lines_truncated_at_limit`,
      `::test_fetch_day_lines_not_truncated_below_limit`,
      `tests/test_metrics.py::test_build_metrics_loki_truncated_flag_propagates`.
- [x] 12.4 **Should-fix**: `cli.main`'s backfill loop now runs each date
      through a new `run_dates` helper that catches per-date exceptions,
      logs and continues to the next date, and returns the list of
      failed dates; `main` exits `1` with a summary line when any date
      failed (`0` only if every date succeeded). Tests:
      `tests/test_cli.py::test_run_dates_continues_past_a_failing_date`,
      `::test_run_dates_all_succeed_returns_empty_failed_list`,
      `::test_main_returns_nonzero_and_summarizes_failed_dates`.
- [x] 12.5 **Should-fix**: `clips.pull_day_clips` gated its skip-if-
      already-pulled check on `any(dest.glob("*.wav"))`, which a partial
      pull (network drop mid-tar-stream) also satisfies — nothing would
      ever re-trigger the pull once *some* clips existed, silently
      running the audit against an incomplete day forever. Added a
      `.complete` sentinel file, written only after
      `nas_transport.pull_dir` returns successfully; the skip check now
      gates on the sentinel, not the glob. Tests:
      `tests/test_clips.py::test_pull_day_clips_skips_pull_when_sentinel_present`,
      `::test_pull_day_clips_repulls_partial_extraction_missing_sentinel`,
      `::test_pull_day_clips_writes_sentinel_after_successful_pull`.
- [x] 12.6 **Should-fix**: the plist template's and this file's original
      wording ("inherits that user's ssh keys/known_hosts") overstated
      what `UserName` actually buys — launchd daemons/agents get no
      ssh-agent forwarding, so the NAS tar-over-ssh transport only works
      if the account has a passphrase-free key on disk the NAS accepts
      and `HOME` resolves for `~/.ssh/known_hosts` under launchd. Not a
      code fix (nothing to test without a real Studio) — reworded the
      plist comment into an explicit deploy-time verification step
      (`launchctl kickstart -k system/<label>`, then confirm the NAS
      pull/push actually succeeds, not just that the process starts) and
      updated this file + `specs/turn-audit/spec.md` to match. The
      Studio-side deploy phase of this loop exercises it for real.
- [x] 12.7 **One-liners**: `classify.py`'s module docstring now records
      the taxonomy decision that a salvaged-but-misrouted turn still
      buckets as `failure:misroute` (misroute is checked before
      skill-error/tts-error in the pipeline regardless of whether
      `voice.intent`'s `state_change.salvaged` fired — the taxonomy
      scores intent fulfilment, not whether the orchestrator recovered
      gracefully from a bad route). Added
      `tools/turn_audit/src/*.egg-info/` to `.gitignore` so a future
      `git add -A` can't sweep the local `uv sync` build artifact in.
