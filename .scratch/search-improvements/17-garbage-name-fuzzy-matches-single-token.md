# A garbage audio name resolves to a real podcast on one shared token ("brand")

Status: ready-for-agent (refined 2026-11-11, Maz — **option A: query-coverage floor on the legacy auto-play path**; priority lowered to low, see "## Refined 2026-11-11" at the bottom) — was: needs-triage
Priority: low (re-rated 2026-11-11: no longer reds the gate, and prod voice doesn't use this path; see Refined) — was: medium
Reported: 2026-10-10
Reporter: Claude, during the whatsmeow hotfix VM gate

## Symptom

`make test-vm` → `resolver/tests/integration/podcast.integration.test.ts`
"returns 404 with unknown_entity for nonexistent brand" now gets **200**:

```
POST /resolve {"kind":"audio","name":"nonexistent-brand-12345-xyzzy"}
→ 200 tier1 "Fame Under Fire: Russell Brand on Trial — Russell Brand Trial: All You Need To Know"
```

The resolver image is unchanged (`debian-trixie-a913150`, the same bytes as the
Pi), so the trigger is live data: a new BBC podcast whose title contains
"Brand". The input shares one token with it ("brand"), and the other three
tokens (`nonexistent`, `12345`, `xyzzy`) match nothing, yet tier1 accepts the match.

## Prior art

`archive/15-unknown-brand-resolved-200-once.md` covered the same test, fixed
2026-09-20 with a title-similarity floor. That floor only applies when
`tier1_count == 0` and every row came from tier-3 brand promotion. Today's
hit is **tier1** (an RSS candidate), so it goes around that gate. The fix
probably extends the same floor to tier1 catalog/RSS matches rather than adding
a new mechanism.

## Likely cause

The tier1 / catalog fuzzy match scores token overlap without requiring that
most of the *query's* tokens are covered (or without a minimum score relative
to query length). A 1-of-4 token hit should be a miss.

## Fix sketch (TDD)

- Unit test on the matcher with an offline catalog fixture containing
  "Fame Under Fire: Russell Brand on Trial": `nonexistent-brand-12345-xyzzy` → no
  match. Real short names ("The Archers", "More or Less") still match.
- Then tighten the acceptance rule (query-coverage threshold), and check the
  `search-improvements` corpus doesn't regress.

## Files

- `resolver/` tier1 catalog / RSS matcher (locate the scorer first)
- `resolver/tests/integration/podcast.integration.test.ts:184`

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Decision (Maz)

**Option A: a small fix.** Replace the "at least one shared word" floor with a query-coverage floor.
Priority is now low (the facts below), but the fix is cheap, offline, and makes the CI VM gate
trustworthy on the path it actually exercises.

### Facts checked 2026-11-11

- **The gate is not red any more:** `03f15b85` (2026-10-10) changed the VM probe name to
  `zqxvj-48213-xyzzy` (`resolver/tests/integration/podcast.integration.test.ts:184`). The matcher
  itself was not changed.
- **The floor is in `resolver/src/resolver/cascade.ts:119-139`:** `relevanceScore(name, chosen) <= 0`
  → 404 `unknown_entity`. One shared non-stop token passes. The canonical scorer is `scoreTitle` in
  `resolver/src/resolver/candidatePick.ts:90` (symmetric min of query and title coverage, with a
  `SINGLE_TOKEN_CAP`); `normalizeTokens` drops stop words.
- **The issue's "tier1 RSS" framing is not quite right.** The floor gates the **legacy auto-play**
  path (`/resolve` and `/play` with `{kind:"audio", name}`) for every candidate source. The
  candidate-list path (`/resolve/candidates`) is deliberately not gated.
- **Who uses the legacy path:** with `radiobox_on_demand_ranking: "on"` (`group_vars/all.yml:320`,
  so the Pi) the orchestrator's voice and MCP plays go through `on_demand::execute` (candidates +
  ranker). The legacy path runs when ranking is off (`ci_vms.yml:19` → the CI VMs, so the VM
  integration tests) and in the resume fallback (`playback_ops/resume.rs:227`, which re-resolves
  by the recorded canonical title, so a coverage floor can't hurt it).

### Scope (one unit, resolver only)

1. **Unit tests first** (vitest, offline, next to the existing `candidatePick`/cascade tests):
   - `nonexistent-brand-12345-xyzzy` against a fixture candidate "Fame Under Fire: Russell Brand on
     Trial" → 404 `unknown_entity`, with the tier1 miss reason `no_relevant_candidate`.
   - Real names still resolve: "the archers", "more or less", "today", "in our time", a
     single-token query against a longer title, and a query with one extra word ("archers omnibus"
     → The Archers).
2. **Floor:** a candidate auto-plays only when the share of the **query's** normalised tokens found
   in its title is **≥ 0.5** (name the constant; say in a comment why this differs from
   `scoreTitle`'s symmetric score: long titles mustn't punish short real queries). Keep the
   empty-candidate and phonetic-only refusals as they are. Do **not** touch the candidates path or
   the score carried on each candidate (the orchestrator's thresholds read it).
3. **Corpus check:** run every legacy-path name in the existing resolver tests and fixtures, and the
   `search-improvements` corpus if one is loadable offline, through the new floor; **no** real
   name may flip to 404. If one does, stop and report it.
4. **Restore the regression probe:** add a second VM integration case using a name with one real
   dictionary word (e.g. `nonexistent-brand-12345-xyzzy`) that must 404, keeping the no-word probe
   too. Its comment says the floor, not the probe name, is what keeps it green.
5. Mutation-check: reverting the floor to `<= 0` must red the step-1 unit test.

### Done when

`make test-local` green with the new tests; `make test-all` (VM leg, ranking off) green including
the restored probe. No Pi check needed (the Pi's voice path does not use this floor).
