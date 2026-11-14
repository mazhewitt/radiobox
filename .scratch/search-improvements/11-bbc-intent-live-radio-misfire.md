# "Play the world at one" plays BBC World Service — intent extraction misfires to live radio

Status: done (implemented 2026-11-14) — was: ready-for-agent (re-queued 2026-11-14, Maz — **a bare stepping phrase such as "play the next episode" never takes a probe hit; losing the programme "The Next Episode" by name is accepted**; remaining: unit 2; see "## Re-queued 2026-11-14" at the bottom) — was: ready-for-human (escalated 2026-11-12, scratch-loop: two attempts failed) — was: ready-for-agent (unit 1 landed 2026-11-12; remaining: unit 2 (probe sees the programmes index)) — was: ready-for-agent (refined 2026-11-11, Maz — **option C: the index probe sees the programmes index; a hit from either source means "BBC on-demand programme"; Spotify elimination stays off**; two serial units, see "## Refined 2026-11-11" at the bottom) — was: needs-info — **downgraded 2026-08-02 from ready-for-agent.** The
recorded decision is not implementable: both station vocabularies are already/clear
anchored closed sets, so there is nothing to anchor. Needs a re-decision on
which layer fixes it. See "Finding 2026-08-02" below.
Reported: 2026-07-28
Reporter: mazda (observed live on the dev VM during the [[archive/07-sounds-exclusives-catalog]] human check)

## What

Spoken to the dev VM, wake word and ASR both clean:

```
raw_transcript      = hey jarvis, play the world at one.
stripped_transcript = play the world at one.
```

The box answered **"playing BBC World Service"** and started the live station.
`The World at One` is a Radio 4 programme; BBC World Service is a station. The
user got a different thing, on a different tier, with no clarification.

## Where it goes wrong

Not in the resolver, and not in search. The resolver was handed
`kind: live_radio` and behaved correctly for that input:

```
orch.catalog_probe   outcome=below_threshold score=0.667
picker               picker_pick=bbc confidence=0.985 mechanism=classifier
voice.intent         model=gemma4:e4b-nvfp4 scope=scoped skill=bbc   541 ms
resolver.tier1       outcome=skip skip_reason="live_radio"
resolver.tier2       outcome=win
resolver.tier3       outcome=skip skip_reason="live_radio_no_tier3"
```

So the **scoped intent extraction for the `bbc` skill** turned an on-demand
programme request into a live-station request. The station matcher then did
what it was asked and matched "world" → BBC World Service. Everything
downstream of the intent call is working as designed; the merged search path —
and therefore the whole programmes index — is never consulted on this turn.

## Why it matters more than one wrong answer

This is a **kind** error, not a ranking error, and the existing safety net does
not cover it:

- The verdict/confirm work ([[archive/03-never-blind-play]], [[archive/05-resolution-verdict-and-confirm]])
  operates on *candidates within a kind*. A turn that resolves to live radio
  never produces on-demand candidates to be unsure about, so no amount of
  confidence plumbing on the search path will catch this.
- The catalog probe scored 0.667 and fell through, which is correct behaviour
  for a probe that only reads `catalogCache` — but note it would have scored
  much higher against the programmes index, where the programme is present as
  `World at One` (`b006qptc`). See task 4.7 of `sounds-programmes-index` and
  [[archive/02-provider-routing-index-probe]]: the probe currently answers "which
  provider", not "which kind", and widening what it reads is already an open
  decision there.
- Station names are a small closed set. A programme whose title merely
  *contains* a station word ("world", "news", "radio", "four") is the general
  case here, not a one-off: `The World at One`, `The World This Weekend`,
  `The News Quiz`, `Radio 4 Appeal` are all exposed.

## Sibling

`04-spotify-side.md` §C is the same failure class on the
Spotify side — the query handed to the provider does not describe what the user
asked for. This one is BBC-side and picks the wrong *tier* rather than the wrong
*query string*.

