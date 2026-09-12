## Why

Having finished the latest More or Less, mazda could not ask for the one
before it (real failure, 2026-09-11). `bbc-episode-navigation` (shipped
2026-09-12) fixed the *replay* half — the system now remembers what was heard,
resumes part-heard episodes and offers the newest unheard one — but there is
still no way to *name* a different episode of a BBC programme: `play_audio`
takes only a programme name, BBC on-demand always selects the newest RSS item,
and the playback verbs `next`/`previous` are a deliberate refusal on the BBC
provider. Spotify already has exactly this interface (`play_spotify.episode`:
"the previous Hard Fork", "yesterday's Pivot") with a deterministic,
provider-agnostic classifier sitting in `spotify/episodes.rs`. This change
lifts that interface onto BBC programmes, reusing the listing, play-by-pid and
one-candidate follow-up window that 01 shipped. Promoted from
`.scratch/bbc-episode-navigation/02-stepping-selector.md` (all decisions
taken: D3, D4, D10, D12).

## What Changes

- **`episode` selector on `play_audio`.** The scoped BBC extraction and the
  aggregator both extract WHICH episode the user named into an optional
  `episode` token, verbatim, stripped of "the" / "episode" / "one" — the same
  rule `play_spotify` uses. "play the previous More or Less" → `name = "More or
  Less", episode = "previous"`; "play last Saturday's More or Less" → `episode
  = "last saturday"`. The MCP `play_audio` tool gains the same optional field.
- **One shared selector classifier.** `classify_episode_selector`,
  `select_episode` and `parse_relative_date` move out of `spotify/` into a
  provider-neutral module both skills use. On the BBC path the recognised
  selectors are relative ordinals (previous/before/older/earlier = older;
  next/after/newer = newer), `latest`/`newest`, and relative dates
  (yesterday, weekday, last \<weekday\>, last week). A bare number or a word
  ordinal ("episode 3", "the second one") is **not** a selector on BBC — the
  feeds carry no episode numbers, and "first" is ambiguous between newest-first
  position and oldest — so it falls back to today's behaviour (newest), as the
  spec already says for an unrecognised token. Spotify keeps its numeric
  ordinals; nothing changes for it.
- **Stepping and dating over the 01 listing.** For a Tier 1 (RSS) programme
  with a recognised selector the orchestrator fetches `GET
  /programmes/:pid/episodes`, resolves the selector against it, and plays by
  `episode_pid`. Relative ordinals anchor on the programme's **cursor**: the
  episode the resolver is currently playing when it belongs to that programme,
  otherwise the programme's most recently played episode from the resolver's
  memory (survives EOF, stop and restarts). Stepping stays within the anchor's
  edition (D10) and does not skip heard items — "the one before" is the
  adjacent item whether or not you've heard it. Date selection picks the
  nearest episode published on or before the target date, within the edition
  of the cursor when there is one and of the newest item otherwise.
- **The listing exposes `last_played_at`** so the orchestrator can find the
  cursor without a second endpoint. The resolver already stores it per
  episode; the entry gains the field (`null` when never played).
- **Bare stepping phrases with no programme named** ("play the one before",
  "the previous one", "play the next one", "an older one") are regex claims on
  the BBC skill, taken only when the BBC provider is current with an on-demand
  item; they never reach the LLM. They anchor on what is playing (or last
  played) and step within that programme.
- **Misses speak and do not play.** No cursor for a relative ordinal, a step
  off either end (except "next" on the newest, below), no episode on or before
  the date, or a recognised selector on a Tier 3 candidate → "I couldn't find
  that episode." and nothing plays — never a silent latest. A listing that
  cannot be fetched keeps today's fail-open play of the newest.
- **"Next" while already on the newest asks** (D12): "That's the newest one.
  The one before is \<title\>, shall I play it?" — the one-candidate window
  from 01; "yes" plays it, "no" or silence plays nothing.
- **The stepped-to episode is named and resumes.** Confirmation is "Playing
  More or Less, \<episode title\>", plus "from N minutes in" when that episode
  has its own resume point (the feed title is the only identity the BBC gives
  an episode, and stepping back to something half-heard is the main resume
  case).
- Riding along on touched surfaces (architecture-debt co-requisites named in
  the programme README): bbc.rs sheds its copy of the scoped-LLM-call block
  behind a shared helper (debt 03, bbc only); the `Command` /
  `ResolvedPlayable` parallel-enum tax is paid but not widened (debt 04 —
  `episode` rides on the existing `PlayAudio` / `Audio` variants).
- **Not in this change:** making the bare playback verbs `next`/`previous`
  step episodes (the refusal in `playback` stays; the phrasings above are the
  interface until real utterances say otherwise); topic picks and spoken lists
  (programme issue 03); Tier 3 brands (their children listing is
  page-1-alphabetical, so stepping there is unreliable — a selector on a Tier
  3 pick is a spoken miss); Spotify behaviour changes.

## Capabilities

### New Capabilities

_None — explicit stepping extends the `episode-navigation` capability 01 created._

### Modified Capabilities

- `episode-navigation`: new requirements for the `episode` selector on BBC
  programmes (classification, cursor, stepping within an edition, relative
  dates, spoken misses, the "next on newest" question, the named
  confirmation) and for bare stepping phrases with no programme named; the
  programme episode listing entries gain `last_played_at`.
- `speech-understanding`: `play_audio` gains an optional `episode` argument
  with the same verbatim-token extraction rule as `play_spotify.episode`;
  the "exactly one play tool for non-live audio" wording is updated to name
  the new parameter.
- `mcp-tool-surface`: `/mcp/tools/play_audio` accepts optional `episode`; the
  served schema still matches the one shipped to Gemma.
- `skill-routing`: the BBC skill claims the bare stepping phrasings via regex
  when BBC on-demand is current, with precedence over the Spotify keyword
  claim and without stealing turns when Spotify is current.

## Impact

- **Tiers / VPN:** Tier 1 (RSS) only — one feed listing (60 s cache from 01),
  no VPN, no browser. Tier 3 picks with a selector speak a miss and play
  nothing; without one they play as today.
- **Deployment targets:** `vm` / prod resolver container (listing field only,
  no unit or volume changes, no `test-from-scratch-deployment`);
  `mac-studio` orchestrator (new tool argument, prompt fragment, regex claims,
  shared selector module). Mixed deploys are safe both ways: an old resolver
  simply omits `last_played_at` (the orchestrator treats it as never played);
  an old orchestrator never sends `episode`.
- **Code:** `resolver/src/programmesRoute.ts` (+ `episodeMemory.ts` flag
  join; `spotify-playback` spec untouched — Spotify's behaviour does not
  change, only where its classifier lives); `crates/radiobox-voice/src/{types,tools,resolve}.rs` (`episode` on
  `PlayAudio` / `Audio`); `crates/radiobox-common/src/skill_prompts.rs`
  (schema + BBC prompt fragment + aggregator rule); new
  `crates/radiobox-orchestrator/src/episode_selector/` (lifted from
  `spotify/{episodes,episode_date}.rs`, Spotify re-pointed);
  `crates/radiobox-orchestrator/src/{skills/bbc.rs, skills/episode_play.rs,
  on_demand.rs, http/tools.rs, resolve/episodes.rs}`; new shared
  `skills/scoped_extract.rs` (bbc.rs migrates, other skills untouched);
  routing corpus rows in `crates/radiobox-voice/src/eval.rs`; a
  `deploy/satellite/tests/episode-stepping-e2e.sh` leg for `make test-all`.
- **Phase:** Phase 2+ on-demand UX; second of three programme issues under
  `.scratch/bbc-episode-navigation/`.
