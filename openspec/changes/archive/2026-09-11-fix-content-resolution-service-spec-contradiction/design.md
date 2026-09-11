## Context

See proposal.md — Why. The spec file grew by archive accretion: slice 6
(`resolver-consolidation`) wrote `:8` and `:143` when `POST /resolve` genuinely
was the orchestrator's one call; slice 7 added `:171`, `:263` and `:285` to
demote it, but never modified the slice-6 requirements, so both generations sit
in the same file. The ranked on-demand flow (`/resolve/candidates` →
orchestrator ranking → `/play/chosen`) later became the real resolution path and
was specified in `content-resolution` ("On-demand candidate extraction and
ranking", "…one verdict…") without revisiting the delegation requirement either.

Verified 2026-09-11 against the working tree:

- Resolver routes (`resolver/src/{resolveRoute,playRoute,seekRoute,volumeRoutes,zoneRoutes,catalogMatchRoute}.ts`, `index.ts`):
  `POST /resolve/candidates`, `POST /resolve/chosen`, `POST /resolve`,
  `POST /play`, `POST /play/chosen`, `POST /pause`, `POST /unpause`,
  `POST /stop`, `GET /state`, `POST /seek`, `POST /volume/host`,
  `POST /volume/restore`, `GET /output/zone`, `GET /catalog/match`,
  `GET /resolve/on-demand`, `GET /health`, browser-control routes.
- Orchestrator client (`crates/radiobox-orchestrator/src/resolve/*.rs`) builds:
  `/resolve/candidates`, `/resolve/chosen`, `/play/chosen`, `/play`, `/pause`,
  `/unpause`, `/stop`, `/state`, `/seek`, `/catalog/match`, `/output/zone`,
  `/volume/host`, `/volume/duck`, `/volume/restore` — and `search.rs` issues
  `GET /resolve?q=`, which no route serves.
- Nothing in the orchestrator posts a `content_ref` to `POST /resolve`.

## Goals / Non-Goals

**Goals:**

- One truthful answer, in both specs, to "what is the orchestrator-facing
  resolution surface?" — the answer the code already gives.
- Every scenario left in the touched requirements is satisfiable by the current
  tree (so `openspec validate --strict` and a human drift check both pass).
- Leave a clean base for the episode-navigation delta to ADD a listing endpoint
  beside `/resolve/candidates`.

**Non-Goals:**

- Fixing `search_bbc_sounds` / `GET /resolve?q=`. Tracked in
  `.scratch/bbc-search-endpoint-missing/`; it needs a resolver-side design
  decision (real search route vs. repoint at `/resolve/candidates`).
- Collapsing `/resolve/chosen` and `/play/chosen` (architecture-debt 08 §4).
  This delta describes both as they are; deleting one is a code change with
  its own delta.
- Correcting every stale `/resolve` mention. Scenarios under "Tier ordering
  and fallback…", "VPN readiness pre-flight…" and "Resolved response shape…"
  still say "a `/resolve` request"; they remain literally true of the debug
  side door and are not contradictory, so they are left alone to keep the diff
  reviewable.
- Fixing the `kind` enum in `:171` (`live_radio|podcast|on_demand` vs the
  resolver's `live_radio|audio`). Same-class drift, different requirement; noted
  under Risks for a follow-up.

## Decisions

1. **`:171` is the true requirement; `:8`/`:143` are retired, not reconciled.**
   Alternative considered: keep `:8` and soften it to "MAY". Rejected — a
   requirement about an endpoint the orchestrator never calls has no scenario a
   test could pin, and "single endpoint" is false in the title itself.

2. **REMOVE + ADD for `:8`, MODIFY for `:143`/`:175`.** The `:8` title is the
   falsehood, so it is removed (with Reason/Migration) and a correctly-titled
   requirement added. The delegation requirement's title is still true — only
   its body is wrong — and it has the same title in both specs, so it is
   MODIFIED in place, keeping the cross-spec pairing greppable.
   Alternative: RENAMED + MODIFIED for `:8`. Rejected — two delta operations on
   one requirement for no reader benefit.

3. **The new resolution requirement describes the two-step surface as it is.**
   `POST /resolve/candidates { name }` → `{ query, candidates: [{ programme_id,
   title, href, source, score, phonetic }] }`; `POST /resolve/chosen <candidate>`
   → `Resolved` (with `stream_url`, debug/verdict use); `POST /play/chosen
   <candidate>` → playback state (the canonical play leg). Live radio and the
   Tier-1 short-circuit go straight through `POST /play { kind, name }`, which
   is already specified at `:171`. Request bodies are `additionalProperties:
   false` on both `/*/chosen` routes and the orchestrator echoes the whole
   candidate — that mixed-deploy constraint is stated in the requirement because
   it is a contract obligation on both sides, not an implementation detail.

4. **Narrow the playback-path grep scenario instead of deleting it.** `:273`'s
   `git grep '/resolve'` matches `resolve/search.rs` (production) today, so the
   scenario is false. Narrowed to "the MCP `play_*` handlers and the voice play
   path do not call `POST /resolve`" with the search defect cross-referenced.
   The scenario stays because it is the one guard against re-introducing the
   slice-6 shape.

5. **Fix the sister requirement in `content-resolution` in the same change.**
   Alternative: scope strictly to debt 12's named file. Rejected — leaving
   `content-resolution:175` saying "only resolution module is a thin HTTP client
   targeting `${RESOLVER_URL}/resolve`" would move the contradiction across a
   file boundary rather than remove it.

## Risks / Trade-offs

- [Archive merges MODIFIED by exact title; a whitespace or punctuation slip
  silently leaves the old text] → task 2.3 runs `openspec validate --strict`
  and task 3.x diffs the archived specs for the retired phrases.
- [The `kind` enum drift in `:171` stays wrong after this lands] → recorded
  here and as a one-line addendum on architecture-debt `SURVEY.md` under 12;
  the episode-navigation change touches `/play/chosen` and can carry it.
- [Search defect reads as "blessed" because its scenario is narrowed] → the
  narrowed scenario names the defect and the tracking issue explicitly.

## Migration Plan

Spec-only: `/opsx:archive` merges the deltas into `openspec/specs/`. No deploy,
no rollback beyond reverting the commit.
