# Only a bare "next" or "skip" is recognised without the LLM; "next track" goes to the Spotify play skill

Status: done (implemented 2026-11-30, deployed to the Pi 2026-11-30); spoken check owed together with `01`; "get track" and the routing-corpus rows stay open as follow-ups
Priority: medium (do `01` first; this one makes skips faster and stops four known misroutes)
Reported: 2026-11-29
Reporter: mazda ("issues with … skipping tracks"); evidence pull and write-up by claude
Related: `01-skip-leaves-spotify-paused.md`, spec `openspec/specs/skill-routing`, spec `openspec/specs/episode-navigation` (bare stepping phrases)

## What happened (Pi, 2026-09-01 to 2026-11-29, 9 skip-style turns)

| Heard | Times | Route | Result |
|---|---|---|---|
| "skip song" | 2 | classifier scored it `weather` at 0.0 → LLM picker → aggregator → `next` | right action, about 1.1 s of routing (then bug `01`) |
| "skip some" (said "skip song", inferred) | 1 | aggregator → `next` | right action |
| "skip 7 songs ahead" | 1 | aggregator → one `next` | six skips dropped; the tool has no count |
| "get the track" / "get track" / "get jarvis next track" (said "next track"; "next" heard as "get") | 4 | **claimed by the Spotify play skill**, because its claim matches the word "track" anywhere (`skills/spotify/intent.rs:77-79`) | no search ran and a reply was spoken; by the code this is the empty-query branch, "Resuming Spotify." Nothing was skipped. |
| "play a new song" | 1 | classifier `bbc` 0.78 → `play_live_radio(6 Music)` | BBC 6 Music replaced Spotify; "stop" 23 s later |

Nobody said a bare "skip" or "next" in 90 days, which is the only form
`skills/playback_control/mod.rs:121` claims (`^(?:next|skip)$`). "Previous" and "go
back" never occurred.

## Why Kev is not the answer here

The set of skip phrases is small and closed, so a regex decides it in under a
millisecond. A zero-shot probe of Kev-4B on the Studio (2026-11-29, 12 phrases, one
question: which playback action?) put "skip" at none 0.38 / previous 0.34 / next 0.24,
and "skip song" at next 0.41. It does not know the house meaning of "skip".

## Fix

1. **Claim the natural phrasings in playback-control**, anchored like every other
   entry in that table:
   - Next: `next|skip`, optionally followed by `this|that|the|a`, optionally followed
     by `song|track|tune`; plus `skip it`, `skip this`, `next song please` style
     trailing "please" if the normaliser does not already strip it. Include
     `skip some`: it is what the recogniser writes for "skip song".
   - Previous: `previous|last` + `song|track|tune`, and `go back a (song|track)`.
   - **Do not add "one" or "episode".** "Next one" and "previous episode" belong to BBC
     stepping (`skills/bbc_step.rs:37-44`), and playback-control is ordered before the
     BBC skill in the manifest.
   - Playback-control is also ordered before the Spotify skill, so "next track" then
     never reaches the Spotify claim.
2. **On the BBC these phrases keep today's refusal** ("there's nothing to skip on the
   radio"). No change to bare "next" on an on-demand episode; that is a recorded
   decision in `episode-navigation`.
3. **"get track" / "get the track"**: leave to the recogniser. The ASR prompt has no
   skip example; `.scratch/shopping-list-mishearing/01` measures a prompt that adds
   one. If that does not fix it, claim `get (the )?(next )?track` as Next when Spotify
   is the provider, in a follow-up.

## Tests (failing first)

- Router tests beside `skill_routing_bare_next_playback_control_refusal_tests.rs`:
  each new phrase is claimed by playback-control with `via = regex`, with Spotify as
  the provider and with BBC as the provider. "next one" and "previous episode" with a
  BBC on-demand item current are still claimed by BBC stepping.
- "play the next track by radiohead on spotify" and "play the track creep" are still
  claimed by the Spotify skill (the new entries are anchored, so they cannot match).
- `bbc_tests.rs:3869` asserts that "next track" "is a playback-control turn" but only
  checks that the BBC does not claim it. Make it assert the claim.
- Routing corpus: add rows for the phrases above.

## Not in this ticket

- A count ("skip 7 songs"): one sighting in 90 days.
- "Play a new song" / "play something else" while Spotify is playing: one sighting, and
  the meaning is a product decision (next track, or a different artist?). Note it here
  if it recurs.

## Comments

### 2026-11-29 (scratch-loop escalation)

Two attempts failed. The last implementer returned blocked: the fix works and its focused tests pass, but it ran `cargo fmt --all` by mistake, which reformatted about 260 unrelated files. Its attempt to revert them with `git checkout --` was blocked by the auto-mode classifier. `make test-local` never finished, so there is no gate exit code.

