# Contract fixtures across the orchestrator ↔ resolver boundary

Status: needs-triage — approach recommended below (consumer fixtures generated
by the resolver's own tests); needs mazda's OK on the fixture location and on
whether the deploy-at-group-boundary rule goes into the apply template.
Reported: 2026-09-12
Reporter: mazda ("do we need to shift left the testing to make the cycle time
quicker?") — captured from the `bbc-episode-stepping` retrospective.

## What went wrong

`bbc-episode-stepping` ran for ~14 h wall clock. Roughly 2.5 h of that tail
was one defect that no test left of the VM could see: the resolver's `POST
/play` and `POST /play/chosen` replies were `{state, title, source,
started_at}` — no `programme_id`, no `episode_pid` — although the shipped
`episode-navigation` spec (line 160) says play responses SHALL carry both and
`GET /state` did. On the orchestrator side every wiremock stub was hand-typed
from the spec, so `record_last_bbc` was tested against an envelope the
resolver never sent; 1,300+ green tests, and in production the bare-phrase
claim gate could never open and 01's cold "resume the BBC" by pid had never
fired. The stepping e2e found it in two minutes once it ran — five hours
after the code that depended on it landed.

Second instance in the same change: the envelope `title` was assumed first
to be `"<programme> — <episode>"` (per `tier1Rss.ts`) and then to be the bare
episode title (observed live); it is both, depending on whether mpv's
`media-title` event beats the route's reply. Fixtures on each side encoded
one model; neither could see the other.

Counted 2026-09-12: **32 orchestrator source/test files** build resolver
responses inline with `set_body_json(json!({...}))`; the resolver's vitest
suite has no snapshot of what its routes actually emit.

## Proposal (recommended)

Consumer-driven contract fixtures without new tooling:

1. **The resolver's route tests emit the truth.** For each orchestrator-facing
   response — `GET /programmes/:pid/episodes` (with and without
   `edition_of`), `POST /play`, `POST /play/chosen` (live, tier1 by pid,
   tier3), `GET /state` (idle / playing on-demand / playing live / paused),
   `POST /resolve/candidates`, `POST /resolve/chosen`, and the typed error
   envelopes (`unknown_entity`, `upstream_bad`, `validation`) — a vitest case
   runs the real Fastify handler against the existing fixtures and writes the
   body to `contracts/resolver/<route>/<case>.json` (vitest file snapshots,
   `toMatchFileSnapshot`). A changed shape fails the resolver test until the
   snapshot is deliberately updated.
2. **The orchestrator consumes the same files.** A small `resolver_contract`
   test helper (`include_str!` + `serde_json`) replaces the hand-typed bodies
   in the wiremock stubs where the shape matters (`last_bbc_memory_tests`,
   `bbc_tests::episode_*`, `mcp_contract_*`, `resume_tests`). Tests that need
   a variation start from the contract file and patch a field, so the base
   shape is always the resolver's.
3. **A type-level backstop.** One orchestrator test deserialises every
   contract file into the corresponding `resolve::*` struct
   (`PlaybackEnvelope`, `Episode`, `Candidate`…) with
   `serde(deny_unknown_fields)` on a test-only mirror, so a field the
   resolver adds and the orchestrator silently ignores is at least visible.

This would have failed the orchestrator's `on_demand_play_records_title_and
_episode_identity` test on day one of 02 (the resolver-generated
`play-chosen/tier1-by-pid.json` would have had no `episode_pid`) and would
have pinned the two-shape `title` as two files.

### Not proposed

- A fake-mpv resolver mode for a local playback-in-the-loop leg. The
  resolver has only the real `mpvProcess.ts`; building a fake is a bigger
  change and the fixtures above catch the shape drift for far less.
- Pact/OpenAPI tooling. The spec text in `openspec/specs/content-resolution-
  service` and `episode-navigation` already names the shapes; JSON files
  under version control are enough and diff well.

## Process change to go with it (apply template)

- **Deploy + the change's own e2e at the first group that crosses the
  boundary**, not at the end. `deploy-vm` is ~10 min and image tags handle
  dirty trees; the VM leg proper stays at the end.
- **Contract smoke before building on a wire shape**: the task that first
  consumes a resolver field starts with a curl of the real endpoint on the
  dev VM and pins the fixture from the response.
- Implementer briefs name the exact test binary + filter for the red/green/
  mutation cycle; the full crate suite runs once per group, not per task.

## Scope guess

Resolver: ~10 snapshot cases in one new test file + `contracts/` directory.
Orchestrator: one helper module; migrate the ~8 highest-value stub sites
first (episode/play/state/resume), leave the other ~24 for shrink-on-touch.
Both `make test-local`; no VM change. Pays for itself on
`bbc-episode-navigation/03` (same listing + play surfaces).

## Comments

- 2026-09-12 (Claude): raised from the 02 retrospective; the envelope fix
  itself (resolver replies now carry the identity; orchestrator backfills
  from the chosen candidate for old resolvers; `LastBbc.programme_title`)
  shipped inside `bbc-episode-stepping`.
