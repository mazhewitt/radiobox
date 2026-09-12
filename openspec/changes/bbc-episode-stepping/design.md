## Context

See proposal.md — Why. What 01 (`bbc-episode-navigation`, archived
2026-09-12) left in place, and what this change must fit around:

- **Resolver.** `GET /programmes/:programme_id/episodes[?edition_of=]`
  (newest-first, cap 50, 60 s feed cache shared with Tier 1 resolve) joins
  `heard` / `resume_from_s` from the persisted `episodeMemory.ts` store. The
  store already holds `last_played_at` per pid (written on every play start
  and resume) but the listing does not expose it. `/state` carries
  `programme_id` / `episode_pid` only while an item is loaded: `stop` and
  end-of-file reset `currentState` to `{ state: 'idle' }`
  (`resolver/src/playback.ts`), so the live state cannot be the stepping
  cursor for the headline case ("I just finished it, play the one before").
- **Orchestrator.** `on_demand::execute(state, tool, name, heard_text,
  can_ask)` resolves candidates → verdict → `plan_episode` (Tier 1 only:
  listing → `decide_episode_play` → `EpisodePlan::{AsToday, Play, Ask}`) →
  `play_chosen(.., episode_pid)` → seek → `record_last_bbc` → confirmation.
  `skills/bbc.rs::dispatch_audio` turns `PlayOutcome::{Played, Ask,
  AskEpisode}` into a spoken confirmation or a follow-up window;
  `dispatch_episode_answer` plays by pid on the re-entry turn. The BBC skill's
  `claim` is regex for live stations and the `bbc` keyword; everything else
  goes through the scoped LLM call (the copy of the 6-step block debt 03
  describes).