## Decision (mazda, 2026-08-01)

**Fix at layer 2: anchor the station vocabulary.** Require the utterance to
*be* a station name rather than merely to contain one, the same anchoring D7
applied to the generic-BBC vocabulary — where the note that "`The News Quiz`
starts with the same words" as "the news" already recorded exactly this
problem. Chosen because it is deterministic: the temp-0 gemma classification
has flipped on model and quant changes before (see the ASR-bump ↔ LLM-decider
coupling), so a prompt tweak (layer 1) is not a guarantee, and the fix must
hold across quant swaps.

Layer 3 (consult the programmes index before choosing the kind) was NOT
chosen — it cannot be decided alone, being entangled with task 4.7 /
[[archive/02-provider-routing-index-probe]] on what a probe hit means. It
remains the better long-term answer if the anchored vocabulary proves too
narrow; revisit when 4.7 is settled.

Test surface as written below: assert the *kind*, not the resolved PID, over a
table seeded with `The World at One`, `The World This Weekend`, `The News
Quiz`, `Radio 4 Appeal` plus the genuine station phrasings that must keep
working ("play radio four", "put the radio on", "play the world service").

## Finding 2026-08-02 — the decision above cannot be implemented

Checked against the code before dispatching. **Both station vocabularies are
already exactly what the decision asks for**, so there is no unanchored
matching to anchor:

- `crates/radiobox-orchestrator/src/skills/bbc.rs:77` — `STATION_PATTERNS` is
  four fully `^…$`-anchored regexes over a closed alternation
  (`STATION_PHRASE_INNER:75`). It lists `world service`; it does not list
  `world`. `"play the world at one"` cannot match it, and did not.
- `resolver/src/catalog.ts:47` — `resolveStationId` is an **exact** lookup on a
  whitespace-stripped key. `"the world at one"` → `"theworldatone"` → not a
  key → `null`.
- `resolver/src/resolver/cascade.ts:39` throws `unknown_entity` 404 on a `null`
  station. The trace in this issue shows `resolver.tier2 outcome=win`, so the
  station **did** resolve — meaning the string handed to the resolver was
  already a closed-set key (`"world service"` or `"world"`), never the spoken
  title.

So nothing loose-matched "world" to BBC World Service. **The scoped LLM
extraction both chose `kind: live_radio` and rewrote the programme title into
a station name, in one step.** This issue's own "Where it goes wrong" section
says the station matcher "did what it was asked" — that reading is correct, and
it means the fix cannot live in either vocabulary.

This is a known species, not a new one: the `gemma-nvfp4-think-false`
hallucination finding is "scoped BBC intent call mis-extracts a play request
into a wrong famous programme", and it was fixed there with a verbatim-copy
prompt rule.

### The re-decision

- **Layer 1 (prompt)** — apply the verbatim-copy rule to the scoped BBC
  extraction. Precedented; already fixed this class once. It was rejected on
  08-01 as "not a guarantee across quant swaps" — a fair objection, but one
  made while believing a deterministic layer-2 option existed. It does not, so
  the comparison that produced the rejection was never real. A prompt fix needs
  a **corpus row**, not just a unit test, precisely because of the quant-swap
  risk (see [[../picker-classifier-corpus-growth]]).
- **A deterministic pre-claim** — recognise a known programme title before the
  LLM is consulted, per the general prescription in the ASR-bump ↔ LLM-decider
  coupling note. This is layer 3 in different clothes.
- **Layer 3 as framed** — consult the programmes index before choosing kind.
  Now arguably unblocked: 4a shipped and the index carries `World at One`
  (`b006qptc`). Still entangled with task 4.7.

**Not downgraded lightly:** left at `ready-for-agent`, the loop would dispatch
an implementer that finds the vocabulary already anchored and either writes a
green no-op test or invents a fix nobody chose.

## Open questions

