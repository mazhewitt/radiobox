# The turn audit counts phantom "turns": spans whose turn_id never belonged to a voice turn (on-demand resolver calls and WhatsApp commands drop the turn_id), plus one day the logs never shipped

Status: code landed 2026-10-01 (Units A + A2 + B), `make test-all` (Fusion VM) and the Loki acceptance re-run of 2026-09-13 / 09-06 outstanding — was: code landed 2026-10-01 (Units A + B), `make test-all` (Fusion VM) and the Loki acceptance re-run of 2026-09-13 / 09-06 outstanding — was: code landed 2026-10-01 (Unit B, turn_audit), Unit A (orchestrator) and the Loki acceptance re-run of 2026-09-13 / 09-06 outstanding — was: ready-for-agent (refined 2026-10-01, Maz + Claude). **No voice turns were dropped.** All 240 rows are explained: 229 are phantoms (turn_id propagation gaps) and 11 are a log-shipping gap. Two units of work, A (orchestrator) and B (turn_audit), are independent and can land in either order; C is optional. Details under "## Refinement 2026-10-01". Original report kept below under "## Original report (2026-09-20)".
Reported: 2026-09-20
Reporter: Maz + Claude (hoisted from `.scratch/m5-ultra-studio-upgrade/01`, "Not fixed by hardware")

## Refinement 2026-10-01

### Population

All 68 NAS reports (`/volume1/docker/radiobox-logs/turn-audit-reports/date=*/turns.ndjson`,
2026-07-24 → 09-30, 1,564 turn rows) contain **240** rows with reason
`no orchestrator activity recorded for this turn_id`; the issue's original
165 was an earlier count. They split cleanly:

| Kind | Rows | Has a wake clip / `wake_confidence`? | What it actually is |
|---|---|---|---|
| Phantom: resolver-only turn_id | ~80 % of 229 | no | on-demand `POST /resolve/candidates` (+ `/resolve/chosen`, `/play/chosen`) sent **without `X-Radiobox-Turn`**; the resolver mints its own id (`resolver/src/index.ts:36`), so its `resolver.tier1/2/3` + `resolver.mpv.first_playing` spans form a turn of their own |
| Phantom: orchestrator-only turn_id | ~20 % of 229 | no | **WhatsApp control-group commands** (`whatsapp_inbound`): no turn scope, so *each span* gets a fresh random id (`orch.tts.confirm` and `orch.resolve` for one "stop" had two different ids) |
| Real wakes, logs never reached Loki | 11 (all 2026-09-06) | yes | Pi lost its route to 192.168.1.x (Studio ASR/Ollama *and* NAS Loki) ~08:00 → 21:33 CEST reboot. The orchestrator **did** handle the turns (`orch.recv ok=false`, "ASR unavailable", spoken error), as the Pi's own journal shows; Alloy logged `error sending batch, will retry` all day and that window never landed in Loki |

Sampled evidence (Loki via the Pi, every phantom id on the day searched across all `radiobox-*` units):
- 2026-08-02: 13 phantoms, 11 resolver-only, 2 orchestrator-only
- 2026-09-13: 37 phantoms, 27 resolver-only, 10 orchestrator-only
- 2026-09-27: 11 phantoms, 11 resolver-only

