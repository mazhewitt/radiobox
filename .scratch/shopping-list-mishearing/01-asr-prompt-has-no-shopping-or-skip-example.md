# The recogniser's prompt has no shopping-list or skip example; measure one that does

Status: ready-for-agent (the measurement; changing the prod prompt afterwards is Maz's call)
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

