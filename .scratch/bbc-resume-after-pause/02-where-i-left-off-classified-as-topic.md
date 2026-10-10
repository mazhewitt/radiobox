# Bug: "play X where I left off" refuses — the phrase is scored as an episode topic

Status: ready-for-agent
Priority: medium
Reported: 2026-10-10
Reporter: mazda (prod incident, turn `cf47ea73-d2fc-4dc3-a0c1-73c0e59e4bb8`)
Implement via OpenSpec promotion (this changes the spec'd selector classification).

## Symptom

"hey jarvis, play from our own correspondent where I left off" (16:30:50 UTC)
found the right programme and then refused with "I couldn't find that
episode."

```
orch  on-demand ranked: candidate selected rank_path="llm_ranked" chosen_programme_id=b006qjlq query=our own correspondent
orch  topic phrase matched no episode programme_id=b006qjlq episode.decision="topic" episode.topic_outcome="miss" episode.miss_reason="no_topic_match"
orch  episode selector resolved nothing; refusing
wakeword dispatch ... returned HTTP 404 {"ok":false,"tool":"play_audio",...,"error":{"kind":"unknown_entity"...
```

Thirteen seconds later, a plain "play from our own correspondence" resumed
the same episode from 1167 s (`episode.decision="play_latest"
episode.resume_from_s=1167`). Asking explicitly to resume made it fail; not
asking worked.

## Root cause

The scoped LLM put "where i left off" in `play_audio`'s `episode` argument.
`crates/radiobox-orchestrator/src/episode_selector/mod.rs::classify_episode_selector`
classifies any token that is not an ordinal or a date as
`EpisodeSelector::Topic`. `on_demand_plan.rs::plan_topic` then scores it against
the feed, nothing matches, and the spec requires a miss to refuse
(`openspec/specs/episode-navigation/spec.md` line 201: no fallback to newest).

The spec (line 199) enumerates the classes: relative ordinal, newest,
relative date, "otherwise a topic phrase". There is no resume class.

## Decision

Add a **resume phrase** selector class for BBC (`Numerals::Reject`) only.

- **Classification.** In `classify_episode_selector`, under
  `Numerals::Reject`, check before the date and topic fallbacks. Lowercase,
  strip punctuation, collapse whitespace, then strip one optional leading
  `from` / `at` / `back`. A token that then **equals** one of the following
  is `EpisodeSelector::Resume`:
  - `where i left off`, `where we left off`, `where you left off`
  - `where i left it`, `where we left it`
  - `where i stopped`, `where we stopped`, `where i was`, `where we were`
  - `where i paused it`, `where i paused`
  - `continue`, `carry on`, `resume`

  Whole-token equality only, no substring match. "the one about where I was
  born" stays a topic.
- **Spotify unchanged.** Under `Numerals::Accept`, return exactly what it
  returns today. Today that is `Topic(...)`, which
  `skills/spotify/episodes.rs` treats like `Unrecognised`. Spotify behaviour
  must be byte-identical: the `bbc-episode-stepping` non-goals forbid changing
  what Spotify plays for any utterance.
- **Planning (`on_demand_plan.rs::plan_selected_episode`).** `Resume`
  targets the programme's **cursor episode**, using `cursor_for(programme_id,
  snapshot, listing)` as relative stepping already does. Play that episode by
  pid with its `resume_from_s` (the resolver's per-episode memory,
  `RESUME_FLOOR_S` applies), using the same play-and-seek path and
  confirmation as a stepped-to episode. Spec §"A stepped-to episode is named
  and resumes", line 362: "Playing <programme>, <episode title>, from N
  minutes in". Log `episode.decision = "resume"`.
- **No cursor** (the programme was never played): behave exactly as **no
  selector**, i.e. the plain heard-aware play of the newest episode. It never
  refuses, because the user asked to resume, not to pick a specific episode.
- **Tier 3:** `Resume` on a Tier 3 pick also behaves as no selector, not the
  Tier 3 miss.
- The listing-unavailable fallback is unchanged: play the newest episode, as
  for other selectors.

OpenSpec: create a change (e.g. `episode-selector-resume-phrase`) with a
MODIFIED delta of `episode-navigation` §"An episode selector on a play request
picks a specific episode of a programme". Add the resume class to the
enumeration in line 199, plus scenarios for:

- resume phrase with a cursor resumes the cursor episode
- resume phrase with no cursor plays as no selector
- "the one about where I was born" is still a topic
- Spotify is unaffected

Implement in the same iteration; it's small.

## Test surface

- `episode_selector/mod.rs` unit tests (existing table near line 700). Failing
  first: `classify_episode_selector("where i left off", Numerals::Reject) ==
  Resume`, plus the `from`-prefixed and punctuated forms. `Accept` is
  unchanged. A topic containing "where I was" is still a `Topic`.
- `on_demand_plan` / `skills/bbc_tests.rs` stub-resolver tests (contract
  fixtures via `resolve::contracts::contract`). Resume with a cursor
  `/play/chosen`s the cursor's pid, seeks to its `resume_from_s` and speaks
  "…from N minutes in". Resume with no cursor equals the no-selector outcome
  (`play_latest`).
- `make test-local`.

## Couplings

- Sibling 01 (bare "resume" via `resume_bbc`) touches
  `http/playback/mod.rs` and `playback_ops/resume.rs`, not the selector or
  planner. No shared files.