1. ~~**Fix where?**~~ — settled above. Original options retained for context: Three candidate layers, and the choice is not obvious:
   - Tighten the scoped intent prompt so a leading "the" plus a multi-word title
     biases to on-demand (cheap, but prompt-tuning is not a guarantee).
   - Anchor station matching the way D7 anchored the generic-BBC vocabulary:
     require the utterance to be a station name, not merely to contain one.
     D7's note that "`The News Quiz` starts with the same words" as "the news"
     is precisely this problem, already recorded once.
   - Consult an index before choosing the kind: an exact-ish title hit against
     the programmes index is strong evidence the user named a programme.
     Overlaps with 4.7 above and should be decided together.
2. **How common?** Wants the prod evidence table replayed for kind errors
   specifically — the existing table records what was *served* versus asked, but
   was read for ranking accuracy, not for tier confusion.

## Test surface

- Orchestrator intent extraction is the unit under test; a table of utterances
  → expected `kind` is the natural shape, seeded with the four collision titles
  above plus the genuine station phrasings that must keep working ("play radio
  four", "put the radio on", "play the world service").
- The regression must assert the *kind*, not the resolved PID — the whole defect
  is that the wrong tier was chosen before any PID existed.

## Where it lives

- `crates/radiobox-orchestrator/src/skills/` — the `bbc` skill's scoped intent
  extraction
- station resolution: `resolveStationId` (wired in `resolver/src/index.ts`)
- `crates/radiobox-orchestrator/src/http/listen/` — the turn pipeline that
  produced the trace above

## Related

- [[archive/07-sounds-exclusives-catalog]] — found during its human check; the index it
  built cannot help until the kind decision is right
- [[archive/02-provider-routing-index-probe]] — D7's anchoring decision is the nearest
  existing precedent, and task 4.7's "what does a probe hit mean" question is
  entangled with fix option 3
- `04-spotify-side.md` §C — same class, other provider

- 2026-09-23 (Claude, triage sweep): left at needs-info — the evidence gate is a **re-repro**,
  not a decision. Since this was filed the scoped BBC extraction got the verbatim-copy prompt
  rule (memory `gemma-nvfp4-think-false-hallucination`) and moved onto `skills::scoped_extract`
  (`architecture-debt-survey/03`, done 2026-09-21), so "play the world at one" may already
  extract correctly. Next step: say it to the VM (or `POST /listen` text input) a few times and
  read the `voice.intent` span's `kind`. Still misfires → pick layer 1 + corpus row vs layer 3;
  plays The World at One → close as fixed-by-03.

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Re-repro on the dev VM (2026-11-11, Studio)

`POST /say {"text":"play the world at one"}` ×3 → **3/3 BBC World Service** (`play_live_radio`,
`station_id: bbc_world_service`). Per turn: `orch.catalog_probe outcome=below_threshold
score=0.667` → picker `bbc` 0.985 → scoped extraction (`gemma4:e4b-nvfp4`) emits
`play_live_radio(station='World Service', heard_text='play the world at one')` (salvaged from
prose). The verbatim-copy prompt rule did not fix it.

Downstream checks on the same VM:
- `GET /catalog/match?q=the world at one` → `{"pid":"p02sx794","title":"World War One","score":0.667}`.
- `POST /resolve/candidates {"kind":"audio","name":"The World at One"}` → first candidate
  **`b006qptc` "World at One", `source: tier1`, score 1.0**; then `p0l7p059` (tier3 highlights, 0.75).
- `POST /resolve {"kind":"audio","name":"The World at One"}` → **`tier_exhausted`: "RSS feed for
  b006qptc had no items"** (`tiers/tier1Rss.ts:273`, `empty_feed`). A failed tier1 skips tier2/3
  (`resolveAudioByCandidate`, `resolver/src/resolver/cascade.ts`, `skip('tier1_path')`), so even a
  correctly routed request plays nothing.

### Decisions (Maz)

1. **Option C: consult the index before the live-vs-on-demand choice.** It runs as the existing
   phase-1.5 index probe (`skills/mod.rs` ~357, before the picker and the scoped LLM).
2. **What a probe hit means (settles `sounds-programmes-index` task 4.7):** a confident hit
   (single threshold **0.9**, unchanged) from the podcast directory **or** the programmes index
   means "this is a BBC on-demand programme". The orchestrator already acts on a hit as
   `ResolvedPlayable::Audio { name: m.title }` (on-demand by title, never live, never a PID;
   `skills/mod.rs` ~395), which is right for both sources. The probe response gains
   `source: "directory" | "programmes_index"`, logged on `orch.catalog_probe`, so the future
   elimination decision can tell them apart.
3. **The Spotify-elimination default stays OFF**; it is a separate later decision
   (`02-provider-routing-index-probe` / D6). This change must not alter any turn that misses the
   probe.
4. Station requests are unaffected: "play radio 4" / "play the world service" are claimed by the
   anchored `STATION_PATTERNS` (`skills/bbc.rs` ~77) in phase 1, before the probe.

### Unit 1 — make a routed programme playable (resolver)

- **First explain the disagreement:** for the same title, `/catalog/match` (`catalogMatch` →
  `bestTokenMatch`, `mergedSearch.ts:143`/`:289`) returns World War One 0.667, while
  `/resolve/candidates` (`tier1Search` / `searchCorpus` + merge) lists `b006qptc` at 1.0 as
  `tier1`. Find which corpus or normalisation each reads, and record it in Comments; it decides
  whether unit 2 is "widen" or "make the probe use the same scorer and corpus as tier1Search".
- **Fallback:** a `tier1` candidate whose RSS feed is empty (`empty_feed`) or missing falls back
  to that programme's BBC Sounds brand on tier 3 (the same `resolveBrandEpisodeVpid` /
  `/sounds/brand/<pid>` route that `toIndexCandidate` uses) and plays the latest available
  episode, instead of throwing `tier_exhausted`. Other tier1 errors keep their current behaviour.
  Spans: tier1 `miss_reason=empty_feed`, then the tier3 attempt, so the fallback is visible.
