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

**Decision taken during promotion — generic music utterances keep today's behaviour.**
The elimination default ("no BBC match, therefore Spotify") must not swallow "play some
music", which the existing spec calls out by name as a routing rule
(`project_spotify_disambiguation`). The probe therefore only routes to Spotify when the
utterance names *something specific*; a generic music request with no nameable subject
falls through to the picker exactly as it does today. This keeps the existing scenario
true verbatim and is the conservative reading — widening it later is a one-line change,
un-widening it after a user hears the wrong thing is not.

## Capabilities

### Modified Capabilities
- `content-resolution-service`: the resolver gains a catalog-match probe endpoint
  alongside the existing orchestrator-facing routes.
- `skill-routing`: bare `play <X>` becomes a deterministic provider decision (explicit
  clue, then index probe) instead of an unconditional fall-through to the picker; the
  "Spotify is not picker-advertised" pairing is preserved and restated.

## Impact

- **Phase**: Phase 2. **Tiers**: Tier 1 (catalog/RSS) on the BBC side. **Targets**: dev VM
  for `make test-all`; Mac Studio orchestrator + resolver in prod.
- Code: `resolver/src/` (new route + catalog match fn),
  `crates/radiobox-orchestrator/src/skills/{bbc.rs,spotify/intent.rs,registry.rs}`, and the
  claim→picker seam in `skills/picker.rs`.
- **Deploy ordering matters**: the orchestrator probe calls a resolver endpoint that older
  resolvers do not serve. A 404/timeout/connection error MUST fall through to the picker,
  so a new orchestrator against an old resolver degrades to today's behaviour rather than
  stranding the turn. Task group 1 (the endpoint) can therefore ship on its own, ahead of
  the orchestrator work.
- Out of scope: the Sounds-exclusives index (`.scratch/search-improvements/07`), a
  music-side index for two-sided matching (`.scratch/search-improvements/06` Tier 2), and
  any confirmation dialogue (`03`/`05`).
