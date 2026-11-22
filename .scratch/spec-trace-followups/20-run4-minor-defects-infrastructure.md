# Eight minor defects in observability, packaging and the verifier

Status: ready-for-agent — unit 8 landed 2026-11-22; remaining: unit 1 (unit 1 not for the loop) — was: ready-for-agent — unit 7 landed 2026-11-22; remaining: units 1, 8 (unit 1 not for the loop) — was: ready-for-agent — unit 6 landed 2026-11-22; remaining: units 1, 7, 8 (unit 1 not for the loop) — was: ready-for-agent — units 2, 3, 4, 5 landed 2026-11-22; remaining: units 1, 6, 7, 8 — was: ready-for-agent — units 2, 3, 4 landed 2026-11-22; remaining: units 1, 5, 6, 7, 8 — was: ready-for-agent — units 2, 3 landed 2026-11-22; remaining: units 1, 4, 5, 6, 7, 8 (2026-11-22 — eight independent units, each specified; do one per iteration. Unit 1 is NOT for the loop, see its note)
Priority: low (none changes what a listener hears)
Reported: 2026-11-22
Reporter: claude (spec-trace run 4, `.scratch/spec-traceability/runs/run4-keepalive-and-infra-a/`)

In each unit the spec is already right and the code does not do it. Do not
edit `openspec/specs/` from this ticket. Evidence for each is in the
`verdicts.json` of the capability's chunk (rows with `"verdict": "defect"`).

For every unit: failing test first, mutation-test it, then tag the test with
the scenario ID and record it with `python3 scripts/spec_trace.py apply` and
`promote --method mutation`
(`.scratch/spec-traceability/03-spec-trace-tool-interface.md`).

## Unit 1 — schema validation errors do not use the typed error envelope

**Not for the scratch loop:** it changes a resolver response body, so the
`contracts/resolver/` fixtures and the orchestrator's `resolve::*` types move
with it (`CLAUDE.md`, "Resolver ↔ orchestrator contract").

Scenario `content-resolution-service/validation-errors-return-http-400`:
invalid JSON, a missing `kind` or `name`, or an unknown `kind` should give 400
with `error.kind: "validation"` and a message naming the field. Fastify's
schema and parse errors are rethrown to its default handler
(`resolver/src/errorMapping.ts:101`), so the body is
`{ statusCode, error: "Bad Request", message }`; the typed envelope is only
reachable for a blank `name` (`resolver/src/resolveRoute.ts:73`). Map Fastify
validation errors to the typed envelope. Check what the orchestrator does with
the current body first (`crates/radiobox-orchestrator/src/resolve/errors.rs:54`).

## Unit 2 — `turn_id_origin` is not on every span when the header is missing

Scenario `latency-observability/missing-header-is-tolerated-not-rejected`:
every span should carry `attrs.turn_id_origin = "self"` when `X-Radiobox-Turn`
is absent. The resolver computes the origin (`resolver/src/index.ts:38`) but
`withSpan` never writes it (`resolver/src/span.ts:58`); the orchestrator tags
only `orch.recv` (`crates/radiobox-orchestrator/src/http/listen/mod.rs:148`).
Two sub-steps, resolver then orchestrator.

## Unit 3 — `voice.asr` `transcript_len` counts bytes, not characters

Scenario `latency-observability/asr-span-emitted-on-every-listen`.
`crates/radiobox-orchestrator/src/http/listen/asr.rs:156` uses
`r.transcript.len()`. Use `chars().count()`; test with a non-ASCII transcript.

## Unit 4 — `resolver.mpv.first_playing` reports `ok: true` on a timeout

Scenario `latency-observability/first-playing-span-captures-playback-start-latency`:
`ok` is false when the playback-start poll times out.
`resolver/src/firstPlaying.ts:73` returns normally on the 10 s timeout inside
`withSpan`, which marks any resolved callback ok (`resolver/src/span.ts:49`).
Only `attrs.reason = "no_playback_time_advance"` marks the failure, so anyone
counting failed starts by `ok: false` misses them. The response body must not
change.

