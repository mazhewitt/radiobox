# `/resolve` returned 200 for a deliberately nonexistent brand, once, and took 9.3s doing it

Status: needs-info (re-triaged 2026-09-13) — now seen twice (2026-08-02, 2026-09-12), both during a VM `test-all` leg, never on demand. Next step is evidence, not a fix: on the next occurrence capture the resolver journal for that request (`journalctl -u radiobox-resolver.service` on the VM — no Loki there) to see which tier returned the 200 and with what title.
Reported: 2026-08-02
Reporter: claude (a `make test-all` failure during the news-retarget deploy)

## What

`resolver/tests/integration/podcast.integration.test.ts` — *"returns 404 with
unknown_entity for nonexistent brand"* — failed:

```
POST /resolve {kind: "audio", name: "nonexistent-brand-12345-xyzzy"}
AssertionError: expected 200 to be 404
  duration: 9270ms
```

The name is deliberate nonsense. A 200 means the resolver found *something*
playable for a string that matches nothing.

## Why it is not obviously test noise

Two signals, and the second is the interesting one:

1. **It did not reproduce.** Called directly against the VM resolver moments
   later, the same body returned the expected
   `404 {"kind":"unknown_entity","message":"No matching programme found for
   query: nonexistent-brand-12345-xyzzy"}`. A `make test-vm` re-run passed the
   whole file.
2. **It took 9.3 seconds.** The passing re-run completed the *entire* 9-test
   integration file in 9.72 s; the failing run's single test took 9.27 s of a
   21.46 s file. So the failing path was dramatically slower than the passing
   one — that is the shape of a fallback that normally never runs. A fast 404
   is "nothing matched"; a slow 200 is "something eventually answered".

The obvious candidate is the **tier3 browser** path: `mergedSearch` finds no
catalog or index candidate, and something downstream still reaches the browser
extractor, which finds a page for a junk query. That is a hypothesis, not a
finding — nobody has looked at the spans for the failing turn.

## Why this is recorded rather than waved away

`archive/09-mergedsearch-test-flake` in this very programme was an apparent
flake that turned out to be a real defect (live network I/O in a unit test),
and the README states the rule outright: *"Precedent from `09` says treat an
apparent flake as real until measured."* `12-tier1-rss-play-miss` is a second
instance of the same rule paying off.

A resolver that occasionally returns a playable stream for a nonsense query is
the "confidently wrong" failure mode the whole verdict layer exists to prevent,
so a one-in-N 200 here matters more than the flake rate suggests.

## What would settle it

1. Re-run the integration file in a loop (say 20×) against the VM resolver and
   count 200s. If it never recurs, look at (2) anyway.
2. The spans are the answer, not the status code: for a failing turn, read
   `resolver.tier1` / `tier2` / `tier3` and see which tier won and with what
   `vpid_source`. If `tier3` won with `vpid_source: browser`, the hypothesis
   above is confirmed and the fix is a guard on what the browser path is
   allowed to accept.
3. Check whether the resolver had just restarted. This ran shortly after a
   `deploy-vm`, so a cold or partially-warm catalog/programmes index is a
   plausible contributing condition — and if so it is a **startup-window**
   defect, which is worse than a flake because every deploy opens one.

## Where it lives

- `resolver/tests/integration/podcast.integration.test.ts:184-195` — the test
- `resolver/src/mergedSearch.ts` — candidate assembly
- `resolver/src/resolver/cascade.ts:130-180` — the tier3 branch and its browser
  fallback

## Related

- [[archive/09-mergedsearch-test-flake]] — the precedent: apparent flake, real defect
- [[12-tier1-rss-play-miss]] — same rule applied, same programme
- [[README]] — the "treat a flake as real until measured" convention

## Comments

- 2026-09-12 (Claude, `bbc-episode-navigation` final `make test-vm`): recurred once
  more — `POST /resolve {kind: audio, name: nonexistent-brand-12345-xyzzy}`
  returned 200 during the VM leg; an immediate manual re-run of the same
  request on the VM returned the expected 404 `unknown_entity`. Same
  intermittent shape as the original report; not caused by that change (its
  cascade edit touches only the `audio_candidate` Tier 1 branch).