- Tests (vitest, offline, existing tier/cascade fixtures + the fake-mpv harness where play is
  involved): empty feed → tier3 brand → playing; feed present → tier1 unchanged; a non-empty-feed
  failure → unchanged error. Regenerate `contracts/resolver/` only if a response shape changes, and
  read the diff (CLAUDE.md contract rules).
- Note in Comments whether the empty feed looks geo- or time-dependent (memory
  `bbc-rss-feed-size-geo`); either way the fallback stands.

### Unit 2 — the probe sees the programmes index (resolver + orchestrator)

- `catalogMatch` also scores the programmes index (`setProgrammesIndex` / `ProgrammesIndexEntry`,
  same `scoreTitle` and the existing directory-vs-index tie-break), returns the best of both, and adds
  `source`. Keep the measured latency budget in mind (index scan 3–19 ms, task 4.8). Update the
  `/catalog/match` contract case (`cd resolver && npx vitest run tests/contract -u`), read the diff,
  then the orchestrator `resolve::catalog_match` type (`cargo test -p radiobox-orchestrator --lib
  contracts`).
- Orchestrator: record `source` on the `orch.catalog_probe` span; routing on a hit is unchanged
  (already on-demand by title).
- Spec: `skill-routing` / `content-resolution-service` describe the probe as the podcast
  directory and "hit ⇒ BBC". Update via a small OpenSpec change (probe corpus + `source` field +
  the 4.7 meaning above, elimination still off). Diff `openspec/specs/` after archiving.
- Tests: resolver unit: "the world at one" → `b006qptc`, `source` matching the corpus it came from,
  score ≥ 0.9; a directory-only title still returns `source: directory`; a nonsense query → null.
  Orchestrator routing test (contract fixture, not a hand-typed body): a probe hit with
  `source: programmes_index` dispatches BBC `Audio { name }` and never reaches the picker.
