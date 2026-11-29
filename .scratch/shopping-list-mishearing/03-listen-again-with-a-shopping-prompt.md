# Shopping turns: listen to the audio a second time, knowing it is a shopping item

Status: ready-for-agent (unit 1, the confirmation on the prod recogniser, then unit 2 behind a flag that defaults to off; turning it on in prod is Maz's call)
Priority: high (halves the item errors in the probe, and cannot affect any other command)
Reported: 2026-11-29
Reporter: mazda ("I would like things that go on the shopping list to be re-examined for an item that you might buy"); probes and write-up by claude
Related: `01-asr-prompt-has-no-shopping-or-skip-example.md` (its variant C is this), `02-check-the-item-before-sending.md` (the check that runs after this), spec `openspec/specs/shopping-list-write`, spec `openspec/specs/asr-server`

## The idea

Once a turn is known to be "add … to the shopping list", the box knows something the
recogniser did not when it first transcribed the audio: the middle of the sentence is a
thing to buy. So decode the same audio again with a prompt made only of shopping
sentences, and take the item from that reading.

## What was tried (2026-11-29, on the Studio)

**Re-reading the text does not work.** Asked to rewrite a heard item as "the thing a
household would buy that sounds like it" (`probe/gemma_item_reexamine.py`):

| Model | Misheard items repaired (of 14 with a known answer) | Good items changed (of 79) |
|---|---|---|
| gemma4:e4b-nvfp4 (prod) | 1 | 8, including "gin" → "ginger" and "spelt flakes" → "oat flakes" |
| gemma4:12b | 3 (nitrile, basmati, whole milk) | 2, both harmless |

"chenith" became "cinnamon" and "zenith"; "posata" became "pasta". The sound is gone
from the text, so the model guesses. Kev cannot do it either (see `02`).

**Re-reading the audio does.** `probe/redecode_with_shopping_prompt.py`, on the 106
human-labelled shopping clips in the ASR eval set, whisper large-v3 at temperature 0:

| Reading | Item exactly right (of 106) | Of the 76 clips whose item is not named in the shopping prompt |
|---|---|---|
| Prod prompt (`deploy/asr-vocabulary.txt`) | 92 | 65 |
| Shopping prompt | **99** | **70** |
| Right in at least one of the two | 100 | |
| Kev choosing between the two when they differ | 99 | 70 |

What the second reading fixed: "charlotte" → shallots, "large night trail gloves" →
large nitrile gloves, "batter" → butter, "10 tomatoes" → tinned tomatoes, "baked
fiends" → baked beans, "tin salmon" → tinned salmon, "oatmilk" → oat milk. It made
nothing worse that the first reading had right, with one doubtful case: the label says
"erin", the second reading says "margarine".

Still wrong in both readings: puy lentils ("brie lentils"), shallots once ("lots"),
orchid food ("all kid food"), ajvar ("ivar"), fennel tea ("penalty" / "tennel tea"),
olive oil ("the foil" / "oil"). Four of those six are what the check in `02` holds.

**Kev adds nothing at the choosing step.** It picked the right reading 8 times of 11,
and never picked a wrong reading over a right one, but simply taking the shopping
reading scores the same 99. Kev's place is the check afterwards (`02`).

Limits of the probe: mlx-whisper, not the whisper.cpp build prod runs; one prompt,
not tuned; the 18 holdout clips were included (nothing was tuned on them, but they
have now been looked at once); the clips are from August to October.

The shopping prompt used:

> Hey Jarvis, add oat milk to the shopping list. Hey Jarvis, put butter on the shopping
> list. Hey Jarvis, add eggs, cheddar, onions and olive oil to the shopping list. Hey
> Jarvis, add bin bags to the shopping list. Thank you.

## Unit 1: confirm on the prod recogniser

Start a second `radiobox-asr-server` on a spare port with
`RADIOBOX_ASR_INITIAL_PROMPT` set to the shopping prompt (same model file as prod) and
run the shopping clips through it with `radiobox-asr-eval run --server …`; compare
with the existing `large-v3__sentence5` results for the same clips. Report the same
table. Also run the **non-shopping** clips whose prod transcript contains "shopping"
or which the classifier would send to the shopping skill, to see what a shopping prompt
does to audio that is not a shopping add (TV speech, false wakes): the second reading
must not turn noise into an item.

Run it when the box is quiet (prod ASR shares the Studio); it is under two minutes.
Stop here and report if the gain is less than half of the probe's (fewer than 4 more
clips right).

## Unit 2: build it, default off

1. **ASR server**: `TranscribeRequest` gains an optional `initial_prompt`. Empty means
   the server's own prompt, as today. `transcribe_wav` uses it for that request only.
2. **Orchestrator**: the `/listen` path keeps the turn's WAV until the turn ends, and
   the shopping skill can ask for a second transcription with the shopping prompt
   (the prompt text lives in one file under `deploy/`, beside `asr-vocabulary.txt`,
   and reaches the orchestrator by env).
3. **Shopping skill**: after the turn is claimed (regex or LLM) and an item is in
   hand, when `RADIOBOX_SHOPPING_RELISTEN=on`:
   - transcribe again with the shopping prompt, under its own short deadline
     (1,500 ms; the first pass took about 400 ms in prod);
   - if the second transcript is itself a shopping add and its item differs, use the
     second item;
   - if the second pass fails, times out, or is not a shopping add, keep the first
     item. The second pass must never lose an item.
   - Log both items and which was used (`item_first`, `item_relisten`,
     `item_source`).
   - Typed turns (WhatsApp control group) have no audio and skip this.
4. Then the check in `02`, if that is built, runs on the chosen item.

Cost: one more decode on shopping turns only, about 12 a week.

## Tests (failing first)

- ASR server: a request with `initial_prompt` uses it; the next request without one
  uses the server's prompt again (no leak between requests).
- Skill, with a stub ASR: second reading differs and parses → second item sent and
  spoken; second reading times out → first item sent; second reading is not a
  shopping sentence → first item sent; flag off → no second call.
- A typed turn makes no second call.
- Spec: scenarios in `shopping-list-write` and `asr-server` for the above.

## Deploy note

Two hosts: the ASR server on the Studio (`make deploy-macstudio`) first, since an old
server ignores the new field safely only if the proto change is additive (it is), then
the Pi. Rollback: the flag.

## Comments
