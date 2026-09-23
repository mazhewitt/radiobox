# "Play the world at one" plays BBC World Service — intent extraction misfires to live radio

Status: needs-info — **downgraded 2026-08-02 from ready-for-agent.** The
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