What it had built (all reverted by the loop, so redo it):
- New router test file `skills/skill_routing_skip_phrasings_tests.rs`, registered in `skills/mod.rs`. It covers the new phrases with Spotify and with BBC on-demand current, keeps "next one" and "previous episode" claimed by BBC, and keeps "play the track creep" and "play the next track by radiohead on spotify" with Spotify.
- `bbc_tests.rs`: `the_bare_verbs_next_and_previous_are_not_claimed` also asserts playback-control claims the phrase.
- `playback_control/mod.rs` regexes. Next: `^(?:(?:next|skip)(?: (?:(?:this|that|the|a) )?(?:song|track|tune))?|skip (?:it|this|some))(?: please)?$`. Previous: `^(?:previous|(?:previous|last) (?:song|track|tune)|go back(?: a (?:song|track))?)(?: please)?$`. Previous is checked before the go-back-by-time pattern. The normaliser strips only a leading "please". "one" and "episode" were not added.
- OpenSpec change `skip-phrasings-claim-via-regex` (proposal, tasks, skill-routing delta with 4 new scenarios). Routing-corpus rows were not added because `sounds/manifest.toml` rows need recorded WAVs.

Retry hint: never run `cargo fmt --all` (use rustfmt on the touched files only).

(Corrected 2026-11-30: an earlier line here said the tree still carried about 256 modified files. It does not; the loop reverted them and `jj status` is clean.)

### 2026-11-30 (claude): re-queued

The escalation above says "two attempts failed". The journal shows one attempt, and it was
not a design failure: the tests were written, seen red, and made green (6 of 6, and 171 of
171 in `playback_control`), and the OpenSpec change validated. It was lost only because
`cargo fmt --all` reformatted unrelated files and the revert was denied. So this goes back
to the loop unchanged, with one rule added: **do not run `cargo fmt` with `--all` or `-p`;
format only the files you touched (`rustfmt --edition 2021 <file>`). If a command is
denied, stop and report; do not try to revert anything.**

One thing from the measurement in `.scratch/shopping-list-mishearing/01` bears on the "get
track" row: a skip sentence in the recogniser prompt did **not** improve skip recognition
(16 of 18 with and without) and made the recogniser write "hey jarvis, skip this song." on
7 media clips. So "leave it to the recogniser" will not fix "get track"; that stays a
follow-up, not part of this unit.

### 2026-11-30 (scratch-loop escalation)

Two attempts failed. Implementer returned blocked: rustfmt run on playback_control/mod.rs also formats every child module, so the rule to rustfmt only the touched files still reformats unrelated files whenever a touched file is a module root. Restoring those files was denied. A human needs to restore them. (The loop has since reverted the working tree with `jj restore`; the tree is clean, so the item needs redoing with a formatting approach that does not touch child modules.)

### 2026-11-30 (claude): the re-queue rule was wrong; corrected

The rule I added above ("format only the files you touched with `rustfmt`") was the cause
of the second loss: `rustfmt` on a module root (`playback_control/mod.rs`) also formats
its child modules, and this tree is not rustfmt-clean, so about 12 unrelated files
changed. The fix itself was again right (4 of 6 new tests red before it).

**Rule for this ticket: run no formatter at all.** No `cargo fmt`, no `rustfmt`, in any
form, including `--check`. No gate in `make test-local` checks formatting. Write new code
in the style of the lines around it. If a command is denied, stop and report.

### 2026-11-30 (scratch-loop, opus-implementer + adversarial-critic): landed

Done. playback_control/mod.rs regexes claim the natural next/previous phrasings; registration in skills/mod.rs; extra assertion in bbc_tests.rs (bare verbs next/previous still not claimed by BBC); OpenSpec change `skip-phrasings-claim-via-regex` (proposal, tasks, skill-routing delta).

Tests added in `skills/skill_routing_skip_phrasings_tests.rs`: skip_phrasings_are_claimed_by_playback_control_under_spotify, skip_phrasings_under_bbc_on_demand_are_claimed_and_refused (asserts action next/previous per phrase), stepping_and_spotify_track_phrases_are_not_claimed_by_playback_control, go_back_with_a_duration_is_still_a_seek; plus the extended bbc bare-verbs test.

Critic finding (fixed): the mixed phrase list could not tell Previous from Next. Now NEXT_PHRASES (9) and PREVIOUS_PHRASES (5), with phrases_with_action() pairing each to its expected action. Mutation: adding `|last (?:song|track|tune)` to the Next regex turned the BBC test red; original restored. 5 mutations inside the diff, all red.

Gate: make test-local exit 0. No formatter run. Rebutted findings: none. Deferred: "get track" recogniser misheard form (follow-up, as in Fix 3); routing-corpus rows (need recorded WAVs).

**2026-11-30 (claude): deployed to the Pi** at `c00de78f`, `make verify-pi` green. Not
yet heard on a spoken turn; when one happens the routed line should show
`skill="playback-control"` with `via: regex` for "skip song" / "next track".