## Unit 5 — one failed image load stops the prune handlers of other services

Scenario `pi-deployment/load-failure-preserves-rollback-tarballs`: after a
load handler fails, prune handlers for unrelated services that loaded
successfully still fire.
`deploy/ansible/roles/image_delivery/handlers/main.yml:15`: with default
Ansible semantics a failed handler ends handler execution for the host. The
design of `2026-05-12-pi-image-cache-retention` wanted per-service isolation.
Test with the role's existing test approach (see `deploy/TESTING.md`); do not
run any playbook against the Pi.

## Unit 6 — resolver `/health` always reports version `unknown`

Scenario `resolver-packaging/upgrade-path-is-image-build-image-load-restart`:
after a restart `/health` reports the new build's identifier.
`resolver/src/health.ts:36` reads `RADIOBOX_RESOLVER_VERSION`, which neither
the Containerfile, the Quadlet nor `resolver.env` sets. The image tag already
carries the build revision (`debian-trixie-<rev>`); pass it through. The
Quadlet source of truth is
`deploy/ansible/roles/quadlet_install/templates/*.j2`, and adding a line to an
existing env template is a value-only change.

## Unit 7 — the Ansible verifier's resolver probes fail without a log pointer

Scenario `resolver-packaging/verifier-fails-loudly-when-the-resolver-is-missing-or-unreachable`:
a failing resolver probe points at `journalctl -u radiobox-resolver.service -n 50`
and `podman logs radiobox-resolver`. Since the verify split (`8e70a51f`) the
state probes in `deploy/ansible/roles/verification/tasks/main.yml:36` fail
without it; only `deploy/satellite/verify.sh`'s probes still print it.

## Unit 8 — verifier probe S9 does not say that `stream_url` leaked

Scenario `resolver-packaging/verifier-fails-when-play-returns-a-stream-url`:
the failure message names the regression. `deploy/satellite/verify.sh:286`
discards the assertion output (`2>/dev/null`) and prints the generic
"POST /play smoke failed". Test in `scripts/tests/` or `deploy/scripts/tests/`
with a stubbed response, as the other verify tests do.

## Comments

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit 2 landed

Unit 2 is done. When a request arrives without `X-Radiobox-Turn`, every span now carries `attrs.turn_id_origin = "self"`, on both the resolver and the orchestrator. Only span attrs change: response bodies and contracts are untouched, and nothing changes when the header is present.

- Resolver: `withSpan` adds the attr when the stored origin is `'self'`, into a copy, so the caller's `attrs` is never mutated. resolver/tests/span_propagation.test.ts: the missing-header test requires the tag on every span; the with-header audio test requires no span to have it.
- Orchestrator: `radiobox-common` gained a second task-local and `run_with_turn_id_origin(turn_id, origin, f)`. Inside a self-origin scope `SpanGuard::start` adds the tag, only to spans for that same turn. `/listen`, `/say` and WhatsApp inbound use it; their hand-written tag on `orch.recv` is gone. Tests: `missing_turn_id_header_is_generated_and_tagged` (every span of the turn, requires a span other than `orch.recv`; failed before the fix on `voice.asr`), whatsapp_inbound_tests `.any` changed to `.all`, new `radiobox-common` unit test `self_origin_tags_every_span_inherited_tags_none`.
- Mutation: 5 mutations inside the diff, all red. Both new assertions failed before the fix.
- Caveat: the resolver test builds its own Fastify app and copies the `onRequest` hook from `index.ts`, so it proves `withSpan` plus that copy, not the real wiring. The `cascadeSpanCharacterisation` helper hard-coded origin `'self'` (28 exact-match span checks picked up the new attr); changed to `'inherited'`.
- Traceability: scenario tagged in both tests, `spec_trace apply` run, links promoted with method mutation, removed from baseline via `scan --update-baseline`; `scan --gate` clean. No openspec/specs edits.
- Gate: `make test-local` exit 0. Nothing deferred.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit 3 landed

