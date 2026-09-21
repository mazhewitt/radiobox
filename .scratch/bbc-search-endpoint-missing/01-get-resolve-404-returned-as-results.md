# search_bbc_sounds calls `GET /resolve`, which the resolver never registers — the 404 body is returned to the user as search results

Status: ready-for-human (triaged 2026-09-13) — severity downgraded from high to medium on data: Loki shows **zero** `search_bbc_sounds` turns on the Pi in the last 30 days, so the broken path is live but never taken by the model (it IS reachable from voice: `Command::Search` → `BbcSkill` → `execute_search`, `bbc.rs:~975`). Decision needed: repoint `resolve::search` at `/resolve/candidates`, build a real search route, or retire the tool from the schema. Not loop-able until one is picked.
Reported: 2026-08-31
Reporter: Claude (fell out of the critic review of `.scratch/architecture-debt-survey/02` Unit A; not caused by that change)
Severity: high — a live user-facing path that fails silently, with a passing contract test hiding it

## Summary

`search_bbc_sounds` appears to be broken end-to-end, and the orchestrator's own
contract test cannot see it because the test mock implements an endpoint the
real resolver does not serve.

## The chain

1. `crates/radiobox-orchestrator/src/resolve/search.rs:13` issues
   **`GET {resolver}/resolve?q=<query>`**.
2. The resolver registers **no `GET /resolve` route**. Verified exhaustively:
   the only `/resolve*` routes are `POST /resolve` (`resolveRoute.ts:108`),
   `POST /resolve/candidates` (`:43`), `POST /resolve/chosen` (`:66`) and
   `GET /resolve/on-demand` (`index.ts:189`). There is no `app.route(...)`
   anywhere, no `register(..., { prefix })`, and no `setNotFoundHandler`. So
   Fastify answers with its default 404 JSON.
3. `search()` **never checks `resp.status()`** — it returns `resp.text()`
   unconditionally (`search.rs:22-23`).
4. `skills/bbc.rs::execute_search` (`:878`) treats that body as a
   "line-oriented snapshot": it splits on newlines and returns the lines as
   `results`, plus the raw body as `snapshot`.

Net effect: a search turn returns `ok: true` with `results` containing the
fragments of a Fastify 404 payload (`{"message":"Route GET:/resolve?q=… not
found","error":"Not Found","statusCode":404}`) instead of programmes. No error
is raised anywhere, so nothing logs a failure and no health signal moves.

Even a POST would not fix it as-is: `POST /resolve`'s schema requires
`{kind: 'live_radio'|'audio', name}` with `additionalProperties: false` — there
is no query-shaped request it accepts.

## Why the tests are green

`crates/radiobox-orchestrator/tests/mcp_resolver_contract.rs:347,358` stands up
a mock that *does* serve `GET /resolve?q=...` — its own comments say so
("search uses GET /resolve?q=...", "Search hits GET /resolve?q=... endpoint").
`mcp_contract_happy_paths.rs:47-57` then asserts `ok == true` against it.

So the contract test asserts the orchestrator's side of a contract **the
resolver never agreed to**. This is exactly the over-mocked stand-in failure
mode — the test would pass with the feature completely broken, which is
apparently the situation. Any fix must include a test that pins the
orchestrator's outbound shape against the resolver's *actual* route table, not
against a bespoke mock.

## Confidence

The static evidence is conclusive (no route registered, no wildcard, no
not-found handler, status never checked). **Not yet confirmed at runtime** —
before fixing, confirm on the dev VM with:

```
curl -sS -o /dev/null -w '%{http_code}\n' "http://<resolver>:<port>/resolve?q=test"
```

Expect `404`. If it returns 200, this issue is wrong and the route is coming
from somewhere the greps missed — say so and close it.

## Open questions for triage

- Was `GET /resolve?q=` ever served? `search.rs`'s doc comment says "still uses
  `/resolve` internally", implying it once worked and was dropped in a resolver
  refactor without the orchestrator following. Worth a `git log` on
  `resolveRoute.ts` to date the regression and size the user impact.
- Is search reachable from voice today, or only via `/mcp/tools/search_bbc_sounds`?
  That decides severity.
- The fix is probably a real search endpoint on the resolver (or repointing
  `search.rs` at `/resolve/candidates`, which is the modern candidate-listing
  path) — a design decision, so this is not loop-able as written.

## Related

- Spec drift on the same surface is recorded in
  `.scratch/architecture-debt-survey/12-content-resolution-spec-contradiction.md`.
- Found while reviewing `.scratch/architecture-debt-survey/02` Unit A. That
  change deleted a *different*, genuinely dead `/resolve` client
  (`legacy::resolve`, a 3-arg POST wrapper with no callers). `resolve::search`
  is live and was correctly left alone.

- 2026-09-21 (Maz, via scratch-loop): asked to pick between repoint-at-`/resolve/candidates`, retire, or a real search route; answer was "leave it for now". Stays `ready-for-human`.
