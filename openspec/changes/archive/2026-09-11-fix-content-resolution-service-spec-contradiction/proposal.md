## Why

`openspec/specs/content-resolution-service/spec.md` contradicts itself: two
requirements (`:8` "Resolver exposes a single content-resolution endpoint" and
`:143` "Orchestrator delegates all content resolution to the resolver") say
`POST /resolve` is "the canonical orchestrator-facing entry point for all
content resolution" and the orchestrator's `resolve` module's "only job" is to
post `content_ref` bodies to it — while `:171` says `/play`/`/pause`/`/stop`/
`/state` are the canonical surface and "the orchestrator SHALL NOT call
`/resolve` on the playback path", and `:263`/`:285` demote `/resolve` to a
debug-only side door. The sister requirement in `content-resolution/spec.md`
(`:175`, same title) repeats the `:8`/`:143` version. Reality matches `:171`:
the orchestrator never posts to `/resolve`; it uses `/resolve/candidates` and
`/resolve/chosen` for resolution, `/play` and `/play/chosen` for playback, plus
the transport/volume/zone/catalog endpoints. A normative spec that cannot be
satisfied misleads every future delta and every spec-drift check. Filed as
`.scratch/architecture-debt-survey/12-content-resolution-spec-contradiction.md`
(2026-08-31); now a **prerequisite** for `.scratch/bbc-episode-navigation/`,
whose first change adds a new resolver listing endpoint and needs an honest
description of the surface it extends.

## What Changes

- **Spec-only.** No code, deployment, or runtime behaviour changes.
- Retire the false requirement "Resolver exposes a single content-resolution
  endpoint" (`content-resolution-service:8`) and replace it with a requirement
  that names the real canonical resolution surface: `POST /resolve/candidates`
  (candidate listing for orchestrator-side ranking) and `POST /resolve/chosen`
  (resolve one chosen candidate), with `POST /resolve` retained only as the
  already-specified debug side door.
- Rewrite "Orchestrator delegates all content resolution to the resolver" in
  **both** `content-resolution-service` (`:143`) and `content-resolution`
  (`:175`) so the delegation requirement points at the real surface and no
  longer forbids what the codebase does. The "no tier code in the orchestrator"
  half of each requirement is preserved verbatim in intent — that part was
  always true.
- Make the "Orchestrator does not call /resolve on the playback path" scenario
  (`:271`) satisfiable as written: it currently fails on
  `resolve/search.rs:13`, which issues `GET /resolve?q=` (a separately-tracked
  defect, `.scratch/bbc-search-endpoint-missing/`). The scenario is narrowed to
  the play path; the search bug is **not** fixed here and is cross-referenced.
- Close out the debt-survey entry and unblock the episode-navigation programme.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `content-resolution-service`: REMOVE "Resolver exposes a single
  content-resolution endpoint"; ADD "Resolver exposes candidate listing and
  chosen-candidate resolution as the canonical resolution surface"; MODIFY
  "Orchestrator delegates all content resolution to the resolver"; MODIFY
  "Resolver `/resolve` is a debug-only side door" (narrow the playback-path
  grep scenario to the play handlers and cross-reference the search defect).
- `content-resolution`: MODIFY "Orchestrator delegates all content resolution
  to the resolver" (same title, same falsehood, same fix).

## Impact

- `openspec/specs/content-resolution-service/spec.md`,
  `openspec/specs/content-resolution/spec.md` — text only.
- No content tier, no deployment target, no VPN dependency is affected. Phase:
  maintenance of the Phase-2 resolver contract; unblocks the Phase-2+
  episode-navigation feature work.
- `.scratch/architecture-debt-survey/12-…md` is deleted on archive and
  `SURVEY.md` marked; `.scratch/bbc-episode-navigation/README.md` prerequisite
  line updated.
- Deliberately **not** touched (recorded in design.md): the stale
  `kind: "live_radio"|"podcast"|"on_demand"` enum in `:171` (the resolver
  accepts `live_radio|audio`), the `/resolve`-worded scenarios under the tier
  ordering / VPN / response-shape requirements, and the `GET /resolve?q=`
  search defect.
