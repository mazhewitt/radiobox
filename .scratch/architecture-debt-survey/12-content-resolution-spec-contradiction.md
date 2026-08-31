# `content-resolution-service` spec contradicts itself about whether the orchestrator may call `/resolve`

Status: needs-triage
Reported: 2026-08-31
Reporter: Claude (critic review of issue 02 Unit A)
Severity: medium — no runtime risk; a normative spec that cannot be satisfied misleads every future change and every spec-drift check

## The contradiction

`openspec/specs/content-resolution-service/spec.md` says both of these:

- **`:8`** — "The resolver service SHALL expose `POST /resolve` … The endpoint
  SHALL be **the canonical orchestrator-facing entry point for all content
  resolution**".
- **`:143`** — "The orchestrator SHALL delegate **every** content-resolution
  operation to the resolver via `POST /resolve`. The orchestrator's `resolve`
  module SHALL be a thin HTTP client whose **only job** is to (a) translate MCP
  tool calls into `content_ref` shapes, (b) post them to the resolver, and (c)
  translate the response…".

and then, 28 lines later:

- **`:171`** — "The resolver SHALL expose `POST /play`, `POST /pause`,
  `POST /stop`, and `GET /state` as **the canonical orchestrator-facing entry
  points** for content playback… The orchestrator **SHALL NOT call `/resolve`
  on the playback path**".

Two requirements in one capability each claim to be "the canonical
orchestrator-facing entry point", and one forbids what the other mandates.

## What the code actually does

The orchestrator's `resolve` module posts to `/play`, `/play/chosen`,
`/resolve/candidates`, `/resolve/chosen`, `/pause`, `/stop`, `/state`, `/seek`,
`/catalog/match`, `/output/zone`, `/volume/*` — ten-plus endpoints, not the one
"only job" `:143` describes. `:171` matches reality; `:8` and `:143` do not.

This predates the Unit A deletions. What Unit A changed is only that the last
*dead* implementation of the `:8`/`:143` shape (`legacy::resolve`, a 3-arg
async POST wrapper with no callers) is now gone, so the requirement no longer
has even an unreachable implementation to point at.

⚠️ One nuance the first review got wrong, corrected here: bare `/resolve` is
**still called** by the orchestrator — `resolve/search.rs:13` issues
`GET /resolve?q=…`. That is a different verb and body shape from the `POST`
`:8` requires, and it appears to be broken independently; see
`.scratch/bbc-search-endpoint-missing/01-get-resolve-404-returned-as-results.md`.
Do not resolve this spec issue by declaring `/resolve` unused — it is
mis-used, which is a different problem.

## Direction (for triage, not decided)

Rewrite `:8` and `:143` to describe the actual canonical surface
(`/resolve/candidates` + `/resolve/chosen` for resolution, `/play` +
`/play/chosen` + transport controls for playback), or retire them in favour of
`:171`, which is already correct. Needs a spec delta through an OpenSpec change
— `openspec/specs/` is never edited directly.

Worth doing alongside the search bug above, since both concern what `/resolve`
is for and a decision on one constrains the other.

## Not loop-able

Requires a design decision about which requirement is the true one, and touches
a normative spec. `ready-for-human` at minimum, probably an OpenSpec change.
