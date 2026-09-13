# `extract_play_subject` leaves "on the bbc" in the subject, costing the probe short-circuit

Status: ready-for-human (triaged 2026-09-13) — needs the one decision it was filed for: should `extract_play_subject` strip provider clues ("on the bbc", "on spotify") before the index probe, at the cost of the regex growing towards eating title words? Pinned by a test; loop-able once decided.
Reported: 2026-08-02
Reporter: claude (found by writing the characterisation test the task asked for)

## What

`extract_play_subject` (`crates/radiobox-orchestrator/src/skills/bbc.rs:260`)
runs `PLAY_COMMAND_PATTERNS`, whose first pattern is `^play (?P<subj>.+)$`.
Greedy to the end of the utterance, so an explicit provider clue rides along:

```
extract_play_subject("play the archers on the bbc")
  → Some("the archers on the bbc")     // task 2.1 asked for "the archers"
```

Pinned today by `explicit_provider_clue_is_left_in_the_play_subject_today` in
`bbc.rs`, which is written to fail if the behaviour changes — deliberately, so
this cannot be fixed silently.

## Why it matters (and why it isn't urgent)

**Not** a wrong answer. The BBC skill still claims the turn — `\bbbc\b` fires
regardless of what the subject looks like — so the user gets BBC content.

The cost is latency, and it is slightly perverse. The subject is what the
**index probe** is asked (`PLAY_COMMAND_PATTERNS` exists for the probe gate,
task 3.2 — see the doc-comment at `bbc.rs:218`). `"the archers on the bbc"`
scores worse against the catalog and the programmes index than `"the archers"`
would, so it is less likely to clear the ≥0.9 short-circuit. **The most
explicit possible "this is BBC" phrasing is the one most likely to miss the
fast path and pay for the ~600 ms picker LLM that the probe was built to
remove.**

Unquantified: nobody has measured how far `"the archers on the bbc"` actually
scores below `"the archers"`, or how often the suffix phrasing occurs in real
turns. Both are cheap to check and should precede any fix.

## Why it wasn't fixed on the spot

Stripping a trailing provider clue changes the string handed to the probe,
which is a routing input — a different query can flip a turn between the
catalog short-circuit and the picker. That is a behaviour change to the
provider-routing path, not a tidy-up, and the same change wants a decision on
scope: only `on the bbc` / `on spotify`, or a general trailing-clue stripper?
The general version starts overlapping the scoped LLM's own filler-stripping
rules and can start eating real title words ("Live from the BBC").

## Where it lives

- `crates/radiobox-orchestrator/src/skills/bbc.rs:228` — `PLAY_COMMAND_PATTERNS`
- `crates/radiobox-orchestrator/src/skills/bbc.rs:260` — `extract_play_subject`
- `crates/radiobox-orchestrator/src/skills/bbc.rs` — the pinning test
- `openspec/changes/archive/2026-09-13-provider-routing-index-probe/tasks.md` §2.1, §3.2

## Related

- [[README]] — the programme; task 2.1 is where this surfaced
- [[11-bbc-intent-live-radio-misfire]] — also a "the extraction layer produced
  the wrong string" bug, but that one is the LLM and this one is a regex
