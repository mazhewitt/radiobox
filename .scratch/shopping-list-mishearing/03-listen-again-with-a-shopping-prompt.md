# Shopping turns: listen to the audio a second time, knowing it is a shopping item

Status: ready-for-human (escalated 2026-11-29, scratch-loop: two attempts failed) — was: ready-for-human (measured 2026-11-29; decision owed — see Comments) — was: ready-for-agent (unit 1, the confirmation on the prod recogniser, then unit 2 behind a flag that defaults to off; turning it on in prod is Maz's call)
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

### 2026-11-29 (scratch-loop measurement)

## Unit 1 result (reconciled from two independent runs, 2026-11-29)

**Method.** Quiet gate: before each run, Loki on the NAS was queried read-only from the Pi (`ssh radiobox-pi curl -G http://192.168.1.9:3100/loki/api/v1/query_range`, `{unit="radiobox-orchestrator.service"} |= "post-ASR transcript ready"`, last 20 min). It returned 0 turns before, between and after the runs.

On the Studio, a second radiobox-asr-server was started with the prod binary and the prod model file (`/usr/local/var/radiobox/models/ggml-large-v3.bin`; the eval copy has the same sha1). It ran with `RADIOBOX_ASR_INITIAL_PROMPT` set to the probe's shopping prompt, verbatim, on a spare loopback port (8651 in run A, 8661 in run B). It was driven by `cd tools/turn_audit; uv run radiobox-asr-eval run --out /usr/local/var/radiobox/turn-audit/asr-eval --split dev|holdout`. Timings were dev 705 clips in about 6:00 and holdout 100 clips in 0:51, with 0 errors. Afterwards the server was stopped and nothing was left on the port. Prod :8645 was not touched.

Two independent runs produced the same transcripts: all 705 dev clips identical, and 99 of 100 holdout clips identical. The one holdout difference is the repetition length of a fabricated "add butter" on a media clip.

Scoring uses the probe's own `norm()`/`item()` from `probe/redecode_with_shopping_prompt.py`, verbatim, against gold-dev.csv and gold.csv. It reproduces the probe's 106-clip set exactly, and compares with the existing `results/{dev,holdout}/large-v3__sentence5.jsonl` (prod prompt). The outputs are `results/{dev,holdout}/large-v3__shopping.jsonl`, outside the repo. The scoring script is `/private/tmp/claude-501/-Users-mazhewitt-projects-radiobox/a063fd1a-1c32-4cc7-8615-21c19fe73334/scratchpad/score.py`.

**whisper.cpp large-v3 (prod build), temperature 0, 106 human-labelled shopping clips (88 dev + 18 holdout)**

| Reading | Item exactly right (of 106) | Of the 76 clips whose item is not named in the shopping prompt |
|---|---|---|
| Prod prompt (large-v3__sentence5) | 94 | 66 |
| Shopping prompt (second server) | **97** | **68** |
| Right in at least one of the two | 99 | |
| Probe's claim (mlx-whisper) | 92 to 99 (+7) | 65 to 70 |

By split, prod prompt to shopping prompt: dev 77 to 81 (of 88), holdout 17 to 16 (of 18).

**The net gain is +3, under half the probe's +7 and below the issue's bar of 4 more clips right. The stop-and-report rule applies, so unit 2 should not be started.** The probe's prod-prompt baseline was 92 on mlx-whisper, while the whisper.cpp prod build already gets 94, so there is less left to fix. If the two punctuation-only changes are treated leniently, the net is still +3: chilli/chili counted right, and mini-cokes/mini cokes no longer counted as a fix. A second, differently written matcher (hyphens become spaces, and "to/on" is required before "shopping") gives 94 to 96 of 105. Under any matcher the gain is +2 or +3.

Gross movement is 5 fixed and 2 broken.
- Fixed: oatmeal to oat milk, charlotte to shallots, mini-cokes to mini cokes (hyphen only), tin salmon to tinned salmon, baked fiends to baked beans.
- Broke: "erin" to "margarine". The probe had already flagged this label as doubtful.
- Broke: "chilli flakes" to "chili flakes" (spelling only).
- Wrong in both readings and different from each other: puy lentils ("brie lentils" / "three lentils"), tinned tomatoes ("10 tomatoes" / "ten tomatoes"; the probe's fix did not reproduce), olive oil ("the foil" / "oil"), fennel tea ("penalty" / "tennel tea").
- Wrong in both readings and identical: shallots ("lots"), orchid food ("all kid food"), ajvar ("ivar").
- The probe's nitrile-gloves and batter-to-butter fixes were already right on the prod build.

Five truncated-gold shopping clips sit outside the 106 because their gold has no full item. All five moved the right way:
- "pouilly lentils" to "puy lentils to the shopping list"
- "put eggs on the shelf" to "...shopping list"
- "tin tomatoes ... show" to "tinned tomatoes ... shopping list"
- "add honey to the cake" to "...shopping list"
- "add butter to the show" to "...shopping list"
Counting them would rest on my reading of the transcripts rather than human gold, so they are not scored.

**The second reading does turn noise into shopping items (the hazard the issue warned about).** Of the 699 clips that are not a shopping add, the shopping prompt changed the transcript on 171. Six media clips (TV or false wakes, empty gold) became invented shopping adds:
- "hey, johnny." became "hey jarvis, add eggs to the shopping list."
- "hey jarvis, play that." became "...add a little bit of butter..."
- "play the whole city" became "add butter..."
- "you can get in careers ... dried fishes" became "...add a little bit of salt..."
- "post-cost, you can gum this in people's heads" became "...add a little bit of butter..."
- "...off the stove." (holdout) became "add butter to the shopping list", repeated.
The inserted items are the prompt's own words (butter, eggs) or close to them (salt). This is the model echoing the prompt, not recognising speech. Unit 2 would only re-read turns already claimed as shopping, which limits the exposure. A false wake that the classifier claims as shopping would still risk an invented item.

**Caveats.** Scoring is an exact match on the extracted item, so spelling variants count as wrong. The baseline differs from the probe's (94 vs 92) because this is the whisper.cpp prod build, not mlx-whisper. This was a fresh server process with the same weights and flags, not prod :8645. The dev run took about 6 minutes, not the "under two minutes" the issue estimated, though the box was quiet; the 51 s holdout run suggests that is just how long whisper.cpp takes, not load. It is one prompt at temperature 0, on clips from August to October. The 18 holdout clips have now been looked at twice. Whether to go ahead with unit 2 anyway is for Maz to decide.

Discrepancies: The two tables differ (A: 94 to 97 of 106; B: 94 to 96 of 105), but this comes only from how each run scored the clips, not from what the ASR heard. I checked the transcripts directly: results/dev/large-v3__shopping.jsonl and large-v3__shoprelisten.jsonl are identical on all 705 dev clips. On holdout, 99 of 100 match. The one that differs is a media clip ("...off the stove") where both runs invent "add butter to the shopping list" and only the length of the repetition tail varies. That is whisper.cpp repetition nondeterminism and has no effect on scoring.

Run A is correct. Run B's table is not on the issue's scale. A reused the probe's own norm() and item() from .scratch/shopping-list-mishearing/probe/redecode_with_shopping_prompt.py verbatim, and that is the metric the issue's 92 to 99 and the "fewer than 4 more clips right" threshold are defined on. B wrote its own matcher, and it moves the counts in two ways:
(1) Its norm() turns "-" into a space. Prod's "mini-cokes" therefore counts as right under the prod prompt, so B never shows it as fixed. A follows the probe, which keeps hyphens, and counts it as fixed.
(2) Its item() requires "to/on" before "shopping". That drops the holdout clip whose gold is "Jarvis, add oats the shopping list." (right in both readings), so B has 105 clips, not 106.
Oat milk also shows a different prod reading in each table ("oatmeal" vs unparseable), but both count it as fixed.

I also corrected one claim in A. It says counting chili/chilli as right gives +4. That leniency is applied to one side only: mini-cokes to mini cokes is also a punctuation-only change. Applying leniency to both gives +3, the same as the strict figure. Every scoring gives +2 or +3, so the verdict is the same either way: below the stop threshold of 4, and unit 2 should not be started.

### 2026-11-29 (scratch-loop escalation)

Escalated after two failed loop attempts. The implementer returned pushback: the work only goes ahead if unit 1 shows at least 4 more clips right, and that is not met. Unit 1 measured a net +3 (97 against 94 of 106; another scoring gives +2). The measurement also found that the shopping prompt invents items: 6 non-shopping media clips came back as shopping adds such as "add eggs/butter/salt to the shopping list", with the model echoing the prompt's own words. Building unit 2 (the optional initial_prompt in the ASR proto, keeping the turn's WAV on /listen, and the RADIOBOX_SHOPPING_RELISTEN flag) would go against the issue's own stop rule. Whether to override that is Maz's call. If he does, re-dispatch the item. No code changes were left in the tree to revert.