- **Spotify.** `spotify/episodes.rs` holds `Direction`, `EpisodeSelector`,
  `SelectErr`, `classify_episode_selector`, `select_episode` (over
  `EpisodeMeta` with Spotify's `release_date` / precision) and
  `spotify/episode_date.rs` holds `parse_relative_date` /
  `is_relative_date_token`. All `pub(crate)`, all pure, none Spotify-specific
  except the `EpisodeMeta` field names and the coarse-precision rule.
- **Voice crate.** `Command::PlayAudio { name, heard_text }` and
  `ResolvedPlayable::Audio(String)` (17 match sites across
  `radiobox-voice` and the orchestrator). `Command::PlaySpotify` already
  carries `episode: Option<String>` and `tool_call_to_command` reads it with
  a trim-and-drop-empty `pick`.
- **Tool schemas** live once in `radiobox-common/src/skill_prompts.rs`
  (`play_audio_schema` feeds both the scoped BBC tool subset and the
  aggregator union; `GET /mcp/tools` serves the same array). The BBC
  extraction rule is duplicated between `BBC_PROMPT_FRAGMENT` (aggregator)
  and `BBC_SCOPED_SYSTEM_PROMPT` (bbc.rs).
- **Corpus.** `sounds/manifest.toml` entries (WAV + expected tool/entity)
  drive the voice eval; the entry has no `episode` expectation today.
  `deploy/satellite/tests/*.sh` legs run under `make test-vm`, and 01 showed
  that new spoken fixtures can be synthesised with the Piper container on
  the VM (`sounds/followup-yes.wav`).

## Goals / Non-Goals

**Goals:**

- One selector vocabulary and one pure selection function shared by Spotify
  and BBC, with provider differences expressed as parameters, not copies.
- Stepping that works after the episode has finished and after restarts,
  without adding a second memory of "what played" on the orchestrator side
  (D5 from the programme README: the resolver is the only owner).
- The bare phrases ("play the one before") never touch the LLM and never
  re-resolve the programme by title.
- Misses are spoken, specific and never a silent replay of the newest.
- bbc.rs gets smaller, not larger: the scoped-call block moves out, the
  selector logic lives in `episode_play.rs` / the shared module.

**Non-Goals:**

- Migrating the other seven skills onto the shared scoped-call helper (debt
  03 in full) — bbc.rs only; the helper's shape is the seam they can move to
  later.
- Collapsing the `Command` / `ResolvedPlayable` parallel enums (debt 04).
  `episode` rides on the existing variants; the tax is paid once.
- Any change to what Spotify plays for any utterance.
- Stepping on Tier 3 brands, or a deeper-than-50 listing.

## Decisions

### D1. Lift the selector into `crates/radiobox-orchestrator/src/episode_selector/`

Move `Direction`, `EpisodeSelector`, `SelectErr`, `classify_episode_selector`,
`select_episode` and the whole of `episode_date.rs` into a new
provider-neutral module (`episode_selector/{mod,date}.rs`); `spotify/mod.rs`
re-exports what its callers use so the Spotify skill and its wiremock tests
change only their `use` lines. Two parameters express the provider
differences:

- `classify_episode_selector(token, Numerals::Accept | Numerals::Reject)`.
  Spotify passes `Accept` (its spec names "first" / "second" / a bare N);
  BBC passes `Reject`, under which a word ordinal or a number is
  `Unrecognised`. `Reject` also admits the radio direction words `older` /
  `earlier` (= Prev) and `newer` (= Next) — what people actually say about
  radio episodes. These are **BBC-only**: under `Accept` they stay
  `Unrecognised` (→ "no selector" → latest episode), because Spotify's
  live spec enumerates its four direction words exhaustively and this
  proposal's Non-Goals forbid changing what Spotify plays for any
  utterance. (Amended after review: the original text widened the
  vocabulary for both providers, which would have turned "play an older
  Hard Fork" from "latest episode" into a spoken selector miss.)
- `select_episode` becomes generic over a small trait `SelectableEpisode {
  fn release_day(&self) -> DayPrecision }` where `DayPrecision::{Day(NaiveDate),
  Coarse, Unknown}`. Spotify's `EpisodeMeta` maps its `release_date` +
  precision onto it (coarse → the existing `CoarsePrecision` error); the
  resolver's `Episode` maps `published_at` (RFC 3339 → the date) and never
  reports coarse. The stepping arithmetic (newest-first, Prev = +1, Next =
  −1, `NothingPlaying` without a cursor) is untouched.

*Alternative rejected:* a BBC-side copy of the classifier. It is 60 lines
today; two copies would drift exactly the way the programme README warns
(debt 03/04 pattern), and the Spotify tests already cover the shared core.

### D2. The cursor comes from the listing's `last_played_at`, with the live state taking precedence

The resolver already records `last_played_at` per episode; the listing entry
gains it (`null` when never played). The orchestrator's cursor for a
programme is:

1. the resolver's `/state` `episode_pid` when `/state` is `playing` or
   `paused` and its `programme_id` equals the programme's — the user is
   pointing at what they hear now;
2. otherwise the listing entry with the greatest `last_played_at`;
3. otherwise no cursor → `SelectErr::NothingPlaying` → the spoken miss.

Rule 1 matters when the user steps back to an older episode and then says
"the next one": the most recently *started* episode is also the playing one,
so 1 and 2 agree in practice, but 1 is the intent and costs one cached
`/state` read. Rule 2 is what makes "I just finished it" and "the VM
restarted overnight" work, and it is the resolver's memory — no orchestrator
copy (D5 of the programme). `last_bbc.episode_pid` stays what it is (the
provider-named-resume target) and is *not* consulted for stepping: it is
lost on orchestrator restart and would be a second owner.

*Alternative rejected:* keep `episode_pid` on `/state` after stop. That
changes the meaning of `/state` for every reader (now-playing, resume
detection, the satellite) to fix one consumer.

### D3. Selection runs inside `on_demand::execute`, after the candidate verdict

`execute` gains `selector: Option<EpisodeSelector>`; `dispatch_audio` /
`http/tools.rs` classify the raw `episode` token before calling it. The
verdict machinery (deterministic clear, ranking, ask-on-ambiguous) is
unchanged: a selector never changes *which programme* resolves. After
`Confident(chosen)`:

- `chosen.source != tier1` with a selector → `PlayOutcome::EpisodeMiss`
  (the Tier 3 rule). Without a selector Tier 3 plays as today.
- Tier 1 with a selector → `plan_selected_episode`: unfiltered listing
  (fails open to `plan_episode`'s no-selector path on error, like today);
  cursor per D2; edition listing `edition_of=<cursor>` (or of the newest
  entry when there is no cursor and the selector is a date); `select_episode`
  over the edition listing with `playing_index` = cursor's index there.
  Result → `EpisodePlan::Play { episode_pid, title, resume_from_s, announcement:
  None, named: true }` / `Ask(EpisodeAsk { kind: BeforeNewest, .. })` /
  `EpisodeMiss`.
- `EpisodeSelector::AbsoluteOrdinal(1)` ("latest") and `Unrecognised` take
  the existing `plan_episode` path unchanged — "play the latest More or
  Less" is a plain heard-aware play, per spec.

`EpisodePlan::Play` gains a `named` flag so the confirmation is "Playing More
or Less, <title>" for every selected episode (today the title is only spoken
alongside a resume suffix). `EpisodeAsk` gains `kind:
EpisodeAskKind::{UnheardOffer, BeforeNewest}`; `bbc_episode_offer_outcome`
picks the prompt and sets `on_dismiss` only for `UnheardOffer` (D12: "no" to
"shall I play the one before?" plays nothing). The re-entry path
(`dispatch_episode_answer`, candidate id `episode-<programme>-<pid>`) is
reused as is.

The miss is a new `PlayOutcome::EpisodeMiss` rather than an `AppError`
variant: `dispatch_audio` speaks `EPISODE_NOT_FOUND` ("I couldn't find that
episode.") through the existing `speak_error` path and returns
`SkillFailure::UnknownEntity`; `played_or_refuse` on the MCP surface maps it
to HTTP 404 `unknown_entity`. Logged as `episode.decision = "miss"` with
`episode.miss_reason = nothing_playing | out_of_range | no_episode_on_or_before_date | tier3`.

### D4. `episode` rides on `PlayAudio` / `Audio`

`Command::PlayAudio { name, episode: Option<String>, heard_text }` and
`ResolvedPlayable::Audio { name, episode: Option<String> }`;
`tool_call_to_command` uses the same `pick` as `play_spotify`. The 17 match
sites are mechanical (`Audio(name)` → `Audio { name, .. }`). The MCP
`PlayAudioArgs` gains `#[serde(default)] episode`. This is the debt 04 tax
the README predicted (~8 edits in 3 crates); it is not widened.

*Alternative rejected:* carrying the token on `ResolvedCommand` or in the
`Claim`. Both hide an argument of one tool in a struct every skill sees, and
neither reaches the MCP path.

### D5. Prompt rule and schema in one place

`play_audio_schema` gains the optional `episode` property whose description
carries the verbatim-token rule (mirroring `play_spotify`'s wording so the
two examples read the same to the model). The BBC extraction rule is stated
once in a shared `BBC_EPISODE_RULE` string that both `BBC_PROMPT_FRAGMENT`
(aggregator) and `BBC_SCOPED_SYSTEM_PROMPT` (scoped) include — the scoped
prompt moves into `radiobox-common` beside the fragment so the two cannot
drift (debt 04 §registration notes exactly this split). Examples in the
rule: "play the previous More or Less" → `episode='previous'`; "play last
Saturday's More or Less" → `episode='last saturday'`; "play More or Less from
yesterday" → `episode='yesterday'`; "play More or Less" → unset. The
`CRITICAL — copy the title verbatim` rule is extended: the selector words
are removed from `name`.

### D6. Bare phrases are a regex claim with a pid, not a title

`BbcSkill::claim` gains a third arm: `STEP_PATTERNS` over the normalised
utterance (`^(?:play |put on )?(?:the |an? )?(?:one before|previous one|one
after|next one|older one|newer one|earlier one|later one)$` and the
`episode`-for-`one` variants, mapped to `Direction`). The claim is taken only
when `current_provider == Bbc` and `last_bbc` is `OnDemand` with a
`programme_id` (Tier 1 only records one, so a Tier 3 item cannot be
stepped — consistent with D3). The claim stashes `Audio { name:
last_bbc.station_or_title, episode: Some(word) }` for the activations record
and dispatch routes the `bbc-step` diagnostic to a new
`dispatch_episode_step(ctx, programme_id, selector)` that skips candidate
resolution and calls the D3 planner directly with the known pid. This is the
same "carry the pid, not the label" lesson as 01's answer turn.

`PlaybackControlSkill` is registered before BBC, so the bare verbs `next` /
`previous` never reach this arm; the patterns require the "one"/"episode"
noun so "next" alone cannot match even if order changed.

### D7. The scoped-call block leaves bbc.rs

`skills/scoped_extract.rs`: `pub(crate) async fn scoped_extract(skill_id:
&'static str, system_prompt: &str, tools: &[Value], text: &str) ->
anyhow::Result<ResolvedCommand>` = `Input::text` → `VoiceConfig::for_intent()`
→ `voice.intent` span (`scope=scoped`, `skill`, `model`) → `ollama::chat`
(think: false) → span end on the chat result → `tool_call_to_command` →
`resolve`. bbc.rs keeps only its policy: `is_recoverable_clarify` /
`extraction_error_to_skill_failure` and the clarify-on-failure branch. Other
skills are not migrated (Non-Goals) but the span attrs are asserted by the
existing `voice_intent_spans` test so the helper cannot change them.

### D8. Date selection edition rule

A relative date needs an edition too (the More or Less feed has three cuts a
week). With a cursor, the cursor's edition; without one, the newest entry's
edition. The residual is a programme whose newest item is a bonus cut and
which has never played on this box; the miss is then possible ("last
Saturday's" finds the bonus feed's nearest) and is acceptable for a first
cut — the programme README's D10 names the cursor's edition as the rule and
this is the closest analogue when there is none.

### D9. Corpus and fixtures

`sounds/manifest.toml` `Entry` gains optional `episode` (expected selector
token); the eval harness compares it when present so a regression in the
extraction rule is caught by `make eval`, not by the VM leg. New WAVs are
synthesised with the VM's Piper container as 01 did: "play the previous
more or less", "play last saturday's more or less", "play the one before",
"play the next more or less". The `make test-vm` leg
(`deploy/satellite/tests/episode-stepping-e2e.sh`) seeds the memory by
playing the newest by pid and stopping, then checks the three headline
paths via `/say` and the voice path.

## Risks / Trade-offs

- [The scoped model puts the selector words into `name`] → the BBC rule
  strips them explicitly with examples; the corpus rows pin it; and a
  selector left in the name still resolves the programme through the
  candidate ranker (which tolerated "the latest X" before). Worst case is
  today's behaviour, not a wrong programme.
- [`older` / `newer` leaking into the Spotify vocabulary] → gated on
  `Numerals::Reject`, pinned by both a classifier test and a wiremock
  `resolve_show_episode_pick` test asserting "older" still plays the latest
  episode; the Spotify spec is untouched.
- [`/state` read on every stepping turn] → one local HTTP call on the
  stepping path only (never on plain "play X"); a failure falls through to
  rule 2, logged.
- [Two listing calls (unfiltered + edition)] → both hit the 60 s cache after
  the first; measured in 01 at ~1 ms cached.
- [Bare phrase claimed while a BBC item was *last* but Spotify is now
  playing] → the claim requires `current_provider == Bbc`, which every
  Spotify play flips; verified by a claim test.
- [Mixed deploy: old resolver, new orchestrator] → `last_played_at` absent
  → treated as never played → relative ordinals miss ("I couldn't find that
  episode") until the resolver ships; dates still work. Resolver deploys
  first, as 01 did.
- [17 mechanical enum edits] → compiler-driven; `cargo build --workspace`
  is the check, plus the tool-schema parity test.

## Migration Plan

1. Resolver: listing `last_played_at` (additive); `make deploy-vm`; curl the
   listing and confirm the field.
2. Orchestrator: selector module lift (Spotify tests green before any BBC
   code), voice-crate enum fields, schema + prompts, planner, claim, e2e.
3. `make test-all`; prod later as a normal deploy (resolver first). Rollback
   is a redeploy of the previous orchestrator image; the resolver field is
   harmless to an old orchestrator.

## Open Questions

None that change the specs or tasks. Whether the shared `scoped_extract`
helper should take the remaining seven skills is debt 03's call, not this
change's.
