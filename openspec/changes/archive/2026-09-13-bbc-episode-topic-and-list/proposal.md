## Why

Heard-aware play (01) and explicit stepping (02) let a listener say "another one" and "the one before", but not "the one about card shuffles" or "what else is there?" — the original complaint was *"I would like to hear different ones but I couldn't describe what I wanted"*. BBC Sounds answers that with a scrolling list of topic titles; by voice the equivalents are a topic match against the feed text and a short spoken list to pick from. Everything it needs (the heard-aware listing, the pid play path, the one-candidate follow-up window, the shared episode selector) shipped in `bbc-episode-navigation` and `bbc-episode-stepping`, so this is the third and last leg of the programme in `.scratch/bbc-episode-navigation/`.

The stepping retrospective also showed that the orchestrator ↔ resolver wire shape is tested from hand-typed stubs on both sides: a missing field in the resolver's `/play` reply was invisible to 1,300 green tests and cost ~2.5 h on the VM. This change consumes the same listing and play surfaces again, so it opens with resolver-generated contract fixtures that the orchestrator's stubs load, and every later task group builds on the pinned shape (`.scratch/resolver-contract-fixtures/01`).

Phase 3 (skills router, scoped BBC path) of `design/DESIGN.md`; content tier 1 (RSS) only; deploys to the VM for the e2e legs and then the Pi. No satellite change.

## What Changes

- **Pick an episode by topic.** `play_audio` / the scoped BBC call already carry an `episode` selector token. A token that is neither a relative ordinal, `latest`, a relative date, nor a bare number is now a **topic query**: the orchestrator scores it against every listing entry's `title` + `subtitle` + `description` (deterministic token scorer, no LLM), auto-plays a confident match and names it, and on an ambiguous match asks with the top three titles through the existing follow-up window. A topic search spans the programme's whole feed, not the 50-item listing cap (D15). Unheard matches outrank heard ones at equal score. No match is a spoken miss.
- **Hear what's there.** A new scoped BBC tool `list_episodes { name }` ("what other More or Less episodes are there?") speaks the three newest **unheard** episode titles of the current edition and opens a follow-up window whose candidates are those three; the reply resolves against them exactly as `PickFrom` does today. Three titles, no paging (D14).
- **Listing carries `description`.** The resolver's `GET /programmes/:pid/episodes` entries gain the RSS `description` text (segment lists, guests) so topic scoring has something to bite on, plus a `?limit=` up to the feed size for topic search.
- **Resolver-generated contract fixtures.** The resolver's route tests snapshot the bodies they actually emit for every orchestrator-facing route into `contracts/resolver/<route>/<case>.json`; the orchestrator's wiremock stubs for the listing, play and state surfaces load those files instead of hand-typed JSON, and a test-only `deny_unknown_fields` mirror flags fields one side has that the other ignores.
- **Apply-template process rule.** The first task group that crosses the HTTP boundary ends with `deploy-vm` + the change's own e2e, not the last one.

Nothing is removed. Not **BREAKING**: `episode` tokens that used to fall through to "plain play" (only a topic-shaped phrase could do that) now topic-match, which is the intended reading.

## Capabilities

### New Capabilities

(none)

### Modified Capabilities

- `episode-navigation`: the "unrecognised selector token behaves as plain play" clause of *An episode selector on a play request picks a specific episode* becomes "is a topic query"; new requirements *A topic phrase picks the best-matching episode* and *A spoken list offers the newest unheard episodes*; the listing requirement gains `description` and `limit`.
- `speech-understanding`: the BBC scoped tool set gains `list_episodes`; the episode-selector prompt rule covers topic phrases ("the one about X", "the one with X").
- `content-resolution-service`: orchestrator-facing response shapes are pinned by resolver-generated contract fixtures that the orchestrator's tests consume (the playback API and candidate-listing requirements gain a fixture clause).
- `mcp-tool-surface`: `play_audio.episode` accepts a topic phrase; an ambiguous topic match on a surface that cannot ask returns `unknown_entity` with the candidate titles in the error detail.

## Impact

- **Resolver** (`resolver/`): `tier1Rss.ts` `FeedItem.description`; `programmesRoute.ts` `description` + `limit`; new `tests/contract/*.test.ts` writing `contracts/resolver/**`. Container image changes → `deploy-vm` before `test-vm`.
- **Orchestrator** (`crates/radiobox-orchestrator`): `episode_selector` gains a `Topic` class; new pure `skills::episode_topic` (scorer over listing entries, confident/ambiguous/miss decision) and `skills::episode_list`; `on_demand_plan` gains topic and list plans; a three-candidate `PickFrom` window from the BBC skill; `resolve::Episode.description`; `tests/resolver_contract.rs` helper + migrated stubs in `last_bbc_memory_tests`, `bbc_tests::episode_*`, `mcp_contract_episode_selector`, `resume_tests`.
- **Voice** (`crates/radiobox-voice`, `radiobox-common`): `list_episodes` tool schema + `Command::ListEpisodes`; `BBC_EPISODE_RULE` topic examples; corpus rows and Piper WAVs for the topic and list phrasings.
- **Repo**: new top-level `contracts/` directory (owned by neither service; resolver writes, orchestrator reads); `.claude/commands/opsx/apply.md` process rule.
- **Tests**: `deploy/satellite/tests/episode-topic-e2e.sh` wired into `deploy/test-all.sh` (topic auto-play, ambiguous ask + reply, spoken list + reply).
- **Not touched**: satellite, Spotify, Tier 3 (a topic on a Tier 3 programme is a spoken miss like any selector), the follow-up round cap.
