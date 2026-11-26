# "Play volume 7" should set the volume: a volume command with a stray leading "play"

Status: done (2026-11-26, on main, not deployed: the Pi deploy of the same morning shipped the commit before it) — was: ready-for-agent (2026-11-24 — decided by Maz; one deterministic claim, orchestrator-only, offline-verifiable)
Priority: low (the `sentence5` ASR prompt already fixes the clip that showed it; this is the backstop that survives an ASR change)
Reported: 2026-11-24
Reporter: mazda (via the 2026-11-23 Spotify session), written up by claude
Related: `01-volume-commands-heard-as-play.md` (the cause and the prompt fix)

## What happened

Pi, 2026-11-23 19:02:40 UTC, clip `69157c16`: said "volume seven", prod heard
"play volume 7". No deterministic claim matched, the turn went to the BBC skill, and
the user got a BBC clarify prompt.

## Decision (Maz, 2026-11-24)

Build a deterministic claim for the volume shape with a stray leading verb. It is a
backstop: the prompt change in `01` fixes this clip today, but the next ASR model or
prompt change can bring the mishearing back, and a regex claim does not move.

## What to build

A whole-utterance transcript of the form `play [set] volume <level>` or
`play volume up|down` is claimed deterministically and dispatched exactly as the same
utterance without the leading "play":

| Heard | Dispatched as |
|---|---|
| "play volume 7" / "play volume seven" | `volume_set` 7 |
| "play set volume 7" | `volume_set` 7 |
| "play volume up" / "play volume down" | volume up / down |

- Anchor on the whole utterance (after the wake phrase is stripped, ignoring case and
  trailing punctuation). "play volume 4 by black sabbath" and "play volume one of the
  proms" are not volume commands and must fall through to normal routing unchanged.
- Levels follow whatever the existing spoken volume claim accepts (digits and number
  words, the same range and the same out-of-range refusal). Do not add a second parser:
  strip the stray verb and hand the rest to the existing claim.
- Only "play" is in scope. Do not generalise to other verbs without a clip that shows it.

Assumption (claude, not Maz): a bare "play volume 4" is taken as a volume command even
though an album of that name exists. Say so in the commit if this proves wrong in the
corpus.

## Test surface

- First, failing: next to `voice_utterance_set_volume_7_e2e_posts_absolute_percent_70`
  (`crates/radiobox-orchestrator/src/skills/playback_control/volume.rs`), the same
  end-to-end shape for "play volume 7": the resolver receives the absolute percent 70
  and no LLM call is made.
- A table test for the claim: the three rows above claim; the two non-volume examples
  above do not.
- If the picker or aggregator corpus has rows of this shape, they must still pass
  (`make test-local` covers it).

Spec: add the scenario to the capability that holds the spoken volume commands
(`openspec/specs/`, find it from the existing volume scenarios), tag the test, and
record it with `python3 scripts/spec_trace.py apply`.

## Comments

- 2026-11-26 (claude): built.
  - `PlaybackControlSkill::match_regex` (`skills/playback_control/mod.rs`) tries the
    utterance as heard; if nothing claims it and it starts `play volume ` or
    `play set volume `, it tries again without the "play". The existing anchored volume
    patterns decide, so there is no second parser.
  - Spec: `playback`, scenario 'Voice utterance "play volume 7" with a stray leading
    "play" sets volume 7'.
  - Tests: `voice_utterance_play_volume_7_e2e_posts_absolute_percent_70` (`volume.rs`)
    and the table `stray_leading_play_volume_shape_claims_only_whole_volume_commands`
    (`volume_set_voice_tests.rs`). Both red before the change, and red again with the
    new function made to return nothing.
  - Follows from the design, not in the table above: "play set the volume to 7" is
    claimed too; "play volume 12" is not claimed, exactly as "volume 12" is not.
  - No picker, aggregator or decider corpus row has this shape, so none changed.
  - The assumption about a bare "play volume 4" stands unchallenged: nothing in the
    corpus asks for an album of that name.
