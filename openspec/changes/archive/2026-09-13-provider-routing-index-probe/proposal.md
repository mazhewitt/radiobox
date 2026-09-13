# Provider routing: explicit clues + a catalog index probe before the picker

## Why

A bare `play <thing>` with no provider keyword routes to the **BBC**, whatever the thing
is. BBC's claim regexes need a station phrase or the literal word "bbc"
(`skills/bbc.rs:75-155`); Spotify's needs one of `spotify|album|track|artist|playlist`
(`skills/spotify/intent.rs:77-80`). Neither fires on "play billie eilish", so the turn
falls to the picker LLM (~600 ms) — and Spotify is `picker_advertised: false` by design
(`skills/spotify/mod.rs:97`), so BBC is the only play-capable skill the picker can see.
Result: picker LLM → BBC scoped LLM → 5–15 s Tier 3 browser search of BBC Sounds →
wrong result or failure.

The dependency that makes a deterministic answer possible has shipped: the 1,009-title
podcast directory (`archive/2026-07-07-catalog-from-podcast-directory`). The resolver can
now answer "is this a BBC programme title?" in ~50 µs of in-memory scan, which is cheaper
*and* faster than the picker LLM call it replaces.

Promoted from `.scratch/search-improvements/02-provider-routing-index-probe.md` (stage 1
of that programme). Promotion — rather than a direct fix — is forced by a spec conflict:
`skill-routing`'s "Spotify claims regex-exhaustively" requirement documents that
utterances outside the keyword set fall through to the picker. Routing them by index
probe changes that, so it needs a delta, not a code edit.

## What Changes

- **Resolver: new `GET /catalog/match?q=<text>`** → `{ pid, title, score } | null`. One
  local HTTP call against the in-memory directory. It returns the score even though
  today's decision is a single 0.9 threshold, so a middle band can be added later without
  touching the resolver.
- **Orchestrator: explicit provider clues.** Claim-phase regexes for
  `play <X> on (the )?bbc` and `play <X> on spotify`. The Spotify scoped prompt already
  strips an "on spotify" suffix during extraction — the phrase just never reaches it today
  because no claim fires.
- **Orchestrator: index probe before the picker.** For a bare `play <X>` that no regex
  claims, probe the catalog. Score ≥ 0.9 → BBC with the matched PID (Tier 1 RSS play).
  No match → Spotify. Probe failure, resolver-down, or timeout → today's picker path,
  unchanged.
- Spotify stays out of the picker-advertised set. This slice makes the routing decision
  deterministic *before* the picker runs; it does not smuggle Spotify into the picker.

Decided upstream (2026-07-26, recorded in the issue): **single 0.9 threshold, no middle
band.** No dialogue and no dependency on the verdict work in
`.scratch/search-improvements/03`/`05`.

**Decided 2026-07-27 with the user — the provider taxonomy, and what gates the Spotify
default.** Stations and programmes are BBC-only; music is Spotify-only; podcasts exist on
both and need a confident match. That collapses the routing rule to the single 0.9
threshold with no "specific subject" gate: confident match → BBC, otherwise Spotify.

But measurement says the elimination half is not safe to enable yet. Replaying the
programme README's own prod evidence table through the real 1,004-entry directory sends
**8 of 11 utterances to Spotify, four of them unambiguously BBC** — `Today`, `PM`,
`The World at One`, `The World This Weekend` and `The News Quiz` are simply absent from
`podcasts.json`, and ASR mangling drags correct matches below the bar as well
("for my own correspondent" finds the right show at 0.50 and still loses it). The probe
answers "does this look like a podcast title?", not "is this music?"

So this change ships the **≥0.9 fast path only**: a confident match goes to BBC Tier 1,
and everything else keeps today's picker behaviour — a pure improvement with no
regressions. The Spotify elimination default is gated on
`.scratch/search-improvements/07-sounds-exclusives-catalog`, the index that would contain
those missing programmes. `project_spotify_disambiguation` is superseded on this path
(its rationale was the absence of a cheap discriminator; the probe is one), but only once
"no BBC match" is trustworthy.

**Generic BBC vocabulary.** "play the radio" and "play the news" name no title, so the
probe cannot help: "the radio" scores 0 against every entry, "the news" scores 0.50
against `Global News Podcast`. Both are handled by a small anchored closed vocabulary in
the claim phase — "the radio" → live `bbc_radio_fourfm`, "the news" → the Global News Podcast `p02nq0gn`. Anchoring is load-bearing: `The News Quiz` and
`The World at One` start with the same words.

## Capabilities

### Modified Capabilities
- `content-resolution-service`: the resolver gains a catalog-match probe endpoint
  alongside the existing orchestrator-facing routes.
- `podcasts`: the raw-PID passthrough accepts b/m/p prefixes (it rejected `p002vsmz`
  outright), and a PID absent from the catalog is contributed as a Tier 3 brand candidate
  rather than Tier 1 — `tier1` asserts an RSS feed exists, the Tier 1 cascade has no
  fallback, and Sounds-only brands have no feed.
- `latency-observability`: the probe adds an RPC to the `/listen` hot path, so it gains a
  canonical `orch.catalog_probe` span.
- `skill-routing`: bare `play <X>` becomes a deterministic provider decision (explicit
  clue, then index probe) instead of an unconditional fall-through to the picker; the
  "Spotify is not picker-advertised" pairing is preserved and restated.

## Impact

- **Phase**: Phase 2. **Tiers**: Tier 1 (catalog/RSS) on the BBC side. **Targets**: dev VM
  for `make test-all`; Mac Studio orchestrator + resolver in prod.
- Code: `resolver/src/` (new route + catalog match fn),
  `crates/radiobox-orchestrator/src/skills/{bbc.rs,spotify/intent.rs,registry.rs}`, and the
  claim→picker seam in `skills/picker.rs`.
- **Deploy ordering matters**, and differently per group:
  - Group 1 (the endpoint) is additive and unconsumed — it ships alone safely, and a future
    probe against an old resolver gets a clean 404 it falls through on.
  - Group 2 (the generic vocabulary) is **resolver-first**. A new orchestrator emits
    `Audio("p02nq0gn")`; an old resolver whose `PID_RE` is still `^b…` neither recognises
    it as a PID nor scores it as a title — it runs a Tier 3 browser search for the literal
    string "p02nq0gn", i.e. a slow bogus result rather than a clean failure. Ship the
    resolver first and the window never opens.
  - Group 3 (the probe) MUST fall through to the picker on any probe failure, so a new
    orchestrator against an old resolver degrades to today's behaviour.
- Out of scope: the Sounds-exclusives index (`.scratch/search-improvements/07`), a
  music-side index for two-sided matching (`.scratch/search-improvements/06` Tier 2), and
  any confirmation dialogue (`03`/`05`).

## Archive ordering (recorded 2026-07-28)

This change shares a MODIFIED requirement with `resolution-verdict-and-confirm`, which is
written **on top of** this change's version of it. **Archive this change BEFORE
`resolution-verdict-and-confirm`.**

The overlap is asymmetric, which is why a fixed order works rather than a re-check: that
change's delta already contains this one's text, so archiving it last is correct with no
manual merge. Archiving it *earlier* would let this change silently re-assert the older,
weaker requirement text — and it would pass `openspec validate --strict` while doing so,
because the validator checks structure, not intent. The full table of the three currently
overlapping changes is in `openspec/changes/resolution-verdict-and-confirm/proposal.md`.