Unit 3 is done. The `voice.asr` span's `transcript_len` attribute now counts characters, not bytes. In `crates/radiobox-orchestrator/src/http/listen/asr.rs:156`, `r.transcript.len()` became `r.transcript.chars().count()`.

New test first: `crates/radiobox-orchestrator/tests/asr_span_transcript_len.rs::voice_asr_span_transcript_len_counts_characters_not_bytes`. A stub ASR server returns "café ☕ naïve" (12 characters, 16 bytes) over real gRPC; the test POSTs /listen on a single-threaded runtime so span capture sees the spans, and checks `attrs.transcript_len == 12` and that attrs do not contain the transcript text. Before the fix it failed with 16 against 12; it passes after.

- Mutation: 1 mutation inside the diff, all red.
- Traceability: tagged `// spec: latency-observability/asr-span-emitted-on-every-listen`, linked with `spec_trace.py apply --by scratch-loop` (one ledger row), `scan --update-baseline` removed it from the baseline, `scan --gate` clean. No openspec edits.
- Gate: `make test-local` exit 0. Nothing deferred.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit 4 landed

Unit 4 is fixed. When the playback-start poll times out, the `resolver.mpv.first_playing` span now emits `ok: false`. It still carries `attrs.reason = "no_playback_time_advance"`. The return value is unchanged (`state: 'error'`), so the `/play` response body and `contracts/` did not move.

The fix adds an optional 4th parameter to `withSpan`, `opts?: { okWhen?: (result) => boolean }`, in resolver/src/span.ts. Other callers keep the old default (`ok = true` when the callback resolves). `waitForPlayingOrError` in resolver/src/firstPlaying.ts passes `okWhen: () => spanAttrs.reason !== 'no_playback_time_advance'`. The early return on a terminal `error`/`idle` state keeps `ok: true`, because the spec only names the timeout.

- Tests (TDD, failed first with ok true): resolver/tests/unit/firstPlayingSpan.test.ts "emits ok:false with reason no_playback_time_advance when the poll times out" and "emits ok:true when playback-time advances".
- Mutation: 2 mutations inside the diff, all red.
- Traceability: `// spec:` tag added, `spec_trace.py apply` run (ledger row 239 verified/mutation), baseline updated. No openspec/specs edits.
- Gate: full resolver suite 1281 passed; `make test-local` exit 0. Nothing deferred.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit 5 landed

Unit 5 (pi-deployment/load-failure-preserves-rollback-tarballs) is done, retry addressing the critic's finding (Option 1, minimal). A `notify: restart <svc>` resolves to the last-loaded handler with that name, which is quadlet_install's ungated copy (update.yml:26-27 and bootstrap.yml:25-27 list image_delivery before quadlet_install), so `when:` gates on image_delivery's restart handlers never ran.

- deploy/ansible/roles/image_delivery/handlers/main.yml: removed the eight dead restart gates (restart section byte-identical to before); rewrote header and final fail-handler comments to describe the real order. On a failed load, other services' tarball prunes and the podman image prune still run, then the fail handler stops the host before quadlet_install's ungated restarts. Load handlers use `failed_when: false`; `changed_when` also counts `rc != 0`; each service's four prune steps are gated on its own `<svc>_load.rc`; the fail handler listens on "prune podman images".
- deploy/_lib/tests/test_prune_images.py: test_a_failed_load_cannot_end_other_services_handlers (linked), test_each_service_prune_is_gated_on_its_own_load, test_a_failed_load_fails_the_host_before_any_restart_fires (reads handlers in play order for update.yml and bootstrap.yml).
- Mutation: 3 mutations inside the diff, all red (quadlet_install/image_delivery order swap, piper prune gate removal, one failed_when removal).
- Gate: `make test-local` exit 0.
- Deferred: proof is structural only, no playbook run; real handler behaviour needs a VM deploy. Option 2 (restart unrelated services whose load succeeded) is new behaviour needing a spec delta, out of scope. One header line ("image prune runs after the restarts") remains inaccurate, left to keep scope tight.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit 6 landed

