# A garbage audio name resolves to a real podcast on one shared token ("brand")

Status: needs-triage
Priority: medium (reds `make test-vm`'s last leg; in prod, a nonsense request plays something instead of "couldn't find that")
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
