# Eight minor defects in observability, packaging and the verifier

Status: ready-for-agent — unit 2 landed 2026-11-22; remaining: units 1, 3, 4, 5, 6, 7, 8 — was: ready-for-agent (2026-11-22 — eight independent units, each specified; do one per iteration. Unit 1 is NOT for the loop, see its note)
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