Unit 6 (resolver /health reports the build identifier). The Quadlet template deploy/ansible/roles/quadlet_install/templates/radiobox-resolver.container.j2 now has `Environment=RADIOBOX_RESOLVER_VERSION={{ resolver_image_tag }}` in [Container], next to RADIOBOX_XVF_DMIX_RATE. It is not in resolver.env.j2 because env_rendering runs before image_delivery sets resolver_source_rev. resolver/src/health.ts already reads this variable, so /health resolver.version becomes debian-trixie-<rev>. Only the value changes; response shape and contracts untouched.

- Test: deploy/_lib/tests/test_resolver_version_env.py::ResolverVersionWiringTests::test_quadlet_passes_image_tag_as_resolver_version reads the real template; asserts the exact line appears once, only one RADIOBOX_RESOLVER_VERSION=, and it sits inside [Container].
- Mutation: 3 mutations of the template (line deleted, tag swapped for resolver_source_rev, variable renamed), all red.
- Gate: `make test-local` exit 0.
- Critic findings: both fixed. The inert render test was deleted (it rendered its own constant and always skipped in the gate, which has no jinja2); the resolver.env.j2 guard was dropped (could not fail on revert).
- Deferred: not tagged against the traceability scenario, no spec_trace apply; the test proves wiring only, not the post-restart /health readback (needs a deploy), so resolver-packaging/upgrade-path-is-image-build-image-load-restart stays unproven in the baseline. No playbook run.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit 7 landed (with 22 unit 6)

Verifier resolver and orchestrator probes print a log pointer. Retry fixed the critic's confirmed finding: Probe M ('Check Quadlet Image= refs are the canonical localhost/<unit> images', main.yml ~line 465, the ticket's stale ':447') now registers `quadlet_image_refs` with `failed_when: false`. A new 'Assert Quadlet Image= refs are present' task loops over the results; its per-unit fail_msg names `journalctl -u {{ item.item }}.service -n 50 --no-pager` and `podman logs {{ item.item }}`, rendering the exact pointers for radiobox-resolver and radiobox-orchestrator. The service-active asserts for the resolver (~line 42) and orchestrator (~line 354) are kept.

- Test: deploy/_lib/tests/test_verify_state_behaviour_split.py::RoleOwnsStateTests::test_service_active_failures_point_at_journal_and_podman_logs (extended to cover Probe M: failed_when false, loops over both units, assert reads `.results`, tests `item.rc == 0`, both hints in fail_msg).
- Mutation: 9 mutations inside the diff, all red.
- Gate: make test-local exit 0 (focused test 32, deploy/_lib discover 407).
- Critic finding (Probe M :447 not covered): fixed, not rebutted.
- Deferred: the test is textual only, proving the hint text sits in a fail_msg, not that Ansible renders it on a real host; only `make verify-vm` observes that and it was not run.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit 8 landed
- Probe S9 in `run_play_smoke_probe` (deploy/satellite/verify.sh) now says why the /play check failed: "Probe S9: POST /play smoke failed: AssertionError: stream_url should not be in response — check: <log hint>". If no request gets a response it says "no response from POST /play". A passing check prints what it printed before.
- Cause: the Python assertion's stderr was discarded (`2>/dev/null`), so every failure printed the same generic message. Fix: stderr captured, last assertion line goes into the message.
- TDD: new deploy/_lib/tests/test_verify_play_smoke_message.py (PlaySmokeFailureMessageTests: test_stream_url_regression_is_named_in_the_failure, test_missing_state_is_named_in_the_failure, test_good_body_still_passes). Extracts the function from verify.sh, runs it in bash with stubs for run_remote_root/probe_pass/probe_fail/sleep; python not stubbed. 2 of 3 red before the fix.
- Traceability: resolver-packaging/verifier-fails-when-play-returns-a-stream-url linked via `spec_trace.py apply`, promoted `--method mutation`, `scan --update-baseline` dropped it from baseline.
- Mutation: 3 mutations inside the diff, all red. Gate: make test-local exit 0.
- Deferred: nothing deployed, verify not run on any host. Remaining: unit 1 (resolver contract change), not for the loop.