Worked example (09-27): voice turn `dafaf74d…` ("play the latest More or
Less", bucket `success`) → 09:32:03.334 the orchestrator `POST /resolve/candidates` →
the resolver's spans carry `682b2019…`, which the audit then files as a
separate `non_command`.

### Why the audit's numbers are wrong, not just noisy

`classify.py:176` fires when `not both_bailed and not has_recv`, and a turn
record with **no satellite spans at all** satisfies that trivially. The
original premise ("the satellite emitted `wake.capture` spans that did not
bail") is false: none of the 229 phantoms has a satellite span.
`build_turn_records` (`turns.py:52`) creates a record for **every** turn_id it sees in any span.
So the daily headline counts phantoms as wake events. For example, 09-13's "82 wake events →
39 non-commands" includes 37 phantoms. Every on-demand play and every WhatsApp
command adds a fake non-command, which inflates the denominator and the
non-command rate on exactly the days with the most usage.

Candidates ruled out: the Loki 5000-line cap (no rows are near-cap, and the phantoms
exist in Loki, they just have no satellite counterpart); ANSI-prefixed span
lines; orchestrator restarts.

### Unit A: orchestrator, forward the turn_id on every resolver call

Request builders in `crates/radiobox-orchestrator/src/resolve/` that skip
`with_turn_id_header` (counted 2026-10-01):
- `candidates.rs`: all 3 (`fetch_candidates`, `resolve_chosen`, `play_chosen`). This is the on-demand path and the source of most phantoms.
- `state.rs`: 1 (`playback_state`)
- `schedule.rs`: 1 of 3
- `search.rs`: being deleted by `.scratch/archive/bbc-search-endpoint-missing/01`; ignore it here, or let whichever lands second drop it.

Fix the structure, not the five call sites one by one: route every resolver
request through one helper in `resolve/mod.rs` that always applies
`with_turn_id_header`, so a new module can't forget. Outside a turn
`current_turn_id()` is `None` and the header is simply omitted, which is the
existing behaviour.

Tests (red first): extend `tests/span_propagation.rs`, which already
asserts the header against a stub resolver. Drive a `/listen` (or `/say`)
turn down the **on-demand** path and assert that `/resolve/candidates` and
`/play/chosen` (and `/resolve/chosen` if the path reaches it) receive the
same `X-Radiobox-Turn` as the inbound turn. Load stub bodies with
`resolve::contracts::contract(...)` per CLAUDE.md. Never hand-type a
resolver body.

### Unit A2: WhatsApp inbound opens a turn scope

`whatsapp_inbound` dispatches in the background with no turn scope, so its
spans scatter across random ids. Open one turn_id per inbound message,
using the same task-local scope `/listen` and `/say` use, around the
background dispatch. Test: one inbound command's spans (e.g. `orch.resolve` +
`orch.tts.confirm`) share a single turn_id. This is separate from the audit
fix. It's worth having because WhatsApp commands are currently impossible
to trace. If it turns out to be a tangle, split it into its own issue
instead of blocking A/B.

### Unit B: turn_audit, a turn must start with a wake

- `build_turn_records` / classification: a turn exists only if it has a **wake clip or a satellite
  span** (`wake.capture*`). turn_ids seen only in resolver or orchestrator
  spans are not voice turns. Drop them from the records. Optionally count them in
  metrics as `orphan_span_turn_ids` so a propagation regression stays
  visible; don't put them in a bucket.
- A turn with a clip but **zero spans from any component** goes in a new bucket
  `unobserved` with reason "no logs shipped for this turn (Loki gap)".
  It's excluded from the success-rate denominator and listed in the report
  so a day like 09-06 reads as "logs missing" rather than "11 non-commands".
- Fix the `fetch_day_lines` docstring (`cli.py:118`): Loki `query_range`
  defaults to `direction=backward`, so on truncation the **start** of the day is
  lost, not "turns near the end". Either pass `direction=forward` and keep the docstring, or
  keep backward and correct the docstring.

Tests (`tools/turn_audit/tests/test_turns.py`, `test_classify.py`):
resolver-only spans for an unrelated turn_id produce no record; an
orchestrator-only (WhatsApp-shaped) id produces no record; a clip with no
spans → `unobserved`; a real turn whose resolver spans share its turn_id
(post-Unit-A shape) classifies exactly as before, since the classifier
ignores `resolver.*` stages (verify, don't assume).

### Unit C (optional, human/ops): re-run the history

After B is deployed to the Studio's audit LaunchDaemon, run `radiobox-turn-audit
--backfill 2026-07-24 2026-09-30` so the NAS reports and metrics lose the
phantoms. Loki still held 08-02 and 09-06 data on 2026-10-01, so retention
covers it. The 09-06 logs are gone from Loki for good; they survive only in
the Pi journal (boot -2).

### Acceptance

- Unit A: an on-demand voice play's resolver spans carry the voice turn's id
  (span_propagation test green); `make test-local` + `make test-all` green.
- Unit B: re-running the audit for 2026-09-13 locally (`--no-push-nas
  --no-push-metrics`) reports 0 `no orchestrator activity` rows, and the
  wake-event count drops by the 37 phantoms; 2026-09-06 shows 11 `unobserved`.
- No Pi deploy is needed for B (the audit runs on the Studio). A ships with the next routine deploy.

### Side findings (not in scope; file separately if wanted)

- **Satellite `wake.dispatch` spans always carry `turn_id: ""`** (35/35 on
  the Pi over the last 2 days). The span is emitted outside the turn's id.
  Small satellite fix; it would let the audit see dispatch failures.
- **2026-09-06 network outage**: the Pi lost 192.168.1.x for ~13 h, and every voice
  turn failed with "ASR unavailable" until Maz rebooted it at 21:33. Alloy's WAL did not
  backfill that window into Loki (mechanism not confirmed; Alloy logged no
  explicit drop). This is the same class as `.scratch/pi-wifi-dropoff-and-silence-alert/`;
  add it there as a data point.

## Original report (2026-09-20)

### Symptom

`tools/turn_audit/src/classify.py:176` files a turn as
`non_command: "no orchestrator activity recorded for this turn_id"` when the
satellite emitted `wake.capture` spans that did NOT bail but no `orch.recv`
span shares the `turn_id`. 165 rows all-time (50 dates / 1,157 turns) — 14 %.
Either (a) the satellite POSTed `/listen` and the orchestrator never logged a
turn (dropped request, orchestrator down/restarting, `X-Radiobox-Turn` not
forwarded), or (b) the orchestrator did log it and the audit's join missed it.

### Candidate causes, cheapest first

1. **Loki `query_range` 5000-entry cap** (`tools/turn_audit/src/loki_client.py:21`,
   surfaced as `loki_truncated` in `metrics.py`). Busy days truncate; orchestrator
   spans arrive later in the day than satellite ones, so they are what gets cut.
   Check: are the 165 rows concentrated on dates with `loki_truncated=true`?
2. **Two span line formats** (memory `nas-loki-grafana-log-stack`): orchestrator
   spans are ANSI-prefixed `INFO radiobox.span: {…}`; if the audit's selector
   anchors on `^\{` like the archive exporter does, every orchestrator span is
   invisible to it — but then has_recv would be false for *all* turns, which it
   is not. Still worth a one-line check of the query in `loki_client.py`.
3. **Orchestrator restarts / deploys** — turns during `make update-pi` windows.
   Check: cluster the 165 by hour vs deploy timestamps in the Pi journal.
4. **Genuine drops** — `/listen` timed out on the satellite side before the
   orchestrator opened `orch.recv`. Would show as satellite `listen.post` spans
   with `ok=false` and no orchestrator lines at all.

### The query

```sql
-- from the NAS: DuckDB over the span archive
WITH sat AS (SELECT DISTINCT turn_id, min(coalesce(ts::TIMESTAMP, to_timestamp(t_start_unix_ns/1e9))) t0
             FROM read_json_auto(getenv('RADIOBOX_SPANS')||'/date=*/spans.ndjson', hive_partitioning=true, union_by_name=true)
             WHERE component='satellite' AND stage='wake.capture' GROUP BY turn_id),
     orc AS (SELECT DISTINCT turn_id FROM read_json_auto(getenv('RADIOBOX_SPANS')||'/date=*/spans.ndjson', hive_partitioning=true, union_by_name=true)
             WHERE component='orchestrator')
SELECT date_trunc('day', t0) d, count(*) missing FROM sat WHERE turn_id NOT IN (SELECT turn_id FROM orc) GROUP BY d ORDER BY d;
```
NB the archive excludes ANSI-prefixed orchestrator spans by design (`^\{` selector), so if `orc` is empty the archive is the wrong source and the check must run against Loki directly with `{unit="radiobox-orchestrator.service"} |= "<turn_id>"`.

## Comments

### 2026-10-01 (scratch-loop, opus-implementer + adversarial-critic)

Unit B done test-first. `make test-local` EXIT=0; turn_audit suite 116/116.

- Phantom turns dropped: `turns.build_turn_records` keeps only turn_ids with a wake clip or `wake.capture*` span, before `_attach_by_proximity`; new `turns.orphan_span_turn_ids()`; `cli.run_date` passes the count to metrics.
- New `unobserved` class in `classify.classify_turn` (clip with zero spans, reason "no logs shipped for this turn (Loki gap)"), checked before non_command.
- Metrics: `unobserved` counted in `turns`, excluded from `commands`/`failures`/`success_rate`; `orphan_span_turn_ids` count (not in `turns`).
- Report: `## Unobserved` section + summary count, only when > 0.
- Loki direction: kept backward; corrected `cli.fetch_day_lines` docstring and truncation warning (a truncated day loses its start).
- Spec delta: `openspec/changes/turn-audit-orphan-and-unobserved-turns/` (validates --strict); `openspec/specs/` untouched.
- Tests added: test_turns.py::{test_span_only_turn_id_without_clip_or_wake_capture_is_dropped, test_turn_id_with_wake_capture_span_but_no_clip_is_kept, test_phantom_turn_does_not_steal_text_line_by_proximity, test_orphan_span_turn_ids_lists_dropped_phantoms}; test_classify.py::{test_clip_with_zero_spans_is_unobserved_not_non_command, test_clip_with_only_wake_capture_span_is_still_non_command, test_real_turn_with_resolver_spans_classifies_as_before}; test_metrics.py::{test_unobserved_turns_are_counted_but_kept_out_of_success_rate, test_metrics_default_unobserved_and_orphans_zero}; test_report.py::{test_write_markdown_lists_unobserved_turns, test_write_markdown_omits_unobserved_section_when_none}. Two existing proximity fixtures gained a `wake.capture` span.
- Red first for the right reasons; mutation testing: 11 mutations all red.
- Deferred: Loki acceptance re-run of 2026-09-13 / 09-06 (change task 1.5, human); no end-to-end test of `cli.run_date` orphan count; Unit A (orchestrator) not started.

### 2026-10-01 (scratch-loop, opus-implementer + adversarial-critic) — Unit A

Unit A done test-first. `make test-local` EXIT=0; `cargo test --test span_propagation` 5/5, `--lib resolve::` 40/40.

- New helper `resolve::resolver_request(client, Method, url) -> RequestBuilder` in `resolve/mod.rs` wraps `client.request(...)` in `with_turn_id_header` (now its only caller); header omitted when `current_turn_id()` is None, as before.
- Fixed the five calls that dropped `X-Radiobox-Turn`: candidates.rs (fetch_candidates, resolve_chosen, play_chosen), state.rs (playback_state), schedule.rs (schedules GET).
- Mechanically moved every other resolver call onto the helper: catalog_probe, episodes (header set at build time so the try_clone retry carries it), host_volume, play, playback, schedule, volume, zone. search.rs left alone as asked.
- Tests added: span_propagation::on_demand_resolver_calls_carry_the_inbound_turn_id (contract-backed stub bodies; needs `on_demand_ranking = true` and an Ollama stub returning `content` too); resolve::resolver_request_guard::no_resolver_call_bypasses_resolver_request (fails on bare `client.get/post/put/delete/request(` in resolve/*.rs except search.rs).
- Red first for the right reason (`<absent>` on both routes); mutation testing: 4 mutations all red, restored byte-for-byte.
- No contract or spec change.
- Deferred: `make test-all` (needs the Fusion VM); Loki acceptance re-run (human); pre-existing `cargo fmt --check` drift in http/listen/turn_decision*.rs untouched. A ships with the next routine Pi deploy.

- 2026-10-01 (scratch-loop, opus-implementer + adversarial-critic): Unit A2 — one self-minted turn scope per WhatsApp inbound message. Fixed both critic findings from the previous attempt: (1) `dispatch_and_fanout` now returns `Result<(), &'static str>` (AppError wire kind); `post_whatsapp_inbound` ends `orch.recv` with ok=false + `outcome=<kind>` on failure, ok=true with no outcome on success (same pattern as /say); ▶️/❌ reaction unchanged. `AppError::kind()` widened to `pub(crate)`. Kept orch.recv rather than dropping it: the latency-observability "Missing header is tolerated" scenario needs `turn_id_origin = "self"` and orch.recv is the only span carrying it. (2) Test race fixed with `take_spans_until_recv` (drain until closing orch.recv). Files: `crates/radiobox-orchestrator/src/whatsapp_inbound.rs`, `whatsapp_inbound_tests.rs` (438-line test block moved out — most of the diff), `http/errors.rs`. Tests added: `failed_dispatch_ends_recv_span_not_ok_with_outcome`, `successful_dispatch_ends_recv_span_ok_without_outcome`; `background_dispatch_spans_share_one_turn_id` now uses `take_spans_until_recv`. Red first for the right reason (`left: Bool(true) right: Bool(false)`); mutation testing: 6 mutations all red. Focused suite 15/15 ×3; `make test-local` exit 0. No rebuttals. Ops note: until Unit B turn_audit reaches the Studio, old classify.py counts each WhatsApp orch.recv as a turn (failures now report ok=false). Deferred: `make test-all` (Fusion VM); Loki acceptance re-run (human).
