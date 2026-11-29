# The recogniser's prompt has no shopping-list or skip example; measure one that does

Status: ready-for-human (measured 2026-11-29; decision owed — see Comments) — was: ready-for-agent (the measurement; changing the prod prompt afterwards is Maz's call)
Priority: high (about 1 in 8 items sent to the family group is wrong or probably wrong)
Reported: 2026-11-29
Reporter: mazda ("issues with … understanding things onto the shopping list"); evidence pull and write-up by claude
Related: `02-check-the-item-before-sending.md`, `.scratch/asr-initial-prompt-play-bias/01-volume-commands-heard-as-play.md` (the last change to the same prompt; its watch runs to 2026-12-04), `.scratch/asr-prod-corpus-eval/` (the eval tool), `.scratch/spotify-skip/02-skip-phrasings-fall-to-the-llm.md`

## What happened (Pi, 2026-08-31 to 2026-11-29)

159 real shopping-list turns in 127 sessions; 143 items sent to the family group.
Every turn is in `probe/shopping_turns_table.md`.

| | Count | Share of 143 sent |
|---|---|---|
| Clearly misheard and sent | 13 | 9% |
| Probably misheard and sent | 6 | 4% |
| Sessions with a retry | 12 of 127 | 9% of sessions |
| Sessions where the wrong item stayed in the group beside the right one | 6 | |

What was heard, with what was meant (taken from the retry or from the family's reply in
the group):

- Short common words: cheddar → "that", then "chenith"; butter → "potter"; butter →
  "boxes"; shallots → "lots"; onions → "me"; eggs → "x"; bacon → "the weeknd".
- Less common words: nitrile → "night trail"; viscose → "vsco's"; orchid food → "all kid
  food"; basmati → "marcy"; passata → "posata"; ajvar → "ivar"; bin bags → "advin bags".

It did not get better with large-v3: 9 of 50 sent items wrong or probably wrong since
2026-11-01, against 10 of 93 on medium.en before. The numbers are small, so read that
as "no improvement", not "worse".

## Cause (what the code shows)

- The prompt (`deploy/asr-vocabulary.txt`) is example commands: play, volume, stop,
  Spotify artists. It has **no "add … to the shopping list" sentence and no skip
  sentence**. Its only grocery word is "Mini-Cokes". It contains "The Weeknd", and
  "bacon" was once heard as "the weeknd".
- The 2026-11-01 eval showed prompt shape was the largest single lever (416 → 577
  correct on the same model).
- The server decodes greedily (`best_of: 1`) and returns text only
  (`radiobox-asr-server/src/lib.rs:109-138`): no word probabilities, no second
  hypothesis. The prompt is fixed at model load and cannot be set per request.

## The measurement

Data: `/usr/local/var/radiobox/turn-audit/asr-eval/` on the Studio. The human-labelled
set has 106 shopping clips (88 in `gold-dev.csv`, 18 in `gold.csv`). Tool:
`radiobox-asr-eval run … --prompt-file` (see `.scratch/asr-prod-corpus-eval/02-laptop-handoff.md`).
Prompt drafts live in `asr-eval/prompts/` (`sentence5.txt` is prod).

Run on the dev split, then once on the holdout for the winner:

1. **Baseline**: `sentence5.txt` as deployed.
2. **Variant A, one more sentence**: add "Hey Jarvis, add oat milk to the shopping
   list." and "Hey Jarvis, skip this song." Keep the closing "Thank you.".
3. **Variant B, a shopping sentence with the family's usual items**: as A, plus one
   sentence listing about ten items: the most-sent ones (oat milk, butter, eggs,
   cheddar, onions) and ones that have been misheard (shallots, passata, basmati rice,
   bin bags, nitrile gloves). The 2026-11-01 result was that a word list hurt and
   sentences helped, so keep it a sentence.
4. **Variant C, a second pass for shopping turns only**: transcribe the 106 shopping
   clips with a prompt that is only shopping sentences. This models "once the turn is
   known to be a shopping add, decode the same audio again with a shopping prompt". It
   is only worth building if it clearly beats B, because it needs a per-request prompt
   in the ASR proto and adds about 400 ms.

Report for each: shopping items exactly right (of 106); whole-set score against the
baseline, per stratum, so a gain on shopping is not paid for elsewhere; any transcript
that echoes the prompt (an item from the prompt appearing where the gold has another);
volume and stop commands heard as "play" (the 11-27 fix must hold).

Also replay the turns from the table above that have a known intended item (the 13
clear ones), if their clips are on the NAS (`wake-clips/date=…/`, joined by turn id from
the `wake_clips.uploaded` log line). They are the cases the gold set may not contain.

While the clips are being decoded, record whisper's mean token probability for the
item words, right and wrong. If wrong items score clearly lower, that is a second
signal for `02` and is worth exposing from the server. If they do not, say so and drop
the idea.

**Do not run the eval while the family is using the box**: prod ASR runs on the same
Studio. Run it late evening or during the school day, and say when it ran.

## Done when

- A table of the four runs is appended here, with the eval command lines.
- A recommendation: which prompt, or none. If a new prompt wins, the prompt file change
  is prepared as its own commit but **not deployed**: the `sentence5` watch ends
  2026-12-04, and two prompt changes inside one watch window cannot be told apart.

## Comments

**2026-11-29 (claude): variant C was probed the same evening and has its own ticket.**
Decoding the 106 shopping clips a second time with a shopping-only prompt took the
item from 92 right to 99 (`03-listen-again-with-a-shopping-prompt.md`,
`probe/redecode_with_shopping_prompt.py`; mlx-whisper, so `03` unit 1 repeats it on
the prod build). That removes C from this ticket's runs. Variants A and B are still
worth measuring: they are what helps the first reading, the skip phrases, and the
turns that never get recognised as shopping at all ("at oakmilk, the shopping list").
The probe has looked at the 18 holdout shopping clips once; choose between A and B on
the dev split.


### 2026-11-29 (scratch-loop measurement)

## Method

Both runs used the Studio on 2026-11-29/30 and were read-only. Neither changed deploy/asr-vocabulary.txt, deployed anything or wrote to the repo.

- **Quiet check.** Before each run, Loki was checked for quiet with `ssh radiobox-pi curl -G http://192.168.1.9:3100/loki/api/v1/query_range` and the query `{unit="radiobox-orchestrator.service"} |= "post-ASR transcript ready"` over the last 20 minutes. It returned 0 turns every time.
- **Eval command.** Each prompt ran through `radiobox-asr-eval run --split dev|holdout --model /usr/local/var/radiobox/models/ggml-large-v3.bin --prompt-file <prompt> --asr-server target/release/radiobox-asr-server --eval-asr target/release/eval-asr`. The tool starts its own server on a spare port (8661 in one run, 8651 in the other). Prod 8645 and dev 8646 were not touched.
- **Prompts.**
  - Baseline is sentence5, the same as deploy/asr-vocabulary.txt.
  - A is sentence5 with "Hey Jarvis, add oat milk to the shopping list. Hey Jarvis, skip this song." inserted before "Thank you."
  - B is A plus a ten-item family shopping sentence (oat milk, butter, eggs, cheddar, onions, shallots, passata, basmati rice, bin bags, nitrile gloves).
- **Two independent runs.** The two runs produced byte-identical baseline and A transcripts, because greedy decoding is deterministic.
- **Shopping set.** The shopping set is the 106 clips with flag=ok, a "shopping" gold and an item that the regex in probe/redecode_with_shopping_prompt.py can extract: 88 on dev and 18 on holdout.
- **Choosing the winner.** The winner was chosen on dev: A, which ties B and is simpler. Holdout was then run once, for baseline and A only.
- **Run time.** About 370 s per prompt for the 705 dev clips and about 52 s for the 100 holdout clips. Server p50 went from 249 to 257 ms (A) and 260 ms (B). That is about +8–10 ms, which is negligible.

## Results

**Dev (705 clips: 592 scored commands, 88 shopping clips)**

| Prompt | Shopping items right (/88) | Whole-set command match (/592) | divergence /12 | entity /272 | ordinary /145 | short /163 | Empty | Media clips given text (/113) | Prompt echoes on non-command clips | Volume/stop heard as play | Skip phrases right (/18) |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Baseline | 77 | 534 | 9 | 243 | 124 | 158 | 42 | 108 | 0 skip/shopping echoes | 0 | 16 |
| A | **80** | **538** | 9 | 246 | 125 | 158 | 41 | 111 | **5 × "hey jarvis, skip this song."** (all flag=media, gold empty) + 1 "yeah, oat milk." | 0 | 16 |
| B | **80** | 537 | 9 | 245 | 125 | 158 | 41 | 111–112 | 3+ "oat milk" echoes on media clips; one B wording looped the prompt list ("cheddar, onions, cheddar, onions, ...") | 0 | 16 |

**Holdout (100 clips: 84 scored commands, 18 shopping clips), run once**

| Prompt | Shopping items right (/18) | Whole-set (/84) | Empty | Media given text (/16) | Echoes | Volume/stop as play |
|---|---|---|---|---|---|---|
| Baseline | 17 | 74 | 8 | 15 | 0 | 0 |
| A | 16 | 73 | 8 | 16 | **2 × "hey jarvis, skip this song."** (flag=media) | 0 |

**Combined shopping score:** baseline 94/106, A 96/106 (+2).

### Clip-level detail

**What A fixes on dev (B fixes the same clips):**
- "oatmeal" is now oat milk.
- "tin salmon" is now tinned salmon.
- "baked fiends" is now baked beans.

**Changed but not fixed:**
- One olive-oil clip went from "the foil" to "oil". It is still wrong.

**Differences with B:**
- B alone fixes one "charlotte" to shallots.
- B alone breaks "butter" to "batter".

**Wrong under all three prompts:**
- puy lentils
- "10 tomatoes" for tinned tomatoes
- "lots" for shallots
- orchid food
- ajvar
- mini cokes. This is a hyphen artefact of the item regex, not a real miss.

**Holdout differences:**
- "fennel tea" is wrong under both prompts ("penalty" against "tennel tea").
- "chili/chilli flakes" is a spelling difference.

**Non-shopping changes, gold flag ok:** A gained 5 and lost 4 against baseline on dev, and moved none on holdout. This is noise.

**Other checks:**
- Skip recognition did not improve: 16/18 under every prompt.
- The 2026-11-27 volume/stop fix holds: 0 heard as play under every prompt. The denominator is 146 or 154 depending on the gold filter.

## Verdict

Do not change the prod prompt on this evidence.

- **Small gain.** A's gain is small: +3 of 88 shopping clips on dev, +2 of 106 combined, and +4 of 592 on the whole set. On holdout it is level or one clip behind. None of this can be told apart from noise.
- **New regression.** A has a regression that the accuracy columns do not show. The "skip this song" example makes whisper write "hey jarvis, skip this song." on 7 of 805 media/noise clips. On those clips the baseline wrote harmless text. If such a transcript reached the orchestrator it would cause a false skip.
- **Drop B.** B adds nothing over A and spills shopping words onto unrelated clips, including one prompt-loop runaway. Drop it.
- **If a shopping prompt is ever wanted:** the oat-milk sentence alone is the candidate, without the skip sentence. It would need a re-run and a check of the false-skip path first.
- **Remaining lever:** the 03 shopping-only re-decode probe (92 to 99 on mlx-whisper) still looks like the only large lever. It still needs to be confirmed on this whisper.cpp build.
- **Watch window:** nothing is deployed, and the sentence5 watch window runs to 2026-12-04.

## Caveats

- **Run A's echo claim was wrong.** Run A reported no prompt echoes. Re-reading the raw transcripts disproved this: Run A's own results/dev/m1_A.jsonl holds the 5 skip echoes, and results/holdout/m1_A.jsonl holds the 2 holdout ones. Run A's echo check looked only at shopping items on gold-command clips.
- **Variant B wording differed between the runs.** One run used "Hey Jarvis, add ... to the shopping list.", the other a bare list. The two B wordings differ on 53 dev transcripts. Both score 80/88 on shopping and 537 or 538 on the whole set, so the verdict is the same.
- **Not done:**
  - Token probabilities: radiobox-asr-server returns text only (crates radiobox-asr-server src/lib.rs:109-138), so the signal for ticket 02 is unmeasured.
  - The NAS wake-clip replay of the 13 clear misheard turns.
- **Not comparable with earlier figures.** whisper.cpp large-v3 at temperature 0 gives baseline 94/106, against the mlx-whisper probe's 92/106. The Nov 1 sentence5 figure of 598/676 was on an earlier set. None of these are like-for-like.
- **Small samples.** 3 items is within noise for 88 clips.
- **Gold quality.** The dev gold is mostly autogold plus the human labels from the 2026-11-01 eval. All 7 skip-echo clips are human-labelled media.
- **Column reading not checked.** "Media given text" is read from the scorer's media → command counter. That reading was not checked against asr_eval_score.py.
- **Artefacts kept:**
  - /usr/local/var/radiobox/turn-audit/asr-eval/results/{dev,holdout}/m1_{base,A,Bv}.* (`score` was not run, so report-dev.md and report-holdout.md are untouched)
  - /private/tmp/claude-501/-Users-mazhewitt-projects-radiobox/a063fd1a-1c32-4cc7-8615-21c19fe73334/scratchpad/ev/results/{dev,holdout}/
  - scratchpad scripts an.py and p/an.py. p/an.py now points at holdout.

Discrepancies: The two runs agree on every accuracy count (shopping 77/80/80 of 88 on dev and 17/16 of 18 on holdout; whole set 534/538/537 of 592 on dev and 74/73 of 84 on holdout; same strata; empty 42/41/41; media 108/111 of 113). Baseline and A transcripts were identical in both runs (0 differences on dev and holdout).

Where they disagree:
1. Prompt echoes. Run A reported 0 echoes for every prompt and was wrong. Re-checked on the raw transcripts: prompt A writes "hey jarvis, skip this song." on 5 dev clips and 2 holdout clips. All 7 are human-labelled flag=media with empty gold. On the same clips the baseline wrote harmless text such as "thank you." or "hey jarvis, play that." Run A's echo check looked only at shopping items against gold commands. Its Bv prompt also echoes: 3 media clips give "oat milk", and 2 of them loop the prompt as "add oat milk, butter, eggs, cheddar, onions, cheddar, onions, ...". Run B's echo counts are correct.
2. Volume/stop denominator: 146 (Run A) against 154 (Run B), because the two runs filtered gold differently. Both found 0 heard as play under every prompt.
3. Variant B used different text in each run (53 clips differ), but both score 80 of 88 and tie with A.
4. A small slip in Run B: its holdout cell says "-2". The real figure is -1 (17 to 16).

Resolution: the accuracy numbers are confirmed. Run A's "no echoes" claim is wrong. The final verdict should be not to ship A as it stands, because the skip-this-song echo on media audio is a false-skip risk.