- **Regression sweep:** run the bare-`play X` utterances from the routing corpora and the
  programme README's prod evidence table through the widened probe. List any that **newly** cross
  0.9 and where they went before. Music-like titles that now hit a BBC programme are the risk
  (today a miss also goes to BBC via the picker, so it should be rare), but list them and stop if
  any is clearly wrong.

### Acceptance (VM, after both units)

`POST /say {"text":"play the world at one"}` ×3 → 3/3 plays *The World at One* (latest
episode), `route_path=index_probed`, `orch.catalog_probe source=programmes_index` (or `directory`,
per unit 1's finding). "Play the world service" still plays the live station.

## Comments

### 2026-11-12 (scratch-loop, opus-implementer + adversarial-critic) — Unit 1 landed

Unit 1: a `tier1` candidate whose RSS feed is empty (`empty_feed`) or missing (`not_found`) now falls back to its Sounds brand on tier 3 (`/sounds/brand/<pid>`, then `resolveBrandEpisodeVpid`, then tier 2) and plays the latest episode. Spans: tier1 miss with its miss_reason, then the tier3 attempt, then tier2. If the brand lookup misses: `tier_exhausted` with tried=[tier1, tier3], browser never started. Other tier1 failures unchanged. A play for a specific `episode_pid` keeps the old outcome (422 empty_feed / 404 not_found, no brand lookup). No response shape changed, so contracts were not regenerated. Spec deltas (MODIFIED) in `openspec/changes/tier1-empty-feed-brand-fallback/`. Tests: 5 new in cascadeSpanCharacterisation; 5 mutations all red; `make test-local` green.

Why the two endpoints disagree: same scorer, different corpora. `catalogMatch` -> `bestTokenMatch` -> `bestTokenIn(catalogCache)` reads only the podcast-directory catalog (mergedSearch.ts:143/:289); b006qptc is not in it, so the best match is "World War One" 0.667. `/resolve/candidates` gets b006qptc from the tier3 leg; `probeBrandRssFeeds` (mergedSearch.ts:464-491) HEADs the feed, gets 200, promotes it to `source:'tier1'`, where it scores 1.0. So unit 2 is "widen the probe's corpus" (programmes index), not "change the scorer". HEAD-200-but-zero-items is also how an empty-feed candidate gets labelled tier1. Not checked whether the empty feed is geo/time dependent (needs a fetch of b006qptc.rss from the VM's UK exit, memory bbc-rss-feed-size-geo); the fallback is needed either way.

### 2026-11-12 (scratch-loop) — escalated to ready-for-human: unit 2 attempts failed

Implementer returned pushback: the regression sweep found a clearly wrong new >=0.9 route. "play the next episode" now matches the real BBC programme "The Next Episode" (p0781wkb) at score 1.0; before the change the best match was "Crime Next Door" at 0.333. The stepping pattern in skills/bbc_step.rs:40 only claims that phrase when a BBC on-demand programme is current. In the other states (live radio current, Spotify current, nothing remembered) it falls through to the probe; bbc_tests.rs:3686 and :3702 pin that it is unclaimed in two of them. So the widened probe would send it to BBC and play that unrelated programme instead of reaching the picker.

Proposed fix, needing a decision: skip the probe, or refuse a hit, when the subject matches the bare-stepping pattern (reuse the bbc_step regex). Alternatively, accept the risk. The other nine new >=0.9 hits are all correct: BBC News for "news" and "the news" (as decision D14 says), PM, The News Quiz, World at One, Today, and The World This Weekend.

The uncommitted unit 2 changes were reverted with `jj restore`; the tree is back at main (unit 1 stays landed).

## Re-queued 2026-11-14 (Maz + Claude) — unit 2

### Decision (Maz)

Asked about "play the next episode" matching the real programme "The Next Episode" (`p0781wkb`),
Maz answered: "i wont listen to a program called 'the next episode' so it's ok."

Claude's reading of that (not Maz's words): take the fix proposed in the 2026-11-12 escalation.
The phrase stays a stepping command. That the programme "The Next Episode" can then not be
played by that bare name is accepted.

### What changes in unit 2

Unit 2 is as specified under "### Unit 2" above, plus this guard:

- When the subject matches the bare-stepping pattern (reuse the regex in `skills/bbc_step.rs`
  ~40; one predicate, not a copy), the phase-1.5 probe is skipped, or its hit is refused. The
  turn then goes where it goes today (picker / stepping), in every playback state.
- Tests, failing first:
  - "play the next episode" with live radio current, with Spotify current, and with nothing
    remembered: no probe route to `p0781wkb`; the turn reaches the same place as on main (the
    existing pins at `bbc_tests.rs` ~3686 and ~3702 stay green).
  - "play the world at one" still routes `index_probed` to `b006qptc`.
  - Mutation check: removing the guard makes the "next episode" test red.
- Regression sweep as before. The nine other new >=0.9 hits listed in the escalation are correct
  and expected. Stop only on a wrong hit that is not a stepping phrase.

### 2026-11-14 (scratch-loop, opus-implementer + adversarial-critic) - Unit 2 landed

Unit 2: the phase-1.5 index probe now sees the programmes index (resolver `/catalog/match` widened; orchestrator `catalog_probe` consumes `programmes-index` / `directory` contract cases; span source recorded). Bare-stepping guard: the probe is skipped when the extracted subject matches the shared stepping predicate.

Critic finding (confirmed, fixed): the guard first ran the stepping pattern over the whole utterance, which only allows a `play` / `put on` prefix, so "listen to the next episode" and "stick on the next episode" still probed and could route to "The Next Episode" (p0781wkb). The guard now checks the extracted subject, still one shared predicate: in crates/radiobox-orchestrator/src/skills/mod.rs (~line 413) `bbc::extract_play_subject(&utt.text).filter(|s| bbc_step::step_selector_token(s).is_none())`. The pattern's verb is optional, so "the next episode" matches alone. Probe, hit routing and fall-through are otherwise unchanged.

Tests (failing first): skills::router_tests::index_probe_tests::stepping_subject_after_listen_to_skips_probe and ::stepping_subject_after_stick_on_skips_probe (nothing remembered; p0781wkb contract stub expects zero /catalog/match requests; turn goes to the picker). Shared assertion helper now takes the utterance text. Mutation: removing the filter reds all five guard tests (three "play the next episode" states + two new); restored. `cargo test --lib skills::` 791 pass. Spec: added a scenario to the skill-routing delta (guard tests the probed subject); `openspec validate --strict` passes. Gate: `make test-local` exit 0. Critic findings rebutted: none. Deferred: none.

### 2026-11-14 (Claude) - deployed to the Pi, silent checks only

`make update-pi` from the clean tree at `71593133`, 01:12–01:48 CET, exit 0, "Image freshness OK". Run inside the deploy window Maz gave for the night of 2026-11-13.

- Pi resolver `GET /catalog/match?q=`: "the world at one" → `b006qptc`, score 1, `source: programmes_index`; "more or less" → `b006qshd`, score 1, `source: directory`; a nonsense name → best score 0.14 (below the orchestrator's 0.9 threshold). "the next episode" → `p0781wkb` at score 1, as expected at the resolver; the guard that skips the probe is in the orchestrator.
- Not checked on the Pi: the orchestrator route itself (`route_path=index_probed`, the stepping guard). Any turn that exercises it plays or speaks, and it was 02:00. The VM acceptance ran in the loop's final gate.
- `make verify-pi`: exit 2 with one failure, the idle span-window check (`.scratch/verify-pi-idle-span-check-false-red/01`); the orchestrator had just restarted and had emitted no spans. Orchestrator active, NRestarts=0, resolver idle.
- Human check: say "play the world at one" (plays *World at One*), and "play the next episode" with nothing playing (must not play a programme called "The Next Episode").
